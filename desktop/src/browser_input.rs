use objc2_core_foundation::{
    kCFRunLoopCommonModes, CFMachPort, CFRetained, CFRunLoop, CFRunLoopSource, CGRect,
};
use objc2_core_graphics::{
    CGEvent, CGEventField, CGEventFlags, CGEventTapOptions, CGEventTapPlacement, CGEventTapProxy,
    CGEventType, CGRectContainsPoint,
};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    ffi::c_void,
    ptr::{self, NonNull},
    time::{Duration, Instant},
};

thread_local! {
    // Both the window updates and event taps run on the main run loop.
    static TAPS: RefCell<HashMap<i32, Option<InputTap>>> = RefCell::default();
}

#[derive(Clone, Copy)]
pub struct BlockedInput {
    pub window_id: u32,
    pub content: CGRect,
    pub address_focused: bool,
}

pub fn reconcile(blocked: &HashMap<i32, BlockedInput>) {
    TAPS.with_borrow_mut(|taps| {
        taps.retain(|pid, _| blocked.contains_key(pid));
        for (&pid, &target) in blocked {
            let tap = taps
                .entry(pid)
                .or_insert_with(|| InputTap::new(pid, target));
            if let Some(tap) = tap {
                tap.context.target.set(target);
                if target.address_focused {
                    tap.context.check_address_until.set(None);
                }
                if !CGEvent::tap_is_enabled(&tap.port) {
                    CGEvent::tap_enable(&tap.port, true);
                }
            }
        }
    });
}

struct InputTap {
    port: CFRetained<CFMachPort>,
    source: CFRetained<CFRunLoopSource>,
    context: Box<InputContext>,
}

struct InputContext {
    pid: i32,
    target: Cell<BlockedInput>,
    check_address_until: Cell<Option<Instant>>,
}

const POINTER_EVENTS: &[CGEventType] = &[
    CGEventType::LeftMouseDown,
    CGEventType::LeftMouseUp,
    CGEventType::LeftMouseDragged,
    CGEventType::RightMouseDown,
    CGEventType::RightMouseUp,
    CGEventType::RightMouseDragged,
    CGEventType::OtherMouseDown,
    CGEventType::OtherMouseUp,
    CGEventType::OtherMouseDragged,
    CGEventType::ScrollWheel,
];

impl InputTap {
    fn new(pid: i32, target: BlockedInput) -> Option<Self> {
        let run_loop = CFRunLoop::main()?;
        let context = Box::new(InputContext {
            pid,
            target: Cell::new(target),
            check_address_until: Cell::new(None),
        });
        let keyboard = (1 << CGEventType::KeyDown.0) | (1 << CGEventType::KeyUp.0);
        let mask = POINTER_EVENTS
            .iter()
            .fold(keyboard, |mask, event| mask | (1 << event.0));
        // The context stays allocated until the run-loop source and tap are invalidated.
        let port = unsafe {
            CGEvent::tap_create_for_pid(
                pid,
                CGEventTapPlacement::HeadInsertEventTap,
                CGEventTapOptions::Default,
                mask,
                Some(filter_input),
                ptr::from_ref(context.as_ref()).cast_mut().cast(),
            )
        };
        let Some(port) = port else {
            crate::logger::log(
                "WARN",
                "overlay",
                "Could not filter input for a blocked browser tab.",
            );
            return None;
        };
        let source = CFMachPort::new_run_loop_source(None, Some(&port), 0)?;
        run_loop.add_source(Some(&source), unsafe { kCFRunLoopCommonModes });
        Some(Self {
            port,
            source,
            context,
        })
    }
}

impl Drop for InputTap {
    fn drop(&mut self) {
        self.source.invalidate();
        self.port.invalidate();
    }
}

unsafe extern "C-unwind" fn filter_input(
    _proxy: CGEventTapProxy,
    kind: CGEventType,
    event: NonNull<CGEvent>,
    info: *mut c_void,
) -> *mut CGEvent {
    // The tap owns the context on this run loop until its source is invalidated.
    let context = unsafe { &*info.cast::<InputContext>() };
    let mut target = context.target.get();
    let event_ref = Some(unsafe { event.as_ref() });
    if POINTER_EVENTS.contains(&kind) {
        let window = CGEvent::integer_value_field(
            event_ref,
            CGEventField::MouseEventWindowUnderMousePointerThatCanHandleThisEvent,
        );
        if window == i64::from(target.window_id)
            && CGRectContainsPoint(target.content, CGEvent::location(event_ref))
        {
            return ptr::null_mut();
        }
        return event.as_ptr();
    }
    if kind != CGEventType::KeyDown && kind != CGEventType::KeyUp {
        return event.as_ptr();
    }
    let key = CGEvent::integer_value_field(event_ref, CGEventField::KeyboardEventKeycode);
    let flags = CGEvent::flags(event_ref);
    if browser_shortcut(key, flags) {
        if kind == CGEventType::KeyDown && matches!(key, 37 | 17 | 45) {
            // Promptly recognize the new address focus even before the next browser scan.
            context
                .check_address_until
                .set(Some(Instant::now() + Duration::from_millis(400)));
        }
        return event.as_ptr();
    }
    let check_address = kind == CGEventType::KeyDown
        && context
            .check_address_until
            .get()
            .is_some_and(|until| Instant::now() < until);
    if target.address_focused || (check_address && crate::browser::address_bar_focused(context.pid))
    {
        context.check_address_until.set(None);
        if kind == CGEventType::KeyDown && matches!(key, 36 | 48 | 53 | 76) {
            // Return, Tab and Escape can send focus back into the document.
            target.address_focused = false;
        } else {
            target.address_focused = true;
        }
        context.target.set(target);
        return event.as_ptr();
    }
    ptr::null_mut()
}

fn browser_shortcut(key: i64, flags: CGEventFlags) -> bool {
    let modifiers = flags
        & (CGEventFlags::MaskCommand
            | CGEventFlags::MaskControl
            | CGEventFlags::MaskAlternate
            | CGEventFlags::MaskShift);
    if modifiers == CGEventFlags::MaskCommand {
        // Address, new/close tab or window, quit, previous/next tab, tab numbers.
        return matches!(
            key,
            37 | 17 | 13 | 45 | 12 | 33 | 30 | 18..=23 | 25 | 26 | 28
        );
    }
    if modifiers == CGEventFlags::MaskCommand | CGEventFlags::MaskShift {
        return matches!(key, 13 | 33 | 30); // Close window, previous/next tab.
    }
    if modifiers == CGEventFlags::MaskCommand | CGEventFlags::MaskAlternate {
        return matches!(key, 123 | 124); // Previous/next tab in Chromium and WebKit.
    }
    if modifiers == CGEventFlags::MaskCommand | CGEventFlags::MaskControl {
        return key == 3; // Toggle browser fullscreen.
    }
    key == 48 // Control-Tab and Control-Shift-Tab.
        && (modifiers == CGEventFlags::MaskControl
            || modifiers == CGEventFlags::MaskControl | CGEventFlags::MaskShift)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permits_tab_and_address_shortcuts_but_blocks_player_keys() {
        assert!(browser_shortcut(37, CGEventFlags::MaskCommand));
        assert!(browser_shortcut(
            48,
            CGEventFlags::MaskControl | CGEventFlags::MaskShift
        ));
        for key in [36, 48, 49, 53, 123, 124] {
            assert!(!browser_shortcut(key, CGEventFlags::empty()));
        }
        assert!(!browser_shortcut(49, CGEventFlags::MaskCommand));
    }
}
