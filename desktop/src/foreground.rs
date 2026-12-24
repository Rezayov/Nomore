//! Native macOS foreground eligibility monitor and temporary floating window controller.
//!
//! Eligibility is evaluated strictly on the main thread using AppKit and CoreGraphics
//! APIs (never trusting React state). State changes and short-lived liveness heartbeats
//! are sent directly from Rust to `fokus-helper`, which measures intervals with its own
//! monotonic clock.

use block2::RcBlock;
use fokus::liveness::{ForegroundSignal, IneligibilityReason, HEARTBEAT_INTERVAL_MS};
use objc2::{rc::autoreleasepool, MainThreadMarker};
use objc2_app_kit::{
    NSApplication, NSWindow, NSWindowCollectionBehavior, NSWindowOcclusionState, NSWorkspace,
};
use objc2_core_foundation::{CFArray, CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType, CGRect};
use objc2_core_graphics::{
    kCGWindowAlpha, kCGWindowBounds, kCGWindowNumber,
    CGMainDisplayID, CGRectIntersection, CGRectMakeWithDictionaryRepresentation,
    CGWindowListCopyWindowInfo, CGWindowListOption,
};
use objc2_foundation::{NSNotification, NSString};
use serde_json::{json, Value};
use std::{
    ffi::c_void,
    os::unix::net::UnixStream,
    ptr::NonNull,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc, Arc, Mutex,
    },
    time::Duration,
};
use tauri::{AppHandle, Emitter, Manager};

/// macOS `NSFloatingWindowLevel` (above normal app windows, below modal/system security prompts).
const FLOATING_WINDOW_LEVEL: isize = 3;

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGSessionCopyCurrentDictionary() -> *const c_void;
    fn CGDisplayIsAsleep(display: u32) -> i32;
}

#[derive(Clone, Copy, Debug)]
pub struct WindowEntry {
    pub id: u32,
    pub alpha: f64,
    pub bounds: CGRect,
}

/// Pure occlusion check on an ordered front-to-back window list.
/// Returns `Ok(())` when `our_window_id` is present and unobscured, or an
/// `IneligibilityReason` explaining why it is not eligible.
pub fn verify_unobscured(
    our_window_id: u32,
    windows: &[WindowEntry],
) -> Result<(), IneligibilityReason> {
    let Some((our_index, ours)) = windows
        .iter()
        .enumerate()
        .find(|(_, w)| w.id == our_window_id)
    else {
        return Err(IneligibilityReason::WindowHiddenOrMinimized);
    };

    let our_area = ours.bounds.size.width * ours.bounds.size.height;
    if our_area <= 0.0 || ours.alpha <= 0.05 {
        return Err(IneligibilityReason::WindowHiddenOrMinimized);
    }

    for above in &windows[..our_index] {
        if above.alpha <= 0.05 {
            continue;
        }
        let inter = CGRectIntersection(ours.bounds, above.bounds);
        if inter.size.width <= 0.0 || inter.size.height <= 0.0 {
            continue;
        }
        let overlap = inter.size.width * inter.size.height;
        if overlap >= 400.0 || (overlap / our_area) >= 0.01 {
            return Err(IneligibilityReason::Obscured);
        }
    }

    Ok(())
}

#[derive(Clone, Copy)]
struct SavedWindowStyle {
    level: isize,
    collection_behavior: NSWindowCollectionBehavior,
}

#[derive(Default)]
struct SharedEvents {
    screen_asleep: AtomicBool,
    session_resigned: AtomicBool,
    space_generation: AtomicU64,
    pending_invalidation: Mutex<Option<IneligibilityReason>>,
    saved_style: Mutex<Option<SavedWindowStyle>>,
    active_challenge_id: Mutex<Option<String>>,
}

impl SharedEvents {
    fn note_invalidation(&self, reason: IneligibilityReason) {
        if let Ok(mut guard) = self.pending_invalidation.lock() {
            if guard.is_none() {
                *guard = Some(reason);
            }
        }
    }

    fn take_invalidation(&self) -> Option<IneligibilityReason> {
        self.pending_invalidation
            .lock()
            .ok()
            .and_then(|mut guard| guard.take())
    }
}

#[derive(Clone, Debug)]
struct MonitorTarget {
    challenge_id: String,
    float_when_eligible: bool,
}

enum CommandMsg {
    SetTarget(Option<MonitorTarget>),
    Wake,
}

pub struct ForegroundMonitor {
    tx: Mutex<mpsc::Sender<CommandMsg>>,
    events: Arc<SharedEvents>,
    app: AppHandle,
}

/// Reuse workspace events instead of asking the window server on each timer.
pub(crate) fn background_suspended(app: &AppHandle) -> bool {
    app.try_state::<ForegroundMonitor>().is_some_and(|monitor| {
        monitor.events.screen_asleep.load(Ordering::Acquire)
            || monitor.events.session_resigned.load(Ordering::Acquire)
    })
}

impl ForegroundMonitor {
    pub fn set_challenge(&self, challenge_id: Option<String>, float_when_eligible: bool) {
        if let Ok(mut guard) = self.events.active_challenge_id.lock() {
            *guard = challenge_id.clone();
        }
        let target = challenge_id.map(|id| MonitorTarget {
            challenge_id: id,
            float_when_eligible,
        });
        if target.is_none() {
            restore_window_style(&self.app, &self.events);
        }
        if let Ok(tx) = self.tx.lock() {
            let _ = tx.send(CommandMsg::SetTarget(target));
        }
    }

    pub fn take_active_challenge_id(&self) -> Option<String> {
        self.events
            .active_challenge_id
            .lock()
            .ok()
            .and_then(|mut guard| guard.take())
    }

    pub fn notify_window_event(&self, reason: Option<IneligibilityReason>) {
        if let Some(reason) = reason {
            self.events.note_invalidation(reason);
            restore_window_style(&self.app, &self.events);
        }
        if let Ok(tx) = self.tx.lock() {
            let _ = tx.send(CommandMsg::Wake);
        }
    }

    pub fn restore_now(&self) {
        restore_window_style(&self.app, &self.events);
    }
}

pub fn install(app: &AppHandle) {
    let events = Arc::new(SharedEvents::default());
    let (tx, rx) = mpsc::channel::<CommandMsg>();
    let monitor = ForegroundMonitor {
        tx: Mutex::new(tx.clone()),
        events: events.clone(),
        app: app.clone(),
    };
    app.manage(monitor);

    // Register NSWorkspace notifications on the main thread when not in a headless sandbox.
    if crate::sandbox().is_none() {
        let events_for_obs = events.clone();
        let tx_for_obs = tx.clone();
        let app_for_obs = app.clone();
        let _ = app.run_on_main_thread(move || {
            register_workspace_observers(&app_for_obs, events_for_obs, tx_for_obs);
        });
    }

    let handle = app.clone();
    std::thread::spawn(move || {
        let mut active: Option<MonitorTarget> = None;
        let mut seq: u64 = 0;
        let mut last_space_gen = events.space_generation.load(Ordering::Acquire);
        let heartbeat = Duration::from_millis(HEARTBEAT_INTERVAL_MS);

        loop {
            let msg = if active.is_some() {
                match rx.recv_timeout(heartbeat) {
                    Ok(msg) => Some(msg),
                    Err(mpsc::RecvTimeoutError::Timeout) => None,
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            } else {
                match rx.recv() {
                    Ok(msg) => Some(msg),
                    Err(_) => break,
                }
            };

            if let Some(msg) = msg {
                let mut latest = msg;
                while let Ok(next) = rx.try_recv() {
                    match (&latest, &next) {
                        (_, CommandMsg::SetTarget(_)) => latest = next,
                        (CommandMsg::SetTarget(_), CommandMsg::Wake) => {}
                        _ => latest = next,
                    }
                }
                if let CommandMsg::SetTarget(next_target) = latest {
                    let changed = active.as_ref().map(|t| &t.challenge_id)
                        != next_target.as_ref().map(|t| &t.challenge_id);
                    if changed {
                        seq = 0;
                        let _ = events.take_invalidation();
                        last_space_gen = events.space_generation.load(Ordering::Acquire);
                    }
                    if next_target.as_ref().is_none_or(|t| !t.float_when_eligible) {
                        restore_window_style(&handle, &events);
                    }
                    active = next_target;
                }
            }

            let Some(target) = active.as_ref() else {
                continue;
            };

            // Check whether a Space change or workspace invalidation happened between ticks.
            let current_space_gen = events.space_generation.load(Ordering::Acquire);
            let space_changed = current_space_gen != last_space_gen;
            if space_changed {
                last_space_gen = current_space_gen;
            }
            let event_reason = events.take_invalidation().or_else(|| {
                space_changed.then_some(IneligibilityReason::SpaceChanged)
            });

            let (eligible, reason) = if let Some(reason) = event_reason {
                restore_window_style(&handle, &events);
                (false, Some(reason))
            } else {
                match inspect_foreground(&handle, &events, target.float_when_eligible) {
                    Ok(()) => (true, None),
                    Err(reason) => {
                        if target.float_when_eligible {
                            restore_window_style(&handle, &events);
                        }
                        (false, Some(reason))
                    }
                }
            };

            seq = seq.saturating_add(1);
            let signal = ForegroundSignal {
                challenge_id: target.challenge_id.clone(),
                seq,
                eligible,
                reason,
            };

            if let Ok(stream) = UnixStream::connect(crate::socket_path()) {
                let payload = json!({
                    "type": "foreground",
                    "challengeId": signal.challenge_id,
                    "seq": signal.seq,
                    "eligible": signal.eligible,
                    "reason": signal.reason,
                });
                match fokus::query(stream, &payload) {
                    Ok(response) => {
                        let _ = handle.emit("nomore-foreground", &response);
                        // Stop monitoring automatically if the helper reports a terminal/non-active state.
                        if response.get("challenge").is_some_and(Value::is_null) {
                            if let Ok(mut guard) = events.active_challenge_id.lock() {
                                *guard = None;
                            }
                            restore_window_style(&handle, &events);
                            active = None;
                        }
                    }
                    Err(error) => {
                        let _ = handle.emit(
                            "nomore-foreground",
                            json!({
                                "error": error,
                                "eligible": false,
                                "reason": reason,
                            }),
                        );
                        if error.contains("Stale") || error.contains("Request access again") {
                            if let Ok(mut guard) = events.active_challenge_id.lock() {
                                *guard = None;
                            }
                            restore_window_style(&handle, &events);
                            active = None;
                        }
                    }
                }
            }
        }
        restore_window_style(&handle, &events);
    });
}

fn register_workspace_observers(
    app: &AppHandle,
    events: Arc<SharedEvents>,
    tx: mpsc::Sender<CommandMsg>,
) {
    let center = NSWorkspace::sharedWorkspace().notificationCenter();
    let specs: &[(&str, IneligibilityReason, Option<&str>)] = &[
        ("NSWorkspaceScreensDidSleepNotification", IneligibilityReason::DisplayAsleep, Some("sleep")),
        ("NSWorkspaceWillSleepNotification", IneligibilityReason::DisplayAsleep, Some("sleep")),
        ("NSWorkspaceScreensDidWakeNotification", IneligibilityReason::DisplayAsleep, Some("wake")),
        ("NSWorkspaceDidWakeNotification", IneligibilityReason::DisplayAsleep, Some("wake")),
        ("NSWorkspaceSessionDidResignActiveNotification", IneligibilityReason::ScreenLocked, Some("resign")),
        ("NSWorkspaceSessionDidBecomeActiveNotification", IneligibilityReason::ScreenLocked, Some("become")),
        ("NSWorkspaceActiveSpaceDidChangeNotification", IneligibilityReason::SpaceChanged, Some("space")),
        ("NSWorkspaceDidDeactivateApplicationNotification", IneligibilityReason::AppSwitched, Some("deactivate")),
        ("NSWorkspaceDidHideApplicationNotification", IneligibilityReason::WindowHiddenOrMinimized, Some("hide")),
    ];

    for &(name, reason, mode) in specs {
        let ev = events.clone();
        let sender = tx.clone();
        let app_handle = app.clone();
        let block = RcBlock::new(move |_notif: NonNull<NSNotification>| {
            match mode {
                Some("sleep") => {
                    ev.screen_asleep.store(true, Ordering::Release);
                    ev.note_invalidation(reason);
                    restore_window_style(&app_handle, &ev);
                }
                Some("wake") => {
                    ev.screen_asleep.store(false, Ordering::Release);
                }
                Some("resign") => {
                    ev.session_resigned.store(true, Ordering::Release);
                    ev.note_invalidation(reason);
                    restore_window_style(&app_handle, &ev);
                }
                Some("become") => {
                    ev.session_resigned.store(false, Ordering::Release);
                }
                Some("space") => {
                    ev.space_generation.fetch_add(1, Ordering::AcqRel);
                    ev.note_invalidation(reason);
                    restore_window_style(&app_handle, &ev);
                }
                Some("deactivate") | Some("hide") => {
                    // Only flag if Nomore is no longer frontmost.
                    let front_pid = NSWorkspace::sharedWorkspace()
                        .frontmostApplication()
                        .map(|a| a.processIdentifier());
                    if front_pid != Some(std::process::id() as i32) {
                        ev.note_invalidation(reason);
                        restore_window_style(&app_handle, &ev);
                    }
                }
                _ => {}
            }
            if matches!(mode, Some("sleep" | "wake" | "resign" | "become")) {
                crate::menubar::refresh(&app_handle);
                crate::website_overlay::wake(&app_handle);
            }
            let _ = sender.send(CommandMsg::Wake);
        });
        let ns_name = NSString::from_str(name);
        let observer = unsafe {
            center.addObserverForName_object_queue_usingBlock(
                Some(&ns_name),
                None,
                None,
                &block,
            )
        };
        // Keep observers registered for the lifetime of the application.
        std::mem::forget(observer);
    }
}

fn inspect_foreground(
    app: &AppHandle,
    events: &Arc<SharedEvents>,
    float_when_eligible: bool,
) -> Result<(), IneligibilityReason> {
    if events.screen_asleep.load(Ordering::Acquire) || display_is_asleep() {
        return Err(IneligibilityReason::DisplayAsleep);
    }
    if events.session_resigned.load(Ordering::Acquire) || screen_is_locked() {
        return Err(IneligibilityReason::ScreenLocked);
    }

    let (tx, rx) = mpsc::sync_channel::<Result<u32, IneligibilityReason>>(1);
    let app_clone = app.clone();
    let events_clone = events.clone();
    if app
        .run_on_main_thread(move || {
            let res = inspect_main_window(&app_clone, &events_clone, float_when_eligible);
            let _ = tx.send(res);
        })
        .is_err()
    {
        return Err(IneligibilityReason::MonitorUnavailable);
    }

    let window_id = match rx.recv_timeout(Duration::from_millis(250)) {
        Ok(Ok(id)) => id,
        Ok(Err(reason)) => return Err(reason),
        Err(_) => return Err(IneligibilityReason::MonitorUnavailable),
    };

    let Some(windows) = read_on_screen_windows() else {
        return Err(IneligibilityReason::MonitorUnavailable);
    };
    verify_unobscured(window_id, &windows)?;
    Ok(())
}

fn inspect_main_window(
    app: &AppHandle,
    events: &Arc<SharedEvents>,
    float_when_eligible: bool,
) -> Result<u32, IneligibilityReason> {
    autoreleasepool(|_| {
        let Some(mtm) = MainThreadMarker::new() else {
            return Err(IneligibilityReason::MonitorUnavailable);
        };
        let ns_app = NSApplication::sharedApplication(mtm);
        if ns_app.isHidden() {
            return Err(IneligibilityReason::WindowHiddenOrMinimized);
        }
        if !ns_app.isActive() {
            return Err(IneligibilityReason::NotFrontmost);
        }
        let our_pid = std::process::id() as i32;
        let front_pid = NSWorkspace::sharedWorkspace()
            .frontmostApplication()
            .map(|a| a.processIdentifier());
        if front_pid != Some(our_pid) {
            return Err(IneligibilityReason::NotFrontmost);
        }
        let Some(window) = app.get_webview_window("main") else {
            return Err(IneligibilityReason::WindowHiddenOrMinimized);
        };
        let Ok(ptr) = window.ns_window() else {
            return Err(IneligibilityReason::MonitorUnavailable);
        };
        let native = unsafe { &*ptr.cast::<NSWindow>() };
        if !native.isVisible() || native.isMiniaturized() {
            return Err(IneligibilityReason::WindowHiddenOrMinimized);
        }
        if !native.isOnActiveSpace() {
            return Err(IneligibilityReason::WrongSpace);
        }
        if !native.isKeyWindow() {
            return Err(IneligibilityReason::WindowNotKey);
        }
        if !native
            .occlusionState()
            .contains(NSWindowOcclusionState::Visible)
        {
            return Err(IneligibilityReason::Obscured);
        }

        if float_when_eligible {
            apply_floating_style(native, events);
        } else {
            restore_style_on_native(native, events);
        }

        let id = u32::try_from(native.windowNumber())
            .map_err(|_| IneligibilityReason::MonitorUnavailable)?;
        Ok(id)
    })
}

fn apply_floating_style(native: &NSWindow, events: &Arc<SharedEvents>) {
    if let Ok(mut guard) = events.saved_style.lock() {
        if guard.is_none() {
            *guard = Some(SavedWindowStyle {
                level: native.level(),
                collection_behavior: native.collectionBehavior(),
            });
        }
        let saved = guard.unwrap();
        // Float above ordinary app windows on the CURRENT Space only.
        // Never follow across Spaces and never sit above system security prompts.
        let mut behavior = saved.collection_behavior;
        behavior.remove(NSWindowCollectionBehavior::CanJoinAllSpaces);
        behavior.remove(NSWindowCollectionBehavior::MoveToActiveSpace);
        if native.collectionBehavior() != behavior {
            native.setCollectionBehavior(behavior);
        }
        if native.level() != FLOATING_WINDOW_LEVEL {
            native.setLevel(FLOATING_WINDOW_LEVEL);
        }
    }
}

fn restore_style_on_native(native: &NSWindow, events: &Arc<SharedEvents>) {
    if let Ok(mut guard) = events.saved_style.lock() {
        if let Some(saved) = guard.take() {
            if native.level() != saved.level {
                native.setLevel(saved.level);
            }
            if native.collectionBehavior() != saved.collection_behavior {
                native.setCollectionBehavior(saved.collection_behavior);
            }
        }
    }
}

fn restore_window_style(app: &AppHandle, events: &Arc<SharedEvents>) {
    if events.saved_style.lock().ok().is_none_or(|g| g.is_none()) {
        return;
    }
    let app_clone = app.clone();
    let events_clone = events.clone();
    let _ = app.run_on_main_thread(move || {
        if let Some(window) = app_clone.get_webview_window("main") {
            if let Ok(ptr) = window.ns_window() {
                let native = unsafe { &*ptr.cast::<NSWindow>() };
                restore_style_on_native(native, &events_clone);
            }
        }
    });
}

pub(crate) fn display_is_asleep() -> bool {
    unsafe { CGDisplayIsAsleep(CGMainDisplayID()) != 0 }
}

pub(crate) fn screen_is_locked() -> bool {
    unsafe {
        let raw = CGSessionCopyCurrentDictionary();
        let Some(ptr) = NonNull::new(raw as *mut CFDictionary) else {
            return false;
        };
        let dict: CFRetained<CFDictionary> = CFRetained::from_raw(ptr);
        let typed: &CFDictionary<CFString, CFType> = dict.cast_unchecked();
        let locked_key = CFString::from_static_str("CGSSessionScreenIsLocked");
        if let Some(val) = typed.get(&locked_key) {
            if let Ok(b) = val.downcast::<CFBoolean>() {
                if b.value() {
                    return true;
                }
            }
        }
        let console_key = CFString::from_static_str("kCGSessionOnConsoleKey");
        if let Some(val) = typed.get(&console_key) {
            if let Ok(b) = val.downcast::<CFBoolean>() {
                if !b.value() {
                    return true;
                }
            }
        }
        false
    }
}

fn read_on_screen_windows() -> Option<Vec<WindowEntry>> {
    let raw = CGWindowListCopyWindowInfo(
        CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements,
        0,
    )?;
    let array: CFRetained<CFArray<CFType>> = unsafe { CFRetained::cast_unchecked(raw) };
    let mut entries = Vec::with_capacity(array.len());
    for item in array.iter() {
        let Some(dict) = item.downcast_ref::<CFDictionary>() else {
            continue;
        };
        let fields: &CFDictionary<CFString, CFType> = unsafe { dict.cast_unchecked() };
        let Some(id) = fields
            .get(unsafe { kCGWindowNumber })
            .and_then(|v| v.downcast::<CFNumber>().ok())
            .and_then(|n| n.as_i64())
            .and_then(|n| u32::try_from(n).ok())
        else {
            continue;
        };
        let alpha = fields
            .get(unsafe { kCGWindowAlpha })
            .and_then(|v| v.downcast::<CFNumber>().ok())
            .and_then(|n| n.as_f64())
            .unwrap_or(1.0);
        let Some(bounds_dict) = fields
            .get(unsafe { kCGWindowBounds })
            .and_then(|v| v.downcast::<CFDictionary>().ok())
        else {
            continue;
        };
        let mut bounds = CGRect::default();
        if !unsafe { CGRectMakeWithDictionaryRepresentation(Some(&bounds_dict), &mut bounds) } {
            continue;
        }
        entries.push(WindowEntry { id, alpha, bounds });
    }
    Some(entries)
}

#[tauri::command]
pub fn stop_challenge_monitor(app: AppHandle) {
    if let Some(monitor) = app.try_state::<ForegroundMonitor>() {
        monitor.set_challenge(None, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2_core_foundation::{CGPoint, CGSize};

    fn win(id: u32, x: f64, y: f64, w: f64, h: f64, alpha: f64) -> WindowEntry {
        WindowEntry {
            id,
            alpha,
            bounds: CGRect::new(CGPoint::new(x, y), CGSize::new(w, h)),
        }
    }

    #[test]
    fn verifies_unobscured_window_and_detects_covering_windows() {
        let ours = win(10, 100.0, 100.0, 500.0, 400.0, 1.0);
        // Behind our window -> unobscured
        let behind = win(11, 100.0, 100.0, 500.0, 400.0, 1.0);
        assert_eq!(verify_unobscured(10, &[ours, behind]), Ok(()));

        // Disjoint window above -> unobscured
        let side = win(12, 700.0, 100.0, 300.0, 300.0, 1.0);
        assert_eq!(verify_unobscured(10, &[side, ours]), Ok(()));

        // Transparent overlay above -> ignored
        let transparent = win(13, 100.0, 100.0, 500.0, 400.0, 0.0);
        assert_eq!(verify_unobscured(10, &[transparent, ours]), Ok(()));

        // Visible covering window above -> Obscured
        let covering = win(14, 200.0, 200.0, 100.0, 100.0, 1.0);
        assert_eq!(
            verify_unobscured(10, &[covering, ours]),
            Err(IneligibilityReason::Obscured)
        );

        // Missing from on-screen window list -> Hidden/Minimized
        assert_eq!(
            verify_unobscured(10, &[side]),
            Err(IneligibilityReason::WindowHiddenOrMinimized)
        );
    }
}
