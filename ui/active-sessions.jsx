import React from "react";
import { CalendarClock, Clock3, Coffee, Timer } from "lucide-react";
import {
  formatSessionEnd,
  formatSessionTimer,
  isTimerSession,
  resolveTargetLabel,
} from "./active-sessions.mjs";

function SessionIcon({ session }) {
  if (session.paused) return <Coffee size={14} aria-hidden="true" />;
  if (session.kind === "pomodoro") return <Timer size={14} aria-hidden="true" />;
  if (session.kind === "schedule") return <CalendarClock size={14} aria-hidden="true" />;
  return <Clock3 size={14} aria-hidden="true" />;
}

function SessionEnding({ end, now, compact }) {
  if (end === null || end === undefined) {
    return (
      <div className="active-session-end">
        {!compact && <small>Status</small>}
        <span className="active-session-time ongoing">Ongoing</span>
      </div>
    );
  }
  const timer = isTimerSession(end, now);
  if (timer) {
    const text = formatSessionTimer(end - now);
    return (
      <div className="active-session-end" aria-label={`Ends in ${text}`}>
        {!compact && <small>Ends in</small>}
        <span className="active-session-time countdown">
          <Clock3 size={compact ? 11 : 12} aria-hidden="true" />
          {text}
        </span>
      </div>
    );
  }
  const text = formatSessionEnd(end, now);
  return (
    <div className="active-session-end" aria-label={`Ends ${text}`}>
      {!compact && <small>Ends</small>}
      <span className="active-session-time datetime">
        <CalendarClock size={compact ? 11 : 12} aria-hidden="true" />
        {text}
      </span>
    </div>
  );
}

export function ActiveSessions({ sessions, now, compact = false }) {
  if (!sessions || sessions.length === 0) return null;

  if (compact) {
    return (
      <section
        className="active-sessions active-sessions-compact"
        aria-label="Active sessions"
      >
        <span className="active-sessions-compact-label">Active sessions</span>
        <div className="active-sessions-chips">
          {sessions.map((session) => (
            <div
              key={session.id}
              className={"active-session-chip" + (session.paused ? " paused" : "")}
              title={session.meta ? `${session.name} · ${session.meta}` : session.name}
            >
              <SessionIcon session={session} />
              <strong className="active-session-name">{session.name}</strong>
              <span className="active-session-sep" aria-hidden="true">·</span>
              <SessionEnding end={session.end} now={now} compact />
            </div>
          ))}
        </div>
      </section>
    );
  }

  return (
    <section className="active-sessions" aria-label="Active sessions">
      <div className="section-head">
        <h2>
          Active sessions <span className="count">{sessions.length}</span>
        </h2>
      </div>
      <div className="panel active-sessions-list">
        {sessions.map((session) => (
          <div
            key={session.id}
            className={"active-session-row" + (session.paused ? " paused" : "")}
          >
            <span className="active-session-icon">
              <SessionIcon session={session} />
            </span>
            <div className="active-session-info">
              <strong className="active-session-name">{session.name}</strong>
              {session.meta && <small>{session.meta}</small>}
            </div>
            <SessionEnding end={session.end} now={now} />
          </div>
        ))}
      </div>
    </section>
  );
}

export function ProtectionOverview({ state, sessions, navigate, startProfile, busy }) {
  const { rules, dailyLimitsView = [] } = state;
  const profiles = rules.profiles?.filter((p) => !p.archived) || [];
  const schedules = (rules.focusTimes || []).filter((ft) =>
    !sessions.some((session) => session.id === `ft:${ft.id}`),
  );
  const limits = rules.dailyLimits || [];
  function heading(title, page) {
    return (
      <div className="section-head">
        <h2>{title}</h2>
        <button className="text-action" onClick={() => navigate(page)}>Manage {page.toLowerCase()}</button>
      </div>
    );
  }
  return (
    <div className="protection-overview">
      <section>
        {heading("Blocker profiles", "Blockers")}
        <div className="panel">
          {profiles.map((p) => (
            <div className="protection-row" key={p.id}>
              <div>
                <strong>{p.name}</strong>
                <small>{p.mode === "completeBan" ? "Complete ban" :
                  state.profilePreviews?.[p.id]?.totalMinimumSecs
                    ? `Reducer · ${state.profilePreviews[p.id].totalMinimumSecs}s minimum` : "Reducer"}</small>
              </div>
              {startProfile && (
                <button className="text-action" aria-label={`Start with ${p.name}`}
                  disabled={busy} onClick={() => startProfile(p.id)}>Start</button>
              )}
            </div>
          ))}
          {!profiles.length && <div className="protection-row">No saved profiles</div>}
        </div>
      </section>
      <section>
        {heading("Focus times", "Focus times")}
        <div className="panel">
          {schedules.map((ft) => (
            <div className="protection-row" key={ft.id}>
              <div>
                <strong>{ft.name}</strong>
                <small>{ft.assignments.map(({ groupId, profileId }) => [
                  rules.groups.find((g) => g.id === groupId)?.name,
                  rules.profiles.find((p) => p.id === profileId)?.name,
                ].filter(Boolean).join(" — ")).join(" · ")}</small>
              </div>
              <small>{!ft.enabled ? "Off" : ft.paused ? "Paused" : ft.skippedUntil > state.now ? "Skipped" : "Scheduled"}</small>
            </div>
          ))}
          {!schedules.length && <div className="protection-row">
            {rules.focusTimes?.length ? "All schedules are active" : "No scheduled focus times"}
          </div>}
        </div>
      </section>
      {limits.length > 0 && <section>
        {heading("Daily limits", "Daily limits")}
        <div className="panel">
          {limits.map((limit) => {
            const view = dailyLimitsView.find((v) => v.id === limit.id);
            return (
              <div className="protection-row" key={limit.id}>
                <strong>{resolveTargetLabel(limit.target, rules)}</strong>
                <small>{!limit.enabled ? "Off" : view?.exhausted ? "Limit reached" :
                  `${limit.limitMinutes} min per day`}</small>
              </div>
            );
          })}
        </div>
      </section>}
    </div>
  );
}
