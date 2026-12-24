//! Shared timeline evaluator, transition finder, and conflict resolver.
//!
//! All enforcement surfaces (hosts sync, website overlays, Mac app hiding,
//! status snapshots, menu bar, and Strict recovery) derive effective rules
//! from this single pure source of truth.

use crate::policy::{self, BlockerMode, BlockerProfile};
use crate::{DayRange, FocusTime, Rules};
use chrono::{DateTime, Datelike, Duration, Local, TimeZone, Timelike};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Explicit three-state coverage model.
/// A missing finite end timestamp must NEVER be treated as inactive.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum CoverageState {
    #[default]
    Inactive,
    ActiveUntil {
        end: i64,
    },
    ActiveContinuous,
}

impl CoverageState {
    pub fn is_active(self) -> bool {
        !matches!(self, Self::Inactive)
    }

    pub fn is_continuous(self) -> bool {
        matches!(self, Self::ActiveContinuous)
    }

    pub fn end_timestamp(self) -> Option<i64> {
        match self {
            Self::ActiveUntil { end } => Some(end),
            Self::Inactive | Self::ActiveContinuous => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContributingRule {
    pub source: String, // "schedule" | "manual" | "pomodoro" | "dailyLimit"
    pub source_id: String,
    pub source_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group_id: Option<u32>,
    pub profile_id: String,
    pub profile_name: String,
    pub profile_revision: u64,
    pub mode: BlockerMode,
    pub minimum_secs: u64,
    pub final_wait_secs: u64,
    pub coverage: CoverageState,
    pub strict: bool,
    pub is_winner: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TargetResolution {
    pub target: String,
    pub blocked: bool,
    pub unrestricted: bool,
    pub access_available: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>, // "completeBan" | "dailyLimitExhausted" | "reducer" | "break"
    #[serde(skip_serializing_if = "Option::is_none")]
    pub winning_profile_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub winning_profile_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub winning_profile_revision: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub winning_mode: Option<BlockerMode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub winning_minimum_secs: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub winning_final_wait_secs: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub win_reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub winning_source_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub winning_source_name: Option<String>,
    pub coverage: CoverageState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_rule_change: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub access_available_at: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub break_until: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub daily_limit_remaining_secs: Option<u64>,
    pub daily_limit_exhausted: bool,
    pub permitted_actions: Vec<String>,
    pub contributors: Vec<ContributingRule>,
    // The gate needs the exact revision. Status clients already have the profile metadata.
    #[serde(skip)]
    pub winning_profile_snapshot: Option<BlockerProfile>,
}

impl TargetResolution {
    pub fn profile_key(&self) -> Option<(String, u64)> {
        self.winning_profile_id.clone().zip(self.winning_profile_revision)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolutionSnapshot {
    pub coverage: CoverageState,
    pub strict_active: bool,
    pub strict_continuous: bool,
    pub strict_until: Option<i64>,
    pub next_rule_change: Option<i64>,
    pub access_available_at: Option<i64>,
    pub scheduled_active: bool,
    pub manual_active: bool,
    pub active_focus_time_ids: Vec<String>,
    pub blocked_sites: Vec<String>,
    pub blocked_apps: Vec<String>,
    pub complete_ban_targets: Vec<String>,
    pub exhausted_targets: Vec<String>,
    pub targets: Vec<TargetResolution>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reporting_period_label: Option<String>,
}

const LOOKAHEAD_MINUTES: i64 = 8 * 1440;

fn floor_minute(at: DateTime<Local>) -> Option<DateTime<Local>> {
    at.with_second(0)?.with_nanosecond(0)
}

/// Merge adjacent or overlapping daytime ranges (`start < end`) within a single day.
/// Overnight ranges (`end < start`) are preserved separately sorted by start time.
pub fn merge_day_ranges(ranges: &[DayRange]) -> Vec<DayRange> {
    let mut daytime: Vec<DayRange> = ranges
        .iter()
        .filter(|r| r.start < r.end)
        .cloned()
        .collect();
    let mut overnight: Vec<DayRange> = ranges
        .iter()
        .filter(|r| r.end < r.start)
        .cloned()
        .collect();
    daytime.sort_by_key(|r| (r.start, r.end));
    let mut merged: Vec<DayRange> = Vec::new();
    for r in daytime {
        if let Some(last) = merged.last_mut() {
            if r.start <= last.end {
                last.end = last.end.max(r.end);
                continue;
            }
        }
        merged.push(r);
    }
    overnight.sort_by_key(|r| (r.start, r.end));
    merged.extend(overnight);
    merged
}

/// Returns true if the given calendar minute falls inside `ft` for `group_id`
/// (ignoring `ft.skipped_until`). Uses half-open intervals `[start, end)`.
pub fn focus_time_calendar_covers_group(
    ft: &FocusTime,
    group_id: u32,
    at: DateTime<Local>,
    strict_mode: bool,
) -> bool {
    if !ft.enabled || ft.paused || ft.days.len() != 7 {
        return false;
    }
    if !ft.assignments.iter().any(|a| a.group_id == group_id) {
        return false;
    }
    let weekday = at.weekday().num_days_from_monday() as usize;
    let prev_weekday = (weekday + 6) % 7;
    let minute = at.hour() * 60 + at.minute();

    let day = &ft.days[weekday];
    let prev_day = &ft.days[prev_weekday];

    let in_today = day.enabled
        && (day.all_day
            || day.ranges.iter().any(|r| {
                if r.start < r.end {
                    minute >= r.start && minute < r.end
                } else if r.end < r.start {
                    minute >= r.start
                } else {
                    false
                }
            }));

    let in_prev_overnight = prev_day.enabled
        && !prev_day.all_day
        && prev_day
            .ranges
            .iter()
            .any(|r| r.end < r.start && minute < r.end);

    if !in_today && !in_prev_overnight {
        return false;
    }

    let excluded_by = |ex: &crate::DayExclusion| -> bool {
        if ex.from_planned_window && strict_mode {
            return false;
        }
        let scoped_match = match &ex.group_ids {
            None => true,
            Some(ids) => ids.contains(&group_id),
        };
        if !scoped_match {
            return false;
        }
        if ex.start < ex.end {
            minute >= ex.start && minute < ex.end
        } else if ex.end < ex.start {
            false
        } else {
            false
        }
    };

    if day.exclusions.iter().any(excluded_by) {
        return false;
    }
    // Check overnight exclusion starting on the previous day spilling into this morning.
    let excluded_from_prev = prev_day.exclusions.iter().any(|ex| {
        if ex.from_planned_window && strict_mode {
            return false;
        }
        let scoped_match = match &ex.group_ids {
            None => true,
            Some(ids) => ids.contains(&group_id),
        };
        scoped_match && ex.end < ex.start && minute < ex.end
    });
    if excluded_from_prev {
        return false;
    }
    // Also check overnight exclusion starting today after `ex.start`.
    let excluded_overnight_today = day.exclusions.iter().any(|ex| {
        if ex.from_planned_window && strict_mode {
            return false;
        }
        let scoped_match = match &ex.group_ids {
            None => true,
            Some(ids) => ids.contains(&group_id),
        };
        scoped_match && ex.end < ex.start && minute >= ex.start
    });
    if excluded_overnight_today {
        return false;
    }

    true
}

pub fn focus_time_active_for_group(
    ft: &FocusTime,
    group_id: u32,
    at: DateTime<Local>,
    strict_mode: bool,
) -> bool {
    if at.timestamp() < ft.skipped_until {
        return false;
    }
    focus_time_calendar_covers_group(ft, group_id, at, strict_mode)
}

pub fn focus_time_any_active(ft: &FocusTime, at: DateTime<Local>, strict_mode: bool) -> bool {
    ft.assignments
        .iter()
        .any(|a| focus_time_active_for_group(ft, a.group_id, at, strict_mode))
}

/// Returns true when the given schedule alone covers the entire upcoming 8-day window for `group_id`.
pub fn focus_time_group_coverage(
    ft: &FocusTime,
    group_id: u32,
    at: DateTime<Local>,
    strict_mode: bool,
) -> CoverageState {
    if !focus_time_active_for_group(ft, group_id, at, strict_mode) {
        return CoverageState::Inactive;
    }
    let Some(base) = floor_minute(at) else {
        return CoverageState::Inactive;
    };
    for m in 1..=LOOKAHEAD_MINUTES {
        let t = base + Duration::minutes(m);
        if !focus_time_active_for_group(ft, group_id, t, strict_mode) {
            return CoverageState::ActiveUntil { end: t.timestamp() };
        }
    }
    CoverageState::ActiveContinuous
}

/// Returns coverage across ALL enabled focus times (and legacy schedule if pre-v2).
pub fn schedule_coverage(rules: &Rules, at: DateTime<Local>) -> CoverageState {
    if !scheduled_any_active(rules, at) {
        return CoverageState::Inactive;
    }
    let Some(base) = floor_minute(at) else {
        return CoverageState::Inactive;
    };
    for m in 1..=LOOKAHEAD_MINUTES {
        let t = base + Duration::minutes(m);
        if !scheduled_any_active(rules, t) {
            return CoverageState::ActiveUntil { end: t.timestamp() };
        }
    }
    CoverageState::ActiveContinuous
}

pub fn scheduled_any_active(rules: &Rules, at: DateTime<Local>) -> bool {
    if rules.schema_version >= crate::SCHEMA_VERSION || !rules.focus_times.is_empty() {
        rules
            .focus_times
            .iter()
            .any(|ft| focus_time_any_active(ft, at, rules.strict_mode))
    } else {
        at.timestamp() >= rules.skipped_until && rules.schedule.active(at)
    }
}

pub fn next_schedule_transition(rules: &Rules, at: DateTime<Local>) -> Option<i64> {
    if rules.schema_version >= crate::SCHEMA_VERSION
        && !rules.focus_times.iter().any(|ft| ft.enabled && !ft.paused)
    {
        return None;
    }
    let active_now = scheduled_any_active(rules, at);
    let base = floor_minute(at)?;
    for m in 1..=LOOKAHEAD_MINUTES {
        let t = base + Duration::minutes(m);
        if scheduled_any_active(rules, t) != active_now {
            return Some(t.timestamp());
        }
    }
    None
}

fn manual_covers_target(rules: &Rules, target: &str, now: i64) -> bool {
    if rules.manual_end(now) <= now {
        return false;
    }
    // Pomodoro rest suspends ONLY that manual run's own protection when configured.
    if rules.in_pomodoro_break(now) {
        return false;
    }
    if !rules.manual_targets.is_empty() || !rules.manual_group_ids.is_empty() {
        if rules.manual_targets.iter().any(|t| t == target) {
            return true;
        }
        for &gid in &rules.manual_group_ids {
            if let Some(g) = rules.groups.iter().find(|g| g.id == gid) {
                if target.starts_with("app:") {
                    if g.apps.iter().any(|a| format!("app:{}", a.id) == target) {
                        return true;
                    }
                } else if g.sites.iter().any(|s| s == target) {
                    return true;
                }
            }
        }
        return false;
    }
    // Legacy manual sessions can outlive a temporary group choice.
    if rules.groups.is_empty() {
        return !target.starts_with("app:") && rules.sites.iter().any(|s| s == target);
    }
    rules.groups.iter().any(|group| group.enabled_at(now) && group_contains(group, target))
}

fn group_contains(group: &crate::Group, target: &str) -> bool {
    match target.strip_prefix("app:") {
        Some(bundle) => group.apps.iter().any(|app| app.id == bundle),
        None => group.sites.iter().any(|site| site == target),
    }
}

fn manual_profile(rules: &Rules) -> BlockerProfile {
    if let Some(snap) = &rules.manual_profile_snapshot {
        return snap.clone();
    }
    if let Some(id) = &rules.manual_profile_id {
        if let Some(p) = rules.profile_by_id(id) {
            return p.clone();
        }
    }
    rules.effective_profile_for_legacy()
}

fn profile_metrics(profile: &BlockerProfile) -> (u64, u64) {
    if profile.mode == BlockerMode::CompleteBan {
        return (u64::MAX, u64::MAX);
    }
    match policy::preview_profile(profile) {
        Ok(p) => (p.total_minimum_secs, p.final_wait_secs),
        Err(_) => (policy::DEFAULT_WAIT_ONLY_SECS, policy::DEFAULT_WAIT_ONLY_SECS),
    }
}

fn active_schedule_signature(rules: &Rules, target: &str, at: DateTime<Local>) -> Vec<(String, u32, String)> {
    let mut sig = Vec::new();
    if rules.schema_version >= crate::SCHEMA_VERSION || !rules.focus_times.is_empty() {
        for ft in &rules.focus_times {
            for a in &ft.assignments {
                if !focus_time_active_for_group(ft, a.group_id, at, rules.strict_mode) {
                    continue;
                }
                if let Some(g) = rules.groups.iter().find(|g| g.id == a.group_id) {
                    let matched = if let Some(bundle) = target.strip_prefix("app:") {
                        g.apps.iter().any(|app| app.id == bundle)
                    } else {
                        g.sites.iter().any(|s| s == target)
                    };
                    if matched {
                        sig.push((ft.id.clone(), a.group_id, a.profile_id.clone()));
                    }
                }
            }
        }
    } else if rules.scheduled(at)
        && rules
            .enabled_items_at(at, target.starts_with("app:"))
            .iter()
            .any(|item| item == target)
    {
        sig.push(("legacy-schedule".into(), 0, String::new()));
    }
    sig
}

fn target_active_in_schedules(rules: &Rules, target: &str, at: DateTime<Local>) -> bool {
    !active_schedule_signature(rules, target, at).is_empty()
}

fn target_active_at(rules: &Rules, target: &str, at: DateTime<Local>) -> bool {
    manual_covers_target(rules, target, at.timestamp()) || target_active_in_schedules(rules, target, at)
}

fn target_coverage_and_transitions(
    rules: &Rules,
    target: &str,
    at: DateTime<Local>,
    daily_exhausted: bool,
    has_schedule: bool,
) -> (CoverageState, Option<i64>, Option<i64>) {
    let now = at.timestamp();
    let schedule_active = target_active_in_schedules(rules, target, at);
    let manual_active = manual_covers_target(rules, target, now);
    let active_now = schedule_active || manual_active || daily_exhausted;

    // Next local midnight for exhausted daily limits.
    let next_midnight = (at.date_naive() + Duration::days(1))
        .and_hms_opt(0, 0, 0)
        .and_then(|dt| Local.from_local_datetime(&dt).earliest())
        .map(|dt| dt.timestamp());

    // Collect finite non-schedule transitions (manual/pomodoro phase end, breaks, daily midnight).
    let mut point_transitions: Vec<i64> = Vec::new();
    let manual_end = rules.manual_end(now);
    if manual_end > now {
        point_transitions.push(manual_end);
    }
    if let Some(pomo) = rules.active_pomodoro(now) {
        if pomo.phase_end > now {
            point_transitions.push(pomo.phase_end);
        }
    }
    if rules.break_until > now {
        point_transitions.push(rules.break_until);
    }
    if let Some(&sb) = rules.site_breaks.get(target) {
        if sb > now {
            point_transitions.push(sb);
        }
    }
    if daily_exhausted {
        if let Some(mid) = next_midnight {
            if mid > now {
                point_transitions.push(mid);
            }
        }
    }

    if !active_now {
        // A target outside every schedule cannot start in the next eight days
        // unless a manual session or a future Pomodoro could still cover it.
        if !has_schedule && manual_end <= now
            && !rules.pomodoro.as_ref().is_some_and(|p| p.started_at > now)
        {
            return (CoverageState::Inactive, point_transitions.into_iter().min(), None);
        }
        // Find next start across schedules (up to 8 days).
        let mut next_start: Option<i64> = None;
        if let Some(base) = floor_minute(at) {
            for m in 1..=LOOKAHEAD_MINUTES {
                let t = base + Duration::minutes(m);
                if target_active_at(rules, target, t) {
                    next_start = Some(t.timestamp());
                    break;
                }
            }
        }
        let next_change = point_transitions
            .into_iter()
            .chain(next_start)
            .min();
        return (CoverageState::Inactive, next_change, None);
    }

    // Check if any schedule covers every minute continuously across the next 8 days.
    let schedule_continuous = schedule_active
        && floor_minute(at).is_some_and(|base| {
            (1..=LOOKAHEAD_MINUTES)
                .all(|m| target_active_in_schedules(rules, target, base + Duration::minutes(m)))
        });

    let access_available_at = if schedule_continuous {
        None
    } else if let Some(base) = floor_minute(at) {
        let mut found = None;
        for m in 1..=LOOKAHEAD_MINUTES {
            let t = base + Duration::minutes(m);
            let ts = t.timestamp();
            let limit_blocks = daily_exhausted && next_midnight.is_some_and(|mid| ts < mid);
            if !limit_blocks && !target_active_at(rules, target, t) {
                found = Some(ts);
                break;
            }
        }
        found
    } else {
        None
    };

    // Next rule change is the earliest minute where ANY contributing rule for this target changes
    // (or a point transition occurs), distinct from access_available_at when another rule continues.
    let mut first_sched_change: Option<i64> = None;
    let sig_now = active_schedule_signature(rules, target, at);
    if let Some(base) = floor_minute(at).filter(|_| has_schedule) {
        for m in 1..=LOOKAHEAD_MINUTES {
            let t = base + Duration::minutes(m);
            if active_schedule_signature(rules, target, t) != sig_now {
                first_sched_change = Some(t.timestamp());
                break;
            }
        }
    }
    let next_rule_change = point_transitions
        .into_iter()
        .chain(first_sched_change)
        .min();

    let coverage = if schedule_continuous {
        CoverageState::ActiveContinuous
    } else if let Some(end) = access_available_at {
        CoverageState::ActiveUntil { end }
    } else if daily_exhausted {
        next_midnight
            .map(|end| CoverageState::ActiveUntil { end })
            .unwrap_or(CoverageState::ActiveContinuous)
    } else {
        CoverageState::ActiveContinuous
    };

    (coverage, next_rule_change, access_available_at)
}

/// Resolves effective rules for every configured or active target at `at`.
/// `exhausted_targets`: targets whose daily limit has reached 0 remaining for the local day.
/// `limit_remaining_secs`: optional remaining seconds per daily-limited target.
pub fn resolve(
    rules: &Rules,
    at: DateTime<Local>,
    exhausted_targets: &BTreeSet<String>,
    limit_remaining_secs: &BTreeMap<String, u64>,
) -> ResolutionSnapshot {
    let now = at.timestamp();
    let is_v2 = rules.schema_version >= crate::SCHEMA_VERSION || !rules.focus_times.is_empty();

    // Collect universe of targets that matter right now.
    let mut universe = BTreeSet::new();
    for g in &rules.groups {
        for s in &g.sites {
            universe.insert(s.clone());
        }
        for a in &g.apps {
            universe.insert(format!("app:{}", a.id));
        }
    }
    for t in &rules.manual_targets {
        universe.insert(t.clone());
    }
    for dl in &rules.daily_limits {
        if dl.enabled {
            universe.insert(dl.target.clone());
        }
    }
    if !is_v2 {
        for s in &rules.sites {
            universe.insert(s.clone());
        }
    }

    let mut active_focus_time_ids = Vec::new();
    if is_v2 {
        for ft in &rules.focus_times {
            if focus_time_any_active(ft, at, rules.strict_mode) {
                active_focus_time_ids.push(ft.id.clone());
            }
        }
    } else if rules.scheduled(at) {
        active_focus_time_ids.push("legacy-schedule".into());
    }

    let scheduled_active = !active_focus_time_ids.is_empty();
    let manual_active = rules.manual_end(now) > now;
    let pomo_rest_suspends_manual = rules.in_pomodoro_break(now);
    let mut targets_out = Vec::with_capacity(universe.len());
    let mut blocked_sites = Vec::new();
    let mut blocked_apps = Vec::new();
    let mut complete_ban_targets = Vec::new();
    let mut exhausted_out = Vec::new();

    // Determine overall coverage across schedules + manual session.
    let sched_cov = schedule_coverage(rules, at);
    let manual_end = rules.manual_end(now);
    // A manual run bridges any gaps until its own end. The schedule at that
    // instant determines whether coverage continues, without changing which
    // rules contribute to each target right now.
    let overall_coverage = if manual_active && !sched_cov.is_continuous() {
        match Local.timestamp_opt(manual_end, 0).single().map(|end| schedule_coverage(rules, end)) {
            Some(coverage) if coverage.is_active() => coverage,
            _ => CoverageState::ActiveUntil { end: manual_end },
        }
    } else {
        sched_cov
    };

    // Targets in the same groups follow the same calendar even across overnight
    // ranges and exclusions. Share only within this resolution and keep each
    // target's exceptions, manual selection and daily exhaustion distinct.
    let scheduled_groups: BTreeSet<_> = rules.focus_times.iter()
        .filter(|ft| ft.enabled && !ft.paused)
        .flat_map(|ft| ft.assignments.iter().map(|a| a.group_id))
        .collect();
    let mut transitions = BTreeMap::new();
    let mut group_coverage = BTreeMap::new();
    for target in universe {
        let mut contributors: Vec<ContributingRule> = Vec::new();
        let mut profile_snapshots = BTreeMap::new();

        // 1. Focus time / schedule contributions
        if is_v2 {
            for ft in &rules.focus_times {
                for a in &ft.assignments {
                    if !focus_time_active_for_group(ft, a.group_id, at, rules.strict_mode) {
                        continue;
                    }
                    let Some(group) = rules.groups.iter().find(|g| g.id == a.group_id) else {
                        continue;
                    };
                    if !group_contains(group, &target) {
                        continue;
                    }
                    let Some(profile) = rules.profile_by_id(&a.profile_id) else {
                        continue;
                    };
                    let key = (profile.id.clone(), profile.revision);
                    if profile_snapshots.contains_key(&key) {
                        continue;
                    }
                    let (min_secs, wait_secs) = profile_metrics(profile);
                    let cov = *group_coverage.entry((&ft.id, a.group_id)).or_insert_with(|| {
                        focus_time_group_coverage(ft, a.group_id, at, rules.strict_mode)
                    });
                    profile_snapshots.insert(key, profile.clone());
                    contributors.push(ContributingRule {
                        source: "schedule".into(),
                        source_id: ft.id.clone(),
                        source_name: ft.name.clone(),
                        group_id: Some(a.group_id),
                        profile_id: profile.id.clone(),
                        profile_name: profile.name.clone(),
                        profile_revision: profile.revision,
                        mode: profile.mode,
                        minimum_secs: min_secs,
                        final_wait_secs: wait_secs,
                        coverage: cov,
                        strict: rules.strict_mode,
                        is_winner: false,
                    });
                }
            }
        } else if rules.scheduled(at)
            && rules
                .enabled_items_at(at, target.starts_with("app:"))
                .iter()
                .any(|item| item == &target)
        {
            let profile = rules.effective_profile_for_legacy();
            let (min_secs, wait_secs) = profile_metrics(&profile);
            profile_snapshots.insert((profile.id.clone(), profile.revision), profile.clone());
            contributors.push(ContributingRule {
                source: "schedule".into(),
                source_id: "legacy-schedule".into(),
                source_name: "Working hours".into(),
                group_id: None,
                profile_id: profile.id.clone(),
                profile_name: profile.name.clone(),
                profile_revision: profile.revision,
                mode: profile.mode,
                minimum_secs: min_secs,
                final_wait_secs: wait_secs,
                coverage: sched_cov,
                strict: rules.strict_mode,
                is_winner: false,
            });
        }

        // 2. Manual / Pomodoro session contribution
        if manual_active && !pomo_rest_suspends_manual && manual_covers_target(rules, &target, now)
        {
            let profile = manual_profile(rules);
            let key = (profile.id.clone(), profile.revision);
            if !profile_snapshots.contains_key(&key) {
                let (min_secs, wait_secs) = profile_metrics(&profile);
                let (src, src_id, src_name) = if let Some(pomo) = &rules.pomodoro {
                    ("pomodoro", format!("pomo:{}", pomo.started_at), "Pomodoro session")
                } else {
                    (
                        "manual",
                        format!(
                            "manual:{}",
                            if rules.focus_started_at > 0 {
                                rules.focus_started_at
                            } else {
                                rules.focus_until
                            }
                        ),
                        "Focus session",
                    )
                };
                profile_snapshots.insert(key, profile.clone());
                contributors.push(ContributingRule {
                    source: src.into(),
                    source_id: src_id,
                    source_name: src_name.into(),
                    group_id: None,
                    profile_id: profile.id.clone(),
                    profile_name: profile.name.clone(),
                    profile_revision: profile.revision,
                    mode: profile.mode,
                    minimum_secs: min_secs,
                    final_wait_secs: wait_secs,
                    coverage: CoverageState::ActiveUntil { end: manual_end },
                    strict: rules.strict_mode,
                    is_winner: false,
                });
            }
        }

        // 3. Daily limit state
        let daily_remaining = limit_remaining_secs.get(&target).copied();
        let daily_exhausted = exhausted_targets.contains(&target)
            || daily_remaining.is_some_and(|rem| rem == 0);

        let (coverage, next_rule_change, access_available_at) = if is_v2 && !rules.groups.is_empty() {
            let groups: Vec<_> = rules.groups.iter()
                .filter(|g| group_contains(g, &target))
                .map(|g| g.id)
                .collect();
            let has_schedule = groups.iter().any(|id| scheduled_groups.contains(id));
            let key = (
                groups, rules.manual_targets.contains(&target), daily_exhausted,
                rules.site_breaks.get(&target).copied().filter(|end| *end > now),
            );
            *transitions.entry(key).or_insert_with(|| {
                target_coverage_and_transitions(rules, &target, at, daily_exhausted, has_schedule)
            })
        } else {
            target_coverage_and_transitions(rules, &target, at, daily_exhausted, true)
        };

        // Determine winner using Section 5 contract:
        // 1) Exhausted daily cap or any active CompleteBan blocks unconditionally.
        // 2) Among reducers, greatest minimum completion time, then longest final wait, then stable profile ID.
        // 3) No contributors => freely available.
        let mut winning_idx: Option<usize> = None;
        let mut win_reason: Option<String> = None;

        if !contributors.is_empty() {
            if let Some((idx, _)) = contributors
                .iter()
                .enumerate()
                .find(|(_, c)| c.mode == BlockerMode::CompleteBan)
            {
                winning_idx = Some(idx);
                win_reason = Some("Complete ban takes precedence over reducers.".into());
            } else {
                let best = contributors.iter().enumerate().max_by(|(_, a), (_, b)| {
                    a.minimum_secs
                        .cmp(&b.minimum_secs)
                        .then_with(|| a.final_wait_secs.cmp(&b.final_wait_secs))
                        // Lexicographically smaller ID wins ties deterministically.
                        .then_with(|| b.profile_id.cmp(&a.profile_id))
                });
                if let Some((idx, winner)) = best {
                    winning_idx = Some(idx);
                    win_reason = Some(if contributors.len() == 1 {
                        format!("{} is the active profile.", winner.profile_name)
                    } else {
                        format!(
                            "{} has the longest minimum unlock ({}s).",
                            winner.profile_name, winner.minimum_secs
                        )
                    });
                }
            }
        }

        if let Some(idx) = winning_idx {
            contributors[idx].is_winner = true;
        }

        let winner = winning_idx.map(|i| &contributors[i]);
        let has_complete_ban = winner.is_some_and(|w| w.mode == BlockerMode::CompleteBan);
        let unrestricted = contributors.is_empty() && !daily_exhausted;

        let matches_profile = |(id, rev): &(String, u64)| {
            winner.is_some_and(|w| w.profile_id == *id && w.profile_revision == *rev)
        };
        let whole_break = (rules.break_until > now && rules.whole_break_profiles.as_ref()
            .is_none_or(|profiles| profiles.get(&target).is_some_and(matches_profile)))
            .then_some(rules.break_until);
        let site_break = rules.site_breaks.get(&target).copied().filter(|&end| {
            end > now && rules.site_break_profiles.get(&target).is_none_or(matches_profile)
        });
        let active_break_end = whole_break.max(site_break);

        let (blocked, access_available, reason, permitted_actions) = if daily_exhausted {
            exhausted_out.push(target.clone());
            (
                true,
                false,
                Some("dailyLimitExhausted".into()),
                vec!["backToWork".into(), "closeTab".into(), "manageProtection".into()],
            )
        } else if has_complete_ban {
            complete_ban_targets.push(target.clone());
            (
                true,
                false,
                Some("completeBan".into()),
                vec!["backToWork".into(), "closeTab".into(), "manageProtection".into()],
            )
        } else if unrestricted {
            (false, true, None, vec![])
        } else if active_break_end.is_some() {
            (
                false,
                true,
                Some("break".into()),
                vec!["blockNow".into(), "manageProtection".into()],
            )
        } else {
            (
                true,
                false,
                Some("reducer".into()),
                vec!["unlock".into(), "backToWork".into(), "manageProtection".into()],
            )
        };

        if blocked {
            if target.starts_with("app:") {
                blocked_apps.push(target.clone());
            } else {
                blocked_sites.push(target.clone());
            }
        }

        let winning_snapshot = winner.and_then(|w| {
            profile_snapshots.remove(&(w.profile_id.clone(), w.profile_revision))
        });

        targets_out.push(TargetResolution {
            target,
            blocked,
            unrestricted,
            access_available,
            reason,
            winning_profile_id: winner.map(|w| w.profile_id.clone()),
            winning_profile_name: winner.map(|w| w.profile_name.clone()),
            winning_profile_revision: winner.map(|w| w.profile_revision),
            winning_mode: winner.map(|w| w.mode),
            winning_minimum_secs: winner.map(|w| w.minimum_secs),
            winning_final_wait_secs: winner.map(|w| w.final_wait_secs),
            win_reason,
            winning_source_id: winner.map(|w| w.source_id.clone()),
            winning_source_name: winner.map(|w| w.source_name.clone()),
            coverage,
            next_rule_change,
            access_available_at,
            break_until: if has_complete_ban || daily_exhausted || unrestricted {
                None
            } else {
                active_break_end
            },
            daily_limit_remaining_secs: daily_remaining,
            daily_limit_exhausted: daily_exhausted,
            permitted_actions,
            contributors,
            winning_profile_snapshot: winning_snapshot,
        });
    }

    let strict_active = rules.strict_mode && overall_coverage.is_active();
    let strict_continuous = rules.strict_mode && overall_coverage.is_continuous();
    let strict_until = if strict_active {
        overall_coverage.end_timestamp()
    } else {
        None
    };

    let next_rule_change = targets_out
        .iter()
        .filter_map(|t| t.next_rule_change)
        .chain(next_schedule_transition(rules, at))
        .min();

    let access_available_at = overall_coverage.end_timestamp();
    let reporting_period_label = overall_coverage
        .is_continuous()
        .then(|| "Today".to_owned());

    ResolutionSnapshot {
        coverage: overall_coverage,
        strict_active,
        strict_continuous,
        strict_until,
        next_rule_change,
        access_available_at,
        scheduled_active,
        manual_active,
        active_focus_time_ids,
        blocked_sites,
        blocked_apps,
        complete_ban_targets,
        exhausted_targets: exhausted_out,
        targets: targets_out,
        reporting_period_label,
    }
}

/// Computes the stable reporting/session ID.
/// Continuous schedules return a local-day key (`today:YYYY-MM-DD`) so reporting
/// rolls over cleanly at midnight without interrupting enforcement or pending edits.
pub fn active_session_id(rules: &Rules, at: DateTime<Local>) -> Option<String> {
    let now = at.timestamp();
    if rules.active_pomodoro(now).is_some() {
        if let Some(pomo) = &rules.pomodoro {
            return Some(format!("pomo:{}", pomo.started_at));
        }
    }
    if rules.focus_until > now {
        let start = if rules.focus_started_at > 0 {
            rules.focus_started_at
        } else {
            rules.focus_until
        };
        return Some(format!("manual:{start}"));
    }
    match schedule_coverage(rules, at) {
        CoverageState::Inactive => None,
        CoverageState::ActiveUntil { end } => Some(format!("sched:{end}")),
        CoverageState::ActiveContinuous => {
            Some(format!("today:{}", crate::stats::local_date_key(&at)))
        }
    }
}

/// Split a broad request spanning targets into per-effective-profile buckets so an
/// easier profile can never be used to unlock harder targets.
pub fn split_targets_by_profile(
    resolution: &ResolutionSnapshot,
    requested_targets: &[String],
) -> BTreeMap<String, Vec<String>> {
    let mut buckets: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for t in requested_targets {
        if let Some(res) = resolution.targets.iter().find(|r| &r.target == t) {
            if let Some(pid) = &res.winning_profile_id {
                buckets.entry(pid.clone()).or_default().push(t.clone());
            }
        }
    }
    buckets
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DayExclusion, DaySchedule, FocusAssignment, Group, ScheduleMode};

    fn make_profile(id: &str, name: &str, mode: BlockerMode, steps: Vec<policy::ProfileStep>) -> BlockerProfile {
        BlockerProfile {
            id: id.into(),
            name: name.into(),
            revision: 1,
            mode,
            steps,
            final_wait_secs: None,
            archived: false,
        }
    }

    fn wait_profile(id: &str, name: &str, secs: u64) -> BlockerProfile {
        make_profile(
            id,
            name,
            BlockerMode::Reducer,
            vec![policy::ProfileStep {
                id: "w1".into(),
                kind: policy::ProfileStepKind::Wait { duration_secs: secs },
            }],
        )
    }

    fn deep_work_rules() -> Rules {
        let mut r = Rules::new_install();
        r.groups = vec![
            Group {
                id: 1,
                name: "Social".into(),
                sites: vec!["x.com".into(), "instagram.com".into()],
                apps: vec![],
                enabled: true,
                session_choice: None,
                choice_until: 0,
            },
            Group {
                id: 2,
                name: "Video".into(),
                sites: vec!["youtube.com".into()],
                apps: vec![],
                enabled: true,
                session_choice: None,
                choice_until: 0,
            },
            Group {
                id: 3,
                name: "Messaging".into(),
                sites: vec!["slack.com".into()],
                apps: vec![],
                enabled: true,
                session_choice: None,
                choice_until: 0,
            },
        ];
        r.profiles = vec![
            wait_profile("everyday-15", "Quick pause", 15),
            make_profile(
                "study-sudoku",
                "Study break",
                BlockerMode::Reducer,
                vec![policy::ProfileStep {
                    id: "s1".into(),
                    kind: policy::ProfileStepKind::Sudoku {
                        size: policy::SudokuSize::Mini,
                        tier: 8,
                    },
                }],
            ),
            make_profile("complete-ban", "No scrolling", BlockerMode::CompleteBan, vec![]),
        ];

        // Weekday Deep work: 09:00-12:00 and 13:00-17:00
        let mut dw_days = FocusTime::empty_days();
        for d in 0..5 {
            dw_days[d] = DaySchedule {
                enabled: true,
                all_day: false,
                ranges: vec![
                    DayRange { start: 9 * 60, end: 12 * 60 },
                    DayRange { start: 13 * 60, end: 17 * 60 },
                ],
                exclusions: vec![],
            };
        }
        // Everyday 24/7 reducer on Social
        let mut ev_days = FocusTime::empty_days();
        for d in 0..7 {
            ev_days[d] = DaySchedule {
                enabled: true,
                all_day: true,
                ranges: vec![],
                exclusions: vec![],
            };
        }

        r.focus_times = vec![
            FocusTime {
                id: "everyday".into(),
                name: "Everyday reducer".into(),
                enabled: true,
                paused: false,
                revision: 1,
                mode: ScheduleMode::Simple,
                days: ev_days,
                sync_groups: vec![],
                assignments: vec![FocusAssignment {
                    group_id: 1,
                    profile_id: "everyday-15".into(),
                }],
                skipped_until: 0,
            },
            FocusTime {
                id: "deep-work".into(),
                name: "Deep work".into(),
                enabled: true,
                paused: false,
                revision: 1,
                mode: ScheduleMode::Advanced,
                days: dw_days,
                sync_groups: vec![],
                assignments: vec![
                    FocusAssignment {
                        group_id: 1,
                        profile_id: "complete-ban".into(),
                    },
                    FocusAssignment {
                        group_id: 2,
                        profile_id: "study-sudoku".into(),
                    },
                    FocusAssignment {
                        group_id: 3,
                        profile_id: "everyday-15".into(),
                    },
                ],
                skipped_until: 0,
            },
        ];
        r
    }

    #[test]
    fn shared_calendars_preserve_each_targets_exceptions() {
        let at = Local.with_ymd_and_hms(2026, 11, 9, 10, 0, 5).unwrap();
        let mut rules = deep_work_rules();
        rules.groups.push(Group {
            id: 4,
            name: "Unscheduled".into(),
            sites: vec!["a.test".into(), "b.test".into(), "c.test".into()],
            apps: vec![],
            enabled: true,
            session_choice: None,
            choice_until: 0,
        });
        rules.groups[1].sites.push("video.test".into());
        rules.site_breaks.insert("youtube.com".into(), at.timestamp() + 17);
        let exhausted = BTreeSet::from(["c.test".to_string()]);
        for manual in [false, true] {
            if manual {
                rules.focus_until = at.timestamp() + 90;
                rules.manual_targets = vec!["a.test".into()];
            }
            let snap = resolve(&rules, at, &exhausted, &BTreeMap::new());
            for t in snap.targets {
                let reference = target_coverage_and_transitions(
                    &rules, &t.target, at, exhausted.contains(&t.target), true,
                );
                assert_eq!(
                    (t.coverage, t.next_rule_change, t.access_available_at),
                    reference, "target {} with manual={manual}", t.target,
                );
            }
        }
    }

    #[test]
    fn deep_work_lunch_gap_and_24_7_overlap_match_spec() {
        let r = deep_work_rules();
        // Monday 10:00 — Deep work active + Everyday active
        let mon_10 = Local.with_ymd_and_hms(2026, 11, 9, 10, 0, 0).unwrap();
        let snap10 = resolve(&r, mon_10, &BTreeSet::new(), &BTreeMap::new());
        assert_eq!(snap10.coverage, CoverageState::ActiveContinuous);
        assert_eq!(snap10.reporting_period_label.as_deref(), Some("Today"));

        let x10 = snap10.targets.iter().find(|t| t.target == "x.com").unwrap();
        assert_eq!(x10.winning_mode, Some(BlockerMode::CompleteBan));
        assert_eq!(x10.reason.as_deref(), Some("completeBan"));
        assert_eq!(x10.coverage, CoverageState::ActiveContinuous);
        assert!(x10.access_available_at.is_none());
        assert!(x10.next_rule_change.is_some()); // 12:00 when Deep work ends!

        let yt10 = snap10.targets.iter().find(|t| t.target == "youtube.com").unwrap();
        assert_eq!(yt10.winning_profile_id.as_deref(), Some("study-sudoku"));
        assert_eq!(yt10.winning_minimum_secs, Some(27)); // 12s + 15s

        // Monday 12:15 — Lunch gap: Deep work is off; Everyday reducer still applies to Social!
        let mon_1215 = Local.with_ymd_and_hms(2026, 11, 9, 12, 15, 0).unwrap();
        let snap12 = resolve(&r, mon_1215, &BTreeSet::new(), &BTreeMap::new());
        let x12 = snap12.targets.iter().find(|t| t.target == "x.com").unwrap();
        assert_eq!(x12.winning_mode, Some(BlockerMode::Reducer));
        assert_eq!(x12.winning_profile_id.as_deref(), Some("everyday-15"));
        let yt12 = snap12.targets.iter().find(|t| t.target == "youtube.com").unwrap();
        assert!(yt12.unrestricted);
        let sl12 = snap12.targets.iter().find(|t| t.target == "slack.com").unwrap();
        assert!(sl12.unrestricted);
    }

    #[test]
    fn exam_ban_over_daily_reducer_blocks_shared_site_and_app_then_restores_wait() {
        let start = Local.with_ymd_and_hms(2026, 11, 9, 12, 15, 0).unwrap();
        let mut r = deep_work_rules();
        r.focus_times.truncate(1);
        r.groups[0].enabled = false;
        r.groups[0].apps.push(crate::MacApp { id: "org.example.Social".into(), name: "Social".into() });
        let app = "app:org.example.Social";
        let action = serde_json::from_value(serde_json::json!({
            "type": "startManualSession", "kind": "pomodoro", "groupIds": [1],
            "profileId": "complete-ban", "focusMinutes": 25, "breakMinutes": 5,
            "sessions": 2, "blockDuringRest": false
        })).unwrap();
        r.apply(action, start.timestamp()).unwrap();
        for (minute, banned) in [(0, true), (25, false), (30, true), (55, false)] {
            let at = start + Duration::minutes(minute);
            let snap = resolve(&r, at, &BTreeSet::new(), &BTreeMap::new());
            assert_eq!(snap.active_focus_time_ids, ["everyday"]);
            assert!(snap.blocked_sites.contains(&"x.com".to_owned()));
            assert_eq!(snap.blocked_apps, [app]);
            for target in ["x.com", app] {
                let t = snap.targets.iter().find(|t| t.target == target).unwrap();
                if banned {
                    assert_eq!(t.reason.as_deref(), Some("completeBan"));
                    assert!(t.break_until.is_none());
                    assert!(!t.permitted_actions.iter().any(|a| a == "unlock"));
                } else {
                    assert_eq!(t.reason.as_deref(), Some("reducer"));
                    assert_eq!(t.winning_minimum_secs, Some(15));
                }
            }
        }
    }

    #[test]
    fn new_schedule_interrupts_only_conflicting_grants_in_either_order() {
        let at = Local.with_ymd_and_hms(2026, 11, 9, 8, 59, 0).unwrap();
        for whole in [true, false] {
            let mut r = deep_work_rules();
            r.groups[1].sites.push("x.com".into());
            r.groups[1].apps.push(crate::MacApp { id: "org.example.app".into(), name: "App".into() });
            r.focus_times[0].assignments.push(FocusAssignment { group_id: 2, profile_id: "everyday-15".into() });
            r.focus_times[1].assignments.retain(|a| a.group_id != 3);
            r.groups[0].sites.retain(|s| s == "x.com");
            r.groups[2].sites.push("unaffected.test".into());
            r.focus_times[0].assignments.push(FocusAssignment { group_id: 3, profile_id: "everyday-15".into() });
            let keys = ["x.com", "app:org.example.app", "unaffected.test"];
            if whole {
                r.apply(crate::Action::Break { minutes: 5, site: None }, at.timestamp()).unwrap();
            } else {
                for key in keys {
                    r.apply(crate::Action::Break { minutes: 5, site: Some(key.into()) }, at.timestamp()).unwrap();
                }
            }
            let mut r: Rules = serde_json::from_value(serde_json::to_value(r).unwrap()).unwrap();
            for _ in 0..2 {
                let snap = resolve(&r, at + Duration::minutes(1), &BTreeSet::new(), &BTreeMap::new());
                let rule = |key| snap.targets.iter().find(|t| t.target == key).unwrap();
                assert_eq!(rule(keys[0]).reason.as_deref(), Some("completeBan"));
                assert_eq!(rule(keys[1]).winning_profile_id.as_deref(), Some("study-sudoku"));
                assert!(rule(keys[1]).blocked);
                assert_eq!(rule(keys[2]).reason.as_deref(), Some("break"));
                r.focus_times.reverse();
            }
        }
    }

    #[test]
    fn pinned_manual_revision_cannot_replace_stronger_schedule_challenge() {
        let mut r = deep_work_rules();
        let at = Local.with_ymd_and_hms(2026, 11, 9, 12, 15, 0).unwrap();
        r.focus_until = at.timestamp() + 1800;
        r.manual_group_ids = vec![1];
        r.manual_profile_snapshot = Some(r.profiles[0].clone());
        r.profiles[0] = wait_profile("everyday-15", "Updated", 45);
        r.profiles[0].revision = 2;
        let snap = resolve(&r, at, &BTreeSet::new(), &BTreeMap::new());
        let target = snap.targets.iter().find(|t| t.target == "x.com").unwrap();
        assert_eq!(target.winning_minimum_secs, Some(45));
        assert_eq!(target.winning_profile_snapshot.as_ref(), Some(&r.profiles[0]));
    }

    #[test]
    fn adjacent_schedules_and_seven_linked_all_day_rows_are_continuous() {
        // Two schedules that together leave zero gap across the entire week.
        let mut r = Rules::new_install();
        r.groups[0].sites = vec!["x.com".into()];
        r.profiles = vec![wait_profile("p1", "Pause", 15)];

        let mut morning_days = FocusTime::empty_days();
        let mut evening_days = FocusTime::empty_days();
        for d in 0..7 {
            morning_days[d] = DaySchedule {
                enabled: true,
                all_day: false,
                ranges: vec![DayRange { start: 0, end: 12 * 60 }],
                exclusions: vec![],
            };
            evening_days[d] = DaySchedule {
                enabled: true,
                all_day: false,
                ranges: vec![DayRange { start: 12 * 60, end: 24 * 60 }],
                exclusions: vec![],
            };
        }
        r.focus_times = vec![
            FocusTime {
                id: "am".into(),
                name: "Morning".into(),
                enabled: true,
                paused: false,
                revision: 1,
                mode: ScheduleMode::Simple,
                days: morning_days,
                sync_groups: vec![],
                assignments: vec![FocusAssignment { group_id: 1, profile_id: "p1".into() }],
                skipped_until: 0,
            },
            FocusTime {
                id: "pm".into(),
                name: "Evening".into(),
                enabled: true,
                paused: false,
                revision: 1,
                mode: ScheduleMode::Simple,
                days: evening_days,
                sync_groups: vec![],
                assignments: vec![FocusAssignment { group_id: 1, profile_id: "p1".into() }],
                skipped_until: 0,
            },
        ];
        r.strict_mode = true;

        let t = Local.with_ymd_and_hms(2026, 11, 9, 11, 59, 0).unwrap();
        let snap = resolve(&r, t, &BTreeSet::new(), &BTreeMap::new());
        assert_eq!(snap.coverage, CoverageState::ActiveContinuous);
        assert!(snap.strict_active);
        assert!(snap.strict_continuous);
        assert!(snap.strict_until.is_none());
        assert_eq!(
            active_session_id(&r, t),
            Some(format!("today:{}", crate::stats::local_date_key(&t)))
        );

        // Single schedule with 7 all-day linked rows is also continuous.
        let mut all_day_days = FocusTime::empty_days();
        for d in 0..7 {
            all_day_days[d] = DaySchedule {
                enabled: true,
                all_day: true,
                ranges: vec![],
                exclusions: vec![],
            };
        }
        r.focus_times = vec![FocusTime {
            id: "week".into(),
            name: "24/7".into(),
            enabled: true,
            paused: false,
            revision: 1,
            mode: ScheduleMode::Advanced,
            days: all_day_days,
            sync_groups: vec![vec![0, 1, 2, 3, 4, 5, 6]],
            assignments: vec![FocusAssignment { group_id: 1, profile_id: "p1".into() }],
            skipped_until: 0,
        }];
        assert_eq!(schedule_coverage(&r, t), CoverageState::ActiveContinuous);

        // Adding a 1-minute exclusion breaks continuity and produces a finite end.
        r.focus_times[0].days[2].exclusions.push(DayExclusion {
            start: 12 * 60,
            end: 12 * 60 + 1,
            group_ids: None,
            label: Some("Gap".into()),
            from_planned_window: false,
        });
        assert!(matches!(schedule_coverage(&r, t), CoverageState::ActiveUntil { .. }));
    }

    #[test]
    fn sunday_overnight_spill_and_single_all_day_sunday() {
        let mut r = Rules::new_install();
        r.groups[0].sites = vec!["x.com".into()];
        r.profiles = vec![wait_profile("p1", "Pause", 15)];

        // Single all-day Sunday covers ONLY Sunday [00:00, 24:00).
        let mut days = FocusTime::empty_days();
        days[6].enabled = true;
        days[6].all_day = true;
        r.focus_times = vec![FocusTime {
            id: "sun".into(),
            name: "Sunday".into(),
            enabled: true,
            paused: false,
            revision: 1,
            mode: ScheduleMode::Simple,
            days,
            sync_groups: vec![],
            assignments: vec![FocusAssignment { group_id: 1, profile_id: "p1".into() }],
            skipped_until: 0,
        }];
        let sun_start = Local.with_ymd_and_hms(2026, 11, 8, 0, 0, 0).unwrap();
        let sun_end = Local.with_ymd_and_hms(2026, 11, 9, 0, 0, 0).unwrap();
        assert!(scheduled_any_active(&r, sun_start));
        assert!(!scheduled_any_active(&r, sun_end));

        // Sunday overnight 22:00 -> 06:00 flows into Monday even when Monday has no starts.
        r.focus_times[0].days[6].all_day = false;
        r.focus_times[0].days[6].ranges = vec![DayRange { start: 22 * 60, end: 6 * 60 }];
        let mon_02 = Local.with_ymd_and_hms(2026, 11, 9, 2, 0, 0).unwrap();
        let mon_06 = Local.with_ymd_and_hms(2026, 11, 9, 6, 0, 0).unwrap();
        assert!(scheduled_any_active(&r, mon_02));
        assert!(!scheduled_any_active(&r, mon_06));
    }

    #[test]
    fn shared_target_conflict_tie_break_exhausted_cap_and_pomodoro_rest() {
        let mut r = deep_work_rules();
        // Put x.com in BOTH Social (Complete ban during Deep work) and Video (Study break).
        r.groups[1].sites.push("x.com".into());
        // Add a second reducer on slack.com longer than everyday-15.
        r.profiles.push(wait_profile("long-wait", "Long pause", 45));
        r.profiles.push(wait_profile("tie-a", "Tie A", 20));
        r.profiles.push(wait_profile("tie-b", "Tie B", 20));
        r.focus_times.push(FocusTime {
            id: "extra".into(),
            name: "Extra".into(),
            enabled: true,
            paused: false,
            revision: 1,
            mode: ScheduleMode::Simple,
            days: r.focus_times[0].days.clone(),
            sync_groups: vec![],
            assignments: vec![
                FocusAssignment { group_id: 3, profile_id: "long-wait".into() },
            ],
            skipped_until: 0,
        });

        let mon_10 = Local.with_ymd_and_hms(2026, 11, 9, 10, 0, 0).unwrap();
        // Whole-session break must NOT lift CompleteBan or exhausted daily cap!
        r.break_until = mon_10.timestamp() + 300;
        let mut exhausted = BTreeSet::new();
        exhausted.insert("youtube.com".into());
        let snap = resolve(&r, mon_10, &exhausted, &BTreeMap::new());

        let x = snap.targets.iter().find(|t| t.target == "x.com").unwrap();
        assert!(x.blocked, "break must not lift Complete ban");
        assert_eq!(x.reason.as_deref(), Some("completeBan"));

        let yt = snap.targets.iter().find(|t| t.target == "youtube.com").unwrap();
        assert!(yt.blocked, "break must not lift exhausted daily cap");
        assert_eq!(yt.reason.as_deref(), Some("dailyLimitExhausted"));

        let sl = snap.targets.iter().find(|t| t.target == "slack.com").unwrap();
        assert!(!sl.blocked, "break lifts reducer");
        assert_eq!(sl.winning_profile_id.as_deref(), Some("long-wait"));

        // Pomodoro rest suspends only manual session, NOT scheduled protection!
        r.break_until = 0;
        r.pomodoro = Some(crate::Pomodoro {
            started_at: mon_10.timestamp() - 26 * 60,
            focus_minutes: 25,
            break_minutes: 5,
            sessions: 2,
            block_during_rest: false,
        });
        r.manual_targets = vec!["slack.com".into(), "news.ycombinator.com".into()];
        let snap_rest = resolve(&r, mon_10, &BTreeSet::new(), &BTreeMap::new());
        let sl_rest = snap_rest.targets.iter().find(|t| t.target == "slack.com").unwrap();
        assert!(sl_rest.blocked, "scheduled rule persists through Pomodoro rest");
        let hn_rest = snap_rest.targets.iter().find(|t| t.target == "news.ycombinator.com").unwrap();
        assert!(hn_rest.unrestricted, "manual-only target opens during Pomodoro rest");

        // Profile splitting keeps separate buckets by winning profile.
        let buckets = split_targets_by_profile(&snap_rest, &["x.com".into(), "youtube.com".into(), "slack.com".into()]);
        assert_eq!(buckets.get("complete-ban"), Some(&vec!["x.com".into()]));
        assert_eq!(buckets.get("study-sudoku"), Some(&vec!["youtube.com".into()]));
        assert_eq!(buckets.get("long-wait"), Some(&vec!["slack.com".into()]));
    }

    #[test]
    fn merge_day_ranges_handles_adjacent_and_overlapping_intervals() {
        let merged = merge_day_ranges(&[
            DayRange { start: 540, end: 720 },
            DayRange { start: 720, end: 900 },
            DayRange { start: 600, end: 800 },
            DayRange { start: 1320, end: 360 },
        ]);
        assert_eq!(
            merged,
            vec![
                DayRange { start: 540, end: 900 },
                DayRange { start: 1320, end: 360 },
            ]
        );
    }

    #[test]
    fn dst_boundary_walk_uses_local_timezone_without_panicking() {
        // Test DST transition weekend safely using real local minute arithmetic.
        let r = deep_work_rules();
        let before = Local.with_ymd_and_hms(2026, 3, 21, 23, 30, 0).unwrap();
        let cov = schedule_coverage(&r, before);
        assert_eq!(cov, CoverageState::ActiveContinuous);
        let next = next_schedule_transition(&r, before);
        assert!(next.is_none(), "24/7 everyday reducer has no global inactive transition");
    }
}
