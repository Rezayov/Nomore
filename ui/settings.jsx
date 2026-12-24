import { rates } from "./performance.mjs";
import { StatisticsView } from "./statistics";
import React, { useEffect, useState } from "react";
import { Check, FolderOpen, ArrowLeft } from "lucide-react";
import { Button, SegmentedControl, Switch, Select } from "@radix-ui/themes";

export const finishes =
  "nomore ceramic celadon midnight obsidian amber frost travertine copper ink bloom graphite safelight".split(
    " ",
  );
const initial = {
  icon: "nomore",
  mode: "dark",
  darkTheme: "Studio",
  lightTheme: "Studio",
  transparency: 0,
  blur: true,
  outlines: true,
  fades: false,
  adaptive: true,
};
const palettes = {
  dark: {
    Studio: [
      "#1a1a20",
      "#eeeeef",
      "#c2b1e5",
      "#121216",
      "#232329",
      "#34343c",
      "#a8a6b0",
    ],
    Dune: [
      "#26221e",
      "#f2ede5",
      "#e2bd8a",
      "#191613",
      "#302b25",
      "#454039",
      "#b5aba0",
    ],
    Grove: [
      "#1c2420",
      "#e8eee9",
      "#a3c6a4",
      "#151b17",
      "#28302a",
      "#3b483e",
      "#a3afa6",
    ],
  },
  light: {
    Studio: [
      "#faf9f7",
      "#29272b",
      "#655382",
      "#eeedeb",
      "#ffffff",
      "#dedce1",
      "#68646e",
    ],
    Dune: [
      "#faf6eb",
      "#352c23",
      "#8c6238",
      "#f1eadb",
      "#fffaf1",
      "#ded5c6",
      "#736959",
    ],
    Grove: [
      "#f2f7f2",
      "#28362c",
      "#476b4f",
      "#e9efe8",
      "#fafcf9",
      "#d1dcd2",
      "#5d705f",
    ],
  },
};
const cssKeys = [
  "base",
  "text",
  "accent",
  "gutter",
  "surface",
  "outline",
  "subtext",
];
function colours(css) {
  const result = {};
  for (const [, key, value] of css
    .replace(/\/\*[\s\S]*?\*\//g, "")
    .matchAll(/--([\w-]+)\s*:\s*(#[\da-f]{3,6})\s*[;}]/gi))
    if (cssKeys.includes(key)) result[key] = value;
  if (!result.base || !result.text || !result.accent) return null;
  return {
    mode: /color-scheme:\s*light/i.test(css) ? "light" : "dark",
    result,
  };
}
export const invoke = (command, args) =>
  window.__TAURI__.core.invoke(command, args);
export function useAppearance(report) {
  const [prefs, set] = useState(() => {
    try {
      return {
        ...initial,
        ...JSON.parse(localStorage.getItem("fokus-appearance")),
      };
    } catch {
      return initial;
    }
  });
  const [system, setSystem] = useState(
    () => matchMedia("(prefers-color-scheme: dark)").matches,
  );
  const [extra, setExtra] = useState({});
  const mode =
    prefs.mode === "system" ? (system ? "dark" : "light") : prefs.mode;
  useEffect(() => {
    const q = matchMedia("(prefers-color-scheme: dark)"),
      cb = (e) => setSystem(e.matches);
    q.addEventListener("change", cb);
    return () => q.removeEventListener("change", cb);
  }, []);
  useEffect(() => {
    let alive = true;
    const refresh = () =>
      invoke("theme_files", { open: false })
        .then((files) => {
          if (alive)
            setExtra((old) =>
              JSON.stringify(old) === JSON.stringify(files) ? old : files,
            );
        })
        .catch(report);
    refresh();
    window.addEventListener("focus", refresh);
    return () => {
      alive = false;
      window.removeEventListener("focus", refresh);
    };
  }, []);
  const all = Object.fromEntries(
    Object.entries({ ...BUNDLED_THEMES, ...extra })
      .map(([name, css]) => [name, colours(css)])
      .filter(([, value]) => value),
  );
  const selected = prefs[mode + "Theme"];
  const base = palettes[mode][selected] || palettes[mode].Studio;
  const colors = {
    ...Object.fromEntries(cssKeys.map((k, i) => [k, base[i]])),
    ...all[selected]?.result,
  };
  useEffect(() => {
    const root = document.documentElement;
    for (const [k, v] of Object.entries(colors))
      root.style.setProperty("--" + k, v);
    root.style.setProperty("--opacity", 100 - 0.7 * prefs.transparency + "%");
    root.dataset.outlines = prefs.outlines;
    root.dataset.fades = prefs.fades;
    root.dataset.adaptive = prefs.adaptive;
    root.style.colorScheme = mode;
    document.querySelector('link[rel="icon"]').href =
      "icons/" + prefs.icon + ".png";
    localStorage.setItem("fokus-appearance", JSON.stringify(prefs));
  }, [prefs, mode, JSON.stringify(colors)]);
  useEffect(() => {
    invoke("appearance", {
      icon: prefs.icon,
      mode: prefs.mode,
      blur: prefs.transparency > 0 && prefs.blur,
    }).catch(report);
  }, [prefs.icon, prefs.mode, prefs.blur, prefs.transparency > 0]);
  return {
    prefs,
    mode,
    colors,
    choices: [
      ...Object.keys(palettes[mode]),
      ...Object.keys(all)
        .filter((n) => all[n].mode === mode)
        .sort(),
    ],
    save: (patch) => set((p) => ({ ...p, ...patch })),
  };
}
const cap = (s) => s[0].toUpperCase() + s.slice(1);
export function Settings({
  rules, act,
  appearance: a,
  policy,
  profilePreviews,
  pendingEdits,
  stats,
  initialTab,

  back,
  ready,
  installed,
  needsUpdate,
  helperUpdateAvailable,
  strict,
  strictRecovery,
  browserAccess,
  onRefresh,
  onOpenBlockers,
  onOpenStatistics,
  blockingSites,
  configure,
  busy,
  reopenOnboarding,
  report,
}) {
  const [tab, setTab] = useState(initialTab || "App icon");
  useEffect(() => {
    if (initialTab) setTab(initialTab);
  }, [initialTab]);
  const { prefs: p, save } = a;
  return (
    <>
      <div className="page-head">
        <h1>Settings</h1>
        <Button variant="ghost" color="gray" onClick={back}>
          <ArrowLeft size={15} />
          Back
        </Button>
      </div>
      <div className="setting-tabs" aria-label="Settings sections">
        {["App icon", "Colours", "Window", "Blocker", "Privacy", "Performance", "About"].map((t) => (
          <button key={t} data-guide-target={t === "Privacy" ? "privacy" : undefined} aria-pressed={tab === t} onClick={() => setTab(t)}>
            {t}
          </button>
        ))}
      </div>
      {tab === "App icon" ? (
        <section>
          <h2>App icon</h2>
          <div className="finish-grid">
            {finishes.map((f) => (
              <button
                key={f}
                className="finish"
                aria-pressed={p.icon === f}
                onClick={() => save({ icon: f })}
              >
                <span>
                  <img src={"icons/" + f + ".png"} alt="" />
                  {p.icon === f && (
                    <i>
                      <Check size={12} />
                    </i>
                  )}
                </span>
                {cap(f)}
              </button>
            ))}
          </div>
        </section>
      ) : tab === "Colours" ? (
        <section>
          <h2>Colours</h2>
          <div className="panel">
            <Row label="Mode">
              <SegmentedControl.Root
                value={p.mode}
                onValueChange={(mode) => save({ mode })}
              >
                {["system", "dark", "light"].map((m) => (
                  <SegmentedControl.Item key={m} value={m}>
                    {cap(m)}
                  </SegmentedControl.Item>
                ))}
              </SegmentedControl.Root>
            </Row>
            <Row label={cap(a.mode) + " theme"}>
              <Select.Root
                value={p[a.mode + "Theme"]}
                onValueChange={(v) => save({ [a.mode + "Theme"]: v })}
              >
                <Select.Trigger aria-label="Colour theme" />
                <Select.Content position="popper">
                  {a.choices.map((c) => (
                    <Select.Item key={c} value={c}>
                      {c}
                    </Select.Item>
                  ))}
                </Select.Content>
              </Select.Root>
            </Row>
            <Row
              label="Custom themes"
              hint="Add a CSS colour scheme to your themes folder."
            >
              <Button
                variant="soft"
                color="gray"
                onClick={() =>
                  invoke("theme_files", { open: true }).catch(report)
                }
              >
                <FolderOpen size={15} />
                Open folder
              </Button>
            </Row>
          </div>
        </section>
      ) : tab === "Window" ? (
        <section>
          <h2>Window</h2>
          <div className="panel">
            <Row label="Transparency">
              <input
                aria-label="Window transparency"
                type="range"
                min="0"
                max="100"
                value={p.transparency}
                onChange={(e) => save({ transparency: Number(e.target.value) })}
              />
              <output>{p.transparency}%</output>
            </Row>
            {[
              [
                "blur",
                "Background blur",
                "Soften the desktop behind a transparent window.",
              ],
              [
                "outlines",
                "Card outlines",
                "Show a fine border around panels.",
              ],
              ["fades", "Scroll fades", "Fade the bottom edge of long pages."],
              [
                "adaptive",
                "Adaptive header colour",
                "Tint the landscape with your theme.",
              ],
            ].map(([k, l, h]) => (
              <Row key={k} label={l} hint={h}>
                <Switch
                  aria-label={l}
                  disabled={k === "blur" && !p.transparency}
                  checked={p[k]}
                  onCheckedChange={(v) => save({ [k]: v })}
                />
              </Row>
            ))}
          </div>
        </section>
      ) : tab === "Performance" ? (
        <PerformancePanel />
      ) : tab === "About" ? (
        <section>
          <h2>Nomore for Mac</h2>
          <div className="panel">
            <Row label="Independent GPL fork of Fokus" hint="Version 0.7.0 · Manual updates only" />
            {reopenOnboarding && (
              <Row label="Getting started guide" hint="Preview the timed unlock flow and review permissions without creating statistics.">
                <Button variant="soft" onClick={reopenOnboarding}>Open guide</Button>
              </Row>
            )}
          </div>
        </section>
      ) : tab === "Privacy" ? (
        <section>
          <h2>On this Mac</h2>
          <div className="panel">
            <Row
              label="Local rules and challenges"
              hint="No analytics, external uploads, or automatic update checks. Website checks and links you open can use the network. No gaze tracking, camera, screenshots, keystrokes, or browsing history are stored."
            />
          </div>
          <div className="section-head" style={{ margin: "22px 0 12px" }}>
            <h2 style={{ margin: 0 }}>Statistics</h2>
            <Button size="1" variant="soft" onClick={onOpenStatistics}>Open Statistics</Button>
          </div>
          <StatisticsView
            stats={stats}
            act={act}
            ready={ready}
            busy={busy}
            report={report}
          />
          <h2 style={{ marginTop: 22 }}>Debugging</h2>
          <DebugLogSettings report={report} />
        </section>
      ) : (
        <section>
          <h2>App and website blocker</h2>
          <div className="panel">
            {!needsUpdate && (
              <Row
                label="Blocker profiles"
                hint="Create and edit reusable Reducer and Complete ban profiles used by sessions and focus times."
              >
                <Button variant="soft" onClick={onOpenBlockers}>
                  Open Blockers
                </Button>
              </Row>
            )}
            {(needsUpdate || helperUpdateAvailable) && (
              <Row
                label="Blocker update available"
                hint={strict
                  ? "Update the helper after this Strict session ends. Your rules will stay in place."
                  : helperUpdateAvailable
                    ? "Update the helper to reduce background CPU use. Your rules will stay in place."
                    : "Update the helper to use the current blocker controls. Saved rules are retained."}
              >
                <Button
                  variant="soft"
                  disabled={busy || strict}
                  onClick={() => configure(true)}
                >
                  Update blocker
                </Button>
              </Row>
            )}
            {!needsUpdate && (
              <Row
                label="Strict mode"
                hint={strict
                  ? "Quitting and changes that weaken blocking are locked until this session ends."
                  : strictRecovery === "unavailable"
                    ? "Background recovery requires macOS 13 or later and the packaged Nomore app."
                    : "Keep Nomore running during focus sessions and reopen it if it is force-quit."}
              >
                <Switch
                  aria-label="Strict mode"
                  checked={Boolean(rules.strictMode)}
                  disabled={!ready || busy || strict || (!rules.strictMode && strictRecovery === "unavailable")}
                  onCheckedChange={(enabled) => act({ type: "strict", enabled }, enabled ? "Strict mode enabled." : "Strict mode disabled.")}
                />
              </Row>
            )}
            {strictRecovery === "requiresApproval" && (
              <Row label="Allow background recovery" hint="Allow Nomore in Login Items, then return to Strict mode.">
                <Button variant="soft" onClick={() => invoke("open_login_items").catch(report)}>Open Login Items</Button>
              </Row>
            )}
            {rules.strictMode && strictRecovery === "disabled" && (
              <Row label="Background recovery is off" hint="Restore automatic reopening after a force quit.">
                <Button variant="soft" disabled={busy || !ready} onClick={() => act({ type: "strict", enabled: true }, "Background recovery enabled.")}>Enable recovery</Button>
              </Row>
            )}
            <WebsiteOverlayCheck
              browserAccess={browserAccess}
              onRefresh={onRefresh}
              report={report}
            />
            <Row
              label="Mandatory foreground wait"
              hint={
                policy
                  ? `Every unlock completes your puzzle sequence (${policy.puzzleMinimumSecs}s minimum) followed by a ${policy.finalWaitSecs}-second uninterrupted foreground wait and a fresh confirmation within ${policy.confirmationWindowSecs} seconds.`
                  : "Every unlock completes your puzzle sequence followed by a 10–15 second uninterrupted foreground wait and a fresh confirmation."
              }
            >
              <span className="timing-readonly">
                {policy ? `${policy.finalWaitSecs}s wait` : "10–15s wait"}
              </span>
            </Row>
            <Row
              label={
                ready
                  ? "Blocker connected"
                  : installed
                    ? "Blocker needs attention"
                    : "Blocker setup"
              }
              hint={
                ready
                  ? "Close the window to keep blocking in the menu bar. Uninstall the blocker before moving Nomore to Trash."
                  : installed
                    ? "The blocker is offline. Reconnect to restore saved rules and refresh website blocks."
                    : "Allow the local helper to apply your block list on this Mac."
              }
            >
              <Button
                variant="soft"
                color="gray"
                disabled={busy || strict}
                onClick={() => configure(!ready)}
              >
                {ready ? "Uninstall blocker" : installed ? "Reconnect blocker" : "Enable blocking"}
              </Button>
            </Row>
          </div>
        </section>
      )}
    </>
  );
}

function PerformancePanel() {
  const [run, setRun] = useState(0);
  const [result, setResult] = useState(null);
  const [error, setError] = useState("");
  useEffect(() => {
    if (!run) return;
    let live = true;
    let timer;
    function cancel() {
      live = false;
      clearTimeout(timer);
    }
    function visibility() {
      if (document.hidden) {
        cancel();
        setRun(0);
        setError("Measurement stopped while the window was hidden.");
      }
    }
    async function measure() {
      try {
        const first = await invoke("performance_sample");
        if (!live) return;
        const start = performance.now();
        await new Promise(resolve => { timer = setTimeout(resolve, 5000); });
        if (!live) return;
        const last = await invoke("performance_sample");
        if (!live) return;
        const ms = performance.now() - start;
        if (ms > 8000 || !first?.app || !last?.app) throw Error();
        const app = rates(first.app, last.app, ms);
        if (!app) throw Error();
        setResult({ ...last, app, helper: rates(first.helper, last.helper, ms), seconds: (ms / 1000).toFixed(1) });
      } catch {
        if (live) setError("Couldn’t complete this measurement. Try again with the window open.");
      } finally {
        if (live) setRun(0);
      }
    }
    document.addEventListener("visibilitychange", visibility);
    measure();
    return () => {
      cancel();
      document.removeEventListener("visibilitychange", visibility);
    };
  }, [run]);
  return <section className="performance-panel">
    <h2>Performance</h2>
    <div className="panel">
      <Row label="Check resource use" hint="Measure the app and blocker for five seconds. Results stay in this window.">
        <Button disabled={Boolean(run)} onClick={() => { setError(""); setResult(null); setRun(1); }}>
          {run ? "Measuring…" : "Measure now"}
        </Button>
      </Row>
      {error && <p role="alert">{error}</p>}
      {result && <>
        <table aria-label="Resource use">
          <thead><tr><th>Process</th><th>CPU</th><th>Memory</th><th>Wakeups</th><th>Writes</th></tr></thead>
          <tbody>{[["Nomore",result.app],["Blocker",result.helper]].map(([label, sample]) =>
            <tr key={label}><th>{label}</th>{sample
              ? [sample.cpu,sample.ram,sample.wakes,sample.writes].map((v,i) => <td key={i}>{v}</td>)
              : <td colSpan={4}>Unavailable · Check the Blocker tab</td>}</tr>)}</tbody>
        </table>
        <p role="status">CPU is averaged over {result.seconds} seconds as a share of one core. Wakeups from idle and disk writes are totals for that interval.</p>
        <Row label="Power source">{result.battery == null ? "Unknown" : result.battery ? "Battery" : "Power adapter"}</Row>
        <Row label="Low Power Mode">{result.lowPower ? "On" : "Off"}</Row>
        <Row label="Browser monitoring">{result.browser}</Row>
        <Row label="Foreground app tracking">{result.tracking ? "Enabled" : "Inactive"}</Row>
      </>}
    </div>
  </section>;
}

function WebsiteOverlayCheck({ browserAccess, onRefresh, report }) {
  const [result, setResult] = useState(null);
  const [resetAppPath, setResetAppPath] = useState(null);
  const [checking, setChecking] = useState(false);
  const [resetting, setResetting] = useState(false);
  // Drop any cached check result whenever live browserAccess changes so a stale
  // `false` never hides newly granted Accessibility approval.
  useEffect(() => {
    setResult((prev) =>
      prev && prev.accessibilityAllowed !== browserAccess ? null : prev,
    );
    if (browserAccess) setResetAppPath(null);
  }, [browserAccess]);
  const allowed = Boolean(result ? result.accessibilityAllowed : browserAccess);
  async function check() {
    setChecking(true);
    try {
      const next = await invoke("check_website_overlays");
      setResult(next);
      onRefresh?.();
    } catch (error) {
      report(error);
    } finally {
      setChecking(false);
    }
  }
  async function resetAccess() {
    setResetting(true);
    try {
      const path = await invoke("reset_browser_access");
      setResetAppPath(path);
      setResult(null);
      onRefresh?.();
    } catch (error) {
      report(error);
    } finally {
      setResetting(false);
    }
  }
  let detail;
  if (!allowed && resetAppPath) {
    detail = "In Accessibility settings, click +, select this copy of Nomore, and turn on access.";
  } else if (result) {
    if (!allowed) detail = "Add this copy of Nomore in Accessibility settings. If an older copy is listed, click Reset Accessibility first.";
    else if (!result.helperConnected) detail = "Accessibility is allowed. Connect the Nomore blocker to apply your website rules.";
    else if (!result.sessionActive) detail = "Accessibility and the blocker are ready. Start a focus session to verify an overlay.";
    else if (!result.blockedSites) detail = "Focus is active with no websites to block. Check which groups are enabled and whether a break is active.";
    else if (!result.browserWindows) detail = "Open a browser window with a website loaded, then check again.";
    else if (!result.readableTabs) detail = "Nomore found a browser window but could not read a website address. Load a regular web page and check again.";
    else if (!result.matchingTabs) detail = "Nomore read the browser tabs. None matched an active website rule.";
    else if (!result.visibleOverlays) detail = "A browser tab matched an active rule, but Nomore found no visible overlay. Bring the browser window forward and check again.";
    else detail = "Nomore found a matching tab and a visible website overlay.";
  }
  return (
    <>
      <Row label="Website overlays" hint={allowed ? "Accessibility is allowed for this copy." : "macOS Accessibility access is needed to read browser tabs. After reinstalling, reset the old entry if access stays blocked."}>
        <div className="website-check-actions">
          <Button variant="soft" disabled={checking || resetting} onClick={check}>
            {checking ? "Checking…" : "Check website blocking"}
          </Button>
          {!allowed && (
            <>
              <Button variant="soft" disabled={resetting} onClick={() => invoke("open_browser_access_settings").catch(report)}>
                Open Accessibility
              </Button>
              <Button variant="outline" color="gray" disabled={checking || resetting} onClick={resetAccess}>
                {resetting ? "Resetting…" : "Reset Accessibility"}
              </Button>
            </>
          )}
        </div>
      </Row>
      {detail && (
        <Row
          label={<span role="status">{detail}</span>}
          hint={allowed ? undefined : resetAppPath ?? result?.appPath}
        >
          {allowed && result && <span>{result.readableTabs} readable · {result.visibleOverlays} visible overlays</span>}
        </Row>
      )}
    </>
  );
}

function formatBytes(bytes) {
  if (!bytes || bytes <= 0) return "0 B";
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
}

function DebugLogSettings({ report }) {
  const [status, setStatus] = useState({
    enabled: false,
    path: "",
    sizeBytes: 0,
    exists: false,
  });
  const [pending, setPending] = useState(false);

  useEffect(() => {
    let alive = true;
    if (!window.__TAURI__?.core?.invoke) return () => {};
    invoke("debug_log_status")
      .then((next) => {
        if (alive && next) setStatus(next);
      })
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, []);

  async function toggle(enabled) {
    setPending(true);
    try {
      const next = await invoke("set_debug_mode", { enabled });
      if (next) setStatus(next);
    } catch (error) {
      report(error);
    } finally {
      setPending(false);
    }
  }

  async function reveal() {
    try {
      await invoke("reveal_debug_log");
    } catch (error) {
      report(error);
    }
  }

  async function clear() {
    setPending(true);
    try {
      const next = await invoke("clear_debug_log");
      if (next) setStatus(next);
    } catch (error) {
      report(error);
    } finally {
      setPending(false);
    }
  }

  return (
    <div className="panel">
      <Row
        label="Debug mode"
        hint="Write local diagnostic logs for errors, helper version checks, and actions. Off by default and stored only on this Mac."
      >
        <Switch
          aria-label="Debug mode"
          checked={Boolean(status.enabled)}
          disabled={pending}
          onCheckedChange={toggle}
        />
      </Row>
      {(status.enabled || status.exists) && (
        <Row
          label="Debug log"
          hint={
            status.path
              ? `${status.exists ? formatBytes(status.sizeBytes) : "No entries yet"} · ${status.path}`
              : status.exists
                ? formatBytes(status.sizeBytes)
                : "No entries yet"
          }
        >
          <div className="website-check-actions">
            <Button variant="soft" color="gray" disabled={pending} onClick={reveal}>
              Show in Finder
            </Button>
            <Button
              variant="soft"
              color="gray"
              disabled={pending || !status.exists}
              onClick={clear}
            >
              Clear log
            </Button>
          </div>
        </Row>
      )}
    </div>
  );
}

export function Row({ label, hint, children }) {
  return (
    <div className="setting-row">
      <div>
        <b>{label}</b>
        {hint && <small>{hint}</small>}
      </div>
      <div className="row-control">{children}</div>
    </div>
  );
}
