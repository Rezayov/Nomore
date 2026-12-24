//! Only read on request. No sample history or identifiers leave the app.
use serde_json::{json, Value};

pub fn process_sample() -> Option<Value> {
    // Both calls describe this process. getrusage reports timeval, independent
    // of the processor's Mach timebase.
    unsafe {
        let mut io: libc::rusage_info_v2 = std::mem::zeroed();
        let mut cpu: libc::rusage = std::mem::zeroed();
        if libc::proc_pid_rusage(
            libc::getpid(),
            libc::RUSAGE_INFO_V2,
            std::ptr::addr_of_mut!(io).cast(),
        ) != 0
            || libc::getrusage(libc::RUSAGE_SELF, &mut cpu) != 0
        {
            return None;
        }
        let micros = |t: libc::timeval| t.tv_sec * 1_000_000 + i64::from(t.tv_usec);
        Some(json!({
            "pid":libc::getpid(),
            "cpuUs":micros(cpu.ru_utime) + micros(cpu.ru_stime),
            "memoryBytes":io.ri_phys_footprint,
            "wakeups":io.ri_pkg_idle_wkups,
            "writes":io.ri_diskio_byteswritten,
        }))
    }
}

#[test]
fn live_counters_are_monotonic() {
    let a = process_sample().unwrap();
    let b = process_sample().unwrap();
    assert!(a["memoryBytes"].as_u64().unwrap() > 0);
    for field in ["cpuUs", "wakeups", "writes"] {
        assert!(b[field].as_u64().unwrap() >= a[field].as_u64().unwrap());
    }
}
