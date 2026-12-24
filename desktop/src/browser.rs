mod audio;
mod events;

pub use audio::TabAudio;

use objc2::rc::autoreleasepool;
use objc2_app_kit::{NSApplicationActivationOptions, NSRunningApplication, NSWorkspace};
use objc2_application_services::{AXError, AXUIElement, AXValue, AXValueType};
use objc2_core_foundation::{
    CFArray, CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType, CGPoint, CGRect,
    CGSize, CFURL,
};
use objc2_core_graphics::{
    kCGWindowBounds, kCGWindowLayer, kCGWindowNumber, kCGWindowOwnerPID, CGDisplayBounds, CGError,
    CGGetActiveDisplayList, CGRectIntersection, CGRectMakeWithDictionaryRepresentation,
    CGWindowListCopyWindowInfo, CGWindowListOption,
};
use objc2_foundation::{NSString, NSURL};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    ffi::c_void,
    ptr::NonNull,
};
use url::Url;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Browser {
    Chromium,
    Gecko,
    WebKit,
    Registered,
}

impl Browser {
    fn identify(bundle: &str) -> Option<Self> {
        let bundle = bundle.to_ascii_lowercase();
        if [
            "com.google.chrome",
            "org.chromium.chromium",
            "com.brave.browser",
            "com.microsoft.edgemac",
            "com.operasoftware.opera",
            "company.thebrowser.browser",
            "company.thebrowser.dia",
            "net.imput.helium",
        ]
        .iter()
        .any(|id| {
            bundle == *id
                || bundle
                    .strip_prefix(id)
                    .is_some_and(|suffix| suffix.starts_with('.'))
        }) {
            return Some(Self::Chromium);
        }
        match bundle.as_str() {
            "org.mozilla.firefox"
            | "org.mozilla.firefoxdeveloperedition"
            | "org.mozilla.nightly"
            | "app.zen-browser.zen"
            | "io.gitlab.librewolf-community" => Some(Self::Gecko),
            "com.apple.safari"
            | "com.apple.safaritechnologypreview"
            | "com.kagi.kagimacos"
            | "com.duckduckgo.macos.browser" => Some(Self::WebKit),
            _ => None,
        }
    }
}

pub fn authorized() -> bool {
    unsafe { objc2_application_services::AXIsProcessTrusted() }
}

pub fn app_path() -> Result<String, String> {
    let executable = std::env::current_exe().map_err(|error| error.to_string())?;
    Ok(executable
        .ancestors()
        .nth(3)
        .filter(|path| path.extension().is_some_and(|ext| ext == "app"))
        .unwrap_or(&executable)
        .display()
        .to_string())
}

#[tauri::command]
pub fn open_browser_access_settings() -> Result<(), String> {
    let status = std::process::Command::new("/usr/bin/open")
        .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility")
        .status()
        .map_err(|error| error.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err("Open System Settings → Privacy & Security → Accessibility to add Nomore.".into())
    }
}

#[tauri::command]
pub fn reset_browser_access() -> Result<String, String> {
    let path = app_path()?;
    if crate::sandbox().is_some() {
        return Ok(path);
    }
    let bundle_id =
        std::env::var("NOMORE_BUNDLE_ID").unwrap_or_else(|_| "io.github.rezayov.nomore".into());
    // Scoped strictly to Nomore's own stale TCC Accessibility entry after reinstall.
    let status = std::process::Command::new("/usr/bin/tccutil")
        .args(["reset", "Accessibility", &bundle_id])
        .status()
        .map_err(|e| e.to_string())?;
    if !status.success() {
        return Err("macOS could not reset Nomore’s Accessibility entry. Remove it manually in System Settings → Accessibility and re-add this copy.".into());
    }
    open_browser_access_settings()?;
    Ok(path)
}

pub fn close_tab(pid: i32, window_frame: CGRect, blocked_host: &str) -> Result<(), String> {
    if !authorized() {
        return Err("Allow Browser Access in Settings to close tabs.".into());
    }
    autoreleasepool(|_| {
        let workspace = NSWorkspace::sharedWorkspace();
        if let Some(running) = workspace
            .runningApplications()
            .iter()
            .find(|app| app.processIdentifier() == pid)
        {
            running.activateWithOptions(NSApplicationActivationOptions::empty());
        }
        let app = unsafe { AXUIElement::new_application(pid) };
        let _ = unsafe { app.set_messaging_timeout(0.5) };
        let target_window = elements(&app, "AXWindows", 32)
            .into_iter()
            .find(|win| frame(win).is_some_and(|rect| close_frames(rect, window_frame)))
            .or_else(|| {
                value(&app, "AXFocusedWindow").and_then(|v| v.downcast::<AXUIElement>().ok())
            });
        let win = target_window.ok_or("Could not find the blocked browser window.")?;
        let current = page(&win, frame(&win).unwrap_or(window_frame));
        if current.host.as_deref() != Some(blocked_host)
            && current.address_host.as_deref() != Some(blocked_host)
        {
            return Err(
                "The browser tab has changed. Check the current page before closing it.".into(),
            );
        }
        let _ = unsafe {
            win.set_attribute_value(&CFString::from_static_str("AXMain"), CFBoolean::new(true))
        };
        let _ = unsafe { win.perform_action(&CFString::from_static_str("AXRaise")) };
        let item = find_close_tab_menu_item(&app)
            .ok_or_else(|| "Could not find the browser's Close Tab command.".to_owned())?;
        let status = unsafe { item.perform_action(&CFString::from_static_str("AXPress")) };
        if status == AXError::Success {
            Ok(())
        } else {
            Err("The browser did not close the tab.".into())
        }
    })
}

fn find_close_tab_menu_item(app: &AXUIElement) -> Option<CFRetained<AXUIElement>> {
    let menu_bar = value(app, "AXMenuBar")?.downcast::<AXUIElement>().ok()?;
    let mut fallback = None;
    for bar_item in elements(&menu_bar, "AXChildren", 24) {
        for menu in elements(&bar_item, "AXChildren", 4) {
            for item in elements(&menu, "AXChildren", 64) {
                if value(&item, "AXEnabled")
                    .and_then(|v| v.downcast::<CFBoolean>().ok())
                    .is_some_and(|enabled| !enabled.value())
                {
                    continue;
                }
                let is_cmd_w = text(&item, "AXMenuItemCmdChar")
                    .is_some_and(|ch| ch.eq_ignore_ascii_case("w"))
                    && value(&item, "AXMenuItemCmdModifiers")
                        .and_then(|v| v.downcast::<CFNumber>().ok())
                        .and_then(|n| n.as_i32())
                        .unwrap_or(0)
                        == 0;
                if is_cmd_w {
                    return Some(item);
                }
                if fallback.is_none()
                    && text(&item, "AXTitle")
                        .is_some_and(|title| title.eq_ignore_ascii_case("close tab"))
                {
                    fallback = Some(item);
                }
            }
        }
    }
    fallback
}

pub struct BrowserWindow {
    pub id: u32,
    pub pid: i32,
    pub level: i32,
    pub frame: Option<CGRect>,
    pub window_frame: CGRect,
    pub host: Option<String>,
    pub address_host: Option<String>,
    pub location_known: bool,
    pub focused: bool,
    pub address_focused: bool,
    pub fullscreen: bool,
}

#[derive(Default)]
pub struct BrowserSnapshot {
    pub visible: usize,
    pub windows: Vec<BrowserWindow>,
}

pub fn ordered_overlays(pairs: &[(u32, u32)]) -> usize {
    if pairs.is_empty() {
        return 0;
    }
    let Some(windows) = on_screen_windows() else {
        return 0;
    };
    let order: HashMap<_, _> = windows
        .iter()
        .enumerate()
        .filter_map(|(index, window)| {
            let window = window.downcast_ref::<CFDictionary>()?;
            let fields = unsafe { window.cast_unchecked::<CFString, CFType>() };
            let id = unsigned_window_id(fields)?;
            Some((id, index))
        })
        .collect();
    pairs
        .iter()
        .filter(|(target, cover)| {
            order
                .get(target)
                .zip(order.get(cover))
                .is_some_and(|(target, cover)| cover < target)
        })
        .count()
}

fn on_screen_windows() -> Option<CFRetained<CFArray<CFType>>> {
    let windows = CGWindowListCopyWindowInfo(
        CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements,
        0,
    )?;
    // The window server returns an array of Core Foundation dictionaries.
    Some(unsafe { CFRetained::cast_unchecked(windows) })
}

fn unsigned_window_id(fields: &CFDictionary<CFString, CFType>) -> Option<u32> {
    u32::try_from(
        fields
            .get(unsafe { kCGWindowNumber })?
            .downcast::<CFNumber>()
            .ok()?
            .as_i64()?,
    )
    .ok()
}

static WORKSPACE_EPOCH: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub fn applications_changed() {
    WORKSPACE_EPOCH.fetch_add(1, std::sync::atomic::Ordering::Release);
}

#[derive(Default)]
pub struct BrowserScan {
    inventory: Option<(std::time::Instant, u64, bool)>,
    prepared: HashSet<i32>,
    owners: HashMap<i32, (objc2::rc::Retained<NSRunningApplication>, Option<Browser>)>,
    watches: HashMap<i32, Option<events::Watch>>,
    watch: bool,
    pub no_browser_running: bool,
    registered: Option<HashSet<String>>,
}

impl BrowserScan {
    pub fn snapshot(&mut self) -> BrowserSnapshot {
        autoreleasepool(|_| self.scan(None, |_, _, _| {}))
    }

    pub fn protection_snapshot(
        &mut self,
        audio: &mut TabAudio,
        is_blocked: impl Fn(&str) -> bool,
    ) -> BrowserSnapshot {
        autoreleasepool(|_| {
            self.watch = true;
            self.no_browser_running = false;
            let snapshot = self.scan(None, |browser, window, page| {
                if page.committed {
                    let host = page.host.as_deref();
                    audio.observe(browser, window, host, host.is_some_and(&is_blocked));
                }
            });
            audio.release_allowed(is_blocked);
            snapshot
        })
    }

    fn scan(&mut self, only_pid: Option<i32>, mut observe: impl FnMut(Browser, &AXUIElement, &Page)) -> BrowserSnapshot {
        let workspace = NSWorkspace::sharedWorkspace();
        // Ask Launch Services which other apps can open web links. This is a local lookup.
        let registered = self.registered.get_or_insert_with(|| {
            let url = NSURL::URLWithString(&NSString::from_str("https://example.invalid/"))
                .expect("valid URL for Launch Services lookup");
            workspace
                .URLsForApplicationsToOpenURL(&url)
                .iter()
                .filter_map(|url| url.path().map(|path| path.to_string()))
                .collect()
        });
        let Some(windows) = on_screen_windows() else {
            return BrowserSnapshot::default();
        };
        let mut visible: HashMap<i32, Vec<WindowFrame>> = HashMap::new();
        for value in windows.iter() {
            let Some(dict) = value.downcast_ref::<CFDictionary>() else {
                continue;
            };
            // These Core Graphics dictionaries use CFString keys and CFType values.
            let dict: &CFDictionary<CFString, CFType> = unsafe { dict.cast_unchecked() };
            if let Some((pid, frame)) = WindowFrame::read(dict) {
                visible.entry(pid).or_default().push(frame);
            }
        }

        // Only identify owners of visible windows. Looking up bundle metadata
        // for all background processes every 300 ms is expensive on macOS.
        let mut apps = HashMap::new();
        let identify = |app: &NSRunningApplication| {
            app.bundleIdentifier().and_then(|id| Browser::identify(&id.to_string()))
                .or_else(|| {
                    let path = app.bundleURL()?.path()?.to_string();
                    registered.contains(&path).then_some(Browser::Registered)
                })
        };
        self.owners.retain(|pid, (app, _)| visible.contains_key(pid) && !app.isTerminated());
        visible.retain(|&pid, _| {
            if only_pid.is_some_and(|front| front != pid) {
                return false;
            }
            let kind = if let Some((_, kind)) = self.owners.get(&pid) {
                *kind
            } else {
                let Some(app) = NSRunningApplication::runningApplicationWithProcessIdentifier(pid) else {
                    return false;
                };
                let kind = identify(&app);
                if kind.is_some() || app.bundleURL().is_some() && app.bundleIdentifier().is_some() {
                    self.owners.insert(pid, (app, kind));
                }
                kind
            };
            if let Some(browser) = kind {
                apps.insert(pid, browser);
            }
            kind.is_some()
        });
        self.prepared.retain(|pid| apps.contains_key(pid));
        self.watches.retain(|pid, _| apps.contains_key(pid));
        if visible.is_empty() {
            // Hidden browsers still need fast detection of new windows. Only
            // relax discovery when no browser process is running at all.
            if self.watch {
                let epoch = WORKSPACE_EPOCH.load(std::sync::atomic::Ordering::Acquire);
                self.no_browser_running = match self.inventory {
                    Some((at, generation, empty)) if generation == epoch && at.elapsed().as_secs() < 15 => empty,
                    _ => {
                        let empty = !workspace.runningApplications().iter().any(|app| identify(&app).is_some());
                        self.inventory = Some((std::time::Instant::now(), epoch, empty));
                        empty
                    }
                };
            }
            return BrowserSnapshot::default();
        }
        self.inventory = None;
        let visible_count = visible.values().map(Vec::len).sum();
        let displays = display_frames();
        let mut result = Vec::new();
        for (pid, frames) in visible {
            let browser = apps[&pid];
            let app = unsafe { AXUIElement::new_application(pid) };
            let _ = unsafe { app.set_messaging_timeout(0.10) };
            if self.watch {
                self.watches.entry(pid).or_insert_with(|| events::Watch::new(pid, &app));
            }
            if browser == Browser::Chromium && self.prepared.insert(pid) {
                let _ = unsafe {
                    app.set_attribute_value(
                        &CFString::from_static_str("AXManualAccessibility"),
                        CFBoolean::new(true),
                    )
                };
            }
            let focused = value(&app, "AXFocusedWindow")
                .and_then(|value| value.downcast::<AXUIElement>().ok());
            let mut windows = elements(&app, "AXWindows", 32);
            if let Some(focused) = &focused {
                windows.retain(|window| window != focused);
                windows.insert(0, focused.clone());
            }
            let mut matched = HashSet::new();
            for window in windows {
                let Some(ax_frame) = frame(&window) else {
                    continue;
                };
                let focused = focused.as_ref() == Some(&window);
                let ax_fullscreen = boolean(&window, "AXFullScreen");
                let Some(target) =
                    match_window(&frames, ax_frame, focused, ax_fullscreen, &displays)
                else {
                    continue;
                };
                if !matched.insert(target.id) {
                    continue;
                }
                let page = page(&window, target.frame);
                observe(browser, &window, &page);
                let fullscreen = ax_fullscreen || fills_display(target.frame, &displays);
                result.push(BrowserWindow {
                    id: target.id,
                    pid,
                    level: target.level,
                    frame: if fullscreen && !close_frames(ax_frame, target.frame) {
                        Some(target.frame)
                    } else {
                        page.frame
                    },
                    window_frame: target.frame,
                    host: page.host,
                    address_host: page.address_host,
                    location_known: page.location_known,
                    focused,
                    address_focused: page.address_focused,
                    fullscreen,
                });
            }
            // The window server can still see a window while Accessibility is
            // rebuilding its tree or reporting an earlier position during a drag.
            for target in frames
                .into_iter()
                .filter(|target| !matched.contains(&target.id))
            {
                result.push(BrowserWindow {
                    id: target.id,
                    pid,
                    level: target.level,
                    frame: None,
                    window_frame: target.frame,
                    host: None,
                    address_host: None,
                    location_known: false,
                    focused: false,
                    address_focused: false,
                    fullscreen: fills_display(target.frame, &displays),
                });
            }
        }
        BrowserSnapshot {
            visible: visible_count,
            windows: result,
        }
    }
}

fn match_window<'a>(
    frames: &'a [WindowFrame],
    ax_frame: CGRect,
    focused: bool,
    ax_fullscreen: bool,
    displays: &[CGRect],
) -> Option<&'a WindowFrame> {
    let mut exact = frames
        .iter()
        .filter(|target| close_frames(target.frame, ax_frame));
    let matching = exact.next();
    if focused {
        // A video can get its own full-display surface while Accessibility still reports
        // the page window. The window server lists the frontmost surfaces first.
        let front = frames
            .iter()
            .take_while(|target| matching.is_none_or(|matching| target.id != matching.id));
        if let Some(surface) = front
            .filter(|target| {
                fills_display(target.frame, displays)
                    || (ax_fullscreen
                        && area(CGRectIntersection(ax_frame, target.frame))
                            >= area(ax_frame).max(area(target.frame)) * 0.9)
            })
            .find(|target| area(CGRectIntersection(ax_frame, target.frame)) >= area(ax_frame) * 0.9)
        {
            return Some(surface);
        }
        return matching;
    }
    // Only the focused window can be paired with the topmost identical frame.
    matching.filter(|_| exact.next().is_none())
}

/// Returns `(targets, eligible)` for daily usage metering.
/// Measures ONLY the frontmost active Mac app bundle ID or, when Accessibility
/// permission is granted, the frontmost supported browser's focused tab host.
/// Never logs URLs, paths, or tab titles.
pub fn frontmost_usage_targets(scan: &mut BrowserScan, meter_sites: bool) -> (Vec<String>, bool) {
    autoreleasepool(|_| {
        let workspace = NSWorkspace::sharedWorkspace();
        let Some(front) = workspace.frontmostApplication() else {
            return (vec![], false);
        };
        let Some(bundle) = front.bundleIdentifier().map(|b| b.to_string()) else {
            return (vec![], false);
        };
        if bundle == "io.github.rezayov.nomore" {
            return (vec![], false);
        }
        let pid = front.processIdentifier();
        let mut targets = vec![format!("app:{bundle}")];
        if meter_sites {
            if let Some(host) = scan
                .scan(Some(pid), |_, _, _| {})
                .windows
                .into_iter()
                .find(|window| window.pid == pid && window.focused)
                .and_then(|window| window.host)
            {
                targets.push(host);
            }
        }
        (targets, true)
    })
}

struct WindowFrame {
    id: u32,
    level: i32,
    frame: CGRect,
}

impl WindowFrame {
    fn read(dict: &CFDictionary<CFString, CFType>) -> Option<(i32, Self)> {
        let number = |key| dict.get(key)?.downcast::<CFNumber>().ok()?.as_i32();
        let (pid, id, level, bounds) = unsafe {
            (
                number(kCGWindowOwnerPID)?,
                unsigned_window_id(dict)?,
                number(kCGWindowLayer)?,
                dict.get(kCGWindowBounds)?.downcast::<CFDictionary>().ok()?,
            )
        };
        let mut frame = CGRect::ZERO;
        if !unsafe { CGRectMakeWithDictionaryRepresentation(Some(&bounds), &mut frame) }
            || area(frame) == 0.0
            || level < 0
        {
            return None;
        }
        Some((pid, Self { id, level, frame }))
    }
}

fn elements(
    element: &AXUIElement,
    name: &'static str,
    limit: usize,
) -> Vec<CFRetained<AXUIElement>> {
    let Some(list) = value(element, name).and_then(|value| value.downcast::<CFArray>().ok()) else {
        return vec![];
    };
    // Accessibility window and child arrays contain Core Foundation objects.
    unsafe { list.cast_unchecked::<CFType>() }
        .iter()
        .take(limit)
        .filter_map(|child| child.downcast::<AXUIElement>().ok())
        .collect()
}

fn value(element: &AXUIElement, key: &'static str) -> Option<CFRetained<CFType>> {
    let mut result = std::ptr::null();
    let status = unsafe {
        element.copy_attribute_value(&CFString::from_static_str(key), NonNull::from(&mut result))
    };
    if status != AXError::Success {
        return None;
    }
    // A successful Copy call gives us one owned reference to the attribute.
    NonNull::new(result.cast_mut()).map(|value| unsafe { CFRetained::from_raw(value) })
}

fn text(element: &AXUIElement, key: &'static str) -> Option<String> {
    Some(
        value(element, key)?
            .downcast::<CFString>()
            .ok()?
            .to_string(),
    )
}

fn boolean(element: &AXUIElement, key: &'static str) -> bool {
    value(element, key)
        .and_then(|value| value.downcast::<CFBoolean>().ok())
        .is_some_and(|value| value.value())
}

fn display_frames() -> Vec<CGRect> {
    let mut ids = [0; 32];
    let mut count = 0;
    let status = unsafe { CGGetActiveDisplayList(ids.len() as u32, ids.as_mut_ptr(), &mut count) };
    if status != CGError::Success {
        return vec![];
    }
    ids.into_iter()
        .take(count as usize)
        .map(|id| CGDisplayBounds(id))
        .collect()
}

fn fills_display(frame: CGRect, displays: &[CGRect]) -> bool {
    displays.iter().any(|&display| close_frames(frame, display))
}

fn frame(element: &AXUIElement) -> Option<CGRect> {
    let position = value(element, "AXPosition")?.downcast::<AXValue>().ok()?;
    let size = value(element, "AXSize")?.downcast::<AXValue>().ok()?;
    let mut origin = CGPoint::ZERO;
    let mut extent = CGSize::ZERO;
    // Both destinations match their requested AXValue type.
    if !unsafe {
        position.value(
            AXValueType::CGPoint,
            NonNull::from(&mut origin).cast::<c_void>(),
        )
    } || !unsafe {
        size.value(
            AXValueType::CGSize,
            NonNull::from(&mut extent).cast::<c_void>(),
        )
    } {
        return None;
    }
    let rect = CGRect::new(origin, extent);
    (area(rect) > 0.0).then_some(rect)
}

#[derive(Default)]
struct Page {
    host: Option<String>,
    address_host: Option<String>,
    frame: Option<CGRect>,
    location_known: bool,
    committed: bool,
    address_focused: bool,
}

pub fn address_bar_focused(pid: i32) -> bool {
    let app = unsafe { AXUIElement::new_application(pid) };
    let _ = unsafe { app.set_messaging_timeout(0.05) };
    let Some(field) =
        value(&app, "AXFocusedUIElement").and_then(|field| field.downcast::<AXUIElement>().ok())
    else {
        return false;
    };
    if !matches!(
        text(&field, "AXRole").as_deref(),
        Some("AXTextField" | "AXComboBox")
    ) || !is_address_field(&field)
    {
        return false;
    }
    let mut node = field;
    let mut in_toolbar = false;
    for _ in 0..12 {
        let Some(parent) =
            value(&node, "AXParent").and_then(|parent| parent.downcast::<AXUIElement>().ok())
        else {
            return false;
        };
        match text(&parent, "AXRole").as_deref() {
            Some("AXToolbar") => in_toolbar = true,
            Some("AXWebArea" | "AXDocument") => return false,
            Some("AXWindow") => return in_toolbar,
            _ => {}
        }
        node = parent;
    }
    false
}

fn is_address_field(element: &AXUIElement) -> bool {
    text(element, "AXIdentifier")
        .or_else(|| text(element, "AXDOMIdentifier"))
        .is_some_and(|id| {
            matches!(
                id.to_ascii_lowercase().as_str(),
                "urlbar-input"
                    | "urlbar"
                    | "omnibox"
                    | "urlfieldinput"
                    | "web_browser_address_and_search_field"
            )
        })
        || text(element, "AXDescription").is_some_and(|name| {
            let name = name.to_ascii_lowercase();
            matches!(
                name.as_str(),
                "address and search bar"
                    | "search or enter address"
                    | "address bar"
                    | "smart search field"
            ) || (name.starts_with("search with ") && name.ends_with(" or enter address"))
        })
}

fn page(window: &AXUIElement, bounds: CGRect) -> Page {
    let mut queue: VecDeque<_> = children(window).into();
    let mut document: Option<(String, Option<CGRect>)> = None;
    let mut document_bounds = None;
    let mut page = Page::default();
    let mut toolbar = None;
    for _ in 0..110 {
        let Some(element) = queue.pop_front() else {
            break;
        };
        let role = text(&element, "AXRole");
        match role.as_deref() {
            Some("AXWebArea" | "AXDocument") => {
                let content = frame(&element)
                    .map(|rect| CGRectIntersection(bounds, rect))
                    .filter(|rect| area(*rect) > 0.0);
                if content
                    .is_some_and(|rect| document_bounds.is_none_or(|old| area(rect) > area(old)))
                {
                    document_bounds = content;
                }
                let url = value(&element, "AXURL").and_then(|value| {
                    value
                        .downcast_ref::<CFURL>()
                        .map(|url| url.string().to_string())
                        .or_else(|| value.downcast_ref::<CFString>().map(ToString::to_string))
                });
                if let Some(url) = url.filter(|url| !url.contains(".top-chrome/")) {
                    if document.as_ref().is_none_or(|(_, old)| {
                        content.map(area).unwrap_or(0.0) > old.map(area).unwrap_or(0.0)
                    }) {
                        document = Some((url, content));
                    }
                }
                continue; // An embedded frame is never the active tab.
            }
            Some("AXTextField" | "AXComboBox")
                if page.address_host.is_none() && is_address_field(&element) =>
            {
                let focused = value(&element, "AXFocused")
                    .and_then(|v| v.downcast::<CFBoolean>().ok())
                    .map(|focused| focused.value());
                page.address_focused |= focused == Some(true);
                if focused == Some(false) {
                    page.address_host =
                        text(&element, "AXValue").and_then(|value| page_host(&value, true));
                }
            }
            Some("AXToolbar") if toolbar.is_none() => toolbar = frame(&element),
            Some(
                "AXButton" | "AXMenuButton" | "AXStaticText" | "AXImage" | "AXMenu" | "AXOutline"
                | "AXTable",
            ) => continue,
            _ => {}
        }
        if queue.len() < 110 {
            queue.extend(children(&element));
        }
    }
    let below_toolbar = || {
        let bar = toolbar?;
        let top = bar.origin.y + bar.size.height;
        let content = CGRect::new(
            CGPoint::new(bounds.origin.x, top),
            CGSize::new(
                bounds.size.width,
                bounds.origin.y + bounds.size.height - top,
            ),
        );
        (top >= bounds.origin.y && area(content) > 0.0).then_some(content)
    };
    page.frame = document
        .as_ref()
        .and_then(|(_, frame)| *frame)
        .or(document_bounds)
        .or_else(below_toolbar);
    if let Some((url, _)) = document {
        page.host = page_host(&url, false);
        page.committed = page.host.is_some() || is_committed_non_web_page(&url);
        page.location_known = page.committed;
    }
    if !page.location_known {
        page.host = page.address_host.clone();
        page.location_known = page.host.is_some();
    }
    page
}

fn is_committed_non_web_page(url: &str) -> bool {
    Url::parse(url).is_ok_and(|url| match url.scheme() {
        "http" | "https" => false,
        "about" => !matches!(url.path(), "blank" | "srcdoc"),
        _ => true,
    })
}

fn children(element: &AXUIElement) -> Vec<CFRetained<AXUIElement>> {
    let children = elements(element, "AXChildren", 32);
    if children.is_empty() {
        elements(element, "AXVisibleChildren", 32)
    } else {
        children
    }
}

fn page_host(value: &str, address_field: bool) -> Option<String> {
    let url = Url::parse(value)
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https"))
        .or_else(|| {
            (address_field && !value.contains("://") && !value.chars().any(char::is_whitespace))
                .then(|| Url::parse(&format!("https://{value}")).ok())
                .flatten()
        })?;
    let host = url.domain()?.trim_end_matches('.');
    (host.contains('.') && !host.ends_with(".top-chrome")).then(|| host.to_owned())
}

fn area(rect: CGRect) -> f64 {
    let size = rect.size;
    if size.width.is_finite() && size.height.is_finite() && size.width > 0.0 && size.height > 0.0 {
        size.width * size.height
    } else {
        0.0
    }
}

fn close_frames(a: CGRect, b: CGRect) -> bool {
    [
        (a.origin.x, b.origin.x),
        (a.origin.y, b.origin.y),
        (a.size.width, b.size.width),
        (a.size.height, b.size.height),
    ]
    .into_iter()
    .all(|(a, b)| (a - b).abs() <= 3.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn focused_video_can_have_a_separate_fullscreen_surface() {
        let display = CGRect::new(CGPoint::ZERO, CGSize::new(1920.0, 1080.0));
        let page = CGRect::new(CGPoint::new(120.0, 100.0), CGSize::new(1000.0, 700.0));
        let frames = [
            WindowFrame {
                id: 2,
                level: 0,
                frame: display,
            },
            WindowFrame {
                id: 1,
                level: 0,
                frame: page,
            },
        ];
        assert_eq!(
            match_window(&frames, page, true, false, &[display]).map(|w| w.id),
            Some(2)
        );
        assert_eq!(
            match_window(&frames, page, false, false, &[display]).map(|w| w.id),
            Some(1)
        );
    }

    #[test]
    fn browser_ids_and_committed_web_hosts() {
        for id in [
            "com.google.Chrome",
            "com.brave.Browser",
            "org.mozilla.firefox",
            "com.apple.Safari",
        ] {
            assert!(Browser::identify(id).is_some(), "{id}");
        }
        assert!(Browser::identify("com.apple.TextEdit").is_none());
        assert_eq!(
            page_host("https://WWW.Example.com./path?q=test", false).as_deref(),
            Some("www.example.com")
        );
        assert_eq!(
            page_host("example.com/path", true).as_deref(),
            Some("example.com")
        );
        assert!(page_host("chrome://omnibox.top-chrome/", false).is_none());
        assert!(page_host("file:///tmp/example.com", true).is_none());
        assert!(page_host("example.com other", true).is_none());
    }
}
