use fokus::{query, SOCKET};
use objc2::rc::autoreleasepool;
use objc2_app_kit::NSRunningApplication;
use objc2_foundation::NSString;
use serde_json::json;
use std::{
    env, io,
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::net::UnixStream,
    },
    process::Command,
    thread,
    time::Duration,
};

// Ask the kernel to wake this agent when Nomore exits. Register before
// blocking so an exit between the lookup and registration returns ESRCH.
fn watch_exit(pid: i32, seconds: i64) -> io::Result<bool> {
    unsafe {
        let fd = libc::kqueue();
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let queue = OwnedFd::from_raw_fd(fd);
        let change = libc::kevent {
            ident: pid as usize,
            filter: libc::EVFILT_PROC,
            flags: libc::EV_ADD | libc::EV_ONESHOT,
            fflags: libc::NOTE_EXIT,
            data: 0,
            udata: std::ptr::null_mut(),
        };
        let mut event = std::mem::zeroed::<libc::kevent>();
        let timeout = libc::timespec {
            tv_sec: seconds,
            tv_nsec: 0,
        };
        let count = libc::kevent(queue.as_raw_fd(), &change, 1, &mut event, 1, &timeout);
        if count < 0 {
            return Err(io::Error::last_os_error());
        }
        if event.flags & libc::EV_ERROR != 0 {
            return Err(io::Error::from_raw_os_error(event.data as i32));
        }
        Ok(count > 0)
    }
}

fn running_pid() -> Option<i32> {
    autoreleasepool(|_| {
        let id = NSString::from_str("io.github.rezayov.nomore");
        NSRunningApplication::runningApplicationsWithBundleIdentifier(&id)
            .iter()
            .find(|app| !app.isTerminated())
            .map(|app| app.processIdentifier())
    })
}

fn main() -> io::Result<()> {
    let exe = env::current_exe()?.canonicalize()?;
    let bundle = exe.ancestors().nth(3).filter(|path| {
        path.extension().is_some_and(|ext| ext == "app")
            && path.join("Contents/MacOS/Nomore").is_file()
    });
    let Some(bundle) = bundle else { return Ok(()) };
    let request = json!({"type":"strictStatus"});
    loop {
        if let Some(pid) = running_pid() {
            match watch_exit(pid, 60) {
                Ok(false) => continue,
                Ok(true) | Err(_) => {
                    // A second instance may already have taken over. Keep the
                    // original five-second fallback if kqueue is unavailable.
                    if running_pid().is_some() {
                        thread::sleep(Duration::from_secs(5));
                        continue;
                    }
                }
            }
        }
        // Always ask the helper for fresh Strict state after an exit.
        let strict = UnixStream::connect(SOCKET)
            .ok()
            .and_then(|stream| query(stream, &request).ok())
            .is_some_and(|status| {
                status["strictActive"].as_bool().unwrap_or_else(|| {
                    status["strictUntil"]
                        .as_i64()
                        .is_some_and(|end| end > chrono::Local::now().timestamp())
                })
            });
        if strict && running_pid().is_none() {
            if let Err(error) = Command::new("/usr/bin/open")
                .args(["-g", "-a"])
                .arg(bundle)
                .args(["--args", "--recovered"])
                .status()
            {
                eprintln!("Could not reopen Nomore: {error}");
            }
        }
        thread::sleep(Duration::from_secs(if strict { 5 } else { 20 }));
    }
}

#[test]
fn kernel_reports_process_exit_and_timeout() {
    let mut child = Command::new("/bin/sleep").arg("0.4").spawn().unwrap();
    let pid = child.id() as i32;
    assert!(!watch_exit(pid, 0).unwrap());
    assert!(watch_exit(pid, 3).unwrap());
    child.wait().unwrap();
}
