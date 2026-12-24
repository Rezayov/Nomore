export const DAY_SECONDS = 24 * 60 * 60;
const LOOKAHEAD_MINUTES = 8 * 1440;

export function formatSessionTimer(seconds) {
  const s = Math.max(0, Math.ceil(seconds));
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const sec = s % 60;
  return h > 0
    ? `${h}:${String(m).padStart(2, "0")}:${String(sec).padStart(2, "0")}`
    : `${String(m).padStart(2, "0")}:${String(sec).padStart(2, "0")}`;
}

export function formatSessionEnd(endTs, nowTs = Math.floor(Date.now() / 1000)) {
  const endDate = new Date(endTs * 1000);
  const nowDate = new Date(nowTs * 1000);
  const sameYear = endDate.getFullYear() === nowDate.getFullYear();
  return new Intl.DateTimeFormat(undefined, {
    weekday: "short",
    month: "short",
    day: "numeric",
    ...(sameYear ? {} : { year: "numeric" }),
    hour: "numeric",
    minute: "2-digit",
  }).format(endDate);
}

export function isTimerSession(endTs, nowTs) {
  if (typeof endTs !== "number" || !Number.isFinite(endTs)) return false;
  const remaining = endTs - nowTs;
  return remaining > 0 && remaining < DAY_SECONDS;
}

function exclusionMatches(ex, groupId, strictMode) {
  if (ex.fromPlannedWindow && strictMode) return false;
  if (!ex.groupIds) return true;
  return ex.groupIds.includes(groupId);
}

export function focusTimeCalendarCoversGroup(ft, groupId, date, strictMode = false) {
  if (!ft?.enabled || ft.paused || !Array.isArray(ft.days) || ft.days.length !== 7) {
    return false;
  }
  if (!Array.isArray(ft.assignments) || !ft.assignments.some((a) => a.groupId === groupId)) {
    return false;
  }

  const weekday = (date.getDay() + 6) % 7; // 0 = Monday .. 6 = Sunday
  const prevWeekday = (weekday + 6) % 7;
  const minute = date.getHours() * 60 + date.getMinutes();

  const day = ft.days[weekday];
  const prevDay = ft.days[prevWeekday];

  const inToday =
    Boolean(day?.enabled) &&
    (Boolean(day.allDay) ||
      (day.ranges || []).some((r) =>
        r.start < r.end
          ? minute >= r.start && minute < r.end
          : r.end < r.start
            ? minute >= r.start
            : false,
      ));

  const inPrevOvernight =
    Boolean(prevDay?.enabled) &&
    !prevDay.allDay &&
    (prevDay.ranges || []).some((r) => r.end < r.start && minute < r.end);

  if (!inToday && !inPrevOvernight) return false;

  const excludedToday = (day.exclusions || []).some(
    (ex) =>
      exclusionMatches(ex, groupId, strictMode) &&
      ex.start < ex.end &&
      minute >= ex.start &&
      minute < ex.end,
  );
  if (excludedToday) return false;

  const excludedFromPrev = (prevDay.exclusions || []).some(
    (ex) =>
      exclusionMatches(ex, groupId, strictMode) &&
      ex.end < ex.start &&
      minute < ex.end,
  );
  if (excludedFromPrev) return false;

  const excludedOvernightToday = (day.exclusions || []).some(
    (ex) =>
      exclusionMatches(ex, groupId, strictMode) &&
      ex.end < ex.start &&
      minute >= ex.start,
  );
  if (excludedOvernightToday) return false;

  return true;
}

export function focusTimeAnyActive(ft, date, strictMode = false) {
  const ts = Math.floor(date.getTime() / 1000);
  if (ft?.skippedUntil > ts) return false;
  return (ft?.assignments || []).some((a) =>
    focusTimeCalendarCoversGroup(ft, a.groupId, date, strictMode),
  );
}

export function focusTimeEnd(ft, nowTs, strictMode = false) {
  const base = new Date(nowTs * 1000);
  base.setSeconds(0, 0);
  const baseMs = base.getTime();
  for (let m = 1; m <= LOOKAHEAD_MINUTES; m++) {
    const tMs = baseMs + m * 60_000;
    const tDate = new Date(tMs);
    if (!focusTimeAnyActive(ft, tDate, strictMode)) {
      return Math.floor(tMs / 1000);
    }
  }
  return null;
}

function resolveManualProfile(rules) {
  if (rules?.manualProfileSnapshot?.name) return rules.manualProfileSnapshot;
  if (rules?.manualProfileId) {
    return (rules.profiles || []).find((p) => p.id === rules.manualProfileId) || null;
  }
  return null;
}

export function resolveTargetLabel(targetKey, rules) {
  if (!targetKey) return "";
  if (targetKey.startsWith("app:")) {
    const id = targetKey.slice(4);
    const match = (rules?.groups || [])
      .flatMap((g) => g.apps || [])
      .find((a) => a.id === id);
    return match?.name || id;
  }
  return targetKey;
}

function activeAssignments(ft, rules, date) {
  return (ft.assignments || []).filter(({ groupId }) =>
    focusTimeCalendarCoversGroup(ft, groupId, date, rules.strictMode),
  );
}

// A scheduled group can be protected even when its manual default is off.
export function sessionGroupDefaults(state) {
  const { rules, now } = state;
  const scheduled = new Set();
  for (const ft of rules.focusTimes || []) {
    if (ft.skippedUntil > now) continue;
    if (state.resolved?.activeFocusTimeIds && !state.resolved.activeFocusTimeIds.includes(ft.id)) continue;
    for (const { groupId } of activeAssignments(ft, rules, new Date(now * 1000))) {
      scheduled.add(groupId);
    }
  }
  return rules.groups.filter((g) => {
    const enabled = now < g.choiceUntil ? g.sessionChoice ?? g.enabled : g.enabled;
    return (enabled || scheduled.has(g.id)) && (g.sites.length || g.apps.length);
  }).map((g) => g.id);
}

export function accessOptions(state) {
  const targets = new Map((state?.resolvedTargets || []).map((t) => [t.target, t]));
  const blocked = [...(state?.blocked || []), ...(state?.blockedApps || [])];
  const unlockable = blocked.filter((key) => {
    const rule = targets.get(key);
    return rule ? rule.permittedActions.includes("unlock") : !state?.resolvedTargets;
  });
  return { targets, unlockable, whole: unlockable.length > 0 && unlockable.length === blocked.length };
}

function manualDetails(rules, profile) {
  const groups = rules.groups.filter((g) => rules.manualGroupIds?.includes(g.id));
  return [profile?.name, groups.map((g) => g.name).join(", ")].filter(Boolean).join(" · ");
}

export function getActiveSessions(state, nowTs = state?.now || 0) {
  if (!state?.ready || state?.problem || !state?.rules) return [];
  const rules = state.rules;
  const now = typeof nowTs === "number" && Number.isFinite(nowTs) ? nowTs : state.now || 0;
  const items = [];
  const breakPaused = (rules.breakUntil || 0) > now &&
    (!state.resolvedTargets || state.resolvedTargets.some((t) => t.reason === "break"));

  // 1. Active Pomodoro session
  const pomo = state.pomodoro;
  if (pomo && typeof pomo.end === "number" && pomo.end > now) {
    const isBreak = pomo.kind === "break";
    const profile = resolveManualProfile(rules);
    const metaParts = [
      isBreak
        ? pomo.blockDuringRest
          ? `Rest (blocked) · ${pomo.session} of ${pomo.sessions} done`
          : `On break · ${pomo.session} of ${pomo.sessions} done`
        : `Session ${pomo.session} of ${pomo.sessions}`,
    ];
    if (profile?.name) metaParts.push(manualDetails(rules, profile));
    items.push({
      id: `pomodoro:${pomo.end}`,
      kind: "pomodoro",
      name: "Pomodoro session",
      meta: metaParts.join(" · "),
      end: pomo.end,
      paused: isBreak && !pomo.blockDuringRest,
    });
  } else if (typeof rules.focusUntil === "number" && rules.focusUntil > now) {
    // 2. Active manual timed session
    const profile = resolveManualProfile(rules);
    const singleTarget =
      (!rules.manualGroupIds || rules.manualGroupIds.length === 0) &&
      rules.manualTargets?.length === 1
        ? resolveTargetLabel(rules.manualTargets[0], rules)
        : null;
    const isBan = profile?.mode === "completeBan";
    const name = singleTarget
      ? isBan
        ? `Complete ban · ${singleTarget}`
        : `Timed session · ${singleTarget}`
      : "Timed session";
    const metaParts = [];
    if (breakPaused && !isBan) metaParts.push("On break");
    if (profile?.name) metaParts.push(manualDetails(rules, profile));
    items.push({
      id: `manual:${rules.focusStartedAt || rules.focusUntil}`,
      kind: "manual",
      name,
      meta: metaParts.join(" · "),
      end: rules.focusUntil,
      paused: breakPaused && !isBan,
    });
  }

  // 3. Active Focus time schedules (v2) or legacy Working hours
  const isV2 = (state.schemaVersion || 0) >= 2 || (rules.focusTimes?.length || 0) > 0;
  if (isV2) {
    const activeIds = Array.isArray(state.resolved?.activeFocusTimeIds)
      ? new Set(state.resolved.activeFocusTimeIds)
      : null;
    const refTs = typeof state.now === "number" ? state.now : now;
    const refDate = new Date(refTs * 1000);
    const strictMode = Boolean(rules.strictMode);
    const schedules = [];
    for (const ft of rules.focusTimes || []) {
      const isActive = activeIds
        ? activeIds.has(ft.id)
        : focusTimeAnyActive(ft, refDate, strictMode);
      if (!isActive) continue;
      const end = focusTimeEnd(ft, refTs, strictMode);
      if (end !== null && end <= now) continue;
      const assignments = activeAssignments(ft, rules, refDate);
      const labels = assignments.map(({ groupId, profileId }) => {
        const group = rules.groups.find((g) => g.id === groupId);
        const profile = rules.profiles.find((p) => p.id === profileId);
        return [group?.name, profile?.name].filter(Boolean).join(" — ");
      });
      const paused = breakPaused && assignments.every(({ profileId }) =>
        rules.profiles.find((p) => p.id === profileId)?.mode !== "completeBan"
      );
      schedules.push({
        id: `ft:${ft.id}`,
        kind: "schedule",
        name: ft.name,
        meta: [paused && "On break", ...labels].filter(Boolean).join(" · ") || "Schedule",
        end,
        paused,
      });
    }
    schedules.sort((a, b) => {
      if (a.end === null && b.end !== null) return 1;
      if (a.end !== null && b.end === null) return -1;
      if (a.end !== null && b.end !== null && a.end !== b.end) return a.end - b.end;
      return a.name.localeCompare(b.name);
    });
    items.push(...schedules);
  } else if (state.scheduled) {
    const end = typeof state.transition === "number" && state.transition > now
      ? state.transition
      : null;
    items.push({
      id: "legacy-schedule",
      kind: "schedule",
      name: "Working hours",
      meta: breakPaused ? "On break · Schedule" : "Schedule",
      end,
      paused: breakPaused,
    });
  }

  return items;
}
