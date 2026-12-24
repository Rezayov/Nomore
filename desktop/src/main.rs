mod browser;
mod browser_input;
mod foreground;
mod identity_icons;
mod logger;
mod mac_apps;
mod menubar;
mod power;
mod puzzles;
mod recovery;
mod website_overlay;
use fokus::*;
use serde_json::{json, Value};
use std::{
    fs,
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        atomic::{AtomicI64, Ordering},
        Mutex,
    },
    time::Duration,
};
use tauri::{Manager, WebviewWindow};

struct Store(Mutex<()>);
#[derive(Default)]
struct StrictSession {
    until: AtomicI64,
    continuous: std::sync::atomic::AtomicBool,
}

fn record_strict(app: &tauri::AppHandle, state: &Value) {
    let strict = app.state::<StrictSession>();
    strict.until.store(
        state["strictUntil"].as_i64().unwrap_or(0),
        Ordering::Relaxed,
    );
    strict.continuous.store(
        state["strictContinuous"].as_bool().unwrap_or(false),
        Ordering::Relaxed,
    );
}

fn strict_active(app: &tauri::AppHandle) -> bool {
    let strict = app.state::<StrictSession>();
    strict.continuous.load(Ordering::Relaxed)
        || strict.until.load(Ordering::Relaxed) > chrono::Local::now().timestamp()
}

fn desktop_status(mut state: Value, installed: bool) -> Value {
    state["installed"] = json!(installed);
    state["strictRecovery"] = json!(recovery::status());
    state["browserAccess"] = json!(browser::authorized());
    state
}
fn sandbox() -> Option<PathBuf> {
    std::env::var_os("NOMORE_TEST_DIRECTORY").map(PathBuf::from)
}
fn socket_path() -> PathBuf {
    sandbox()
        .map(|p| p.join("control.sock"))
        .unwrap_or_else(|| PathBuf::from(SOCKET))
}
fn data(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    let dir = sandbox()
        .map(Ok)
        .unwrap_or_else(|| app.path().app_data_dir().map_err(|e| e.to_string()))?;
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir)
}
fn pending(app: &tauri::AppHandle) -> Result<Rules, String> {
    let dir = data(app)?;
    let file = dir.join("pending.json");
    let is_fresh = !file.exists()
        && sandbox().is_none()
        && !Path::new(SERVICE).join("rules.json").exists();
    let mut rules = if file.exists() {
        load_rules(&file)?
    } else if is_fresh {
        Rules::new_install()
    } else {
        Rules::default()
    };
    let marker = dir.join("pending-presets-v1-applied");
    if is_fresh {
        // Fresh installs block only the sites explicitly chosen during onboarding.
        // Mark preset migrations applied so picking the default 3 sites never expands to 25.
        write_atomic(
            &file,
            &serde_json::to_vec(&rules).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
        write_atomic(&marker, b"1").map_err(|e| e.to_string())?;
        write_atomic(&dir.join("presets-v1-applied"), b"1").map_err(|e| e.to_string())?;
    } else if !marker.exists() {
        let changes = rules.preset_additions();
        if !changes.is_empty() {
            for (id, sites) in changes {
                rules.edit_group(GroupEdit::AddSites { id, sites }, chrono::Local::now())?;
            }
            write_atomic(
                &file,
                &serde_json::to_vec(&rules).map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
        }
        write_atomic(&marker, b"1").map_err(|e| e.to_string())?;
    }
    Ok(rules)
}
fn cache_rules(app: &tauri::AppHandle, rules: &Value) -> Result<(), String> {
    let file = data(app)?.join("pending.json");
    let bytes = serde_json::to_vec(rules).map_err(|e| e.to_string())?;
    if fs::read(&file).ok().as_deref() != Some(bytes.as_slice()) {
        write_atomic(&file, &bytes).map_err(|e| e.to_string())?;
    }
    Ok(())
}

// Helpers shipped before the catalogue already support ordinary group edits. Use
// their socket so installing new site data does not require macOS authorization.
fn upgrade_installed_presets(app: &tauri::AppHandle, state: &mut Value) -> Result<(), String> {
    let marker = data(app)?.join("presets-v1-applied");
    if !marker.exists() {
        let rules: Rules =
            serde_json::from_value(state["rules"].clone()).map_err(|e| e.to_string())?;
        for (id, sites) in rules.preset_additions() {
            let stream = UnixStream::connect(socket_path()).map_err(|e| e.to_string())?;
            *state = query(
                stream,
                &json!({"type":"group","change": {"op":"addSites", "id":id, "sites":sites}}),
            )?;
        }
        write_atomic(&marker, b"1").map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[tauri::command]
async fn focus_request(app: tauri::AppHandle, action: Value) -> Result<Value, String> {
    let action_type = action["type"].as_str().unwrap_or("unknown").to_owned();
    let is_poll = matches!(
        action_type.as_str(),
        "status" | "foreground" | "challengeStatus" | "dailyUsageSample" | "appUsageSummary"
    );
    let started = std::time::Instant::now();
    let res = tauri::async_runtime::spawn_blocking(move || {
        let store = app.state::<Store>();
        let _guard = store.0.lock().map_err(|_| "Storage is busy.")?;
        let enable_strict = action == json!({"type":"strict", "enabled":true});
        let needs_current_helper = matches!(
            action["type"].as_str(),
            Some(
                "previewLock"
                    | "lock"
                    | "previewProfile"
                    | "profileSave"
                    | "profileDelete"
                    | "profileArchive"
                    | "profileDuplicate"
                    | "focusTimeSave"
                    | "focusTimeDelete"
                    | "focusTimePause"
                    | "dailyLimitSave"
                    | "dailyLimitDelete"
                    | "startManualSession"
                    | "pendingEdits"
                    | "editChoice"
                    | "confirmPendingEdit"
                    | "cancelPendingEdit"
                    | "dailyUsageSample"
            )
        ) || enable_strict;
        if let Ok(mut stream) = UnixStream::connect(socket_path()) {
            if needs_current_helper {
                let status = query(stream, &json!({"type":"status"}))?;
                let helper_version = status["version"].as_u64().unwrap_or(0);
                if helper_version < MIN_CONTROL_VERSION {
                    logger::log(
                        "WARN",
                        "ipc",
                        &format!(
                            "outdated helper (version={helper_version}, expected>={MIN_CONTROL_VERSION}) blocked action={}",
                            action["type"].as_str().unwrap_or("unknown")
                        ),
                    );
                    return Err("Update the blocker before using these controls.".into());
                }
                if enable_strict && sandbox().is_none() {
                    recovery::enable()?;
                }
                stream = UnixStream::connect(socket_path()).map_err(|e| e.to_string())?;
            }
            let mut state = match query(stream, &action) {
                Ok(state) => state,
                Err(error) if action["type"] == "status" => {
                    let result = snapshot(
                        &pending(&app)?,
                        false,
                        Some(format!("The blocker stopped responding. {error}")),
                    );
                    return Ok(desktop_status(result, true));
                }
                Err(error) => return Err(error),
            };
            if state.get("rules").is_none() {
                if let Some(monitor) = app.try_state::<foreground::ForegroundMonitor>() {
                    if let Some(challenge) = state.get("challenge") {
                        if let Some(req_id) = challenge["requestId"]
                            .as_str()
                            .or_else(|| challenge["id"].as_str())
                        {
                            let float_window = matches!(
                                challenge["phase"].as_str(),
                                Some("wait" | "confirm")
                            );
                            monitor.set_challenge(Some(req_id.to_owned()), float_window);
                        } else {
                            monitor.set_challenge(None, false);
                        }
                    } else if action["type"] == "cancelChallenge" {
                        monitor.set_challenge(None, false);
                    }
                }
                return Ok(state);
            }
            if let Some(monitor) = app.try_state::<foreground::ForegroundMonitor>() {
                if action["type"] != "status" {
                    monitor.set_challenge(None, false);
                }
            }
            record_strict(&app, &state);
            if action == json!({"type":"strict", "enabled":false}) {
                recovery::disable();
            }
            if state["version"].as_u64().unwrap_or(0) >= 3 && action["type"] == "status" {
                if let Err(error) = upgrade_installed_presets(&app, &mut state) {
                    eprintln!("Could not finish updating the site presets: {error}");
                    logger::log("ERROR", "presets", &format!("Could not finish updating site presets: {error}"));
                }
            }
            cache_rules(&app, &state["rules"])?;
            let version = state["version"].as_u64().unwrap_or(1);
            if version < 4 {
                // Older helpers only understand math. Offer an in-place upgrade.
                let rules: Rules =
                    serde_json::from_value(state["rules"].clone()).map_err(|e| e.to_string())?;
                let mut compatible = snapshot(
                    &rules,
                    state["ready"] == true,
                    state["problem"].as_str().map(String::from),
                );
                compatible["blocked"] = state["blocked"].clone();
                state = compatible;
            }
            if version < MIN_CONTROL_VERSION {
                state["needsUpdate"] = json!(true);
            } else if version < PROTOCOL_VERSION {
                state["helperUpdateAvailable"] = json!(true);
            }
            if action["type"] != "status" {
                menubar::refresh(&app);
            }
            return Ok(desktop_status(state, true));
        }
        if enable_strict && sandbox().is_none() {
            return Err("Connect the blocker before enabling strict mode.".into());
        }
        // A partial removal can leave active hosts entries and the original
        // rules behind. Offer reconnection instead of starting onboarding or
        // editing a local draft that the restored helper would discard.
        let service = Path::new(SERVICE);
        let installed = sandbox().is_none()
            && (service.join("fokus-helper").exists() || service.join("rules.json").exists());
        let mut rules = pending(&app)?;
        if action["type"] == "previewProfile" {
            let profile: policy::BlockerProfile = serde_json::from_value(action["profile"].clone())
                .map_err(|e| format!("Invalid blocker profile: {e}"))?;
            let preview = policy::preview_profile(&profile)?;
            return Ok(json!({"preview": preview}));
        }
        if action["type"] == "previewLock" {
            let sequence: Vec<Step> = serde_json::from_value(action["sequence"].clone())
                .map_err(|_| "Choose a valid unlock sequence.".to_string())?;
            let difficulty = action["difficulty"]
                .as_u64()
                .and_then(|v| u8::try_from(v).ok())
                .ok_or("Choose a math starting level between 1 and 10.")?;
            let blanks = action["blanks"]
                .as_u64()
                .and_then(|v| u8::try_from(v).ok())
                .ok_or("Choose a valid Sudoku difficulty tier.")?;
            let preview = policy::preview_sequence(&sequence, difficulty, blanks)?;
            return Ok(json!({"preview": preview}));
        }
        if action != json!({"type":"status"}) {
            if !installed && action["type"] == "statsPrefs" {
                let patch: stats::StatsPreferencesPatch = serde_json::from_value(action)
                    .map_err(|_| "Invalid statistics preference payload.".to_string())?;
                let stats_file = data(&app)?.join("pending-stats.json");
                let mut pending_stats = stats::StatsStore::load(&stats_file);
                pending_stats.apply_preferences_patch(&patch);
                pending_stats
                    .save(&stats_file)
                    .map_err(|err| format!("Could not save statistics preferences: {err}"))?;
                let now = chrono::Local::now();
                let view = pending_stats.view(rules.active_session_id(now).as_deref(), &now);
                let result = snapshot_with_stats(&rules, false, None, Some(&view));
                return Ok(desktop_status(result, installed));
            }
            if matches!(
                action["type"].as_str(),
                Some("break" | "answer" | "confirmBreak" | "cancelChallenge" | "challengeStatus" | "strict" | "editChoice" | "confirmPendingEdit" | "cancelPendingEdit" | "pendingEdits" | "statsPrefs" | "deleteStats" | "deleteSelectedStats" | "previewExport" | "exportStats" | "submitFeedback")
            ) {
                return Err("Connect the blocker first.".into());
            }
            if installed {
                return Err("Reconnect the blocker before editing your rules.".into());
            }
            rules.apply(
                serde_json::from_value(action).map_err(|e| e.to_string())?,
                chrono::Local::now().timestamp(),
            )?;
            write_atomic(
                &data(&app)?.join("pending.json"),
                &serde_json::to_vec(&rules).unwrap(),
            )
            .map_err(|e| e.to_string())?;
        }
        let pending_stats = (!installed)
            .then(|| data(&app).ok().map(|d| stats::StatsStore::load(&d.join("pending-stats.json"))))
            .flatten();
        let now = chrono::Local::now();
        let pending_view = pending_stats
            .as_ref()
            .map(|s| s.view(rules.active_session_id(now).as_deref(), &now));
        let result = snapshot_with_stats(
            &rules,
            false,
            installed.then(|| {
                "The blocker is offline. Website blocks may still be in place. Reconnect to apply your saved rules."
                    .into()
            }),
            pending_view.as_ref(),
        );
        Ok(desktop_status(result, installed))
    })
    .await
    .map_err(|e| e.to_string())?;
    let elapsed_ms = started.elapsed().as_millis();
    match &res {
        Ok(value) if !is_poll => {
            if let Some(problem) = value["problem"].as_str() {
                logger::log(
                    "WARN",
                    "ipc",
                    &format!("focus_request action={action_type} problem ({elapsed_ms}ms): {problem}"),
                );
            } else {
                logger::log(
                    "INFO",
                    "ipc",
                    &format!("focus_request action={action_type} ok ({elapsed_ms}ms)"),
                );
            }
        }
        Err(error) => {
            logger::log(
                "ERROR",
                "ipc",
                &format!("focus_request action={action_type} failed ({elapsed_ms}ms): {error}"),
            );
        }
        Ok(_) => {}
    }
    res
}
fn authorized(script: &Path, args: &[&Path]) -> Result<(), String> {
    let source="on run argv\nset cmd to \"/bin/bash\"\nrepeat with a in argv\nset cmd to cmd & \" \" & quoted form of (contents of a)\nend repeat\ndo shell script cmd with administrator privileges with prompt \"Nomore needs administrator approval to install or remove its blocking service.\"\nend run";
    let result = Command::new("/usr/bin/osascript")
        .args(["-e", source, "--"])
        .arg(script)
        .args(args)
        .output()
        .map_err(|e| e.to_string())?;
    if result.status.success() {
        Ok(())
    } else {
        let msg = String::from_utf8_lossy(&result.stderr);
        Err(if msg.contains("-128") {
            "Setup was cancelled.".into()
        } else {
            format!("macOS could not update the blocker. {msg}")
        })
    }
}
#[tauri::command]
async fn configure_helper(app: tauri::AppHandle, install: bool) -> Result<(), String> {
    logger::log(
        "INFO",
        "helper",
        &format!("configure_helper requested (install={install})"),
    );
    let res = tauri::async_runtime::spawn_blocking(move || {
        if sandbox().is_some() {
            return Err("Helper setup is disabled in a test workspace.".into());
        }
        let current = UnixStream::connect(socket_path())
            .ok()
            .and_then(|stream| query(stream, &json!({"type":"status"})).ok());
        if let Some(state) = &current {
            record_strict(&app, state);
        }
        if strict_active(&app) {
            return Err("The blocker can be changed after the strict session ends.".into());
        }
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let bin = exe.parent().ok_or("Missing app bundle")?;
        let resources = bin.join("../Resources");
        let file = data(&app)?.join("pending.json");
        if install {
            let existing_rules = Path::new(SERVICE).join("rules.json").exists();
            let existing_stats = existing_rules && Path::new(SERVICE).join("stats.json").exists();
            let mut rules = pending(&app)?;
            if !existing_rules {
                rules.strict_mode = false;
            }
            write_atomic(&file, &serde_json::to_vec(&rules).unwrap()).map_err(|e| e.to_string())?;
            authorized(
                &resources.join("install-helper.sh"),
                &[
                    &bin.join("fokus-helper"),
                    &file,
                    Path::new(&unsafe { libc::getuid() }.to_string()),
                ],
            )?;
            for _ in 0..40 {
                if let Ok(s) = UnixStream::connect(socket_path()) {
                    if query(s, &json!({"type":"status"}))
                        .is_ok_and(|v| v["version"].as_u64().unwrap_or(0) >= PROTOCOL_VERSION)
                    {
                        let pending_stats_path = data(&app)?.join("pending-stats.json");
                        if !existing_stats && pending_stats_path.exists() {
                            let pending_stats = stats::StatsStore::load(&pending_stats_path);
                            if let Ok(sync_stream) = UnixStream::connect(socket_path()) {
                                if query(
                                    sync_stream,
                                    &json!({
                                        "type": "statsPrefs",
                                        "collectionMode": pending_stats.collection_mode,
                                        "paused": pending_stats.paused,
                                        "confirmChoice": true,
                                        "metrics": pending_stats.metrics,
                                        "showAttemptWarnings": pending_stats.show_attempt_warnings,
                                    }),
                                )
                                .is_ok()
                                {
                                    let _ = fs::remove_file(&pending_stats_path);
                                }
                            }
                        }
                        menubar::refresh(&app);
                        return Ok(());
                    }
                }
                std::thread::sleep(Duration::from_millis(120));
            }
            Err("The helper was installed but has not started. Try reconnecting.".into())
        } else {
            if let Some(state) = current {
                cache_rules(&app, &state["rules"])?;
            }
            authorized(&Path::new(SERVICE).join("uninstall-helper.sh"), &[])?;
            recovery::disable();
            menubar::refresh(&app);
            Ok(())
        }
    })
    .await
    .map_err(|e| e.to_string())?;
    match &res {
        Ok(()) => logger::log("INFO", "helper", &format!("configure_helper ok (install={install})")),
        Err(err) => logger::log("ERROR", "helper", &format!("configure_helper failed (install={install}): {err}")),
    }
    res
}
#[tauri::command]
fn preview_schedule(mut rules: Rules, schedule: Schedule) -> Result<Value, String> {
    rules.apply(
        Action::Schedule { schedule },
        chrono::Local::now().timestamp(),
    )?;
    Ok(snapshot(&rules, true, None))
}

#[tauri::command]
async fn save_statistics_export(
    format: Option<String>,
    time_zone: Option<String>,
    snapshot_id: Option<String>,
) -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let stream = UnixStream::connect(socket_path())
            .map_err(|_| "Connect the blocker before exporting statistics.")?;
        let mut req = json!({ "type": "exportStats" });
        if let Some(sid) = snapshot_id {
            req["snapshotId"] = json!(sid);
        } else {
            let ext = match format.as_deref() {
                Some("csv") => "csv",
                Some("json") => "json",
                _ => return Err("Choose CSV or JSON export format.".into()),
            };
            req["format"] = json!(ext);
            req["timeZone"] = json!(time_zone.unwrap_or_else(|| "Local".into()));
        }
        let data = query(stream, &req)?;
        let ext = match data["format"].as_str() {
            Some("csv") => "csv",
            Some("json") => "json",
            _ => return Err("Could not read export format from helper.".into()),
        };
        let content = data["content"]
            .as_str()
            .ok_or("Could not read statistics export from helper.")?;
        let default_name = data["defaultFilename"]
            .as_str()
            .filter(|name| {
                !name.is_empty()
                    && !name.contains('/')
                    && !name.contains('\\')
                    && !name.contains('"')
            })
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| format!("nomore-statistics.{ext}"));

        let dest = if let Ok(test_path) = std::env::var("NOMORE_EXPORT_PATH") {
            PathBuf::from(test_path)
        } else {
            let script = format!(
                "POSIX path of (choose file name with prompt \"Save Nomore file ({})\" default name \"{}\")",
                ext.to_uppercase(),
                default_name
            );
            let output = Command::new("/usr/bin/osascript")
                .args(["-e", &script])
                .output()
                .map_err(|e| format!("Could not open save dialog: {e}"))?;
            if !output.status.success() {
                let stderr = String::from_utf8_lossy(&output.stderr);
                if stderr.contains("-128") {
                    return Ok(json!({"saved": false, "cancelled": true}));
                }
                return Err(format!("Could not choose export destination: {stderr}"));
            }
            let chosen = String::from_utf8_lossy(&output.stdout).trim().to_owned();
            if chosen.is_empty() {
                return Ok(json!({"saved": false, "cancelled": true}));
            }
            PathBuf::from(chosen)
        };

        write_atomic(&dest, content.as_bytes())
            .map_err(|e| format!("Could not write export file: {e}"))?;
        Ok(json!({
            "saved": true,
            "cancelled": false,
            "format": ext,
            "path": dest.display().to_string(),
        }))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn open_website(site: String) -> Result<(), String> {
    let host = domain(&site)?;
    Command::new("/usr/bin/open")
        .arg(format!("https://{host}/"))
        .spawn()
        .map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
async fn check_website(site: String) -> Result<Value, String> {
    use std::net::ToSocketAddrs;
    let host = domain(&site)?;
    tauri::async_runtime::spawn_blocking(move || {
        let addresses = (host.as_str(), 443).to_socket_addrs().map_err(|_| {
            "The Mac could not resolve this site. Check your connection or VPN and try again."
        })?;
        let mut sink = false;
        let mut other = false;
        for address in addresses {
            let ip = address.ip();
            if ip.is_unspecified() || ip.is_loopback() {
                sink = true;
            } else {
                other = true;
            }
        }
        Ok(json!({"host":host,"resolution": match (sink,other) {
            (true,false)=>"blocked", (false,true)=>"routable", (true,true)=>"mixed", _=>"unknown"
        }}))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn site_scope(site: String) -> Result<Value, String> {
    let site = domain(&site)?;
    Ok(json!({"site":site,"hosts":hostnames(std::slice::from_ref(&site))}))
}

#[tauri::command]
fn appearance(window: WebviewWindow, icon: String, mode: String, blur: bool) -> Result<(), String> {
    use objc2::{AnyThread, MainThreadMarker};
    use objc2_app_kit::{NSApplication, NSImage, NSWindow};
    use objc2_foundation::NSData;
    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGSMainConnectionID() -> u32;
        fn CGSSetWindowBackgroundBlurRadius(c: u32, w: u32, r: i32) -> i32;
    }
    let theme = match mode.as_str() {
        "dark" => Some(tauri::Theme::Dark),
        "light" => Some(tauri::Theme::Light),
        _ => None,
    };
    window.set_theme(theme).map_err(|e| e.to_string())?;
    if !icon.bytes().all(|c| c.is_ascii_lowercase()) {
        return Err("Unknown finish".into());
    }
    let path = std::env::current_exe()
        .map_err(|e| e.to_string())?
        .with_file_name("../Resources/icons")
        .join(format!("{icon}.png"));
    let bytes = fs::read(path).map_err(|e| e.to_string())?;
    let target = window.clone();
    window
        .run_on_main_thread(move || {
            if let Some(m) = MainThreadMarker::new() {
                if let Some(img) =
                    NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(&bytes))
                {
                    unsafe {
                        NSApplication::sharedApplication(m).setApplicationIconImage(Some(&img));
                    }
                }
            }
            if let Ok(ptr) = target.ns_window() {
                unsafe {
                    let n = (&*ptr.cast::<NSWindow>()).windowNumber();
                    CGSSetWindowBackgroundBlurRadius(
                        CGSMainConnectionID(),
                        n as u32,
                        if blur { 30 } else { 0 },
                    );
                }
            }
        })
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn theme_files(
    app: tauri::AppHandle,
    open: bool,
) -> Result<std::collections::BTreeMap<String, String>, String> {
    let dir = data(&app)?.join("Themes");
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let seeded = dir.join(".bundled-v1");
    if !seeded.exists() {
        let bundled = std::env::current_exe()
            .map_err(|e| e.to_string())?
            .with_file_name("../Resources/themes");
        for item in fs::read_dir(bundled).map_err(|e| e.to_string())? {
            let item = item.map_err(|e| e.to_string())?;
            let target = dir.join(item.file_name());
            if !target.exists() && item.path().extension().and_then(|s| s.to_str()) == Some("css") {
                fs::copy(item.path(), target).map_err(|e| e.to_string())?;
            }
        }
        fs::write(seeded, b"").map_err(|e| e.to_string())?;
    }
    if open {
        Command::new("/usr/bin/open")
            .arg(&dir)
            .spawn()
            .map_err(|e| e.to_string())?;
    }
    let mut files = std::collections::BTreeMap::new();
    for entry in fs::read_dir(dir).map_err(|e| e.to_string())?.flatten() {
        let p = entry.path();
        if p.extension().and_then(|s| s.to_str()) != Some("css")
            || !entry.file_type().is_ok_and(|t| t.is_file())
            || !entry.metadata().is_ok_and(|m| m.len() < 65536)
        {
            continue;
        }
        if let (Some(n), Ok(css)) = (
            p.file_stem().and_then(|s| s.to_str()),
            fs::read_to_string(&p),
        ) {
            files.insert(n.into(), css);
        }
    }
    Ok(files)
}
fn main() {
    use tauri::menu::{Menu, MenuItem, MenuItemKind};
    tauri::Builder::default()
        .manage(Store(Mutex::new(())))
        .manage(StrictSession::default())
        .manage(mac_apps::BlockedApp::default())
        .manage(menubar::PomodoroAlarm::default())
        .setup(|app| {
            if let Ok(dir) = data(app.handle()) {
                logger::init(dir);
            }
            foreground::install(app.handle());
            website_overlay::install(app.handle());
            menubar::install(app)?;
            if std::env::args_os().any(|arg| arg == "--recovered") {
                app.set_activation_policy(tauri::ActivationPolicy::Accessory);
            } else if let Some(window) = app.get_webview_window("main") {
                window.show()?;
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            if window.label() != "main" {
                return;
            }
            match event {
                tauri::WindowEvent::Focused(false) => {
                    if let Some(monitor) = window.app_handle().try_state::<foreground::ForegroundMonitor>() {
                        monitor.notify_window_event(Some(fokus::liveness::IneligibilityReason::WindowNotKey));
                    }
                }
                tauri::WindowEvent::Focused(true) => {
                    if let Some(monitor) = window.app_handle().try_state::<foreground::ForegroundMonitor>() {
                        monitor.notify_window_event(None);
                    }
                }
                tauri::WindowEvent::CloseRequested { api, .. } => {
                    use tauri::Emitter;
                    if let Some(monitor) = window.app_handle().try_state::<foreground::ForegroundMonitor>() {
                        let req_id = monitor.take_active_challenge_id();
                        monitor.notify_window_event(Some(fokus::liveness::IneligibilityReason::WindowHiddenOrMinimized));
                        monitor.set_challenge(None, false);
                        monitor.restore_now();
                        if let Some(rid) = req_id {
                            let app_handle = window.app_handle().clone();
                            std::thread::spawn(move || {
                                if let Ok(stream) = UnixStream::connect(socket_path()) {
                                    let payload = json!({
                                        "type": "cancelChallenge",
                                        "requestId": rid,
                                    });
                                    match query(stream, &payload) {
                                        Ok(response) => {
                                            let _ = app_handle.emit("nomore-foreground", &response);
                                        }
                                        Err(err) => {
                                            eprintln!("Could not cancel active challenge on window close: {err}");
                                            logger::log("ERROR", "challenge", &format!("Could not cancel active challenge on window close: {err}"));
                                            let _ = app_handle.emit(
                                                "nomore-foreground",
                                                json!({"challenge": null, "cancelled": true}),
                                            );
                                        }
                                    }
                                }
                            });
                        }
                    }
                    api.prevent_close();
                    if window.hide().is_ok() {
                        let _ = window
                            .app_handle()
                            .set_activation_policy(tauri::ActivationPolicy::Accessory);
                    }
                }
                _ => {}
            }
        })
        .menu(|app| {
            let menu = Menu::default(app)?;
            if let Some(MenuItemKind::Submenu(sub)) = menu.items()?.first() {
                sub.remove_at(sub.items()?.len() - 1)?;
                sub.append(&MenuItem::with_id(
                    app,
                    "app-quit",
                    "Quit Nomore",
                    true,
                    Some("Cmd+Q"),
                )?)?;
                sub.insert(
                    &MenuItem::with_id(app, "settings", "Settings…", true, Some("Cmd+,"))?,
                    3,
                )?;
            }
            Ok(menu)
        })
        .on_menu_event(|app, e| match e.id().as_ref() {
            "menu-quit" | "app-quit" => app.exit(0),
            "menu-block-now" => menubar::block_now(app),
            "menu-open" => menubar::show(app, "open"),
            "menu-quick" => menubar::show(app, "quick"),
            "menu-add" => menubar::show(app, "add"),
            "settings" => menubar::show(app, "settings"),
            _ => {}
        })
        .invoke_handler(tauri::generate_handler![
            power::performance_sample,
            mac_apps::installed_apps,
            mac_apps::take_blocked_app,
            mac_apps::quit_blocked_app,
            menubar::set_pomodoro_alarm,
            menubar::play_pomodoro_alarm,
            browser::open_browser_access_settings,
            browser::reset_browser_access,
            foreground::stop_challenge_monitor,
            website_overlay::check_website_overlays,
            website_overlay::request_website_break,
            website_overlay::close_blocked_tab,
            website_overlay::take_website_request,
            recovery::open_login_items,
            identity_icons::app_icon,
            identity_icons::site_icon,
            mac_apps::open_game,
            puzzles::new_board,
            focus_request,
            configure_helper,
            appearance,
            theme_files,
            check_website,
            site_scope,
            preview_schedule,
            save_statistics_export,
            open_website,
            logger::debug_log_status,
            logger::set_debug_mode,
            logger::write_debug_log,
            logger::clear_debug_log,
            logger::reveal_debug_log
        ])
        .build(tauri::generate_context!())
        .expect("Could not open Nomore")
        .run(|app, event| match event {
            tauri::RunEvent::ExitRequested { api, .. } if strict_active(app) => {
                api.prevent_exit();
                menubar::show(app, "strict-quit");
            }
            tauri::RunEvent::Reopen {
                has_visible_windows: false,
                ..
            } => menubar::show(app, "reopen"),
            tauri::RunEvent::Exit => {
                if let Some(monitor) = app.try_state::<foreground::ForegroundMonitor>() {
                    monitor.restore_now();
                }
            }
            _ => {}
        });
}
