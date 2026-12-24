import React, { useEffect, useRef, useState } from "react";
import { Button, Dialog } from "@radix-ui/themes";
import { ChevronDown, Settings2, ShieldPlus } from "lucide-react";
import { invoke } from "./settings";
import { ExportFlowPanel } from "./statistics";
import "./statistics-dashboard.css";

const DAY_NAMES = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];
const MODES = [
  { label: "Without app protection", style: "without" },
  { label: "With app protection", style: "with" },
];

const localDate = (key) => new Date(key + "T12:00:00");
const count = (value) => value.toLocaleString();
const visits = (value) => count(value) + (value === 1 ? " visit" : " visits");
const hourLabel = (hour) => new Date(2000, 0, 1, hour).toLocaleTimeString(undefined, { hour: "numeric" });

function duration(ms) {
  if (ms === 0) return "0 min";
  const minutes = Math.floor(ms / 60_000);
  if (!minutes) return "<1 min";
  const hours = Math.floor(minutes / 60);
  return hours ? `${hours}h ${minutes % 60}m` : `${minutes} min`;
}

function usageRate(mode) {
  return mode?.observedMs ? 60 * mode.appMs / mode.observedMs : null;
}

function rateLabel(value) {
  return value == null ? "—" : value > 0 && value < 0.1 ? "<0.1" : value.toFixed(1);
}

function appLabel(key) {
  return key.slice(4).split(".").at(-1).replace(/^./, (letter) => letter.toUpperCase());
}

function configuredApps(rules) {
  const apps = new Map();
  for (const limit of rules.dailyLimits ?? []) {
    if (limit.enabled && limit.target.startsWith("app:")) {
      apps.set(limit.target.toLowerCase(), { target: limit.target, name: appLabel(limit.target) });
    }
  }
  for (const group of rules.groups ?? []) {
    for (const app of group.apps ?? []) {
      const target = "app:" + app.id;
      apps.set(target.toLowerCase(), { target, name: app.name });
    }
  }
  apps.delete("app:io.github.rezayov.nomore");
  apps.delete("app:com.apple.finder");
  return apps;
}

function hoursByWeekday(days) {
  const rows = DAY_NAMES.map(() => Array(24).fill(0));
  for (const day of days) {
    const weekday = (localDate(day.date).getDay() + 6) % 7;
    day.hours.forEach((value, hour) => { rows[weekday][hour] += value; });
  }
  return rows;
}

function SectionHeading({ title, children }) {
  return (
    <div className="insight-heading">
      <h2>{title}</h2>
      {children && <p>{children}</p>}
    </div>
  );
}

function TimeMap({ rows }) {
  const highest = Math.max(...rows.flat());
  const grid = useRef(null);
  const [picked, setPicked] = useState(null);
  const peakIndex = rows.flat().indexOf(highest);
  const selected = picked ?? peakIndex;
  const [selectedDay, selectedHour] = [Math.floor(selected / 24), selected % 24];

  function move(e, day, hour) {
    const delta = { ArrowLeft: -1, ArrowRight: 1, ArrowUp: -24, ArrowDown: 24 }[e.key];
    if (delta == null) return;
    e.preventDefault();
    const target = Math.min(167, Math.max(0, day * 24 + hour + delta));
    grid.current.querySelector(`[data-hour-index="${target}"]`)?.focus();
  }

  return (
    <section className="insight-panel">
      <SectionHeading title="When you use your apps">
        Foreground visits by weekday and hour, in local time.
      </SectionHeading>
      {highest > 0 ? (
        <>
          <div className="insight-heat-scroll">
            <div className="insight-heat" ref={grid} role="group" aria-label="App visits by weekday and hour">
              <div className="insight-heat-hours" aria-hidden="true">
                {[0, 6, 12, 18].map((hour) => (
                  <span key={hour} style={{ gridColumn: hour + 2 }}>{hourLabel(hour)}</span>
                ))}
              </div>
              {rows.map((row, day) => (
                <div className="insight-heat-row" key={DAY_NAMES[day]}>
                  <span>{DAY_NAMES[day].slice(0, 3)}</span>
                  {row.map((value, hour) => {
                    const index = day * 24 + hour;
                    const level = value ? Math.ceil(4 * Math.sqrt(value / highest)) : 0;
                    const label = `${DAY_NAMES[day]}, ${hourLabel(hour)}, ${visits(value)}`;
                    return (
                      <button
                        key={hour}
                        type="button"
                        className={index === selected ? "is-selected" : undefined}
                        data-hour-index={index}
                        data-level={level}
                        tabIndex={index === selected ? 0 : -1}
                        aria-label={label}
                        title={label}
                        onFocus={() => setPicked(index)}
                        onClick={() => setPicked(index)}
                        onKeyDown={(e) => move(e, day, hour)}
                      />
                    );
                  })}
                </div>
              ))}
            </div>
          </div>
          <div className="insight-heat-footer">
            <span>{DAY_NAMES[selectedDay]} at {hourLabel(selectedHour)} <strong>{visits(rows[selectedDay][selectedHour])}</strong></span>
            <div className="insight-heat-key" aria-label="Color intensity represents recorded visits">
              <span>Fewer</span>
              {[0, 1, 2, 3, 4].map((level) => <i key={level} data-level={level} />)}
              <span>More</span>
            </div>
          </div>
        </>
      ) : <p className="insight-empty">The time map fills in as you visit tracked apps.</p>}
    </section>
  );
}

function Comparison({ comparison }) {
  const rates = comparison.map(usageRate);
  const both = rates.every((rate) => rate != null);
  const difference = both ? rates[1] - rates[0] : null;
  const max = Math.max(5, 5 * Math.ceil(Math.max(...rates) / 5));
  return (
    <section className="insight-panel insight-comparison">
      <SectionHeading title="With and without app protection">
        Minutes in tracked apps per active hour on your Mac.
      </SectionHeading>
      <div className="insight-compare-rows">
        {MODES.map(({ label, style }, i) => (
          <div key={style} className={`insight-compare-row mode-${style}`}>
            <div className="insight-compare-label"><i />{label}</div>
            <div className="insight-bar-track" aria-hidden="true">
              {rates[i] != null && <span style={{ width: `${100 * rates[i] / max}%` }} />}
            </div>
            <strong>{rateLabel(rates[i])}{rates[i] != null && <small> min/h</small>}</strong>
            <span>{comparison[i].observedMs ? `${duration(comparison[i].observedMs)} observed` : "No active time recorded"}</span>
          </div>
        ))}
      </div>
      <p className="insight-difference">
        {both
          ? Math.abs(difference) < 0.05
            ? "Usage was about the same in both conditions."
            : `${rateLabel(Math.abs(difference))} min/h ${difference < 0 ? "less" : "more"} with app protection.`
          : "The difference appears after Nomore observes active time in both conditions."}
      </p>
    </section>
  );
}

function DailyUsage({ days }) {
  const max = Math.max(1, ...days.map(({ comparison }) => comparison[0].appMs + comparison[1].appMs));
  const [selected, setSelected] = useState(null);
  const current = days.find((day) => day.date === selected) ?? days.at(-1);
  const dateLabel = (date) => localDate(date).toLocaleDateString(undefined, { month: "short", day: "numeric" });
  return (
    <section className="insight-panel">
      <SectionHeading title="Daily app time">
        Estimated foreground time in your tracked apps.
      </SectionHeading>
      <div className="insight-columns" role="group" aria-label="Daily app time" style={{ "--day-count": days.length }}>
        {days.map(({ date, comparison }, i) => {
          const values = comparison.map((mode) => mode.observedMs ? duration(mode.appMs) : "no observation");
          const label = `${dateLabel(date)}, ${values[0]} without app protection, ${values[1]} with app protection`;
          return (
            <button type="button" key={date} title={label} aria-label={label}
              aria-pressed={current.date === date} onClick={() => setSelected(date)}>
              <span className="insight-column" aria-hidden="true">
                {comparison.map((mode, index) => (
                  <span key={index} className={`mode-${MODES[index].style}`} style={{ height: `${100 * mode.appMs / max}%` }} />
                ))}
              </span>
              <span className="insight-column-date" aria-hidden="true">
                {(days.length === 7 || i % 7 === 0 || i === days.length - 1) && localDate(date).getDate()}
              </span>
            </button>
          );
        })}
      </div>
      <div className="insight-daily-readout">
        <strong>{dateLabel(current.date)}</strong>
        {MODES.map(({ label, style }, i) => (
          <span key={style} className={`mode-${style}`}>
            <i />{label} <strong>{current.comparison[i].observedMs ? duration(current.comparison[i].appMs) : "—"}</strong>
          </span>
        ))}
      </div>
    </section>
  );
}

function CompleteBan({ onOpenChange, target, apps, profiles, manual, busy, error, act, onGroups, onBlockers }) {
  const currentTarget = apps.get(target)?.target ?? apps.values().next().value?.target ?? "";
  const [app, setApp] = useState(currentTarget);
  const [minutes, setMinutes] = useState(25);
  const profile = profiles.find((p) => p.mode === "completeBan" && !p.archived);

  async function submit(event) {
    event.preventDefault();
    const chosen = apps.get(app.toLowerCase());
    if (!profile || !chosen || manual || busy) return;
    const ok = await act({
      type: "startManualSession",
      kind: "quickCompleteBan",
      profileId: profile.id,
      groupIds: [],
      targets: [chosen.target],
      minutes,
    }, `Complete ban started for ${chosen.name}.`);
    if (ok) onOpenChange(false);
  }

  return (
    <Dialog.Root open onOpenChange={onOpenChange}>
      <Dialog.Content maxWidth="430px">
        <Dialog.Title>Start a Complete ban</Dialog.Title>
        <Dialog.Description size="2" color="gray">
          Block one app for a set time. Complete bans offer no temporary unlocks.
        </Dialog.Description>
        <form className="insight-ban-form" onSubmit={submit}>
          {manual ? <p>Finish your current manual session first.</p> : !apps.size ? (
            <p>Add an app to a group or set a daily limit to use this shortcut.</p>
          ) : !profile ? <p>Create a Complete ban profile to use this shortcut.</p> : (
            <>
              <label>
                App
                <select value={app} onChange={(e) => setApp(e.target.value)}>
                  {Array.from(apps.values(), ({ target, name }) => <option value={target} key={target}>{name}</option>)}
                </select>
              </label>
              <label>
                Duration
                <select value={minutes} onChange={(e) => setMinutes(Number(e.target.value))}>
                  {[15, 25, 30, 60].map((value) => <option value={value} key={value}>{value} minutes</option>)}
                </select>
              </label>
            </>
          )}
          {error && <p className="error" role="alert">{error}</p>}
          <div className="unlock-actions">
            <Dialog.Close><Button type="button" variant="soft" color="gray" disabled={busy}>Cancel</Button></Dialog.Close>
            {!manual && (!apps.size
              ? <Button type="button" onClick={onGroups}>Open Groups</Button>
              : !profile
                ? <Button type="button" onClick={onBlockers}>Open Blockers</Button>
                : <Button type="submit" disabled={busy}>Start ban</Button>)}
          </div>
        </form>
      </Dialog.Content>
    </Dialog.Root>
  );
}

function FocusPatterns({ weekly }) {
  const signals = [
    ["Quick returns", "quickReturns", "Unlock requests made within five minutes of a break ending."],
    ["Early session ends", "earlySessionEnds", "Focus or Pomodoro sessions ended early."],
    ["Disabled limits", "disabledLimits", "Protection rules turned off or removed."],
    ["Unlock attempts", "acceptedRequests", "Accepted requests for a temporary unlock."],
  ].filter(([, key]) => weekly.some((day) => day[key] != null));
  if (!signals.length) return null;
  return (
    <section className="insight-panel">
      <SectionHeading title="Focus interruptions">Recorded events over the last 7 days.</SectionHeading>
      <dl className="insight-signals">
        {signals.map(([label, key, detail]) => (
          <div key={key}>
            <dt>{label}<small>{detail}</small></dt>
            <dd>{count(weekly.reduce((sum, day) => sum + (day[key] ?? 0), 0))}</dd>
          </div>
        ))}
      </dl>
    </section>
  );
}

export function StatisticsDashboard({ state, manual, busy, error, act, report, configure, onGroups, onBlockers, onPrivacy, clearError }) {
  const { stats, rules, ready, needsUpdate } = state;
  const [range, setRange] = useState(7);
  const [summary, setSummary] = useState(null);
  const [ban, setBan] = useState(null);
  const [loadError, setLoadError] = useState(false);
  const apps = configuredApps(rules);
  const supported = typeof stats?.metrics?.appUsage === "boolean" && !needsUpdate;
  const recording = Boolean(ready && supported && stats?.collectStatistics && stats?.metrics?.appUsage);
  const saved = Boolean(stats?.savedMetrics?.appUsage);
  const reviewTracking = stats?.paused || Object.entries(stats?.metrics ?? {})
    .some(([metric, enabled]) => metric !== "appUsage" && enabled);
  const revision = stats?.privacyRevision;
  const canLoad = ready && supported && (saved || recording);
  const usage = canLoad && summary?.range === range && summary?.revision === revision ? summary.value : null;
  const rows = usage ? hoursByWeekday(usage.days) : [];
  const top = usage?.apps[0];
  const peak = rows.flat().indexOf(Math.max(...rows.flat()));
  const comparison = usage?.comparison;
  const activeMs = comparison?.reduce((sum, mode) => sum + mode.observedMs, 0) ?? 0;
  const appMs = comparison?.reduce((sum, mode) => sum + mode.appMs, 0) ?? 0;
  const hasData = Boolean(activeMs || top);
  const allowBan = ready && supported && !state.problem;
  const name = (key) => apps.get(key)?.name || appLabel(key);

  useEffect(() => {
    if (!canLoad) return;
    let live = true;
    let loading = false;
    async function load() {
      if (loading || document.hidden) return;
      loading = true;
      try {
        const { usage } = await invoke("focus_request", { action: { type: "appUsageSummary", days: range } });
        if (live) {
          if (!usage) throw new Error("App usage summary is unavailable.");
          setSummary({ value: usage, range, revision });
          setLoadError(false);
        }
      } catch {
        if (live) setLoadError(true);
      } finally {
        loading = false;
      }
    }
    let timer;
    function updateVisibility() {
      clearInterval(timer);
      if (document.hidden) return;
      load();
      if (recording) timer = setInterval(load, 10_000);
    }
    updateVisibility();
    window.addEventListener("focus", load);
    document.addEventListener("visibilitychange", updateVisibility);
    return () => {
      live = false;
      clearInterval(timer);
      window.removeEventListener("focus", load);
      document.removeEventListener("visibilitychange", updateVisibility);
    };
  }, [canLoad, recording, range, revision]);

  function openBan(e, target) {
    clearError();
    setBan({ target, trigger: e.currentTarget });
  }

  function enableTracking() {
    return act({
      type: "statsPrefs",
      collectionMode: "custom",
      confirmChoice: true,
      paused: false,
      metrics: { appUsage: true },
    }, "Foreground app usage enabled.");
  }

  return (
    <div className="insights">
      <header className="insight-header">
        <div>
          <h1>Statistics</h1>
          <p>See when you reach for apps and how your usage changes with protection.</p>
        </div>
        <div className="insight-actions">
          <Button size="2" variant="soft" color="gray" onClick={onPrivacy}><Settings2 size={15} /> Privacy</Button>
          <Button size="2" onClick={(e) => openBan(e, null)} disabled={!allowBan || busy}>
            <ShieldPlus size={16} /> Complete ban
          </Button>
        </div>
      </header>

      <div className="insight-toolbar">
        <div className="insight-range" role="group" aria-label="App statistics period">
          {[7, 28].map((days) => (
            <button key={days} type="button" aria-pressed={days === range} onClick={() => setRange(days)}>Last {days} days</button>
          ))}
        </div>
        <span className="insight-status" data-recording={recording}><i />{recording
          ? apps.size ? "Recording on this Mac" : "Waiting for apps to track"
          : stats?.paused ? "Recording paused" : "App usage tracking off"}</span>
      </div>

      {!ready || !supported ? (
        <div className="insight-empty-state">
          <h2>{ready ? "Update the blocker to track app usage" : "Connect the blocker to see app usage"}</h2>
          <Button size="2" variant="soft" disabled={busy} onClick={() => configure(true)}>{ready ? "Update blocker" : "Connect blocker"}</Button>
        </div>
      ) : !recording && !saved ? (
        <div className="insight-empty-state">
          <h2>Start tracking app usage</h2>
          <p>Nomore keeps visits and estimated foreground time for apps in your Groups and enabled Daily limits for up to 28 days on this Mac.</p>
          <Button size="2" onClick={reviewTracking ? onPrivacy : enableTracking} disabled={busy}>
            {reviewTracking ? "Review tracking settings" : "Track app usage"}
          </Button>
        </div>
      ) : loadError && !usage ? (
        <p className="insight-empty-state" role="status">App usage could not load. Nomore will try again shortly.</p>
      ) : !usage ? (
        <p className="insight-empty-state" role="status">Loading app usage…</p>
      ) : !hasData ? (
        <div className="insight-empty-state">
          <h2>{apps.size ? "No app usage recorded in this period" : "Choose apps to track"}</h2>
          <p>{apps.size ? "Use your Mac as usual while Nomore runs. Visits and active time will appear here as they’re recorded." : "Add an app to a group or set an app daily limit to include it in these statistics."}</p>
          {!apps.size && <Button size="2" variant="soft" onClick={onGroups}>Open Groups</Button>}
        </div>
      ) : (
        <>
          <dl className="insight-highlights">
            <div><dt>Most visited app</dt><dd>{top ? name(top.target) : "—"}</dd><small>{top ? visits(top.visits) : "No recorded visits"}</small></div>
            <div><dt>Busiest time</dt><dd>{top ? hourLabel(peak % 24) : "—"}</dd><small>{top ? DAY_NAMES[Math.floor(peak / 24)] : "No recorded visits"}</small></div>
            <div><dt>Time in tracked apps</dt><dd>{duration(appMs)}</dd><small>{duration(activeMs)} of active time observed</small></div>
          </dl>

          <TimeMap key={range} rows={rows} />
          <Comparison comparison={comparison} />

          {top && <section className="insight-panel">
            <SectionHeading title="Apps you return to most">Ranked by foreground visits, then time spent.</SectionHeading>
            <ol className="insight-ranking">
              {usage.apps.map((app) => (
                <li key={app.target}>
                  <span className="insight-app-name">{name(app.target)}</span>
                  <span className="insight-rank-bar" aria-hidden="true"><i style={{ width: `${100 * app.visits / top.visits}%` }} /></span>
                  <span className="insight-app-usage"><strong>{visits(app.visits)}</strong><small>{duration(app.foregroundMs)}</small></span>
                  {apps.has(app.target) && <Button className="insight-app-action" size="1" variant="ghost" color="gray" disabled={!allowBan || busy} onClick={(e) => openBan(e, app.target)} aria-label={`Complete ban for ${name(app.target)}`}><ShieldPlus size={15} /></Button>}
                </li>
              ))}
            </ol>
          </section>}
          <DailyUsage key={range} days={usage.days} />
          <details className="insight-details">
            <summary>How app usage is measured <ChevronDown size={16} /></summary>
            <p>A visit is a switch to a tracked app, or the first time Nomore observes it in the foreground. Nomore estimates time from foreground samples while it runs, and skips locked, sleeping, and idle periods. It tracks apps in your Groups and enabled Daily limits.</p>
            <p>App protection starts when Nomore applies a blocking rule to an app and includes temporary unlocks during that rule. The comparison uses minutes per active hour to account for different observation times. Your routine can also affect the difference.</p>
          </details>
        </>
      )}

      <FocusPatterns weekly={stats?.weekly ?? []} />
      <details className="insight-details insight-report">
        <summary>Prepare a research report <ChevronDown size={16} /></summary>
        <ExportFlowPanel kind="developerReport" stats={stats} ready={ready} busy={busy} report={report} />
      </details>

      {ban && <CompleteBan onOpenChange={(open) => {
        if (!open && !busy) {
          setBan(null);
          requestAnimationFrame(() => ban.trigger.focus());
        }
      }} target={ban.target} apps={apps} profiles={rules.profiles ?? []} manual={manual} busy={busy}
        error={error} act={act} onGroups={onGroups} onBlockers={onBlockers} />}
    </div>
  );
}
