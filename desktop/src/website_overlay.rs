use crate::{
    browser::{self, BrowserScan, BrowserWindow},
    menubar,
};
use chrono::Local;
use fokus::{hostnames, Rules};
use objc2_app_kit::{
    NSWindow, NSWindowAnimationBehavior, NSWindowCollectionBehavior, NSWindowOrderingMode,
    NSWorkspace,
};
use objc2_core_foundation::{CGPoint, CGRect};
use objc2_core_graphics::{
    CGDisplayBounds, CGMainDisplayID, CGWindowLevelForKey, CGWindowLevelKey,
};
use serde::Serialize;
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashMap},
    os::unix::net::UnixStream,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
    time::{Duration, Instant},
};
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

const CHECK_INTERVAL: Duration = Duration::from_millis(300);
const NAVIGATION_GRACE: Duration = Duration::from_secs(2);

#[derive(Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct TargetMeta {
    reason: Option<String>,
    profile_name: Option<String>,
    next_rule_change: Option<i64>,
    continuous: bool,
}

struct Policy {
    sites: BTreeMap<String, String>,
    meta: BTreeMap<String, TargetMeta>,
    end: Option<i64>,
    continuous: bool,
    session_attempts: u64,
    today_attempts: u64,
    show_attempt_warnings: bool,
}

impl Policy {
    fn new(
        sites: Vec<String>,
        end: Option<i64>,
        continuous: bool,
        meta: BTreeMap<String, TargetMeta>,
        session_attempts: u64,
        today_attempts: u64,
        show_attempt_warnings: bool,
    ) -> Self {
        let mut names = BTreeMap::new();
        for site in sites {
            for name in hostnames(std::slice::from_ref(&site)) {
                names.entry(name).or_insert_with(|| site.clone());
            }
            names.insert(site.clone(), site);
        }
        Self {
            sites: names,
            meta,
            end,
            continuous,
            session_attempts,
            today_attempts,
            show_attempt_warnings,
        }
    }

    fn site(&self, host: &str) -> Option<&str> {
        let mut name = host;
        loop {
            if let Some(site) = self.sites.get(name) {
                return Some(site);
            }
            name = name.split_once('.')?.1;
        }
    }

    fn blocked_host<'a>(&self, window: &'a BrowserWindow) -> Option<&'a str> {
        [window.host.as_deref(), window.address_host.as_deref()]
            .into_iter()
            .flatten()
            .find(|host| self.site(host).is_some())
    }

    fn blocked_page(&self, host: &str) -> Option<BlockedPage> {
        let site = self.site(host)?;
        let meta = self.meta.get(site);
        Some(BlockedPage {
            site: site.into(),
            host: host.into(),
            session_end: self.end,
            continuous: meta.map_or(self.continuous, |m| m.continuous),
            reason: meta.and_then(|m| m.reason.clone()),
            profile_name: meta.and_then(|m| m.profile_name.clone()),
            next_rule_change: meta.and_then(|m| m.next_rule_change),
            session_attempts: self.session_attempts,
            today_attempts: self.today_attempts,
            show_attempt_warnings: self.show_attempt_warnings,
        })
    }
}

enum MonitorEvent {
    Policy(Option<Policy>),
    Wake,
}

struct Monitor(mpsc::Sender<MonitorEvent>);

static SIGNAL: std::sync::OnceLock<mpsc::Sender<MonitorEvent>> = std::sync::OnceLock::new();
static SCANNING: AtomicBool = AtomicBool::new(false);
static PENDING: AtomicBool = AtomicBool::new(false);
static DISCOVERY: AtomicBool = AtomicBool::new(false);

pub fn scan_state() -> &'static str {
    if !SCANNING.load(Ordering::Acquire) { "Paused" }
    else if DISCOVERY.load(Ordering::Acquire) { "Waiting for browser" }
    else { "Active" }
}

pub fn browser_changed() {
    if SCANNING.load(Ordering::Acquire) && !PENDING.swap(true, Ordering::AcqRel) {
        if let Some(tx) = SIGNAL.get() {
            let _ = tx.send(MonitorEvent::Wake);
        }
    }
}

pub fn wake(app: &AppHandle) {
    if let Some(monitor) = app.try_state::<Monitor>() {
        let _ = monitor.0.send(MonitorEvent::Wake);
    }
}

fn active_sites(state: &Value) -> Vec<String> {
    if let Some(arr) = state["blocked"].as_array() {
        if !arr.is_empty() || (state["ready"] == true && state["problem"].is_null()) {
            return arr
                .iter()
                .filter_map(Value::as_str)
                .map(String::from)
                .collect();
        }
    }
    serde_json::from_value::<Rules>(state["rules"].clone())
        .map(|rules| rules.blocked(Local::now()))
        .unwrap_or_default()
}

fn target_meta_map(state: &Value) -> BTreeMap<String, TargetMeta> {
    let mut map = BTreeMap::new();
    if let Some(targets) = state["resolvedTargets"].as_array() {
        for t in targets {
            if let Some(key) = t["target"].as_str() {
                map.insert(
                    key.to_owned(),
                    TargetMeta {
                        reason: t["reason"].as_str().map(String::from),
                        profile_name: t["winningProfileName"].as_str().map(String::from),
                        next_rule_change: t["nextRuleChange"].as_i64(),
                        continuous: t["coverage"]["state"].as_str() == Some("activeContinuous"),
                    },
                );
            }
        }
    }
    map
}

pub fn update(app: &AppHandle, state: &Value) {
    if let Some(monitor) = app.try_state::<Monitor>() {
        let continuous = state["continuous"] == true;
        let end = state["sessionEnd"].as_i64();
        // An exhausted daily limit can block a website outside any session.
        let daily_only = end.is_none() && state["blocked"].as_array().is_some_and(|v| !v.is_empty());
        let active = continuous || end.is_some() || daily_only;
        let policy = active
            .then(|| {
                let sites = active_sites(state);
                let meta = target_meta_map(state);
                let stats = &state["stats"];
                let collect = stats["collectStatistics"].as_bool().unwrap_or(false);
                let attempts_enabled = stats["metrics"]["attempts"].as_bool().unwrap_or(false);
                let show = collect
                    && attempts_enabled
                    && stats["showAttemptWarnings"].as_bool().unwrap_or(true);
                let session_attempts = stats["sessionAttempts"].as_u64().unwrap_or(0);
                let today_attempts = stats["todayAttempts"].as_u64().unwrap_or(0);
                (!sites.is_empty()).then(|| {
                    Policy::new(
                        sites,
                        end,
                        continuous,
                        meta,
                        session_attempts,
                        today_attempts,
                        show,
                    )
                })
            })
            .flatten();
        let _ = monitor.0.send(MonitorEvent::Policy(policy));
    }
}

#[derive(Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct BlockedPage {
    site: String,
    host: String,
    session_end: Option<i64>,
    continuous: bool,
    reason: Option<String>,
    profile_name: Option<String>,
    next_rule_change: Option<i64>,
    session_attempts: u64,
    today_attempts: u64,
    show_attempt_warnings: bool,
}

#[derive(Clone, Copy)]
struct CoverTarget {
    id: u32,
    pid: i32,
    level: i32,
    frame: CGRect,
    window_frame: CGRect,
    focused: bool,
    address_focused: bool,
    fullscreen: bool,
}

struct RecentBlock {
    target: CoverTarget,
    host: String,
    confirmed_at: Instant,
}

fn pages_to_cover(
    windows: Vec<BrowserWindow>,
    policy: &Policy,
    recent: &mut HashMap<u32, RecentBlock>,
    now: Instant,
) -> Vec<(CoverTarget, BlockedPage)> {
    let mut previous = std::mem::take(recent);
    let focused_browsers: HashMap<_, _> = windows
        .iter()
        .filter(|window| window.focused)
        .map(|window| {
            let host = policy.blocked_host(window).map(str::to_owned);
            (window.pid, (window.id, window.fullscreen, host))
        })
        .collect();
    windows
        .into_iter()
        .filter_map(|window| {
            let old = previous
                .remove(&window.id)
                .filter(|old| old.target.pid == window.pid);
            let confirmed = policy.blocked_host(&window);
            let (page, confirmed_at) = if let Some(host) = confirmed {
                (policy.blocked_page(host)?, now)
            } else {
                let old = old.as_ref()?;
                let surface_replaced = old.target.focused
                    && focused_browsers
                        .get(&window.pid)
                        .is_some_and(|(id, fullscreen, host)| {
                            *id != window.id
                                && *fullscreen != old.target.fullscreen
                                && host.as_deref() == Some(old.host.as_str())
                        });
                if window.location_known
                    || surface_replaced
                    || now.duration_since(old.confirmed_at) >= NAVIGATION_GRACE
                {
                    return None;
                }
                (policy.blocked_page(&old.host)?, old.confirmed_at)
            };
            let frame = window
                .frame
                .or_else(|| window.fullscreen.then_some(window.window_frame))
                .or_else(|| old.as_ref()?.target.follow_window(window.window_frame))?;
            let target = CoverTarget {
                id: window.id,
                pid: window.pid,
                level: window.level,
                frame,
                window_frame: window.window_frame,
                focused: window.focused
                    || (!focused_browsers.contains_key(&window.pid)
                        && old.as_ref().is_some_and(|old| old.target.focused)),
                address_focused: window.address_focused,
                fullscreen: window.fullscreen,
            };
            recent.insert(
                window.id,
                RecentBlock {
                    target,
                    host: page.host.clone(),
                    confirmed_at,
                },
            );
            Some((target, page))
        })
        .collect()
}

impl CoverTarget {
    fn follow_window(self, bounds: CGRect) -> Option<CGRect> {
        // Preserve the last known content insets while only the outer window is readable.
        let width = bounds.size.width + self.frame.size.width - self.window_frame.size.width;
        let height = bounds.size.height + self.frame.size.height - self.window_frame.size.height;
        (width > 0.0 && height > 0.0).then(|| {
            CGRect::new(
                CGPoint::new(
                    bounds.origin.x + self.frame.origin.x - self.window_frame.origin.x,
                    bounds.origin.y + self.frame.origin.y - self.window_frame.origin.y,
                ),
                objc2_core_foundation::CGSize::new(width, height),
            )
        })
    }
}

struct Cover {
    window: WebviewWindow,
    page: BlockedPage,
    target: CoverTarget,
    window_id: u32,
}

#[derive(Default)]
struct Covers {
    windows: HashMap<u32, Cover>,
    next_label: u64,
    request: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OverlayCheck {
    app_path: String,
    accessibility_allowed: bool,
    helper_connected: bool,
    session_active: bool,
    blocked_sites: usize,
    browser_windows: usize,
    readable_tabs: usize,
    matching_tabs: usize,
    visible_overlays: usize,
}

#[tauri::command]
pub async fn check_website_overlays(app: AppHandle) -> Result<OverlayCheck, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let app_path = browser::app_path()?;
        let state = UnixStream::connect(crate::socket_path())
            .ok()
            .and_then(|stream| fokus::query(stream, &serde_json::json!({"type":"status"})).ok());
        let accessibility_allowed = browser::authorized();
        let snapshot = if accessibility_allowed {
            BrowserScan::default().snapshot()
        } else {
            Default::default()
        };
        let end = state
            .as_ref()
            .and_then(|state| state["sessionEnd"].as_i64());
        let continuous = state.as_ref().is_some_and(|s| s["continuous"] == true);
        let sites = state.as_ref().map(active_sites).unwrap_or_default();
        let meta = state.as_ref().map(target_meta_map).unwrap_or_default();
        let blocked_sites = sites.len();
        let policy = Policy::new(sites, end, continuous, meta, 0, 0, false);
        let windows: Vec<_> = app
            .state::<Mutex<Covers>>()
            .lock()
            .unwrap()
            .windows
            .iter()
            .map(|(&target, cover)| (target, cover.window_id))
            .collect();
        Ok(OverlayCheck {
            app_path,
            accessibility_allowed,
            helper_connected: state.as_ref().is_some_and(|state| state["ready"] == true),
            session_active: continuous || end.is_some_and(|e| e > Local::now().timestamp()),
            blocked_sites,
            browser_windows: snapshot.visible,
            readable_tabs: snapshot
                .windows
                .iter()
                .filter(|w| w.host.is_some() || w.address_host.is_some())
                .count(),
            matching_tabs: snapshot
                .windows
                .iter()
                .filter(|w| policy.blocked_host(w).is_some())
                .count(),
            visible_overlays: browser::ordered_overlays(&windows),
        })
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub fn request_website_break(window: WebviewWindow) -> Result<(), String> {
    let app = window.app_handle();
    let state = app.state::<Mutex<Covers>>();
    let mut covers = state.lock().unwrap();
    let site = covers
        .windows
        .values()
        .find(|cover| cover.window.label() == window.label())
        .map(|cover| cover.page.site.clone())
        .ok_or("The website block has ended.")?;
    covers.request = Some(site);
    drop(covers);
    menubar::show(app, "website-break");
    Ok(())
}

#[tauri::command]
pub async fn close_blocked_tab(window: WebviewWindow) -> Result<(), String> {
    let app = window.app_handle();
    let (pid, window_frame, host) = {
        let state = app.state::<Mutex<Covers>>();
        let covers = state.lock().unwrap();
        covers
            .windows
            .values()
            .find(|cover| cover.window.label() == window.label())
            .map(|cover| {
                (
                    cover.target.pid,
                    cover.target.window_frame,
                    cover.page.host.clone(),
                )
            })
            .ok_or("The website block has ended.")?
    };
    if crate::sandbox().is_some() {
        return Ok(());
    }
    tauri::async_runtime::spawn_blocking(move || browser::close_tab(pid, window_frame, &host))
        .await
        .map_err(|error| error.to_string())?
}

#[tauri::command]
pub fn take_website_request(app: AppHandle) -> Option<String> {
    app.state::<Mutex<Covers>>().lock().unwrap().request.take()
}

pub fn install(app: &AppHandle) {
    app.manage(Mutex::new(Covers::default()));
    if crate::sandbox().is_some() {
        return;
    }
    let (tx, rx) = mpsc::channel::<MonitorEvent>();
    let _ = SIGNAL.set(tx.clone());
    app.manage(Monitor(tx));
    let handle = app.clone();
    std::thread::spawn(move || {
        let mut scan = BrowserScan::default();
        let mut audio = browser::TabAudio::default();
        let mut recent = HashMap::new();
        let mut policy: Option<Policy> = None;
        let mut showed_cover = false;
        let queued = Arc::new(AtomicBool::new(false));
        loop {
            PENDING.store(false, Ordering::Release);
            // Keep covers in place without polling. A workspace wake event
            // resumes scans even if it races a coalesced menu-bar refresh.
            if crate::foreground::background_suspended(&handle) {
                SCANNING.store(false, Ordering::Release);
                scan = BrowserScan::default();
                match rx.recv() {
                    Ok(MonitorEvent::Policy(next)) => policy = next,
                    Ok(MonitorEvent::Wake) => {}
                    Err(_) => break,
                }
                continue;
            }
            if policy.as_ref().is_some_and(|policy| {
                !policy.continuous && policy.end.is_some_and(|e| e <= Local::now().timestamp())
            }) {
                policy = None;
            }
            let authorized = (policy.is_some() || audio.has_muted_tabs()) && browser::authorized();
            SCANNING.store(authorized && policy.is_some(), Ordering::Release);
            let pages = if let Some(policy) = policy.as_ref().filter(|_| authorized) {
                pages_to_cover(
                    scan.protection_snapshot(&mut audio, |host| policy.site(host).is_some())
                        .windows,
                    policy,
                    &mut recent,
                    Instant::now(),
                )
            } else {
                if authorized {
                    audio.release_allowed(|_| false);
                }
                scan = BrowserScan::default();
                recent.clear();
                Vec::new()
            };
            if (showed_cover || !pages.is_empty()) && !queued.swap(true, Ordering::AcqRel) {
                showed_cover = !pages.is_empty();
                let app = handle.clone();
                let pending = queued.clone();
                if handle
                    .run_on_main_thread(move || {
                        reconcile(&app, pages);
                        pending.store(false, Ordering::Release);
                    })
                    .is_err()
                {
                    break;
                }
            }

            let next = if policy.is_some() {
                let discover = authorized && scan.no_browser_running && !showed_cover && !audio.has_muted_tabs();
                DISCOVERY.store(discover, Ordering::Release);
                let interval = if discover {
                    Duration::from_millis(crate::power::Power::current().discovery_ms())
                } else if authorized {
                    CHECK_INTERVAL
                } else {
                    Duration::from_secs(2)
                };
                match rx.recv_timeout(interval) {
                    Ok(policy) => Some(policy),
                    Err(mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(mpsc::RecvTimeoutError::Disconnected) => None,
                }
            } else if showed_cover || audio.has_muted_tabs() {
                // A previously queued UI update may still need to remove its covers.
                let interval = if showed_cover {
                    CHECK_INTERVAL
                } else {
                    Duration::from_secs(2)
                };
                match rx.recv_timeout(interval) {
                    Ok(policy) => Some(policy),
                    Err(mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(mpsc::RecvTimeoutError::Disconnected) => None,
                }
            } else {
                rx.recv().ok()
            };
            let Some(next) = next else { break };
            for event in std::iter::once(next).chain(rx.try_iter()) {
                if let MonitorEvent::Policy(next) = event {
                    policy = next;
                }
            }
        }
    });
}

fn reconcile(app: &AppHandle, pages: Vec<(CoverTarget, BlockedPage)>) {
    let state = app.state::<Mutex<Covers>>();
    let mut covers = state.lock().unwrap();
    // macOS can give the same page a different window number when entering or
    // leaving fullscreen. Move its loaded cover to that surface before removing old covers.
    for (target, page) in &pages {
        if covers.windows.contains_key(&target.id) || !target.focused {
            continue;
        }
        let previous = covers.windows.iter().find_map(|(&id, cover)| {
            let replaced = cover.target.focused
                && cover.target.pid == target.pid
                && cover.target.fullscreen != target.fullscreen
                && cover.page.host == page.host
                && !pages.iter().any(|(window, _)| window.id == id);
            replaced.then_some(id)
        });
        if let Some(cover) = previous.and_then(|id| covers.windows.remove(&id)) {
            covers.windows.insert(target.id, cover);
        }
    }
    covers.windows.retain(|id, cover| {
        let keep = pages.iter().any(|(window, _)| window.id == *id);
        if !keep {
            if let Ok(ptr) = cover.window.ns_window() {
                unsafe { &*ptr.cast::<NSWindow>() }.orderOut(None);
            }
            let _ = cover.window.destroy();
        }
        keep
    });
    let frontmost_pid = NSWorkspace::sharedWorkspace()
        .frontmostApplication()
        .map(|app| app.processIdentifier());
    let mut blocked_inputs = HashMap::new();
    for (target, page) in pages {
        if !covers.windows.contains_key(&target.id) {
            covers.next_label += 1;
            let label = format!("website-cover-{}", covers.next_label);
            match create_cover(app, label, &target, &page) {
                Ok(cover) => {
                    covers.windows.insert(target.id, cover);
                }
                Err(error) => {
                    eprintln!("Could not open a website overlay: {error}");
                    crate::logger::log(
                        "ERROR",
                        "overlay",
                        &format!("Could not open a website overlay: {error}"),
                    );
                }
            }
        }
        if let Some(cover) = covers.windows.get_mut(&target.id) {
            if cover.page != page && cover.window.eval(page_script(&page, true)).is_ok() {
                cover.page = page;
            }
            place_cover(cover, &target, frontmost_pid);
            if target.focused {
                blocked_inputs.insert(
                    target.pid,
                    crate::browser_input::BlockedInput {
                        window_id: target.id,
                        content: target.frame,
                        address_focused: target.address_focused,
                    },
                );
            }
        }
    }
    crate::browser_input::reconcile(&blocked_inputs);
}

fn page_script(page: &BlockedPage, update: bool) -> String {
    let json = serde_json::to_string(page).expect("website page serialization");
    let mut script = format!("window.nomoreWebsiteOverlay = {json};");
    if update {
        script.push_str("window.dispatchEvent(new Event('nomore-website-overlay'));");
    }
    script
}

fn create_cover(
    app: &AppHandle,
    label: String,
    target: &CoverTarget,
    page: &BlockedPage,
) -> tauri::Result<Cover> {
    let window = WebviewWindowBuilder::new(app, label, WebviewUrl::App("index.html".into()))
        .title("Nomore website block")
        .visible(false)
        .focused(false)
        .focusable(false)
        .decorations(false)
        .shadow(false)
        .resizable(false)
        .accept_first_mouse(true)
        .initialization_script(page_script(page, false))
        .build()?;
    let ptr = window.ns_window()?;
    let native = unsafe { &*ptr.cast::<NSWindow>() };
    native.setExcludedFromWindowsMenu(true);
    native.setHidesOnDeactivate(false);
    native.setMovable(false);
    native.setAnimationBehavior(NSWindowAnimationBehavior::None);
    let mut behavior = NSWindowCollectionBehavior::CanJoinAllSpaces
        | NSWindowCollectionBehavior::FullScreenAuxiliary
        | NSWindowCollectionBehavior::Stationary
        | NSWindowCollectionBehavior::IgnoresCycle;
    if objc2::available!(macos = 13.0) {
        behavior |= NSWindowCollectionBehavior::CanJoinAllApplications;
    }
    native.setCollectionBehavior(behavior);
    native.setFrame_display(screen_frame(target.frame), true);
    Ok(Cover {
        window_id: native.windowNumber() as u32,
        window,
        page: page.clone(),
        target: *target,
    })
}

fn screen_frame(rect: CGRect) -> CGRect {
    let height = CGDisplayBounds(CGMainDisplayID()).size.height;
    CGRect::new(
        CGPoint::new(rect.origin.x, height - rect.origin.y - rect.size.height),
        rect.size,
    )
}

fn place_cover(cover: &mut Cover, target: &CoverTarget, frontmost_pid: Option<i32>) {
    let Ok(ptr) = cover.window.ns_window() else {
        return;
    };
    let native = unsafe { &*ptr.cast::<NSWindow>() };
    if cover.target.frame != target.frame {
        native.setFrame_display(screen_frame(target.frame), true);
    }
    cover.target = *target;
    if target.fullscreen && target.focused && frontmost_pid == Some(target.pid) {
        // Full-screen Spaces can keep ordinary-level windows below the full-screen owner.
        // Keep the cover below the menu bar and use this level only in the active browser.
        let level = CGWindowLevelForKey(CGWindowLevelKey::MainMenuWindowLevelKey) - 1;
        let level = level.max(target.level.saturating_add(1)) as isize;
        if native.level() != level || !native.isVisible() || !native.isOnActiveSpace() {
            native.setLevel(level);
            native.orderFrontRegardless();
        }
        return;
    }
    // Ordering at the browser's own level lets other windows cover it normally.
    if native.level() != target.level as isize {
        native.setLevel(target.level as isize);
    }
    native.orderWindow_relativeTo(NSWindowOrderingMode::Above, target.id as isize);
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2_core_foundation::CGSize;

    fn policy() -> Policy {
        Policy::new(
            vec!["example.com".into()],
            None,
            true,
            BTreeMap::new(),
            0,
            0,
            false,
        )
    }

    fn window(host: Option<&str>, address: Option<&str>) -> BrowserWindow {
        let frame = CGRect::new(CGPoint::new(0.0, 100.0), CGSize::new(800.0, 500.0));
        BrowserWindow {
            id: 1,
            pid: 10,
            level: 0,
            frame: Some(frame),
            window_frame: CGRect::new(CGPoint::ZERO, CGSize::new(800.0, 600.0)),
            host: host.map(str::to_owned),
            address_host: address.map(str::to_owned),
            location_known: host.is_some() || address.is_some(),
            focused: true,
            address_focused: false,
            fullscreen: false,
        }
    }

    #[test]
    fn routes_aliases_and_subdomains_to_the_matching_unlock_target() {
        let policy = Policy::new(
            vec![
                "reddit.com".into(),
                "example.com".into(),
                "m.example.com".into(),
            ],
            Some(100),
            false,
            BTreeMap::new(),
            0,
            0,
            false,
        );
        assert_eq!(policy.site("old.reddit.com"), Some("reddit.com"));
        assert_eq!(policy.site("sub.redd.it"), Some("reddit.com"));
        assert_eq!(policy.site("a.m.example.com"), Some("m.example.com"));
        assert_eq!(policy.site("www.example.com"), Some("example.com"));
        assert_eq!(policy.site("notexample.com"), None);
        assert_eq!(policy.site("example.com.other.net"), None);
    }

    #[test]
    fn covers_a_blocked_link_before_its_document_commits() {
        let mut recent = HashMap::new();
        let pages = pages_to_cover(
            vec![window(Some("allowed.com"), Some("video.example.com"))],
            &policy(),
            &mut recent,
            Instant::now(),
        );
        assert_eq!(pages[0].1.host, "video.example.com");
    }

    #[test]
    fn follows_the_window_through_a_navigation_gap_until_an_allowed_page_is_known() {
        let mut recent = HashMap::new();
        let policy = policy();
        let now = Instant::now();
        let initial = window(Some("example.com"), None);
        assert_eq!(
            pages_to_cover(vec![initial], &policy, &mut recent, now).len(),
            1
        );
        let mut loading = window(None, None);
        loading.frame = None;
        loading.window_frame.origin.x = 40.0;
        loading.window_frame.size.width += 20.0;
        let pages = pages_to_cover(vec![loading], &policy, &mut recent, now + CHECK_INTERVAL);
        assert_eq!(pages[0].0.frame.origin.x, 40.0);
        assert_eq!(pages[0].0.frame.size.width, 820.0);
        let allowed = window(Some("allowed.com"), None);
        assert!(
            pages_to_cover(vec![allowed], &policy, &mut recent, now + CHECK_INTERVAL).is_empty()
        );
    }

    #[test]
    fn covers_a_fullscreen_document_without_content_bounds() {
        let mut fullscreen = window(Some("example.com"), None);
        fullscreen.frame = None;
        fullscreen.fullscreen = true;
        let bounds = fullscreen.window_frame;
        let pages = pages_to_cover(
            vec![fullscreen],
            &policy(),
            &mut HashMap::new(),
            Instant::now(),
        );
        assert_eq!(pages[0].0.frame, bounds);
        assert!(pages[0].0.fullscreen);
    }

    #[test]
    fn a_replaced_fullscreen_surface_takes_over_the_existing_cover() {
        let policy = policy();
        let now = Instant::now();
        let mut recent = HashMap::new();
        pages_to_cover(
            vec![window(Some("example.com"), None)],
            &policy,
            &mut recent,
            now,
        );
        let mut old_surface = window(None, None);
        old_surface.focused = false;
        let mut fullscreen = window(Some("example.com"), None);
        fullscreen.id = 2;
        fullscreen.fullscreen = true;
        let pages = pages_to_cover(
            vec![old_surface, fullscreen],
            &policy,
            &mut recent,
            now + CHECK_INTERVAL,
        );
        assert_eq!(pages.len(), 1);
        assert_eq!(pages[0].0.id, 2);
    }

    #[test]
    fn expires_an_unknown_page_and_releases_a_site_when_its_rule_ends() {
        let mut recent = HashMap::new();
        let policy = policy();
        let now = Instant::now();
        pages_to_cover(
            vec![window(Some("example.com"), None)],
            &policy,
            &mut recent,
            now,
        );
        assert!(pages_to_cover(
            vec![window(None, None)],
            &policy,
            &mut recent,
            now + NAVIGATION_GRACE,
        )
        .is_empty());

        pages_to_cover(
            vec![window(Some("example.com"), None)],
            &policy,
            &mut recent,
            now,
        );
        let end = Policy::new(vec![], None, true, BTreeMap::new(), 0, 0, false);
        assert!(pages_to_cover(vec![window(None, None)], &end, &mut recent, now).is_empty());
    }
}
