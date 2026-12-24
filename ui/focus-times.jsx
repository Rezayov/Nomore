import React, { useMemo, useState } from "react";
import { Button, IconButton, Switch, TextField } from "@radix-ui/themes";
import {
  AlertTriangle,
  CalendarClock,
  Check,
  Copy,
  Link2,
  Pause,
  Pencil,
  Play,
  Plus,
  ShieldBan,
  ShieldCheck,
  Trash2,
  Unlink,
  X,
} from "lucide-react";
import { PendingEditsPanel } from "./protected-edit-dialog";

const DAYS = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];
const SHORT_DAYS = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

function makeId(prefix = "ft") {
  return `${prefix}-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 7)}`;
}

function toTimeInput(mins) {
  const m = ((mins % 1440) + 1440) % 1440;
  return `${String(Math.floor(m / 60)).padStart(2, "0")}:${String(m % 60).padStart(2, "0")}`;
}

function fromTimeInput(val, allow24 = false) {
  if (val === "24:00" && allow24) return 1440;
  const [h, m] = String(val || "00:00").split(":").map(Number);
  if (!Number.isFinite(h) || !Number.isFinite(m)) return 0;
  return Math.max(0, Math.min(allow24 ? 1440 : 1439, h * 60 + m));
}

function formatRange(r) {
  const start = toTimeInput(r.start);
  const end = r.end === 1440 ? "24:00" : toTimeInput(r.end);
  return r.end < r.start ? `${start}–${end} (+1d)` : `${start}–${end}`;
}

function emptyDays() {
  return Array.from({ length: 7 }, () => ({
    enabled: false,
    allDay: false,
    ranges: [],
    exclusions: [],
  }));
}

function cloneDay(day) {
  return {
    enabled: Boolean(day.enabled),
    allDay: Boolean(day.allDay),
    ranges: (day.ranges || []).map((r) => ({ ...r })),
    exclusions: (day.exclusions || []).map((ex) => ({
      ...ex,
      groupIds: ex.groupIds ? ex.groupIds.slice() : null,
    })),
  };
}

function is247(ft) {
  return (ft.days || []).length === 7 && ft.days.every((d) => d.enabled && d.allDay && (!d.exclusions || d.exclusions.length === 0));
}

function summarizeCalendar(ft) {
  if (is247(ft)) return "Every day · 24/7";
  const enabledIdx = (ft.days || [])
    .map((d, i) => (d.enabled ? i : -1))
    .filter((i) => i >= 0);
  if (enabledIdx.length === 0) return "No active days";
  const labels = enabledIdx.map((i) => SHORT_DAYS[i]).join(", ");
  const first = ft.days[enabledIdx[0]];
  if (first.allDay && enabledIdx.every((i) => ft.days[i].allDay)) {
    return `${labels} · All day`;
  }
  const sameRanges =
    enabledIdx.every(
      (i) => JSON.stringify(ft.days[i].ranges) === JSON.stringify(first.ranges),
    );
  if (sameRanges && first.ranges.length > 0) {
    return `${labels} · ${first.ranges.map(formatRange).join(", ")}`;
  }
  return `${labels} · Custom per day`;
}

function findSyncGroupIndex(syncGroups, dayIdx) {
  return (syncGroups || []).findIndex((g) => g.includes(dayIdx));
}

function applyBreakSplit(day, exStart, exEnd) {
  // Converts an all-day or range list into split ranges excluding [exStart, exEnd).
  const baseRanges = day.allDay
    ? [{ start: 0, end: 1440 }]
    : (day.ranges || []).map((r) => ({ ...r }));
  const next = [];
  for (const r of baseRanges) {
    if (r.end < r.start) {
      // Leave overnight range intact and record explicit exclusion.
      next.push(r);
      continue;
    }
    if (exEnd <= r.start || exStart >= r.end) {
      next.push(r);
      continue;
    }
    if (exStart > r.start) next.push({ start: r.start, end: exStart });
    if (exEnd < r.end) next.push({ start: exEnd, end: r.end });
  }
  return {
    ...day,
    allDay: false,
    ranges: next,
    exclusions: day.exclusions || [],
  };
}

function dayCoversMinute(ft, weekday, minute, groupId) {
  if (!ft.enabled || ft.paused || !ft.days || ft.days.length !== 7) return false;
  if (!ft.assignments.some((a) => a.groupId === groupId)) return false;
  const day = ft.days[weekday];
  const prev = ft.days[(weekday + 6) % 7];
  const inToday =
    day.enabled &&
    (day.allDay ||
      (day.ranges || []).some((r) =>
        r.start < r.end ? minute >= r.start && minute < r.end : minute >= r.start,
      ));
  const inPrev =
    prev.enabled &&
    !prev.allDay &&
    (prev.ranges || []).some((r) => r.end < r.start && minute < r.end);
  if (!inToday && !inPrev) return false;
  const excluded = (day.exclusions || []).some((ex) => {
    const scope = !ex.groupIds || ex.groupIds.includes(groupId);
    return scope && ex.start < ex.end && minute >= ex.start && minute < ex.end;
  });
  return !excluded;
}

function WeeklyOverview({ rules, profilePreviews, resolvedTargets }) {
  const allTargets = useMemo(() => {
    const set = new Set();
    for (const g of rules?.groups || []) {
      for (const s of g.sites || []) set.add(s);
      for (const a of g.apps || []) set.add(`app:${a.id}`);
    }
    return Array.from(set).sort();
  }, [rules?.groups]);

  const [target, setTarget] = useState(() => allTargets[0] || "");
  const activeTarget = allTargets.includes(target) ? target : allTargets[0] || "";

  const memberGroupIds = useMemo(() => {
    if (!activeTarget) return new Set();
    const ids = new Set();
    for (const g of rules?.groups || []) {
      if (activeTarget.startsWith("app:")) {
        if ((g.apps || []).some((a) => `app:${a.id}` === activeTarget)) ids.add(g.id);
      } else if ((g.sites || []).includes(activeTarget)) {
        ids.add(g.id);
      }
    }
    return ids;
  }, [rules?.groups, activeTarget]);

  const now = new Date();
  const nowWeekday = (now.getDay() + 6) % 7;
  const nowMinute = now.getHours() * 60 + now.getMinutes();

  function winningAt(dayIdx, minute) {
    let winner = null;
    for (const ft of rules?.focusTimes || []) {
      for (const a of ft.assignments || []) {
        if (!memberGroupIds.has(a.groupId)) continue;
        if (!dayCoversMinute(ft, dayIdx, minute, a.groupId)) continue;
        const p = (rules.profiles || []).find((x) => x.id === a.profileId);
        if (!p) continue;
        const isBan = p.mode === "completeBan";
        const minSecs = isBan ? Infinity : profilePreviews?.[p.id]?.totalMinimumSecs ?? 15;
        if (!winner || minSecs > winner.minSecs) {
          winner = { ftName: ft.name, profileName: p.name, isBan, minSecs };
        }
      }
    }
    return winner;
  }

  const resolved = resolvedTargets?.find((t) => t.target === activeTarget);
  const nowWinner = resolved
    ? resolved.winningProfileName && { profileName: resolved.winningProfileName, ftName: resolved.winningSourceName }
    : activeTarget ? winningAt(nowWeekday, nowMinute) : null;

  return (
    <section className="panel weekly-overview" aria-label="Weekly overview">
      <div className="weekly-head">
        <div>
          <strong>Weekly overview</strong>
          <p className="weekly-sub">
            {activeTarget ? (
              resolved?.dailyLimitExhausted ? (
                <>Daily limit reached for <b>{activeTarget.replace(/^app:/, "")}</b>.</>
              ) : nowWinner ? (
                <>
                  Right now, <b>{activeTarget.replace(/^app:/, "")}</b> is protected by{" "}
                  <b>{nowWinner.profileName}</b> ({nowWinner.ftName}).
                  {resolved?.reason === "break" && " Timed access is active."}
                </>
              ) : (
                <>
                  Right now, <b>{activeTarget.replace(/^app:/, "")}</b> has no active focus
                  time protection.
                </>
              )
            ) : (
              "Add websites or apps in Groups to preview weekly coverage."
            )}
          </p>
        </div>
        {allTargets.length > 0 && (
          <label className="weekly-target-picker">
            <span>Target</span>
            <select
              aria-label="Preview target"
              value={activeTarget}
              onChange={(e) => setTarget(e.target.value)}
            >
              {allTargets.map((t) => (
                <option key={t} value={t}>
                  {t.replace(/^app:/, "")}
                </option>
              ))}
            </select>
          </label>
        )}
      </div>

      {activeTarget && (
        <div className="weekly-grid" role="img" aria-label={`Weekly schedule overview for ${activeTarget}`}>
          {DAYS.map((dayName, dayIdx) => {
            // 24 hourly blocks showing winning protection state (ban / reducer / open).
            const blocks = Array.from({ length: 24 }, (_, hr) => winningAt(dayIdx, hr * 60 + 30));
            return (
              <div key={dayName} className={"weekly-row" + (dayIdx === nowWeekday ? " today" : "")}>
                <span className="weekly-day-label">{SHORT_DAYS[dayIdx]}</span>
                <div className="weekly-bars">
                  {blocks.map((w, hr) => (
                    <span
                      key={hr}
                      className={
                        "weekly-bar " +
                        (!w ? "open" : w.isBan ? "ban" : "reducer")
                      }
                      title={
                        w
                          ? `${dayName} ${String(hr).padStart(2, "0")}:00 — ${w.profileName} (${w.ftName})`
                          : `${dayName} ${String(hr).padStart(2, "0")}:00 — Open`
                      }
                    />
                  ))}
                </div>
              </div>
            );
          })}
          <div className="weekly-legend">
            <span><i className="weekly-dot ban" /> Complete ban</span>
            <span><i className="weekly-dot reducer" /> Reducer</span>
            <span><i className="weekly-dot open" /> Open (no schedule active)</span>
          </div>
        </div>
      )}
    </section>
  );
}

function FocusTimeEditor({
  initial,
  isNew,
  rules,
  profilePreviews,
  pendingEdits,
  busy,
  onSave,
  onCreateProfileInline,
  onEditSharedProfile,
  onCancel,
}) {
  const profiles = (rules?.profiles || []).filter((p) => !p.archived);
  const groups = rules?.groups || [];
  const [draft, setDraft] = useState(() => ({
    id: initial.id || makeId("ft"),
    name: initial.name || "",
    enabled: initial.enabled ?? true,
    paused: Boolean(initial.paused),
    revision: initial.revision || 1,
    mode: initial.mode || "simple",
    days: (initial.days?.length === 7 ? initial.days : emptyDays()).map(cloneDay),
    syncGroups: (initial.syncGroups || []).map((g) => g.slice()),
    assignments: (initial.assignments || []).map((a) => ({ ...a })),
    skippedUntil: initial.skippedUntil || 0,
  }));
  const [bulkProfileId, setBulkProfileId] = useState(profiles[0]?.id || "");
  const [selectedRowGids, setSelectedRowGids] = useState([]);
  const [breakInputs, setBreakInputs] = useState({ start: "12:00", end: "13:00" });
  const [syncSource, setSyncSource] = useState(0);
  const [syncTargets, setSyncTargets] = useState([1, 2, 3, 4]);
  const [syncPreview, setSyncPreview] = useState(false);
  const [modeWarn, setModeWarn] = useState("");
  const [localError, setLocalError] = useState("");

  const assignedIds = new Set(draft.assignments.map((a) => a.groupId));
  const unassignedGroups = groups.filter((g) => !assignedIds.has(g.id));

  // Simple mode derived shared values
  const firstEnabledIdx = draft.days.findIndex((d) => d.enabled);
  const sharedAllDay = firstEnabledIdx >= 0 && draft.days.filter((d) => d.enabled).every((d) => d.allDay);
  const sharedRange =
    firstEnabledIdx >= 0 && draft.days[firstEnabledIdx].ranges?.[0]
      ? draft.days[firstEnabledIdx].ranges[0]
      : { start: 9 * 60, end: 17 * 60 };

  function updateDayWithSync(dayIdx, updater) {
    setDraft((prev) => {
      const nextDays = prev.days.map(cloneDay);
      const updated = updater(nextDays[dayIdx]);
      const sgIdx = findSyncGroupIndex(prev.syncGroups, dayIdx);
      if (sgIdx >= 0) {
        for (const targetIdx of prev.syncGroups[sgIdx]) {
          nextDays[targetIdx] = cloneDay(updated);
        }
      } else {
        nextDays[dayIdx] = updated;
      }
      return { ...prev, days: nextDays };
    });
  }

  function applySimpleRange(patch) {
    setDraft((prev) => {
      const nextDays = prev.days.map((d) => {
        if (!d.enabled) return d;
        const allDay = patch.allDay ?? d.allDay;
        const start = patch.start ?? d.ranges?.[0]?.start ?? 9 * 60;
        const end = patch.end ?? d.ranges?.[0]?.end ?? 17 * 60;
        return {
          ...d,
          allDay,
          ranges: allDay ? [] : [{ start, end }],
        };
      });
      return { ...prev, days: nextDays };
    });
  }

  function toggleSimpleDay(dayIdx) {
    setDraft((prev) => {
      const nextDays = prev.days.map(cloneDay);
      const cur = nextDays[dayIdx];
      if (cur.enabled) {
        cur.enabled = false;
      } else {
        cur.enabled = true;
        cur.allDay = sharedAllDay;
        cur.ranges = sharedAllDay ? [] : [{ ...sharedRange }];
      }
      return { ...prev, days: nextDays };
    });
  }

  function set247() {
    setDraft((prev) => ({
      ...prev,
      mode: "simple",
      syncGroups: [[0, 1, 2, 3, 4, 5, 6]],
      days: Array.from({ length: 7 }, () => ({
        enabled: true,
        allDay: true,
        ranges: [],
        exclusions: [],
      })),
    }));
  }

  function switchMode(nextMode) {
    setModeWarn("");
    if (nextMode === "simple" && draft.mode === "advanced") {
      const enabled = draft.days.filter((d) => d.enabled);
      const first = enabled[0];
      const differs =
        first &&
        enabled.some(
          (d) =>
            d.allDay !== first.allDay ||
            JSON.stringify(d.ranges) !== JSON.stringify(first.ranges) ||
            (d.exclusions || []).length > 0,
        );
      if (differs) {
        setModeWarn(
          "Some days have different ranges or exclusions. Staying in Advanced keeps those differences intact — edit them directly below or apply a shared range explicitly.",
        );
        return;
      }
    }
    setDraft((prev) => ({ ...prev, mode: nextMode }));
  }

  function addGroupRow() {
    if (unassignedGroups.length === 0) return;
    const defaultProfile = profiles[0]?.id || "";
    if (!defaultProfile) {
      setLocalError("Create a blocker profile first.");
      return;
    }
    setDraft((prev) => ({
      ...prev,
      assignments: [
        ...prev.assignments,
        { groupId: unassignedGroups[0].id, profileId: defaultProfile },
      ],
    }));
  }

  function applyProfileToSelected() {
    if (!bulkProfileId || selectedRowGids.length === 0) return;
    setDraft((prev) => ({
      ...prev,
      assignments: prev.assignments.map((a) =>
        selectedRowGids.includes(a.groupId) ? { ...a, profileId: bulkProfileId } : a,
      ),
    }));
  }

  function unlinkDay(dayIdx) {
    setDraft((prev) => {
      const nextGroups = prev.syncGroups
        .map((set) => set.filter((d) => d !== dayIdx))
        .filter((set) => set.length >= 2);
      return { ...prev, syncGroups: nextGroups };
    });
  }

  function commitSync(link) {
    const srcDay = cloneDay(draft.days[syncSource]);
    const affected = Array.from(new Set([syncSource, ...syncTargets])).sort((a, b) => a - b);
    if (affected.length < 2) {
      setSyncPreview(false);
      return;
    }
    setDraft((prev) => {
      const nextDays = prev.days.map(cloneDay);
      for (const idx of syncTargets) {
        nextDays[idx] = cloneDay(srcDay);
      }
      let nextGroups = prev.syncGroups;
      if (link) {
        nextGroups = prev.syncGroups
          .map((set) => set.filter((d) => !affected.includes(d)))
          .filter((set) => set.length >= 2);
        nextGroups.push(affected);
      }
      return { ...prev, days: nextDays, syncGroups: nextGroups };
    });
    setSyncPreview(false);
  }

  function pendingForRow(groupId) {
    return (pendingEdits || []).find(
      (e) => e.scopeKey === `assignment:${draft.id}:${groupId}`,
    );
  }

  function validateAndSave() {
    setLocalError("");
    if (!draft.name.trim()) {
      setLocalError("Give this focus time a name.");
      return;
    }
    if (draft.enabled && draft.assignments.length === 0) {
      setLocalError("Assign at least one group and profile to enable this focus time.");
      return;
    }
    onSave({ ...draft, name: draft.name.trim() });
  }

  return (
    <div className="ft-editor" role="region" aria-label="Edit focus time">
      <div className="blocker-editor-head">
        <h3>{isNew ? "New focus time" : `Edit ${initial.name}`}</h3>
        <Button variant="ghost" color="gray" onClick={onCancel} disabled={busy}>
          <X size={15} /> Back to focus times
        </Button>
      </div>

      <div className="blocker-field-row">
        <label className="blocker-field">
          <span>Schedule name</span>
          <TextField.Root
            data-guide-target="focus-time"
            aria-label="Schedule name"
            value={draft.name}
            maxLength={60}
            placeholder="e.g. Deep work"
            onChange={(e) => setDraft({ ...draft, name: e.target.value })}
          />
        </label>
        <div className="ft-enable-row">
          <Switch
            aria-label="Enable focus time"
            checked={draft.enabled}
            onCheckedChange={(enabled) => setDraft({ ...draft, enabled })}
          />
          <span>{draft.enabled ? "Enabled" : "Disabled"}</span>
        </div>
      </div>

      {/* Groups to block assignment table */}
      <section className="ft-assignments-section">
        <div className="blocker-steps-head">
          <strong>Groups to block</strong>
          <div className="ft-assign-tools">
            {selectedRowGids.length > 0 && profiles.length > 0 && (
              <div className="ft-bulk-apply">
                <select
                  aria-label="Profile to apply to selected groups"
                  value={bulkProfileId}
                  onChange={(e) => setBulkProfileId(e.target.value)}
                >
                  {profiles.map((p) => (
                    <option key={p.id} value={p.id}>{p.name}</option>
                  ))}
                </select>
                <Button size="1" variant="soft" onClick={applyProfileToSelected}>
                  Apply to selected ({selectedRowGids.length})
                </Button>
              </div>
            )}
            <Button size="1" variant="soft" onClick={onCreateProfileInline}>
              <Plus size={13} /> Create profile
            </Button>
            <Button
              size="1"
              disabled={unassignedGroups.length === 0}
              onClick={addGroupRow}
            >
              <Plus size={13} /> Add group
            </Button>
          </div>
        </div>

        <table className="ft-assign-table">
          <thead>
            <tr>
              <th aria-label="Select row" style={{ width: 28 }} />
              <th>Group</th>
              <th>Blocker profile</th>
              <th>How access works</th>
              <th style={{ width: 120 }} />
            </tr>
          </thead>
          <tbody>
            {draft.assignments.length === 0 ? (
              <tr>
                <td colSpan={5} className="ft-empty-cell">
                  No groups assigned yet. Click <strong>Add group</strong> to choose what this schedule protects.
                </td>
              </tr>
            ) : (
              draft.assignments.map((row, idx) => {
                const profile = (rules?.profiles || []).find((p) => p.id === row.profileId);
                const pv = profilePreviews?.[row.profileId];
                const pending = pendingForRow(row.groupId);
                const checked = selectedRowGids.includes(row.groupId);
                return (
                  <tr key={row.groupId}>
                    <td>
                      <input
                        type="checkbox"
                        aria-label={`Select group row ${idx + 1}`}
                        checked={checked}
                        onChange={(e) =>
                          setSelectedRowGids((prev) =>
                            e.target.checked
                              ? [...prev, row.groupId]
                              : prev.filter((id) => id !== row.groupId),
                          )
                        }
                      />
                    </td>
                    <td>
                      <select
                        aria-label={`Group for row ${idx + 1}`}
                        value={row.groupId}
                        onChange={(e) => {
                          const nextGid = Number(e.target.value);
                          setDraft((prev) => ({
                            ...prev,
                            assignments: prev.assignments.map((a, j) =>
                              j === idx ? { ...a, groupId: nextGid } : a,
                            ),
                          }));
                        }}
                      >
                        {groups
                          .filter((g) => g.id === row.groupId || !assignedIds.has(g.id))
                          .map((g) => (
                            <option key={g.id} value={g.id}>
                              {g.name}
                            </option>
                          ))}
                      </select>
                    </td>
                    <td>
                      <select
                        aria-label={`Blocker profile for row ${idx + 1}`}
                        value={row.profileId}
                        onChange={(e) => {
                          const pid = e.target.value;
                          setDraft((prev) => ({
                            ...prev,
                            assignments: prev.assignments.map((a, j) =>
                              j === idx ? { ...a, profileId: pid } : a,
                            ),
                          }));
                        }}
                      >
                        {profiles.map((p) => (
                          <option key={p.id} value={p.id}>
                            {p.name}
                          </option>
                        ))}
                      </select>
                      {pending && (
                        <small className="ft-pending-tag">
                          Pending: {pending.proposedLabel}
                        </small>
                      )}
                    </td>
                    <td className="ft-how-cell">
                      <span>
                        {profile?.mode === "completeBan"
                          ? "Complete ban"
                          : pv?.summary || "Reducer"}
                      </span>
                    </td>
                    <td className="ft-row-actions">
                      <Button
                        size="1"
                        variant="ghost"
                        onClick={() => onEditSharedProfile(row.profileId)}
                      >
                        Edit profile
                      </Button>
                      <IconButton
                        variant="ghost"
                        color="red"
                        aria-label="Remove from schedule"
                        title="Remove from schedule (keeps group and profile)"
                        onClick={() => {
                          if (draft.assignments.length === 1 && draft.enabled) {
                            setLocalError(
                              "Removing the last group requires disabling or deleting this schedule.",
                            );
                          }
                          setDraft((prev) => ({
                            ...prev,
                            assignments: prev.assignments.filter((_, j) => j !== idx),
                          }));
                        }}
                      >
                        <Trash2 size={14} />
                      </IconButton>
                    </td>
                  </tr>
                );
              })
            )}
          </tbody>
        </table>
      </section>

      {/* Calendar mode toggle */}
      <section className="ft-calendar-section">
        <div className="ft-calendar-head">
          <strong>Hours</strong>
          <div className="ft-mode-tabs">
            <button
              type="button"
              className={draft.mode === "simple" ? "selected" : ""}
              onClick={() => switchMode("simple")}
            >
              Simple
            </button>
            <button
              type="button"
              className={draft.mode === "advanced" ? "selected" : ""}
              onClick={() => switchMode("advanced")}
            >
              Advanced
            </button>
            <Button size="1" variant="soft" onClick={set247}>
              24/7
            </Button>
          </div>
        </div>

        {modeWarn && (
          <p className="lock-preview-warning" role="status">
            <AlertTriangle size={14} aria-hidden="true" />
            <span>{modeWarn}</span>
          </p>
        )}

        {draft.mode === "simple" ? (
          <div className="ft-simple-panel">
            <div className="ft-day-chips">
              {DAYS.map((name, i) => (
                <button
                  key={name}
                  type="button"
                  className={"ft-day-chip" + (draft.days[i].enabled ? " selected" : "")}
                  aria-pressed={draft.days[i].enabled}
                  onClick={() => toggleSimpleDay(i)}
                >
                  {SHORT_DAYS[i]}
                </button>
              ))}
            </div>
            <div className="ft-simple-times">
              <label className="blocker-inline-label">
                <input
                  type="checkbox"
                  checked={sharedAllDay}
                  onChange={(e) => applySimpleRange({ allDay: e.target.checked })}
                />
                <span>All day</span>
              </label>
              {!sharedAllDay && (
                <>
                  <label className="blocker-inline-label">
                    <span>From</span>
                    <input
                      type="time"
                      aria-label="Start time"
                      value={toTimeInput(sharedRange.start)}
                      onChange={(e) =>
                        applySimpleRange({ allDay: false, start: fromTimeInput(e.target.value) })
                      }
                    />
                  </label>
                  <label className="blocker-inline-label">
                    <span>To</span>
                    <input
                      type="time"
                      aria-label="End time"
                      value={sharedRange.end === 1440 ? "23:59" : toTimeInput(sharedRange.end)}
                      onChange={(e) =>
                        applySimpleRange({
                          allDay: false,
                          end: fromTimeInput(e.target.value, true),
                        })
                      }
                    />
                  </label>
                </>
              )}
            </div>
          </div>
        ) : (
          <div className="ft-advanced-panel">
            <div className="ft-break-bar">
              <span>Exclude a break:</span>
              <input
                type="time"
                aria-label="Break start"
                value={breakInputs.start}
                onChange={(e) => setBreakInputs({ ...breakInputs, start: e.target.value })}
              />
              <span>to</span>
              <input
                type="time"
                aria-label="Break end"
                value={breakInputs.end}
                onChange={(e) => setBreakInputs({ ...breakInputs, end: e.target.value })}
              />
            </div>

            {DAYS.map((name, dayIdx) => {
              const day = draft.days[dayIdx];
              const sgIdx = findSyncGroupIndex(draft.syncGroups, dayIdx);
              const isLinked = sgIdx >= 0;
              const prevDay = draft.days[(dayIdx + 6) % 7];
              const incomingSpill =
                prevDay.enabled &&
                !prevDay.allDay &&
                (prevDay.ranges || []).filter((r) => r.end < r.start);

              return (
                <div key={name} className={"ft-adv-day" + (day.enabled ? "" : " off")}>
                  <div className="ft-adv-day-head">
                    <Switch
                      aria-label={`${name} enabled`}
                      checked={day.enabled}
                      onCheckedChange={(enabled) =>
                        updateDayWithSync(dayIdx, (d) => ({
                          ...d,
                          enabled,
                          ranges:
                            enabled && !d.allDay && d.ranges.length === 0
                              ? [{ start: 9 * 60, end: 17 * 60 }]
                              : d.ranges,
                        }))
                      }
                    />
                    <strong>{name}</strong>
                    {isLinked && (
                      <span className="ft-linked-badge">
                        <Link2 size={11} /> Linked ({draft.syncGroups[sgIdx].map((i) => SHORT_DAYS[i]).join(", ")})
                        <button type="button" onClick={() => unlinkDay(dayIdx)}>
                          <Unlink size={11} /> Unlink
                        </button>
                      </span>
                    )}
                    {incomingSpill.length > 0 && (
                      <span className="ft-spill-badge">
                        Carryover from {SHORT_DAYS[(dayIdx + 6) % 7]} until{" "}
                        {toTimeInput(incomingSpill[0].end)}
                      </span>
                    )}
                  </div>

                  {day.enabled && (
                    <div className="ft-adv-ranges">
                      <label className="blocker-inline-label">
                        <input
                          type="checkbox"
                          checked={day.allDay}
                          onChange={(e) =>
                            updateDayWithSync(dayIdx, (d) => ({
                              ...d,
                              allDay: e.target.checked,
                              ranges: e.target.checked ? [] : d.ranges.length ? d.ranges : [{ start: 9 * 60, end: 17 * 60 }],
                            }))
                          }
                        />
                        <span>All day</span>
                      </label>

                      {!day.allDay &&
                        (day.ranges || []).map((r, rIdx) => (
                          <div key={rIdx} className="ft-range-chip">
                            <input
                              type="time"
                              aria-label={`${name} range ${rIdx + 1} start`}
                              value={toTimeInput(r.start)}
                              onChange={(e) =>
                                updateDayWithSync(dayIdx, (d) => ({
                                  ...d,
                                  ranges: d.ranges.map((x, j) =>
                                    j === rIdx ? { ...x, start: fromTimeInput(e.target.value) } : x,
                                  ),
                                }))
                              }
                            />
                            <span>–</span>
                            <input
                              type="time"
                              aria-label={`${name} range ${rIdx + 1} end`}
                              value={r.end === 1440 ? "23:59" : toTimeInput(r.end)}
                              onChange={(e) =>
                                updateDayWithSync(dayIdx, (d) => ({
                                  ...d,
                                  ranges: d.ranges.map((x, j) =>
                                    j === rIdx ? { ...x, end: fromTimeInput(e.target.value, true) } : x,
                                  ),
                                }))
                              }
                            />
                            {r.end < r.start && <small className="ft-next-day">+1d</small>}
                            <IconButton
                              variant="ghost"
                              color="red"
                              size="1"
                              aria-label={`Remove range ${rIdx + 1} on ${name}`}
                              onClick={() =>
                                updateDayWithSync(dayIdx, (d) => ({
                                  ...d,
                                  ranges: d.ranges.filter((_, j) => j !== rIdx),
                                }))
                              }
                            >
                              <X size={12} />
                            </IconButton>
                          </div>
                        ))}

                      {!day.allDay && (
                        <Button
                          size="1"
                          variant="ghost"
                          onClick={() =>
                            updateDayWithSync(dayIdx, (d) => ({
                              ...d,
                              ranges: [...(d.ranges || []), { start: 13 * 60, end: 17 * 60 }],
                            }))
                          }
                        >
                          <Plus size={12} /> Add range
                        </Button>
                      )}

                      <Button
                        size="1"
                        variant="ghost"
                        onClick={() => {
                          const s = fromTimeInput(breakInputs.start);
                          const e = fromTimeInput(breakInputs.end, true);
                          if (s >= e) return;
                          updateDayWithSync(dayIdx, (d) => applyBreakSplit(d, s, e));
                        }}
                      >
                        Exclude {breakInputs.start}–{breakInputs.end}
                      </Button>
                    </div>
                  )}
                </div>
              );
            })}

            {/* Sync / Copy once controls */}
            <div className="ft-sync-bar">
              <label className="blocker-inline-label">
                <span>Source day</span>
                <select
                  aria-label="Sync source day"
                  value={syncSource}
                  onChange={(e) => setSyncSource(Number(e.target.value))}
                >
                  {DAYS.map((name, i) => (
                    <option key={name} value={i}>{name}</option>
                  ))}
                </select>
              </label>
              <div className="ft-sync-targets">
                {SHORT_DAYS.map((sd, i) =>
                  i === syncSource ? null : (
                    <button
                      key={sd}
                      type="button"
                      className={"ft-day-chip small" + (syncTargets.includes(i) ? " selected" : "")}
                      onClick={() =>
                        setSyncTargets((prev) =>
                          prev.includes(i) ? prev.filter((x) => x !== i) : [...prev, i],
                        )
                      }
                    >
                      {sd}
                    </button>
                  ),
                )}
              </div>
              <Button size="1" variant="soft" onClick={() => setSyncPreview(true)}>
                Sync days
              </Button>
              <Button size="1" variant="outline" color="gray" onClick={() => commitSync(false)}>
                Copy once
              </Button>
            </div>
            {syncPreview && (
              <div className="blocker-impact-box" role="status">
                <strong>Sync preview</strong>
                <p>
                  Linking replaces ranges and exclusions on{" "}
                  {syncTargets.map((i) => DAYS[i]).join(", ")} with {DAYS[syncSource]}.
                  Editing any linked day updates the whole linked set.
                </p>
                <div className="blocker-editor-footer">
                  <Button size="1" onClick={() => commitSync(true)}>Link and replace</Button>
                  <Button size="1" variant="ghost" color="gray" onClick={() => setSyncPreview(false)}>Cancel</Button>
                </div>
              </div>
            )}
          </div>
        )}
      </section>

      {localError && (
        <p className="lock-preview-warning" role="alert">
          <AlertTriangle size={14} aria-hidden="true" />
          <span>{localError}</span>
        </p>
      )}

      <div className="blocker-editor-footer">
        <Button disabled={busy} onClick={validateAndSave}>
          <Check size={15} /> {isNew ? "Create focus time" : "Save focus time"}
        </Button>
        <Button variant="ghost" color="gray" onClick={onCancel} disabled={busy}>
          Cancel
        </Button>
      </div>
    </div>
  );
}

export function FocusTimes({
  rules,
  resolvedTargets,
  profilePreviews,
  pendingEdits,
  act,
  busy,
  onStartSession,
  onNavigateBlockers,
  onConfirmPending,
  onCancelPending,
}) {
  const focusTimes = rules?.focusTimes || [];
  const [editing, setEditing] = useState(null);

  async function saveFocusTime(ft, isNew) {
    const ok = await act(
      { type: "focusTimeSave", focusTime: ft },
      isNew ? `Created ${ft.name}.` : `Saved ${ft.name}.`,
    );
    if (ok !== false) setEditing(null);
  }

  async function duplicateFocusTime(ft) {
    const copy = {
      ...ft,
      id: makeId("ft"),
      name: `${ft.name} copy`.slice(0, 60),
      enabled: false,
      paused: false,
      revision: 1,
      skippedUntil: 0,
    };
    await act({ type: "focusTimeSave", focusTime: copy }, `Duplicated ${ft.name}.`);
  }

  if (editing) {
    return (
      <FocusTimeEditor
        initial={editing.ft}
        isNew={editing.isNew}
        rules={rules}
        profilePreviews={profilePreviews}
        pendingEdits={pendingEdits}
        busy={busy}
        onSave={(ft) => saveFocusTime(ft, editing.isNew)}
        onCreateProfileInline={onNavigateBlockers}
        onEditSharedProfile={onNavigateBlockers}
        onCancel={() => setEditing(null)}
      />
    );
  }

  return (
    <section className="focus-times-page">
      <header className="page-intro">
        <h1>Focus times</h1>
        <p className="intro-quote">
          Protect recurring hours with one blocker profile per group. Separate schedules
          overlap safely — the strongest active restriction wins without concatenating puzzles.
        </p>
      </header>

      <PendingEditsPanel
        edits={pendingEdits}
        busy={busy}
        onConfirm={onConfirmPending}
        onCancel={onCancelPending}
      />

      <div className="blockers-toolbar">
        <Button
          data-guide-target="focus-time"
          disabled={busy}
          onClick={() =>
            setEditing({
              isNew: true,
              ft: {
                id: makeId("ft"),
                name: "",
                enabled: true,
                paused: false,
                revision: 1,
                mode: "simple",
                days: emptyDays().map((d, i) =>
                  i < 5
                    ? { ...d, enabled: true, ranges: [{ start: 9 * 60, end: 17 * 60 }] }
                    : d,
                ),
                syncGroups: [],
                assignments: [],
                skippedUntil: 0,
              },
            })
          }
        >
          <Plus size={15} /> New focus time
        </Button>
        <Button variant="soft" onClick={onStartSession}>
          <Play size={14} /> Start session
        </Button>
      </div>

      <WeeklyOverview rules={rules} profilePreviews={profilePreviews} resolvedTargets={resolvedTargets} />

      <div className="blocker-list">
        {focusTimes.length === 0 ? (
          <div className="panel blocker-empty">
            <p>No focus times configured yet. Create a recurring schedule or start a manual session anytime.</p>
          </div>
        ) : (
          focusTimes.map((ft) => {
            const pendingCount = (pendingEdits || []).filter(
              (e) =>
                e.scopeKey === `focusTime:${ft.id}` ||
                e.scopeKey.startsWith(`assignment:${ft.id}:`),
            ).length;
            return (
              <article key={ft.id} className="panel blocker-card">
                <div className="blocker-card-main">
                  <div className="blocker-card-title">
                    <CalendarClock size={16} aria-hidden="true" />
                    <strong>{ft.name}</strong>
                    <span
                      className={
                        "blocker-badge " +
                        (ft.paused ? "archived" : ft.enabled ? "reducer" : "archived")
                      }
                    >
                      {ft.paused ? "Paused" : ft.enabled ? "Enabled" : "Disabled"}
                    </span>
                    {pendingCount > 0 && (
                      <span className="blocker-badge pending">
                        {pendingCount} pending change{pendingCount === 1 ? "" : "s"}
                      </span>
                    )}
                  </div>
                  <p className="blocker-card-summary">{summarizeCalendar(ft)}</p>
                  <div className="ft-pair-chips">
                    {(ft.assignments || []).map((a) => {
                      const g = (rules.groups || []).find((x) => x.id === a.groupId);
                      const p = (rules.profiles || []).find((x) => x.id === a.profileId);
                      const isBan = p?.mode === "completeBan";
                      return (
                        <span key={a.groupId} className={"ft-pair-chip" + (isBan ? " ban" : "")}>
                          {isBan ? <ShieldBan size={11} /> : <ShieldCheck size={11} />}
                          <b>{g?.name || `Group ${a.groupId}`}</b>: {p?.name || a.profileId}
                        </span>
                      );
                    })}
                  </div>
                </div>
                <div className="blocker-card-actions">
                  <Button
                    size="1"
                    variant="soft"
                    disabled={busy}
                    onClick={() => setEditing({ isNew: false, ft })}
                  >
                    <Pencil size={13} /> Edit
                  </Button>
                  <IconButton
                    variant="ghost"
                    aria-label={ft.paused ? `Resume ${ft.name}` : `Pause ${ft.name}`}
                    disabled={busy || !ft.enabled}
                    onClick={() =>
                      act(
                        { type: "focusTimePause", id: ft.id, paused: !ft.paused },
                        ft.paused ? `Resumed ${ft.name}.` : `Paused ${ft.name}.`,
                      )
                    }
                  >
                    {ft.paused ? <Play size={14} /> : <Pause size={14} />}
                  </IconButton>
                  <IconButton
                    variant="ghost"
                    aria-label={`Duplicate ${ft.name}`}
                    disabled={busy}
                    onClick={() => duplicateFocusTime(ft)}
                  >
                    <Copy size={14} />
                  </IconButton>
                  <IconButton
                    variant="ghost"
                    color="red"
                    aria-label={`Delete ${ft.name}`}
                    disabled={busy}
                    onClick={() => act({ type: "focusTimeDelete", id: ft.id }, `Deleted ${ft.name}.`)}
                  >
                    <Trash2 size={14} />
                  </IconButton>
                </div>
              </article>
            );
          })
        )}
      </div>
    </section>
  );
}
