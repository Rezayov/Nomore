//! Accessibility notifications are hints only. Unsupported browsers retain
//! the normal scan deadline. No URLs or element contents enter the callback.
use objc2_application_services::{AXError, AXObserver, AXUIElement};
use objc2_core_foundation::{kCFRunLoopCommonModes, CFRetained, CFRunLoop, CFString};
use std::{ffi::c_void, ptr::NonNull};

unsafe extern "C-unwind" fn changed(
    _: NonNull<AXObserver>,
    _: NonNull<AXUIElement>,
    _: NonNull<CFString>,
    _: *mut c_void,
) {
    // A dynamic page can emit hundreds of title mutations. Coalesce only
    // these optional hints, never workspace events or policy refreshes.
    static LAST: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
    if let Ok(mut last) = LAST.try_lock() {
        if last.is_none_or(|t| t.elapsed().as_millis() >= 100) {
            *last = Some(std::time::Instant::now());
            crate::website_overlay::browser_changed();
        }
    }
}

pub(super) struct Watch(CFRetained<AXObserver>);

impl Watch {
    pub fn new(pid: i32, app: &AXUIElement) -> Option<Self> {
        let run_loop = CFRunLoop::main()?;
        let mut raw = std::ptr::null_mut();
        // AXObserverCreate transfers ownership on success. No borrowed context
        // is stored in the observer, including during removal on another thread.
        unsafe {
            if AXObserver::create(pid, Some(changed), NonNull::from(&mut raw)) != AXError::Success {
                return None;
            }
            let observer = CFRetained::from_raw(NonNull::new(raw)?);
            for name in [
                "AXWindowCreated",
                "AXFocusedWindowChanged",
                "AXSelectedChildrenChanged",
                "AXSelectedRowsChanged",
                "AXLoadComplete",
                "AXTitleChanged",
            ] {
                let _ = observer.add_notification(
                    app,
                    &CFString::from_static_str(name),
                    std::ptr::null_mut(),
                );
            }
            run_loop.add_source(Some(&observer.run_loop_source()), kCFRunLoopCommonModes);
            Some(Self(observer))
        }
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        if let Some(run_loop) = CFRunLoop::main() {
            unsafe {
                run_loop.remove_source(Some(&self.0.run_loop_source()), kCFRunLoopCommonModes);
            }
        }
    }
}
