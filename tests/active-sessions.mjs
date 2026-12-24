import test from "node:test";
import assert from "node:assert/strict";
import {
  DAY_SECONDS,
  accessOptions,
  sessionGroupDefaults,
  focusTimeAnyActive,
  focusTimeCalendarCoversGroup,
  focusTimeEnd,
  formatSessionEnd,
  formatSessionTimer,
  getActiveSessions,
  isTimerSession,
} from "../ui/active-sessions.mjs";

function emptyDays() {
  return Array.from({ length: 7 }, () => ({
    enabled: false,
    allDay: false,
    ranges: [],
    exclusions: [],
  }));
}

function makeFocusTime(overrides = {}) {
  return {
    id: "ft-1",
    name: "Deep work",
    enabled: true,
    paused: false,
    revision: 1,
    mode: "simple",
    days: emptyDays(),
    syncGroups: [],
    assignments: [{ groupId: 1, profileId: "p1" }],
    skippedUntil: 0,
    ...overrides,
  };
}

function baseState(overrides = {}) {
  const now = Math.floor(new Date(2026, 11, 14, 10, 0, 0).getTime() / 1000); // Mon Dec 14, 2026 10:00
  return {
    ready: true,
    problem: null,
    schemaVersion: 2,
    now,
    scheduled: false,
    transition: null,
    pomodoro: null,
    resolved: { activeFocusTimeIds: [] },
    rules: {
      strictMode: false,
      focusStartedAt: 0,
      focusUntil: 0,
      breakUntil: 0,
      manualProfileId: null,
      manualProfileSnapshot: null,
      manualGroupIds: [],
      manualTargets: [],
      profiles: [
        { id: "p1", name: "Quick pause", mode: "reducer" },
        { id: "ban", name: "No scrolling", mode: "completeBan" },
      ],
      groups: [
        {
          id: 1,
          name: "Social",
          sites: ["x.com"],
          apps: [{ id: "com.apple.Safari", name: "Safari" }],
          enabled: true,
        },
      ],
      focusTimes: [],
    },
    ...overrides,
  };
}

test("formatSessionTimer formats sub-hour, multi-hour, and sub-24h durations", () => {
  assert.equal(formatSessionTimer(0), "00:00");
  assert.equal(formatSessionTimer(-5), "00:00");
  assert.equal(formatSessionTimer(5), "00:05");
  assert.equal(formatSessionTimer(65), "01:05");
  assert.equal(formatSessionTimer(3599), "59:59");
  assert.equal(formatSessionTimer(3600), "1:00:00");
  assert.equal(formatSessionTimer(86399), "23:59:59");
});

test("isTimerSession applies strict below-24-hour boundary", () => {
  const now = 1_700_000_000;
  assert.equal(isTimerSession(now + 1, now), true);
  assert.equal(isTimerSession(now + DAY_SECONDS - 1, now), true);
  assert.equal(isTimerSession(now + DAY_SECONDS, now), false);
  assert.equal(isTimerSession(now + DAY_SECONDS + 3600, now), false);
  assert.equal(isTimerSession(now, now), false);
  assert.equal(isTimerSession(now - 10, now), false);
  assert.equal(isTimerSession(null, now), false);
});

test("formatSessionEnd includes date and time and adds year across years", () => {
  const nowTs = Math.floor(new Date(2026, 11, 19, 10, 0, 0).getTime() / 1000);
  const sameYearEnd = Math.floor(new Date(2026, 11, 21, 9, 30, 0).getTime() / 1000);
  const nextYearEnd = Math.floor(new Date(2027, 0, 2, 14, 15, 0).getTime() / 1000);
  const sameText = formatSessionEnd(sameYearEnd, nowTs);
  const nextText = formatSessionEnd(nextYearEnd, nowTs);
  assert.match(sameText, /21/);
  assert.match(sameText, /9:30|09:30/);
  assert.doesNotMatch(sameText, /2026/);
  assert.match(nextText, /2027/);
  assert.match(nextText, /2/);
});

test("focusTimeEnd computes daytime, overnight, multi-day, and ongoing schedules", () => {
  // Monday 2026-12-14 10:00
  const mon10 = new Date(2026, 11, 14, 10, 0, 0);
  const mon10Ts = Math.floor(mon10.getTime() / 1000);

  // Daytime 09:00-17:00
  const daytimeDays = emptyDays();
  daytimeDays[0] = { enabled: true, allDay: false, ranges: [{ start: 540, end: 1020 }], exclusions: [] };
  const daytime = makeFocusTime({ days: daytimeDays });
  assert.equal(focusTimeAnyActive(daytime, mon10), true);
  assert.equal(
    focusTimeEnd(daytime, mon10Ts),
    Math.floor(new Date(2026, 11, 14, 17, 0, 0).getTime() / 1000),
  );

  // Overnight Fri 22:00 -> Sat 06:00, queried at Sat 01:00
  const overnightDays = emptyDays();
  overnightDays[4] = { enabled: true, allDay: false, ranges: [{ start: 1320, end: 360 }], exclusions: [] };
  const overnight = makeFocusTime({ days: overnightDays });
  const sat01 = new Date(2026, 11, 19, 1, 0, 0);
  assert.equal(focusTimeCalendarCoversGroup(overnight, 1, sat01), true);
  assert.equal(
    focusTimeEnd(overnight, Math.floor(sat01.getTime() / 1000)),
    Math.floor(new Date(2026, 11, 19, 6, 0, 0).getTime() / 1000),
  );

  // Multi-day Mon-Fri all day -> ends Sat 00:00 (> 24h from Mon 10:00)
  const weekdayDays = emptyDays();
  for (let d = 0; d < 5; d++) {
    weekdayDays[d] = { enabled: true, allDay: true, ranges: [], exclusions: [] };
  }
  const weekdays = makeFocusTime({ name: "Workweek", days: weekdayDays });
  const sat00Ts = Math.floor(new Date(2026, 11, 19, 0, 0, 0).getTime() / 1000);
  assert.equal(focusTimeEnd(weekdays, mon10Ts), sat00Ts);
  assert.equal(isTimerSession(sat00Ts, mon10Ts), false);

  // 24/7 continuous -> null
  const allWeekDays = emptyDays().map(() => ({ enabled: true, allDay: true, ranges: [], exclusions: [] }));
  const alwaysOn = makeFocusTime({ name: "Always on", days: allWeekDays });
  assert.equal(focusTimeEnd(alwaysOn, mon10Ts), null);
});

test("focusTimeEnd respects exclusions, strict override of planned windows, and skippedUntil", () => {
  const mon10 = new Date(2026, 11, 14, 10, 0, 0);
  const mon10Ts = Math.floor(mon10.getTime() / 1000);
  const days = emptyDays();
  days[0] = {
    enabled: true,
    allDay: false,
    ranges: [{ start: 540, end: 1020 }],
    exclusions: [{ start: 720, end: 780, groupIds: [1], fromPlannedWindow: true }],
  };
  const ft = makeFocusTime({ days });

  // Normal mode stops at lunch exclusion (12:00)
  assert.equal(
    focusTimeEnd(ft, mon10Ts, false),
    Math.floor(new Date(2026, 11, 14, 12, 0, 0).getTime() / 1000),
  );
  // Strict mode overrides migrated planned window exclusion and runs until 17:00
  assert.equal(
    focusTimeEnd(ft, mon10Ts, true),
    Math.floor(new Date(2026, 11, 14, 17, 0, 0).getTime() / 1000),
  );
  // skippedUntil disables active state
  assert.equal(focusTimeAnyActive({ ...ft, skippedUntil: mon10Ts + 3600 }, mon10), false);
});

test("getActiveSessions collects manual, pomodoro, and overlapping schedules sharing a profile", () => {
  const s = baseState();
  const mon10Ts = s.now;

  // Not ready or faulted returns empty
  assert.deepEqual(getActiveSessions({ ...s, ready: false }), []);
  assert.deepEqual(getActiveSessions({ ...s, problem: "oops" }), []);

  // Two overlapping focus times sharing the exact same profile p1
  const shortDays = emptyDays();
  shortDays[0] = { enabled: true, allDay: false, ranges: [{ start: 540, end: 720 }], exclusions: [] };
  const longDays = emptyDays();
  for (let d = 0; d < 5; d++) longDays[d] = { enabled: true, allDay: true, ranges: [], exclusions: [] };
  const allDays = emptyDays().map(() => ({ enabled: true, allDay: true, ranges: [], exclusions: [] }));

  s.rules.focusTimes = [
    makeFocusTime({ id: "ft-always", name: "Always on", days: allDays }),
    makeFocusTime({ id: "ft-week", name: "Workweek", days: longDays }),
    makeFocusTime({ id: "ft-morning", name: "Morning sprint", days: shortDays }),
  ];
  s.resolved = { activeFocusTimeIds: ["ft-always", "ft-week", "ft-morning"] };
  s.rules.focusStartedAt = mon10Ts - 300;
  s.rules.focusUntil = mon10Ts + 1800;
  s.rules.manualProfileId = "p1";

  const sessions = getActiveSessions(s, mon10Ts);
  assert.deepEqual(
    sessions.map((x) => x.name),
    ["Timed session", "Morning sprint", "Workweek", "Always on"],
  );
  assert.equal(isTimerSession(sessions[0].end, mon10Ts), true);
  assert.equal(isTimerSession(sessions[1].end, mon10Ts), true);
  assert.equal(isTimerSession(sessions[2].end, mon10Ts), false);
  assert.equal(sessions[3].end, null);
});

test("getActiveSessions handles Pomodoro breaks, quick complete ban, paused breaks, and legacy v1", () => {
  const s = baseState();
  const pomoEnd = s.now + 3600;
  const pomoSessions = getActiveSessions({
    ...s,
    pomodoro: {
      kind: "break",
      session: 1,
      sessions: 3,
      phaseStart: s.now,
      phaseEnd: s.now + 300,
      end: pomoEnd,
      blockDuringRest: false,
    },
    rules: { ...s.rules, manualProfileId: "p1" },
  });
  assert.equal(pomoSessions.length, 1);
  assert.equal(pomoSessions[0].name, "Pomodoro session");
  assert.equal(pomoSessions[0].paused, true);
  assert.equal(pomoSessions[0].end, pomoEnd);
  assert.match(pomoSessions[0].meta, /On break/);

  const banSessions = getActiveSessions({
    ...s,
    rules: {
      ...s.rules,
      focusUntil: s.now + 900,
      breakUntil: s.now + 120,
      manualProfileId: "ban",
      manualGroupIds: [],
      manualTargets: ["app:com.apple.Safari"],
    },
  });
  assert.equal(banSessions.length, 1);
  assert.equal(banSessions[0].name, "Complete ban · Safari");
  assert.equal(banSessions[0].paused, false, "A whole-session break cannot pause a complete ban");
  const pausedReducer = getActiveSessions({
    ...s,
    rules: { ...s.rules, focusUntil: s.now + 900, breakUntil: s.now + 120, manualProfileId: "p1" },
  });
  assert.equal(pausedReducer[0].paused, true);

  const legacySessions = getActiveSessions({
    ...s,
    schemaVersion: 1,
    scheduled: true,
    transition: s.now + 7200,
    rules: { ...s.rules, focusTimes: [] },
  });
  assert.equal(legacySessions.length, 1);
  assert.equal(legacySessions[0].name, "Working hours");
  assert.equal(legacySessions[0].end, s.now + 7200);
});

test("session defaults include active schedule-only groups and respect scoped exclusions", () => {
  const s = baseState();
  s.rules.groups[0].enabled = false;
  s.rules.groups.push(
    { id: 2, name: "Video", enabled: false, sites: ["video.test"], apps: [] },
    { id: 3, name: "News", enabled: true, sites: ["news.test"], apps: [] },
  );
  const ft = makeFocusTime();
  ft.assignments.push({ groupId: 2, profileId: "ban" });
  ft.days[0] = { enabled: true, allDay: true, exclusions: [{ start: 540, end: 660, groupIds: [2] }] };
  s.rules.focusTimes = [ft];
  s.resolved.activeFocusTimeIds = [ft.id];
  assert.deepEqual(sessionGroupDefaults(s), [1, 3]);
  assert.equal(getActiveSessions(s)[0].meta, "Social — Quick pause");
  s.resolved.activeFocusTimeIds = [];
  assert.deepEqual(sessionGroupDefaults(s), [3]);
});

test("only effective reducers offer access, even with other blocks on the same page", () => {
  const s = baseState();
  s.blocked = ["x.com", "video.test"];
  s.blockedApps = ["app:com.apple.Safari"];
  s.resolvedTargets = [
    { target: "x.com", reason: "completeBan", permittedActions: ["backToWork"] },
    { target: "video.test", reason: "reducer", permittedActions: ["unlock"] },
    { target: s.blockedApps[0], reason: "dailyLimitExhausted", permittedActions: ["manageProtection"] },
  ];
  assert.deepEqual(accessOptions(s).unlockable, ["video.test"]);
  assert.equal(accessOptions(s).whole, false);
});
