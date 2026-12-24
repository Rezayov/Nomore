import React, { useEffect, useMemo, useRef, useState } from "react";
import { createRoot } from "react-dom/client";
import {
  Theme,
  Button,
  IconButton,
  Dialog,
  Switch,
  TextField,
  Select,
} from "@radix-ui/themes";
import {
  Aperture,
  ChartNoAxesColumnIncreasing,
  UsersRound, Gamepad2, LibraryBig,
  CalendarClock,
  Settings as Gear,
  Plus,
  Clock3,
  Coffee,
  Play,
  Sun,
  ShieldCheck,
  Check,
  Timer,
  Volume2,
  X as Close,
} from "lucide-react";
import { Unlock } from "./unlock";
import { AttemptBanner } from "./attempt-banner";
import { Onboarding } from "./onboarding";
import { FeedbackPrompt } from "./feedback-prompt";
import { Settings, Row, useAppearance, invoke } from "./settings";
import { installDebugErrorHandlers, logDebug } from "./logger";
import { BlockerProfiles } from "./blockers";
import { FocusTimes } from "./focus-times";
import { DailyLimits } from "./daily-limits";
import { StatisticsDashboard } from "./statistics-dashboard";
import { ProtectedEditDialog, PendingEditsPanel } from "./protected-edit-dialog";
import { ScopePreview, WebsiteCheck } from "./website";
import { Groups, SessionGroups } from "./groups";
import { DailyShelf } from "./library";
import { Activities } from "./activities";
import { IdentityIcon } from "./identity";
import { WebsiteOverlay } from "./website-overlay";
import { PageGuide, tourPages } from "./tour";
import { ActiveSessions, ProtectionOverview } from "./active-sessions";
import { DAY_SECONDS, getActiveSessions, accessOptions, sessionGroupDefaults } from "./active-sessions.mjs";
import "@radix-ui/themes/styles.css";
import "./style.css";
import "./workspace.css";
import "./blocked-app.css";
import { workdayProgress } from "./daylight";

const days = [
  "Monday",
  "Tuesday",
  "Wednesday",
  "Thursday",
  "Friday",
  "Saturday",
  "Sunday",
];
const names = {
  "x.com": "X",
  "reddit.com": "Reddit",
  "instagram.com": "Instagram",
};
const clock = (t) =>
  new Intl.DateTimeFormat(undefined, {
    hour: "numeric",
    minute: "2-digit",
  }).format(new Date(t * 1000));
const formatRemaining = (seconds) => {
  const s = Math.max(0, Math.ceil(seconds));
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const sec = s % 60;
  return h > 0
    ? `${h}:${String(m).padStart(2, "0")}:${String(sec).padStart(2, "0")}`
    : `${String(m).padStart(2, "0")}:${String(sec).padStart(2, "0")}`;
};
const when = (t) => {
  const date = new Date(t * 1000),
    now = new Date();
  return date.toDateString() === now.toDateString()
    ? clock(t)
    : date.toLocaleDateString(undefined, { weekday: "short" }) +
        " at " +
        clock(t);
};
const localTime = (n) =>
  new Date(2000, 0, 1, Math.floor(n / 60), n % 60).toLocaleTimeString(
    undefined,
    { hour: "numeric", minute: "2-digit" },
  );
const timeValue = (n) =>
  [Math.floor(n / 60), n % 60].map((v) => String(v).padStart(2, "0")).join(":");
const minutes = (v) => {
  const [h, m] = v.split(":").map(Number);
  return h * 60 + m;
};
const pages = [
  ["Overview", Aperture],
  ["Blockers", ShieldCheck],
  ["Focus times", CalendarClock],
  ["Daily limits", Timer],
  ["Statistics", ChartNoAxesColumnIncreasing],
  ["Groups", UsersRound],
  ["Activities", Gamepad2],
  ["Daily shelf", LibraryBig],
];
function Days({ selected, onChange }) {
  return (
    <div
      className={"days " + (onChange ? "editable" : "")}
      aria-label="Working days"
    >
      {days.map((day, i) =>
        onChange ? (
          <button
            key={day}
            aria-label={day}
            aria-pressed={selected.includes(i)}
            onClick={() =>
              onChange(
                selected.includes(i)
                  ? selected.filter((d) => d !== i)
                  : [...selected, i].sort(),
              )
            }
          >
            {day.slice(0, 1)}
          </button>
        ) : (
          <span
            key={day}
            title={day + (selected.includes(i) ? " · scheduled" : " · off")}
            className={selected.includes(i) ? "chosen" : ""}
          >
            {day[0]}
          </span>
        ),
      )}
    </div>
  );
}
function Schedule({ rules, ready, onSave, onSaveWindows, busy }) {
  const value = rules.schedule;
  const [preview, setPreview] = useState(null);
  const [draft, set] = useState(value),
    [changed, mark] = useState(false);
  const savedWindows = rules.plannedWindows || [];
  const [windows, setWindows] = useState(savedWindows);
  const [windowsChanged, setWindowsChanged] = useState(false);
  useEffect(() => {
    if (!changed) set(value);
  }, [JSON.stringify(value), changed]);
  useEffect(() => {
    if (!windowsChanged) setWindows(savedWindows);
  }, [JSON.stringify(savedWindows), windowsChanged]);
  const edit = (p) => {
    set({ ...draft, ...p });
    mark(true);
  };
  const editWindows = (next) => {
    setWindows(next);
    setWindowsChanged(true);
  };
  const invalid =
    !draft.days.length ||
    !Number.isFinite(draft.start) ||
    !Number.isFinite(draft.end) ||
    draft.start === draft.end;
  const invalidWindows = windows.some(
    (w) =>
      !w.days.length ||
      !w.groupIds.length ||
      !Number.isFinite(w.start) ||
      !Number.isFinite(w.end) ||
      w.start === w.end,
  );
  useEffect(() => {
    let alive = true;
    setPreview(null);
    if (changed && !invalid) {
      invoke("preview_schedule", { rules, schedule: draft })
        .then((v) => {
          if (alive) setPreview(v);
        })
        .catch(() => {});
    }
    return () => {
      alive = false;
    };
  }, [changed, invalid, JSON.stringify(draft), JSON.stringify(rules)]);
  function saveHint() {
    if (invalid) return "Choose a day and two different times.";
    if (preview) {
      if (!draft.enabled) return "Weekly blocking will pause.";
      if (!ready) return "These hours take effect after blocker setup.";
      if (preview.scheduled)
        return (
          "These hours apply immediately, until " +
          when(preview.transition) +
          "."
        );
      if (preview.nextStart)
        return "Next work period starts " + when(preview.nextStart) + ".";
    }
    return Intl.DateTimeFormat()
      .resolvedOptions()
      .timeZone.replaceAll("_", " ");
  }
  return (
    <>
      <div className="page-head">
        <h1>Working hours</h1>
      </div>
      <section className="editor">
        <div className="panel">
          <Row
            label="Scheduled blocking"
            hint="Apply your block list automatically during these hours."
          >
            <Switch
              checked={draft.enabled}
              aria-label="Scheduled blocking"
              onCheckedChange={(enabled) => edit({ enabled })}
            />
          </Row>
          <Row label="Repeat">
            <Days selected={draft.days} onChange={(days) => edit({ days })} />
          </Row>
          <Row label="Start time">
            <input
              data-guide-target="work-start"
              aria-label="Start time"
              type="time"
              value={timeValue(draft.start)}
              onChange={(e) => edit({ start: minutes(e.target.value) })}
            />
          </Row>
          <Row
            label="End time"
            hint={draft.end < draft.start ? "Ends the following day." : ""}
          >
            <input
              aria-label="End time"
              type="time"
              value={timeValue(draft.end)}
              onChange={(e) => edit({ end: minutes(e.target.value) })}
            />
          </Row>
        </div>
        <div className="save-line">
          <span>{saveHint()}</span>
          <Button
            disabled={busy || invalid || !changed}
            onClick={async () => {
              if (await onSave(draft)) mark(false);
            }}
          >
            Save hours
          </Button>
        </div>
      </section>

      <section className="editor" style={{ marginTop: 28 }}>
        <div className="page-head">
          <h2>Planned social windows</h2>
          <Button
            size="1"
            variant="soft"
            disabled={busy || windows.length >= 8}
            onClick={() =>
              editWindows([
                ...windows,
                {
                  enabled: true,
                  days: [0, 1, 2, 3, 4],
                  start: 720,
                  end: 780,
                  groupIds: rules.groups?.[0] ? [rules.groups[0].id] : [1],
                },
              ])
            }
          >
            <Plus size={13} /> Add window
          </Button>
        </div>
        <p className="stats-caption">
          Allow selected groups during scheduled rest windows without opening
          everything else. Planned windows never weaken Strict mode, and edits
          during active focus require the 30-minute confirmation delay.
        </p>
        {windows.map((w, idx) => (
          <div className="panel" key={idx} style={{ marginBottom: 12 }}>
            <Row
              label={`Window ${idx + 1}`}
              hint={w.end < w.start ? "Overnight window (ends the next day)." : "Applies only to the groups selected below."}
            >
              <div style={{ display: "flex", gap: 8, alignItems: "center" }}>
                <Switch
                  aria-label={`Enable planned window ${idx + 1}`}
                  checked={w.enabled}
                  onCheckedChange={(enabled) =>
                    editWindows(windows.map((x, j) => (j === idx ? { ...x, enabled } : x)))
                  }
                />
                <Button
                  size="1"
                  variant="ghost"
                  color="gray"
                  onClick={() => editWindows(windows.filter((_, j) => j !== idx))}
                >
                  Remove
                </Button>
              </div>
            </Row>
            <Row label="Days">
              <Days
                selected={w.days}
                onChange={(days) =>
                  editWindows(windows.map((x, j) => (j === idx ? { ...x, days } : x)))
                }
              />
            </Row>
            <Row label="Start & end">
              <div style={{ display: "flex", gap: 8, alignItems: "center" }}>
                <input
                  aria-label={`Window ${idx + 1} start`}
                  type="time"
                  value={timeValue(w.start)}
                  onChange={(e) =>
                    editWindows(
                      windows.map((x, j) =>
                        j === idx ? { ...x, start: minutes(e.target.value) } : x,
                      ),
                    )
                  }
                />
                <span>to</span>
                <input
                  aria-label={`Window ${idx + 1} end`}
                  type="time"
                  value={timeValue(w.end)}
                  onChange={(e) =>
                    editWindows(
                      windows.map((x, j) =>
                        j === idx ? { ...x, end: minutes(e.target.value) } : x,
                      ),
                    )
                  }
                />
              </div>
            </Row>
            <Row label="Allowed groups">
              <div className="planned-groups">
                {(rules.groups || []).map((g) => {
                  const checked = w.groupIds.includes(g.id);
                  return (
                    <label key={g.id} className="planned-group-check">
                      <input
                        type="checkbox"
                        checked={checked}
                        onChange={() => {
                          const nextIds = checked
                            ? w.groupIds.filter((id) => id !== g.id)
                            : [...w.groupIds, g.id];
                          editWindows(
                            windows.map((x, j) =>
                              j === idx ? { ...x, groupIds: nextIds } : x,
                            ),
                          );
                        }}
                      />
                      <span>{g.name}</span>
                    </label>
                  );
                })}
              </div>
            </Row>
          </div>
        ))}
        {windows.length > 0 && (
          <div className="save-line">
            <span>
              {invalidWindows
                ? "Choose at least one day, one group, and different start and end times."
                : "Changes apply to selected groups outside Strict mode."}
            </span>
            <Button
              disabled={busy || invalidWindows || !windowsChanged}
              onClick={async () => {
                if (await onSaveWindows(windows)) setWindowsChanged(false);
              }}
            >
              Save planned windows
            </Button>
          </div>
        )}
      </section>
    </>
  );
}

function App() {
  const [page, setPage] = useState("Overview"),
    [tourStep, setTourStep] = useState(null),
    [settingsTab, setSettingsTab] = useState(null),
    [state, setState] = useState(null),
    [selectedGroup,setSelectedGroup] = useState(null),
    [blockedApp, setBlockedApp] = useState(null),
    [dialog, setDialog] = useState(null),
    [protectedPrompt, setProtectedPrompt] = useState(null),
    [manualProfileId, setManualProfileId] = useState(""),
    [manualGroupIds, setManualGroupIds] = useState([]),
    [manualQueue, setManualQueue] = useState(false),
    [site, setSite] = useState(""),
    [duration, setDuration] = useState(5),
    [customDuration, setCustomDuration] = useState(false),
    [pomoFocus, setPomoFocus] = useState(25),
    [pomoBreak, setPomoBreak] = useState(5),
    [pomoSessions, setPomoSessions] = useState(4),
    [pomoBlockRest, setPomoBlockRest] = useState(true),
    [pomoAlarm, setPomoAlarm] = useState(() => localStorage.getItem("nomore.pomodoroAlarm") !== "false"),
    [onboardingDone, setOnboardingDone] = useState(() => localStorage.getItem("nomore.onboardingDone") === "true"),
    [showOnboarding, setShowOnboarding] = useState(false),
    [feedbackContext, setFeedbackContext] = useState(null),
    [visible, setVisible] = useState(() => !document.hidden),
    [clockNow, setClockNow] = useState(() => Math.floor(Date.now() / 1000)),
    [error, setError] = useState(""),
    [busy, setBusy] = useState(false),
    [toast, setToast] = useState(null);
  const priorPage = useRef("Overview"),
    revision = useRef(0),
    inFlight = useRef(false),
    toastTimer = useRef(),
    dialogTrigger = useRef(null),
    blockedHeading = useRef(null),
    prevSessionIdRef = useRef(null),
    feedbackShownForRef = useRef(new Set());
  const notify = (message, undo, label = "Undo") => {
    clearTimeout(toastTimer.current);
    setToast({ message, undo, label });
    toastTimer.current = setTimeout(() => setToast(null), undo ? 8000 : 4500);
  };
  const report = (e) => {
    logDebug("ERROR", "ui.report", e);
    notify(String(e));
  };
  const appearance = useAppearance(report);
  const [challenge, setChallenge] = useState(null);
  const challengeRef = useRef(null);
  challengeRef.current = challenge;

  async function syncChallengeStatus(reqId) {
    if (!reqId || inFlight.current) return;
    try {
      const next = await invoke("focus_request", {
        action: { type: "challengeStatus", requestId: reqId },
      });
      if (next?.stats) {
        setState((prev) => (prev ? { ...prev, stats: next.stats } : prev));
      }
      if (next?.challenge) {
        setChallenge((prev) =>
          prev && prev.requestId === (next.challenge.requestId || prev.requestId)
            ? {
                ...next.challenge,
                stats: next.stats || prev.stats,
                target: prev.target,
                minutes: next.challenge.minutes ?? prev.minutes,
              }
            : prev,
        );
      } else if (next && next.challenge === null) {
        setChallenge(null);
      }
    } catch {
      // Ignore transient sync errors; next user action or poll will re-sync.
    }
  }

  async function closeChallenge() {
    const current = challengeRef.current;
    setChallenge(null);
    setError("");
    try {
      await invoke("stop_challenge_monitor");
    } catch { /* Non-fatal in browser tests. */ }
    if (current?.requestId) {
      try {
        await invoke("focus_request", {
          action: { type: "cancelChallenge", requestId: current.requestId },
        });
      } catch { /* Challenge may already be terminal or expired. */ }
    }
    refresh();
  }

  useEffect(() => {
    installDebugErrorHandlers();
  }, []);

  // Listen to native foreground liveness updates from Rust and sync helper state on focus return.
  useEffect(() => {
    let unlisten = null;
    const listen = window.__TAURI__?.event?.listen;
    if (listen) {
      listen("nomore-foreground", (event) => {
        const payload = event.payload;
        if (payload?.stats) {
          setState((prev) => (prev ? { ...prev, stats: payload.stats } : prev));
        }
        if (payload?.cancelled || payload?.challenge === null) {
          setChallenge(null);
          return;
        }
        if (!payload?.challenge) return;
        setChallenge((prev) => {
          if (!prev) return prev;
          if (payload.requestId && prev.requestId && payload.requestId !== prev.requestId) {
            return prev;
          }
          return {
            ...payload.challenge,
            stats: payload.stats || prev.stats,
            target: prev.target,
            minutes: payload.challenge.minutes ?? prev.minutes,
          };
        });
      }).then((fn) => {
        unlisten = fn;
      }).catch(() => {});
    }
    return () => {
      if (typeof unlisten === "function") unlisten();
    };
  }, []);

  useEffect(() => {
    if (!visible || !challenge?.requestId || challenge.phase === "terminal") return;
    const timer = setInterval(() => {
      syncChallengeStatus(challenge.requestId);
    }, 1000);
    return () => clearInterval(timer);
  }, [visible, challenge?.requestId, challenge?.phase]);
  async function refresh() {
    if (inFlight.current) return;
    const seq = ++revision.current;
    try {
      const next = await invoke("focus_request", {
        action: { type: "status" },
      });
      if (seq === revision.current) {
        setState(next);
        if (next.ready) {
          setBlockedApp((key) => next.blockedApps?.includes(key) ? key : null);
        }
      }
    } catch (e) {
      if (seq === revision.current) {
        setState((old) =>
          old
            ? {
                ...old,
                ready: false,
                blocked: [],
                problem: "The local blocker could not be reached.",
              }
            : null,
        );
        setError(String(e));
      }
    }
  }
  useEffect(() => {
    refresh();
    revealBlockedApp();
    revealWebsiteRequest();
    const visibleRefresh = () => {
      setVisible(!document.hidden);
      if (!document.hidden) {
        refresh();
        if (challengeRef.current?.requestId && challengeRef.current.phase !== "terminal") {
          syncChallengeStatus(challengeRef.current.requestId);
        }
      }
    };
    window.addEventListener("focus", visibleRefresh);
    document.addEventListener("visibilitychange", visibleRefresh);
    return () => {
      window.removeEventListener("focus", visibleRefresh);
      document.removeEventListener("visibilitychange", visibleRefresh);
    };
  }, []);
  // Poll gently while Accessibility access is missing so toggling it ON in
  // System Settings clears the banner immediately even without refocusing.
  useEffect(() => {
    if (!visible || state?.browserAccess !== false) return;
    const timer = setInterval(() => {
      if (!document.hidden && !challengeRef.current) refresh();
    }, 2000);
    return () => clearInterval(timer);
  }, [state?.browserAccess, visible]);
  useEffect(() => {
    if (!visible || page !== "Statistics") return;
    refresh();
    const timer = setInterval(() => {
      if (!document.hidden && !challengeRef.current) refresh();
    }, 15_000);
    return () => clearInterval(timer);
  }, [page, visible]);
  useEffect(() => {
    invoke("set_pomodoro_alarm", { enabled: pomoAlarm }).catch(() => {});
  }, [pomoAlarm]);
  useEffect(() => {
    const onPomodoro = (e) => {
      if (e.detail?.message) notify(e.detail.message);
      refresh();
    };
    const onBreakWarning = (e) => {
      if (e.detail?.message) notify(e.detail.message);
    };
    window.addEventListener("fokus-pomodoro", onPomodoro);
    window.addEventListener("fokus-break-warning", onBreakWarning);
    return () => {
      window.removeEventListener("fokus-pomodoro", onPomodoro);
      window.removeEventListener("fokus-break-warning", onBreakWarning);
    };
  }, []);
  const allActiveSessions = useMemo(
    () => getActiveSessions(state),
    [state],
  );
  const liveNow = Math.max(state?.now || 0, clockNow);
  const activeSessions = useMemo(
    () =>
      allActiveSessions.filter(
        (session) => session.end === null || session.end > liveNow,
      ),
    [allActiveSessions, liveNow],
  );
  const hasSubDayTimer =
    Boolean(state?.pomodoro) ||
    activeSessions.some(
      (session) => session.end !== null && session.end - liveNow < DAY_SECONDS,
    );
  const nextTimerThreshold = useMemo(() => {
    const thresholds = activeSessions
      .filter((session) => session.end !== null && session.end - liveNow >= DAY_SECONDS)
      .map((session) => session.end - DAY_SECONDS);
    return thresholds.length ? Math.min(...thresholds) : null;
  }, [activeSessions, liveNow]);
  useEffect(() => {
    if (!visible) return;
    if (!hasSubDayTimer) {
      if (nextTimerThreshold === null) return;
      const delayMs = Math.max(
        100,
        Math.min(2_000_000_000, nextTimerThreshold * 1000 - Date.now() + 50),
      );
      const timeout = setTimeout(() => {
        setClockNow(Math.floor(Date.now() / 1000));
      }, delayMs);
      return () => clearTimeout(timeout);
    }
    setClockNow(Math.floor(Date.now() / 1000));
    const interval = setInterval(() => {
      setClockNow(Math.floor(Date.now() / 1000));
    }, 1000);
    return () => clearInterval(interval);
  }, [visible, hasSubDayTimer, nextTimerThreshold]);
  // Offer optional feedback once when a session ends naturally (while feedback/collection is enabled).
  useEffect(() => {
    if (!state?.ready) return;
    const prev = prevSessionIdRef.current;
    const curr = state.sessionId || null;
    prevSessionIdRef.current = curr;
    if (prev && !curr && !feedbackShownForRef.current.has(prev)) {
      feedbackShownForRef.current.add(prev);
      if (state.stats?.collectStatistics && state.stats?.metrics?.feedbackReasons) {
        setFeedbackContext("session_end");
      }
    }
  }, [state?.ready, state?.sessionId, state?.stats?.collectStatistics, state?.stats?.metrics?.feedbackReasons]);

  useEffect(() => {
    if (feedbackContext && !(state?.stats?.collectStatistics && state?.stats?.metrics?.feedbackReasons)) {
      setFeedbackContext(null);
    }
  }, [feedbackContext, state?.stats?.collectStatistics, state?.stats?.metrics?.feedbackReasons]);
  // Redraw at access and schedule boundaries, even if the window stays open.
  useEffect(() => {
    if (!visible || !state) return;
    const deadlines = [
      state.transition,
      state.nextRuleChange,
      state.sessionEnd,
      state.rules.focusUntil,
      state.rules.breakUntil,
      state.pomodoro?.phaseEnd,
      state.pomodoro?.end,
      ...allActiveSessions.map((session) => session.end),
      ...(state.pendingEdits || []).flatMap((edit) => [edit.reviewAt, edit.confirmExpiresAt]),
      ...Object.values(state.rules.siteBreaks || {}),
    ].filter((t) => t > state.now);
    if (!deadlines.length) return;
    const timer = setTimeout(() => { if (!document.hidden) refresh(); },
      Math.max(100, Math.min(2_000_000_000, Math.min(...deadlines) * 1000 - Date.now() + 50)));
    return () => clearTimeout(timer);
  }, [state, visible]);
  function navigate(target) {
    if (target === "Settings" && page !== "Settings") priorPage.current = page;
    if (target !== "Settings") setSettingsTab(null);
    setPage(target);
    setTourStep(null);
    setBlockedApp(null);
    setError("");
  }
  function showTourStep(index) {
    navigate(tourPages[index]);
    setTourStep(index);
  }
  function finishOnboarding({ skipped = false } = {}) {
    localStorage.setItem("nomore.onboardingDone", "true");
    setOnboardingDone(true);
    setShowOnboarding(false);
    if (!onboardingDone && !skipped) showTourStep(0);
  }
  async function handleProtectedChoice(draftId, choice) {
    if (choice === "cancel") {
      try {
        await invoke("focus_request", { action: { type: "editChoice", draftId, choice: "cancel" } });
      } catch { /* ignore stale cancel */ }
      setProtectedPrompt(null);
      return;
    }
    setBusy(true);
    setError("");
    try {
      const res = await invoke("focus_request", {
        action: { type: "editChoice", draftId, choice },
      });
      setProtectedPrompt(null);
      setState((prev) =>
        prev ? { ...prev, pendingEdits: res?.pendingEdits ?? prev.pendingEdits } : prev,
      );
      notify(
        choice === "waitUntilEnd"
          ? "Saved draft to review when this block ends."
          : "Countdown started. Your current limits remain active until you review and apply.",
      );
    } catch (e) {
      logDebug("ERROR", "ui.editChoice", e);
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }
  async function handleConfirmPending(editId) {
    await act({ type: "confirmPendingEdit", editId }, "Pending change applied.");
  }
  async function handleCancelPending(editId) {
    setBusy(true);
    setError("");
    try {
      const res = await invoke("focus_request", {
        action: { type: "cancelPendingEdit", editId },
      });
      setState((prev) =>
        prev ? { ...prev, pendingEdits: res?.pendingEdits ?? prev.pendingEdits } : prev,
      );
      notify("Pending change cancelled. Current limits stay in place.");
    } catch (e) {
      logDebug("ERROR", "ui.cancelPending", e);
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }
  async function revealBlockedApp() {
    try {
      const key = await invoke("take_blocked_app");
      if (key) {
        dismiss();
        setBlockedApp(key);
        refresh();
      }
    } catch (e) {
      report(e);
    }
  }
  async function revealWebsiteRequest() {
    try {
      const domain = await invoke("take_website_request");
      if (!domain) return;
      if (challenge || inFlight.current) {
        notify("Finish or close the current challenge first.");
        return;
      }
      openDialog("break", domain);
    } catch (e) {
      report(e);
    }
  }
  useEffect(() => {
    const settings = () => navigate("Settings"),
      key = (e) => {
        if (e.defaultPrevented) return;
        if ((e.metaKey || e.ctrlKey) && e.key === ",") {
          e.preventDefault();
          settings();
        }
        if (
          (e.metaKey || e.ctrlKey) &&
          e.key.toLowerCase() === "n" &&
          !dialog
        ) {
          e.preventDefault();
          openDialog("add");
        }
        if (e.key === "Escape" && !dialog && page === "Settings")
          navigate(priorPage.current);
      };
    const menu = async (e) => {
      if (e.detail === "blocked-app") {
        revealBlockedApp();
        return;
      }
      if (e.detail === "website-break") {
        revealWebsiteRequest();
        return;
      }
      if (e.detail === "strict-quit") {
        notify("Nomore stays open until the strict session ends.");
        return;
      }
      if (inFlight.current) return;
      if (e.detail === "reopen") {
        refresh();
        return;
      }
      if (e.detail === "settings") {
        dismiss();
        settings();
        return;
      }
      dismiss();
      navigate("Overview");
      if (e.detail === "add") {
        openDialog("add");
        return;
      }
      try {
        const next = await invoke("focus_request", {
          action: { type: "status" },
        });
        setState(next);
        if (e.detail !== "quick" || !next.ready || next.problem) return;
        if (!next.rules.groups?.some(g=>g.sites.length||g.apps.length)) {
          openDialog("add");
          return;
        }
        if (next.skipped || next.rules.breakUntil > next.now || next.pomodoro?.kind === "break") return;
        if (next.scheduled || next.sessionEnd || next.pomodoro) {
          if (accessOptions(next).unlockable.length) openDialog("break", null, next);
        } else openDialog("focus", null, next);
      } catch (err) {
        setError(String(err));
      }
    };
    window.addEventListener("fokus-menu", menu);
    window.addEventListener("fokus-settings", settings);
    window.addEventListener("keydown", key);
    return () => {
      window.removeEventListener("fokus-menu", menu);
      window.removeEventListener("fokus-settings", settings);
      window.removeEventListener("keydown", key);
    };
  }, [page, dialog, Boolean(challenge)]);
  const appName = (key) => {
    const id = key?.slice(4);
    return state?.rules.groups?.flatMap((group) => group.apps)
      .find((app) => app.id === id)?.name || id;
  };
  async function act(action, message, undo, label) {
    if (inFlight.current) return false;
    inFlight.current = true;
    revision.current++;
    setBusy(true);
    setError("");
    try {
      const next = await invoke("focus_request", { action });
      if (next.stats) {
        setState((prev) => (prev ? { ...prev, stats: next.stats } : prev));
      }
      if (next.challenge) {
        const target = action.site?.startsWith("app:") ? appName(action.site) : action.site;
        const keepExisting =
          action.type === "answer" ||
          action.type === "confirmBreak" ||
          action.type === "challengeStatus";
        setChallenge({
          ...next.challenge,
          stats: next.stats || challenge?.stats || state?.stats,
          targetKey: keepExisting ? challenge?.targetKey : action.site || null,
          target: keepExisting ? (challenge?.target || target || "All blocked items") : target || "All blocked items",
          minutes: keepExisting ? (next.challenge.minutes ?? challenge?.minutes) : action.minutes,
        });
        dismiss();
        return true;
      }
      if (action.type === "answer" || action.type === "confirmBreak") {
        const prevTarget = challengeRef.current?.target;
        const targetKey =
          challengeRef.current?.targetKey ||
          (next.rules?.siteBreaks
            ? Object.keys(next.rules.siteBreaks).find((k) => next.rules.siteBreaks[k] > next.now)
            : null);
        const actualUntil =
          (targetKey && next.rules?.siteBreaks?.[targetKey]) ||
          (next.rules?.breakUntil > next.now ? next.rules.breakUntil : 0);
        const untilLabel = actualUntil ? ` until ${clock(actualUntil)}` : "";
        setChallenge(null);
        if (blockedApp && !next.blockedApps?.includes(blockedApp)) {
          setBlockedApp(null);
          notify(`Access granted${untilLabel}. Reopen ${appName(blockedApp)}.`);
        } else if (prevTarget && prevTarget !== "All blocked items") {
          notify(`Access granted for ${prevTarget}${untilLabel}.`);
        } else {
          notify(`Access granted${untilLabel}.`);
        }
      }
      if (next.kind === "protectedEdit") {
        setProtectedPrompt(next);
        dismiss();
        return false;
      }
      setState(next);
      if (next.problem) {
        setError(next.problem);
        return false;
      }
      if (next.stats?.collectStatistics && next.stats?.metrics?.feedbackReasons) {
        if (action.type === "endFocus" || action.type === "finishEarly") {
          const prevSess = state?.sessionId || prevSessionIdRef.current;
          if (prevSess) feedbackShownForRef.current.add(prevSess);
          setFeedbackContext("session_end");
        } else if (
          (action.type === "strict" && action.enabled === false) ||
          (action.type === "schedule" && action.schedule?.enabled === false) ||
          (action.type === "group" &&
            ["toggle", "setDefault", "delete", "removeSite", "removeApp"].includes(action.change?.op) &&
            action.change?.enabled !== true)
        ) {
          setFeedbackContext("limit_disabled");
        }
      }
      if (message) notify(message, undo, label);
      return true;
    } catch (e) {
      logDebug("ERROR", "ui.act", `${action?.type || "unknown"}: ${e}`);
      setError(String(e));
      if (action.type === "strict") {
        try {
          setState(await invoke("focus_request", { action: { type: "status" } }));
        } catch { /* Keep the original error visible. */ }
      }
      return false;
    } finally {
      setBusy(false);
      inFlight.current = false;
    }
  }
  async function quitBlockedApp() {
    if (!blockedApp || busy) return;
    const name = appName(blockedApp);
    setBusy(true);
    setError("");
    try {
      await invoke("quit_blocked_app", { id: blockedApp });
      navigate("Overview");
      notify(`Quit ${name}.`);
    } catch (e) {
      logDebug("ERROR", "ui.quitBlockedApp", e);
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }
  function openDialog(type, domain, source = state, profileId = "") {
    dialogTrigger.current = document.activeElement;
    setError("");
    const defaultTarget =
      type === "break" && !domain
        ? accessOptions(source).unlockable[0] || null
        : domain || null;
    setDialog({ type, domain: defaultTarget, fixedSite: !!domain });
    setSite("");
    setCustomDuration(false);
    setDuration(type === "focus" ? 25 : 5);
    if (type === "focus" || type === "pomodoro") {
      setManualProfileId(profileId);
      if (dialog?.type !== "focus" && dialog?.type !== "pomodoro") {
        setManualGroupIds(sessionGroupDefaults(source));
      }
      setManualQueue(false);
    }
    if (type === "pomodoro") {
      setPomoBlockRest(source?.rules?.pomodoroBlockRestDefault ?? true);
    }
  }
  function dismiss() {
    setDialog(null);
    setError("");
  }
  async function configure(install) {
    if (!install) {
      openDialog("uninstall");
      return false;
    }
    if (inSetup) setShowOnboarding(true);
    return await setup(true);
  }
  async function setup(install) {
    if (inFlight.current) return false;
    inFlight.current = true;
    revision.current++;
    setBusy(true);
    setError("");
    try {
      await invoke("configure_helper", { install });
      setState(await invoke("focus_request", { action: { type: "status" } }));
      dismiss();
      if (!install) notify("Blocker uninstalled.");
      else if (state?.needsUpdate || state?.helperUpdateAvailable) notify("Blocker updated.");
      else if (state?.installed && !state?.ready) notify("Blocker reconnected.");
      else notify("Blocking enabled.");
      return true;
    } catch (e) {
      logDebug("ERROR", "ui.configureHelper", e);
      setError(String(e));
      return false;
    } finally {
      inFlight.current = false;
      setBusy(false);
    }
  }
  const access = useMemo(() => accessOptions(state), [state]);
  const appRule = access.targets.get(blockedApp);
  const r = state?.rules,
    now = state?.now || 0,
    ready = state?.ready,
    scheduled = state?.scheduled,
    pomo = state?.pomodoro || null,
    inPomoBreak = pomo?.kind === "break" && !pomo?.blockDuringRest,
    inBlockedPomoRest = pomo?.kind === "break" && Boolean(pomo?.blockDuringRest),
    manual = r?.focusUntil > now || !!pomo,
    focusing = scheduled || manual,
    paused = focusing && r?.breakUntil > now &&
      (!state.resolvedTargets || state.resolvedTargets.some((t) => t.reason === "break"));
  const progress = workdayProgress(now, r?.schedule);
  const daylight = Math.sin(Math.PI * progress);
  const validDuration = Number.isInteger(duration) && duration >= 1 && duration <= 240;
  const validPomodoro =
    Number.isInteger(pomoFocus) && pomoFocus >= 1 && pomoFocus <= 120 &&
    Number.isInteger(pomoBreak) && pomoBreak >= 1 && pomoBreak <= 60 &&
    Number.isInteger(pomoSessions) && pomoSessions >= 1 && pomoSessions <= 12;
  const pomoTotalSeconds = validPomodoro
    ? (pomoSessions * pomoFocus + (pomoSessions - 1) * pomoBreak) * 60
    : 0;
  const fault = state?.problem;
  const active = ready && focusing && !paused && !inPomoBreak && !fault;
  const strict = state?.strictActive || state?.strictUntil > now;
  const appBlocked = state?.blockedApps?.includes(blockedApp);
  useEffect(() => {
    if (!challenge) blockedHeading.current?.focus();
  }, [blockedApp, appBlocked]);
  const appBreak = dialog?.domain?.startsWith("app:");
  const durationBlocked =
    ((dialog?.type === "focus" || dialog?.type === "break") && !validDuration) ||
    (dialog?.type === "pomodoro" && !validPomodoro) ||
    (dialog?.type === "break" && (dialog.domain
      ? !access.unlockable.includes(dialog.domain) : !access.whole));
  const hasItems=r?.groups?.some(g=>g.sites.length||g.apps.length);
  const canStart = ready && hasItems && !manual && !fault && !state.needsUpdate;
  const counts = [[state?.blocked?.length, "site"], [state?.blockedApps?.length, "app"]]
    .filter(([n]) => n).map(([n, label]) => n + " " + label + (n === 1 ? "" : "s")).join(" and ");
  function focusSummary() {
    if (fault)
      return [
        "Blocker needs attention",
        fault,
        "Reconnect blocker",
        ShieldCheck,
      ];
    if (!ready)
      return [
        "Enable website blocking",
        scheduled && hasItems
          ? "Approve the Mac helper once. Blocking starts now and ends at " +
            when(state.transition) +
            "."
          : state?.nextStart
            ? "Approve the Mac helper once. Blocking starts " +
              when(state.nextStart) +
              "."
            : "Approve the Mac helper once to use your block list.",
        "Enable blocking",
        ShieldCheck,
      ];
    if (!hasItems)
      return [
        "Your list is empty",
        "Add a website to block during your sessions.",
        "Add website",
        Plus,
      ];
    if (pomo && inPomoBreak) {
      const remaining = Math.max(0, pomo.phaseEnd - Math.max(now, clockNow));
      return [
        "Break · " + formatRemaining(remaining),
        (counts ? counts + " still blocked · " : "") + "Session " + (pomo.session + 1) + " starts at " + clock(pomo.phaseEnd) + ".",
        "Start next focus",
        Coffee,
      ];
    }
    if (paused)
      return [
        "On a break",
        (counts ? counts + " still blocked · " : "") + "Break ends at " + clock(r.breakUntil) + ".",
        "Resume session",
        Play,
      ];
    if (active && pomo) {
      const remaining = Math.max(0, pomo.phaseEnd - Math.max(now, clockNow));
      const nextStep = inBlockedPomoRest
        ? "Rest (distractions blocked) · Session " + (pomo.session + 1) + " at " + clock(pomo.phaseEnd)
        : pomo.session < pomo.sessions
          ? "Break at " + clock(pomo.phaseEnd)
          : "Finishes at " + clock(pomo.phaseEnd);
      return [
        formatRemaining(remaining),
        (counts.length ? counts + " blocked · " : "") + nextStep,
        "Take a break",
        Coffee,
      ];
    }
    if (active) {
      const end = state.sessionEnd;
      return [
        counts.length ? counts+" blocked" : "No blocks active",
        end ? "Protection ends " + when(end) : "Continuous protection",
        "Take a break",
        Coffee,
      ];
    }
    const next = state.nextStart
      ? "Your next session starts " + when(state.nextStart) + "."
      : "Start a session whenever you need one.";
    if (state.skipped)
      return ["Finished early", next, "Resume working hours", Play];
    return ["Off the clock", next, "Start session", Play];
  }
  const [title, detail, actionText, HeroIcon] = focusSummary();
  async function primary() {
    if (!ready || fault) await configure(true);
    else if (!hasItems) openDialog("add");
    else if (paused)
      await act({ type: "resume", site: null }, "Session resumed.");
    else if (state.skipped && !active)
      await act({ type: "resumeHours" }, "Working hours resumed.");
    else openDialog(active ? "break" : "focus");
  }
  async function submit(e) {
    e.preventDefault();
    if (dialog.type === "uninstall") {
      await setup(false);
      return;
    }
    if (dialog.type === "check") {
      dismiss();
      return;
    }
    if (dialog.type === "finish") {
      if (state.needsUpdate) {
        await setup(true);
        return;
      }
      if (
        await act(
          { type: "finishEarly" },
          "Working hours ended for this session.",
        )
      )
        dismiss();
      return;
    }
    if (durationBlocked) return;
    const isSessionStart = dialog.type === "focus" || dialog.type === "pomodoro";
    const availProfiles = (r?.profiles || []).filter((p) => !p.archived);
    const chosenProfile = availProfiles.some((p) => p.id === manualProfileId)
      ? manualProfileId
      : "";
    const chosenGroups = manualGroupIds.filter((id) =>
      r.groups.some((g) => g.id === id && (g.sites.length || g.apps.length)),
    );
    if (isSessionStart) {
      if (!chosenProfile) {
        setError("Choose a blocker profile before starting.");
        return;
      }
      if (chosenGroups.length === 0) {
        setError("Choose at least one group with a site or app.");
        return;
      }
    }
    const action =
      dialog.type === "add"
        ? { type: "add", site }
        : dialog.type === "pomodoro"
          ? {
              type: "startManualSession",
              kind: "pomodoro",
              profileId: chosenProfile,
              groupIds: chosenGroups,
              targets: [],
              minutes: 0,
              focusMinutes: pomoFocus,
              breakMinutes: pomoBreak,
              sessions: pomoSessions,
              blockDuringRest: pomoBlockRest,
              queue: Boolean(manual && manualQueue),
            }
        : dialog.type === "break"
          ? {
              type: "break",
              minutes: duration,
              site: dialog.domain || null,
              idempotencyKey: `${dialog.domain || "all"}-${duration}-${Date.now()}`,
            }
          : {
              type: "startManualSession",
              kind: "normal",
              profileId: chosenProfile,
              groupIds: chosenGroups,
              targets: [],
              minutes: duration,
              focusMinutes: 0,
              breakMinutes: 0,
              sessions: 0,
              blockDuringRest: true,
              queue: Boolean(manual && manualQueue),
            };
    if (
      await act(
        action,
        dialog.type === "add"
          ? "Website added."
          : dialog.type === "pomodoro"
            ? `Pomodoro started (${pomoSessions} × ${pomoFocus} min).`
          : dialog.type === "break"
            ? dialog.domain
              ? (names[dialog.domain] || dialog.domain) +
                " allowed until " +
                clock(Math.min(state.sessionEnd ?? Infinity, now + duration * 60)) +
                "."
              : "Timed break started."
            : "Session started.",
        dialog.type === "break" && dialog.domain && !appBreak
          ? () => invoke("open_website", { site: dialog.domain }).catch(report)
          : undefined,
        "Open site",
      )
    )
      dismiss();
  }
  const inSetup = state && (showOnboarding || (!state.ready && !state.installed && !onboardingDone));
  const guidePage = inSetup ? "Setup" : page;
  const guideNeedsUpdate = state?.needsUpdate &&
    ["Blockers", "Focus times", "Daily limits", "Groups"].includes(guidePage);
  return (
    <Theme
      appearance={appearance.mode}
      accentColor="gray"
      grayColor="gray"
      radius="medium"
      className="theme"
    >
      {challenge && (
        <Unlock
          key={challenge.requestId || challenge.id}
          prompt={challenge}
          sessionEnd={state?.sessionEnd}
          close={closeChallenge}
          submit={(answer) => act(answer)}
          busy={busy}
          error={error}
          banner={(() => {
            const st = challenge.stats || state?.stats;
            const visible = Boolean(
              st?.collectStatistics &&
                st?.metrics?.attempts &&
                st?.showAttemptWarnings,
            );
            return (
              <AttemptBanner
                compact
                sessionAttempts={st?.sessionAttempts ?? 0}
                todayAttempts={st?.todayAttempts ?? 0}
                visible={visible}
              />
            );
          })()}
        />
      )}
      {appBlocked ? (
        <main className="blocked-app" aria-labelledby="blocked-app-title">
          {access.unlockable.includes(blockedApp) && <PageGuide page="Blocked app" />}
          <div className="blocked-app-time"><Clock3 size={16} /> {appRule?.nextRuleChange
            ? "Next change " + when(appRule.nextRuleChange)
            : state.sessionEnd ? "Focus ends " + when(state.sessionEnd) : "Continuous protection"}</div>
          <div className="blocked-app-message">
            <IdentityIcon appId={blockedApp.slice(4)} />
            <h1 id="blocked-app-title" tabIndex={-1} ref={blockedHeading}>{appName(blockedApp)} can wait</h1>
            <p>{appRule?.dailyLimitExhausted ? "Daily limit reached. Access resets at midnight."
              : appRule?.winningMode === "completeBan"
                ? (appRule.winningProfileName || "Complete ban") + " is active. Timed access is unavailable."
                : "This app is on your block list for the current focus session."}</p>
            <AttemptBanner
              sessionAttempts={state?.stats?.sessionAttempts ?? 0}
              todayAttempts={state?.stats?.todayAttempts ?? 0}
              visible={Boolean(
                state?.stats?.collectStatistics &&
                  state?.stats?.metrics?.attempts &&
                  state?.stats?.showAttemptWarnings,
              )}
            />
            {error && !dialog && !challenge && <p className="error" role="alert">{error}</p>}
          </div>
          <div className="blocked-app-actions">
            <Button size="3" onClick={() => navigate("Overview")}>Back to work</Button>
            <Button size="3" variant="soft" onClick={quitBlockedApp} disabled={busy}>Quit {appName(blockedApp)}</Button>
            {access.unlockable.includes(blockedApp) && (
              <Button size="3" variant="outline" color="gray" data-guide-target="request-access" onClick={() => openDialog("break", blockedApp)} disabled={busy}>Request access</Button>
            )}
          </div>
        </main>
      ) : <div className="shell">
        <aside>
          <div className="brand">
            <img src={"icons/" + appearance.prefs.icon + ".png"} alt="" />
            <div className="brand-label">
              <div className="brand-title"><strong className="wordmark">Nomore</strong></div>
              <span className="today">{new Date((now || Date.now() / 1000) * 1000).toLocaleDateString(undefined, {
                weekday: "long", month: "short", day: "numeric",
              })}</span>
            </div>
          </div>
          <nav aria-label="Workspace">
            {pages.map(([p, I]) => (
              <button
                key={p}
                title={p}
                aria-label={p}
                aria-current={page === p ? "page" : undefined}
                onClick={() => navigate(p)}
              >
                <I />
                <span>{p}</span>
              </button>
            ))}
          </nav>
          <button
            className="settings-link"
            aria-label="Settings"
            title="Settings (⌘,)"
            aria-current={page === "Settings" ? "page" : undefined}
            onClick={() => navigate("Settings")}
          >
            <Gear />
            <span>Settings</span>
            <kbd>⌘,</kbd>
          </button>
        </aside>
        <main key={page}>
          <div className="content">
            {state && (
              <PageGuide
                key={guidePage}
                page={guidePage}
                needsUpdate={guideNeedsUpdate}
                tourStep={tourStep}
                startTour={["Overview", "Settings"].includes(guidePage) ? () => showTourStep(0) : undefined}
                advanceTour={() => showTourStep(tourStep + 1)}
                endTour={() => setTourStep(null)}
                skipTour={() => navigate("Overview")}
              />
            )}
            {state && !inSetup && page !== "Overview" && activeSessions.length > 0 && (
              <ActiveSessions sessions={activeSessions} now={liveNow} compact />
            )}
            {!state ? (
              <div role="status">{error || "Opening"}</div>
            ) : inSetup ? (
              <Onboarding
                rules={r}
                ready={ready}
                isFreshInstall={!state.ready && !state.installed && !onboardingDone}
                browserAccess={state.browserAccess}
                busy={busy}
                act={act}
                configure={configure}
                report={report}
                finish={finishOnboarding}
              />
            ) : page === "Settings" ? (
              <Settings
                rules={r} act={act}
                appearance={appearance}
                policy={state.policy}
                profilePreviews={state.profilePreviews}
                pendingEdits={state.pendingEdits}
                stats={state.stats}
                initialTab={settingsTab}
                ready={ready}
                installed={state.installed ?? ready}
                blockingSites={ready && !state.problem && state.blocked.length > 0}
                needsUpdate={state.needsUpdate}
                helperUpdateAvailable={state.helperUpdateAvailable}
                strict={strict || state.strictContinuous}
                strictRecovery={state.strictRecovery}
                browserAccess={state.browserAccess}
                onRefresh={refresh}
                onOpenBlockers={() => navigate("Blockers")}
                onOpenStatistics={() => navigate("Statistics")}
                busy={busy}
                configure={configure}
                reopenOnboarding={() => {
                  setShowOnboarding(true);
                  navigate("Overview");
                }}
                back={() => navigate(priorPage.current)}
                report={report}
              />
            ) : page === "Statistics" ? (
              <StatisticsDashboard
                state={state}
                manual={manual}
                busy={busy}
                error={error}
                clearError={() => setError("")}
                act={act}
                report={report}
                configure={configure}
                onGroups={() => navigate("Groups")}
                onBlockers={() => navigate("Blockers")}
                onPrivacy={() => {
                  setSettingsTab("Privacy");
                  navigate("Settings");
                }}
              />
            ) : page === "Working hours" ? (
              <Schedule
                rules={r}
                ready={ready}
                busy={busy}
                onSave={(schedule) =>
                  act({ type: "schedule", schedule }, "Working hours saved.")
                }
                onSaveWindows={(windows) =>
                  act({ type: "plannedWindows", windows }, "Planned social windows saved.")
                }
              />
            ) : state.needsUpdate && ["Blockers", "Focus times", "Daily limits"].includes(page) ? (
              <section>
                <header className="page-intro"><h1>{page}</h1></header>
                <div className="permission-repair" role="status">
                  <div>
                    <strong>Blocker update required</strong>
                    <p>{strict || state.strictContinuous
                      ? "You can update the helper after the strict session ends."
                      : "Update the helper to use these controls. macOS will ask for administrator approval."}</p>
                  </div>
                  <Button
                    data-guide-target="helper-update"
                    disabled={busy || strict || state.strictContinuous}
                    onClick={() => configure(true)}
                  >
                    Update blocker
                  </Button>
                </div>
              </section>
            ) : page === "Blockers" ? (
              <BlockerProfiles
                rules={r}
                profilePreviews={state.profilePreviews}
                pendingEdits={state.pendingEdits}
                act={act}
                busy={busy}
              />
            ) : page === "Focus times" ? (
              <FocusTimes
                rules={r}
                profilePreviews={state.profilePreviews}
                pendingEdits={state.pendingEdits}
                act={act}
                busy={busy}
                resolvedTargets={state.resolvedTargets}
                onStartSession={() => openDialog("focus")}
                onNavigateBlockers={() => navigate("Blockers")}
                onConfirmPending={handleConfirmPending}
                onCancelPending={handleCancelPending}
              />
            ) : page === "Daily limits" ? (
              <DailyLimits
                rules={r}
                dailyLimitsView={state.dailyLimitsView}
                browserAccess={state.browserAccess}
                act={act}
                busy={busy}
                report={report}
              />
            ) : page === "Groups" ? (
              state.needsUpdate?<Button data-guide-target="helper-update" onClick={()=>configure(true)}>Update blocker</Button>:
              <Groups state={state} busy={busy} act={act} selected={selectedGroup} setSelected={setSelectedGroup} notify={notify} check={d=>openDialog("check",d)}/>
            ) : page === "Activities" ? (
              <Activities report={report}/>
            ) : page === "Daily shelf" ? (
              <DailyShelf now={now} blocked={state.blocked} report={report}/>
            ) : (
              <>
                <section className="hero" style={{
                  "--sun-progress": progress,
                  "--sun-height": (60 + 5 * progress - 40 * daylight) + "%",
                  "--daylight": daylight,
                }}>
                  <div className="landscape" aria-hidden="true"><span className="sun-disc" /></div>
                  <div className="hero-inner">
                    {(!ready || paused || scheduled || manual) && <div className="hero-state">
                      {(paused || inPomoBreak) && ready ? (
                        <Coffee />
                      ) : pomo ? (
                        <Timer />
                      ) : scheduled ? (
                        <CalendarClock />
                      ) : (
                        <Sun />
                      )}
                      {!ready
                        ? "Mac setup"
                        : inPomoBreak && ready
                          ? `Pomodoro break · ${pomo.session} of ${pomo.sessions} done`
                          : pomo && ready
                            ? `Pomodoro · Session ${pomo.session} of ${pomo.sessions}`
                        : paused && ready
                          ? "Timed break"
                          : manual ? "Timed session" : "Scheduled focus"}
                    </div>}
                    <h1 className={pomo ? "pomo-clock" : undefined}>{title}</h1>
                    <p>{detail}</p>
                    {pomo && (
                      <div className="pomo-steps" aria-label={`Pomodoro progress: session ${pomo.session} of ${pomo.sessions}`}>
                        {Array.from({ length: pomo.sessions }, (_, idx) => {
                          const step = idx + 1;
                          const stateClass = step < pomo.session || (inPomoBreak && step === pomo.session)
                            ? "done"
                            : !inPomoBreak && step === pomo.session
                              ? "active"
                              : "";
                          return <span key={step} className={"pomo-dot " + stateClass} />;
                        })}
                      </div>
                    )}
                    <div className="hero-actions" data-guide-target="session" tabIndex={-1}>
                      {!inPomoBreak && (!active || !hasItems || access.unlockable.length > 0) && (
                        <Button disabled={busy} onClick={primary}>
                          <HeroIcon size={15} />
                          {busy && !ready ? "Connecting" : actionText}
                        </Button>
                      )}
                      {canStart && (scheduled || state.skipped) && (
                        <button disabled={busy} onClick={() => openDialog("focus")}>Start session</button>
                      )}
                      {canStart && (
                        <button
                          disabled={busy}
                          onClick={() => openDialog("pomodoro")}
                        >
                          Start Pomodoro
                        </button>
                      )}
                      {ready && scheduled && !manual && !state.continuous && !fault && !strict && (
                        <button
                          disabled={busy}
                          onClick={() => openDialog("finish")}
                        >
                          Finish early
                        </button>
                      )}
                      {ready && manual && !fault && !strict && (
                        <button
                          disabled={busy}
                          onClick={() =>
                            act({ type: "endFocus" }, pomo ? "Pomodoro ended." : "Session ended.")
                          }
                        >
                          {pomo ? "End Pomodoro" : "End session"}
                        </button>
                      )}
                    </div>
                  </div>
                </section>
                {state.needsUpdate&&<Button onClick={()=>configure(true)} disabled={busy}>Update blocker to edit groups</Button>}
                {ready && state.stats?.needsCollectionChoice && (
                  <div className="permission-repair" role="status">
                    <div>
                      <strong>Choose what statistics to keep locally</strong>
                      <p>
                        Recording is paused until you choose Keep no statistics
                        or Choose what to track. Existing history is preserved.
                      </p>
                    </div>
                    <div className="stats-actions">
                      <Button
                        size="1"
                        variant="soft"
                        disabled={busy}
                        onClick={() =>
                          act(
                            {
                              type: "statsPrefs",
                              collectionMode: "off",
                              confirmChoice: true,
                            },
                            "Local statistics kept off.",
                          )
                        }
                      >
                        Keep no statistics
                      </Button>
                      <Button
                        size="1"
                        variant="soft"
                        onClick={() => {
                          setSettingsTab("Privacy");
                          navigate("Settings");
                        }}
                      >
                        Choose what to track
                      </Button>
                    </div>
                  </div>
                )}
                {ready && state.blocked.length > 0 && state.browserAccess === false && (
                  <div className="permission-repair" role="status">
                    <div>
                      <strong>Website overlays need Accessibility permission</strong>
                      <p>System hosts blocking is active, but covering cached browser tabs requires Accessibility access.</p>
                    </div>
                    <Button size="1" variant="soft" onClick={() => invoke("open_browser_access_settings").catch(report)}>
                      Open Accessibility
                    </Button>
                  </div>
                )}
                <PendingEditsPanel
                  edits={state.pendingEdits}
                  busy={busy}
                  onConfirm={handleConfirmPending}
                  onCancel={handleCancelPending}
                />
                {activeSessions.length > 0 && (
                  <ActiveSessions sessions={activeSessions} now={liveNow} />
                )}
                {!state.needsUpdate && (
                  <ProtectionOverview state={state} sessions={activeSessions} navigate={navigate} busy={busy}
                    startProfile={canStart ? (id) => openDialog("focus", null, state, id) : null} />
                )}
                <SessionGroups state={state} accessOptions={access} active={active} busy={busy} act={act} clock={clock} onEdit={id=>{setSelectedGroup(id);navigate("Groups")}}/>
              </>
            )}
            {r &&
              feedbackContext &&
              state?.stats?.collectStatistics &&
              state?.stats?.metrics?.feedbackReasons &&
              !dialog &&
              !challenge && (
              <FeedbackPrompt
                context={feedbackContext}
                busy={busy}
                onSkip={() => setFeedbackContext(null)}
                onSubmit={async (reason) => {
                  const ctx = feedbackContext;
                  setFeedbackContext(null);
                  await act(
                    { type: "submitFeedback", context: ctx, reason },
                    "Feedback saved locally.",
                  );
                }}
              />
            )}
            {r && error && !dialog && (
              <p className="error" role="alert">
                {error}
              </p>
            )}
          </div>
        </main>
      </div>}
      <Dialog.Root
        open={!!dialog}
        onOpenChange={(v) => {
          if (!v && !busy) dismiss();
        }}
      >
        <Dialog.Content
          maxWidth="385px"
          onCloseAutoFocus={(e) => {
            e.preventDefault();
            dialogTrigger.current?.focus();
          }}
        >
          {dialog && (
            <form onSubmit={submit}>
              <div className="dialog-head">
                <Dialog.Title>
                  {
                    {
                      add: "Add a website",
                      focus: "Start session",
                      pomodoro: "Start Pomodoro",
                      uninstall: "Uninstall blocker?",
                      check: "Check " + dialog.domain,
                      finish: "Finish working early?",
                      break: dialog.domain
                        ? "Allow " + (appBreak ? appName(dialog.domain) : names[dialog.domain] || dialog.domain)
                        : "Take a break",
                    }[dialog.type]
                  }
                </Dialog.Title>
                <IconButton
                  type="button"
                  variant="ghost"
                  color="gray"
                  aria-label="Close"
                  onClick={dismiss}
                  disabled={busy}
                >
                  <Close size={16} />
                </IconButton>
              </div>
              <Dialog.Description size="2">
                {
                  {
                    add: "Enter a domain or paste a link.",
                    uninstall:
                      "Administrator approval is required. Your sites will be unblocked. Your list and working hours will be saved.",
                    focus: "How long would you like to block distractions?",
                    pomodoro: "Run alternating focus sessions and breaks with an alarm at each transition.",
                    check:
                      "Compare the blocking rule with the address macOS returns.",
                    finish: state.needsUpdate
                      ? "This control needs the updated Mac helper. Updating keeps your current session and saved hours."
                      : "Request an early finish. Repeat after 30 minutes to confirm. Your weekly schedule will continue automatically.",
                    break: dialog.domain
                      ? "Only this item will be open."
                      : "Choose how long to pause blocking.",
                  }[dialog.type]
                }
              </Dialog.Description>
              {dialog.type === "add" ? (
                <>
                  <TextField.Root
                    className="domain"
                    aria-label="Website address"
                    autoFocus
                    placeholder="example.com"
                    value={site}
                    onChange={(e) => setSite(e.target.value)}
                    spellCheck={false}
                    autoCapitalize="none"
                  />
                  <ScopePreview input={site} />
                </>
              ) : dialog.type === "check" ? (
                <WebsiteCheck
                  site={dialog.domain}
                  ready={ready}
                  expected={state?.blocked.includes(dialog.domain)}
                />
              ) : dialog.type === "pomodoro" ? (
                <div className="pomo-form">
                  <div className="pomo-mode" role="group" aria-label="Session mode">
                    <button type="button" aria-pressed={false} onClick={() => openDialog("focus")}>Single session</button>
                    <button type="button" aria-pressed={true}>Pomodoro</button>
                  </div>
                  <div className="pomo-field">
                    <span>Focus session (min)</span>
                    <div className="pomo-presets" role="group" aria-label="Focus duration">
                      {[15, 25, 45, 50].map((m) => (
                        <button key={m} type="button" aria-pressed={pomoFocus === m} onClick={() => setPomoFocus(m)}>
                          {m}m
                        </button>
                      ))}
                      <input
                        aria-label="Custom focus minutes"
                        type="number" min="1" max="120" step="1"
                        value={pomoFocus ?? ""}
                        onChange={(e) => setPomoFocus(e.target.value ? e.target.valueAsNumber : null)}
                      />
                    </div>
                  </div>
                  <div className="pomo-field">
                    <span>Break between sessions (min)</span>
                    <div className="pomo-presets" role="group" aria-label="Break duration">
                      {[5, 10, 15].map((m) => (
                        <button key={m} type="button" aria-pressed={pomoBreak === m} onClick={() => setPomoBreak(m)}>
                          {m}m
                        </button>
                      ))}
                      <input
                        aria-label="Custom break minutes"
                        type="number" min="1" max="60" step="1"
                        value={pomoBreak ?? ""}
                        onChange={(e) => setPomoBreak(e.target.value ? e.target.valueAsNumber : null)}
                      />
                    </div>
                  </div>
                  <div className="pomo-field">
                    <span>Sessions</span>
                    <div className="pomo-presets" role="group" aria-label="Number of sessions">
                      {[2, 3, 4, 6].map((n) => (
                        <button key={n} type="button" aria-pressed={pomoSessions === n} onClick={() => setPomoSessions(n)}>
                          {n}
                        </button>
                      ))}
                      <input
                        aria-label="Custom sessions"
                        type="number" min="1" max="12" step="1"
                        value={pomoSessions ?? ""}
                        onChange={(e) => setPomoSessions(e.target.value ? e.target.valueAsNumber : null)}
                      />
                    </div>
                  </div>
                  <div className="pomo-alarm-row">
                    <label>
                      <Switch
                        checked={pomoBlockRest}
                        aria-label="Keep distractions blocked during Pomodoro rests"
                        onCheckedChange={setPomoBlockRest}
                      />
                      <span>Keep distractions blocked during rests</span>
                    </label>
                  </div>
                  {manual && (
                    <label className="blocker-inline-label">
                      <input
                        type="checkbox"
                        checked={manualQueue}
                        onChange={(e) => setManualQueue(e.target.checked)}
                      />
                      <span>Queue after current manual run</span>
                    </label>
                  )}
                  <div className="pomo-alarm-row">
                    <label>
                      <Switch
                        checked={pomoAlarm}
                        aria-label="Alarm for each session and break"
                        onCheckedChange={(checked) => {
                          setPomoAlarm(checked);
                          localStorage.setItem("nomore.pomodoroAlarm", String(checked));
                        }}
                      />
                      <span>Alarm for each session &amp; break</span>
                    </label>
                    <button
                      type="button"
                      className="pomo-test-alarm"
                      onClick={() => invoke("play_pomodoro_alarm", { kind: "focus" }).catch(report)}
                    >
                      <Volume2 size={13} /> Test
                    </button>
                  </div>
                  <small className="resume-time">
                    <Clock3 size={13} />
                    {!validPomodoro
                      ? "Choose 1–120 min focus, 1–60 min breaks, and 1–12 sessions."
                      : `${pomoSessions} × ${pomoFocus} min focus · ${pomoBreak} min breaks · Ends at ${clock(now + pomoTotalSeconds)}`}
                  </small>
                </div>
              ) : (
                (dialog.type === "focus" || dialog.type === "break") && (
                  <>
                    {dialog.type === "focus" && (
                      <div className="pomo-mode" role="group" aria-label="Session mode">
                        <button type="button" aria-pressed={true}>Single session</button>
                        <button type="button" aria-pressed={false} onClick={() => openDialog("pomodoro")}>Pomodoro</button>
                      </div>
                    )}
                    {dialog.type === "break" && !dialog.fixedSite && (
                      <label className="break-scope">
                        Allow access to
                        <Select.Root
                          value={dialog.domain || "all-sites"}
                          onValueChange={(v) =>
                            setDialog({
                              ...dialog,
                              domain: v === "all-sites" ? null : v,
                            })
                          }
                        >
                          <Select.Trigger aria-label="Target to allow" />
                          <Select.Content position="popper">
                            {access.unlockable.filter((key) => !key.startsWith("app:")).map((d) => (
                              <Select.Item key={d} value={d}>
                                {names[d] || d}
                              </Select.Item>
                            ))}
                            {access.unlockable.filter((key) => key.startsWith("app:")).map((k) => (
                              <Select.Item key={k} value={k}>
                                {appName(k)} (app)
                              </Select.Item>
                            ))}
                            {access.whole && (
                              <Select.Item value="all-sites">
                                All session groups (whole-session break)
                              </Select.Item>
                            )}
                          </Select.Content>
                        </Select.Root>
                      </label>
                    )}
                    {dialog.type === "break" &&
                      state?.stats?.collectStatistics &&
                      state?.stats?.metrics?.quickReturns &&
                      state.stats.lastGrantEndedAt &&
                      now >= state.stats.lastGrantEndedAt &&
                      now - state.stats.lastGrantEndedAt <= 300 && (
                        <p className="unlock-note" role="status">
                          Your previous break ended at{" "}
                          {clock(state.stats.lastGrantEndedAt)} (
                          {Math.max(1, Math.round((now - state.stats.lastGrantEndedAt) / 60))}{" "}
                          min ago).
                        </p>
                      )}
                    <div className="durations" role="group" aria-label="Duration">
                      {(dialog.type === "focus"
                        ? [15, 25, 45, 60]
                        : [2, 5, 10]
                      ).map((m) => (
                        <button
                          type="button"
                          aria-pressed={!customDuration && duration === m}
                          key={m}
                          onClick={() => { setCustomDuration(false); setDuration(m); }}
                        >
                          {m} min
                        </button>
                      ))}
                      {dialog.type === "focus" && (
                        <button type="button" aria-pressed={customDuration}
                          onClick={() => setCustomDuration(true)}>Custom</button>
                      )}
                    </div>
                    {dialog.type === "focus" && customDuration && <label className="custom-duration">
                      Minutes
                      <input type="number" min="1" max="240" step="1" required
                        autoFocus value={duration ?? ""} onFocus={e => e.target.select()}
                        onChange={e => setDuration(e.target.value ? e.target.valueAsNumber : null)} />
                    </label>}
                    {dialog.type === "focus" && manual && (
                      <div className="manual-session-opts">
                        <label className="blocker-inline-label">
                          <input
                            type="checkbox"
                            checked={manualQueue}
                            onChange={(e) => setManualQueue(e.target.checked)}
                          />
                          <span>Queue after current manual run</span>
                        </label>
                      </div>
                    )}
                    <small className="resume-time">
                      <Clock3 size={13} />
                      {!validDuration
                        ? "Choose 1–240 minutes."
                        : dialog.type === "focus"
                          ? "Session ends at " + clock(now + duration * 60)
                          : durationBlocked
                          ? "Timed access is no longer available."
                          : state.sessionEnd && now + duration * 60 >= state.sessionEnd
                            ? "Projected return: session ends at " +
                              clock(state.sessionEnd) +
                              " (starts after confirmation)."
                            : "Projected return: blocking resumes around " +
                              clock(now + duration * 60) +
                              " (clock starts after confirmation)."}
                    </small>
                  </>
                )
              )}
              {(dialog.type === "focus" || dialog.type === "pomodoro") && (
                <fieldset className="session-group-picker">
                  <legend>Groups for this session</legend>
                  <div>
                    {r.groups.filter((g) => g.sites.length || g.apps.length).map((g) => (
                      <label key={g.id}>
                        <input type="checkbox" checked={manualGroupIds.includes(g.id)}
                          onChange={(e) => setManualGroupIds(e.target.checked
                            ? [...manualGroupIds, g.id] : manualGroupIds.filter((id) => id !== g.id))} />
                        {g.name}
                      </label>
                    ))}
                  </div>
                  <small>{!manualGroupIds.length ? "Choose at least one group."
                    : "Existing schedules stay on. Complete bans override reducers."}</small>
                </fieldset>
              )}
              {error && (
                <p className="error" role="alert">
                  {error}
                </p>
              )}
              {(() => {
                const isSessionStart =
                  dialog.type === "focus" || dialog.type === "pomodoro";
                const availProfiles = (r?.profiles || []).filter(
                  (p) => !p.archived,
                );
                const selectedProfileObj = availProfiles.find(
                  (p) => p.id === manualProfileId,
                );
                const selectedSummary = selectedProfileObj
                  ? selectedProfileObj.mode === "completeBan"
                    ? "Complete ban"
                    : state?.profilePreviews?.[selectedProfileObj.id]?.summary ||
                      "Reducer"
                  : null;
                const missingProfile = isSessionStart && !selectedProfileObj;
                return (
                  <div
                    className={
                      "dialog-foot" + (isSessionStart ? " with-profile" : "")
                    }
                  >
                    {isSessionStart && (
                      <div className="dialog-profile-slot">
                        {availProfiles.length > 0 ? (
                          <label className="dialog-profile-picker">
                            <span>Blocker profile *</span>
                            <select
                              aria-label={
                                dialog.type === "pomodoro"
                                  ? "Pomodoro blocker profile"
                                  : "Session blocker profile"
                              }
                              required
                              value={manualProfileId}
                              onChange={(e) =>
                                setManualProfileId(e.target.value)
                              }
                            >
                              <option value="">Choose a profile…</option>
                              {availProfiles.map((p) => (
                                <option key={p.id} value={p.id}>
                                  {p.name}
                                </option>
                              ))}
                            </select>
                          </label>
                        ) : (
                          <Button
                            type="button"
                            size="1"
                            variant="soft"
                            onClick={() => {
                              dismiss();
                              navigate("Blockers");
                            }}
                          >
                            Create a blocker profile
                          </Button>
                        )}
                        <small className="dialog-profile-hint">
                          {selectedSummary ||
                            (availProfiles.length > 0
                              ? "Required to start."
                              : "No profiles available yet.")}
                        </small>
                      </div>
                    )}
                    <div className="dialog-foot-actions">
                      {dialog.type !== "check" && (
                        <Button
                          type="button"
                          variant="soft"
                          color="gray"
                          onClick={dismiss}
                          disabled={busy}
                        >
                          Cancel
                        </Button>
                      )}
                      <Button
                        disabled={
                          busy ||
                          (dialog.type === "add" && !site.trim()) ||
                          durationBlocked ||
                          missingProfile ||
                          (isSessionStart && !manualGroupIds.length) ||
                          (dialog.type === "finish" && !scheduled)
                        }
                      >
                        {{
                          add: "Add website",
                          focus: "Start session",
                          pomodoro: "Start Pomodoro",
                          uninstall: "Uninstall",
                          finish: state.needsUpdate
                            ? "Update blocker"
                            : "Finish early",
                          check: "Done",
                          break:
                            dialog.domain && validDuration
                              ? "Allow for " + duration + " min"
                              : "Start break",
                        }[dialog.type]}
                      </Button>
                    </div>
                  </div>
                );
              })()}
            </form>
          )}
        </Dialog.Content>
      </Dialog.Root>
      {protectedPrompt && (
        <ProtectedEditDialog
          prompt={protectedPrompt}
          busy={busy}
          onChoice={handleProtectedChoice}
        />
      )}
      {toast && (
        <div className="toast" role="status">
          <Check size={14} />
          {toast.message}
          {toast.undo && (
            <button
              onClick={() => {
                const undo = toast.undo;
                setToast(null);
                undo();
              }}
            >
              {toast.label}
            </button>
          )}
        </div>
      )}
    </Theme>
  );
}
createRoot(document.getElementById("root")).render(window.nomoreWebsiteOverlay ? <WebsiteOverlay /> : <App />);
