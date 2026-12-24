pub mod app_usage;
pub mod daily_limits;
pub mod gate;
mod groups;
pub mod liveness;
pub mod pending_edits;
pub mod performance;
pub mod policy;
pub mod stats;
pub mod sudoku;
pub mod timeline;
use chrono::{DateTime, Datelike, Duration, Local, TimeZone, Timelike};
pub use groups::{Group, GroupEdit, MacApp};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::{
    fs,
    io::{Read, Write},
    net::Shutdown,
    os::unix::net::UnixStream,
    path::Path,
    time::Duration as IoDuration,
};

pub const SERVICE: &str = "/Library/Application Support/Nomore";
pub const SOCKET: &str = "/var/run/io.github.rezayov.nomore.sock";
// v12 scopes exceptions to effective profiles and omits repeated profile bodies in status.
// v13 adds on-demand performance counters and activation boundaries.
pub const PROTOCOL_VERSION: u64 = 13;
pub const MIN_CONTROL_VERSION: u64 = 10;
pub const SCHEMA_VERSION: u32 = 2;
pub const MIGRATED_FOCUS_TIME_ID: &str = "migrated-working-hours";
pub const MIGRATED_FOCUS_TIME_NAME: &str = "Working hours";
pub const MAX_FOCUS_TIMES: usize = 32;
pub const MAX_PROFILES: usize = 48;
pub const MAX_DAILY_LIMITS: usize = 128;

fn default_true() -> bool {
    true
}

fn default_revision() -> u64 {
    1
}

pub fn query(
    mut stream: UnixStream,
    action: &serde_json::Value,
) -> Result<serde_json::Value, String> {
    stream
        .set_read_timeout(Some(IoDuration::from_secs(6)))
        .map_err(|e| e.to_string())?;
    stream
        .write_all(action.to_string().as_bytes())
        .map_err(|e| e.to_string())?;
    stream
        .shutdown(Shutdown::Write)
        .map_err(|e| e.to_string())?;
    read_response(stream)
}

// Overlapping schedules can contribute several rules per site and app.
const MAX_RESPONSE_BYTES: u64 = 8 * 1024 * 1024;

fn read_response(reader: impl Read) -> Result<serde_json::Value, String> {
    // Read the bounded response in chunks. Parsing the socket directly makes
    // serde_json call read once per byte, including on large status replies.
    let mut bytes = Vec::new();
    reader.take(MAX_RESPONSE_BYTES + 1).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_RESPONSE_BYTES {
        return Err("Blocker response exceeds the size limit.".into());
    }
    let response: serde_json::Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    if let Some(error) = response["error"].as_str() {
        return Err(error.into());
    }
    Ok(response)
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Schedule {
    pub enabled: bool,
    pub days: Vec<u32>, // Monday is zero.
    pub start: u32,
    pub end: u32,
}
impl Schedule {
    pub fn active<T: TimeZone>(&self, at: DateTime<T>) -> bool {
        if !self.enabled {
            return false;
        }
        let day = at.weekday().num_days_from_monday();
        let mins = at.hour() * 60 + at.minute();
        if self.start < self.end {
            self.days.contains(&day) && (self.start..self.end).contains(&mins)
        } else {
            (self.days.contains(&day) && mins >= self.start)
                || (self.days.contains(&((day + 6) % 7)) && mins < self.end)
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PlannedWindow {
    pub enabled: bool,
    pub days: Vec<u32>, // Monday is zero.
    pub start: u32,
    pub end: u32,
    pub group_ids: Vec<u32>,
}

impl PlannedWindow {
    pub fn valid(&self) -> bool {
        self.start < 1440
            && self.end < 1440
            && self.start != self.end
            && !self.days.is_empty()
            && self.days.len() <= 7
            && self.days.iter().all(|d| *d <= 6)
            && !self.group_ids.is_empty()
    }

    pub fn active<T: TimeZone>(&self, at: DateTime<T>) -> bool {
        if !self.enabled || !self.valid() {
            return false;
        }
        let day = at.weekday().num_days_from_monday();
        let mins = at.hour() * 60 + at.minute();
        if self.start < self.end {
            self.days.contains(&day) && (self.start..self.end).contains(&mins)
        } else {
            (self.days.contains(&day) && mins >= self.start)
                || (self.days.contains(&((day + 6) % 7)) && mins < self.end)
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Step {
    Math,
    Sudoku,
    Sudoku6,
    Sudoku9,
}

impl Step {
    pub fn sudoku_size(self) -> Option<sudoku::Size> {
        match self {
            Self::Math => None,
            Self::Sudoku => Some(sudoku::Size::Mini),
            Self::Sudoku6 => Some(sudoku::Size::Medium),
            Self::Sudoku9 => Some(sudoku::Size::Classic),
        }
    }

    pub fn is_sudoku(self) -> bool {
        self.sudoku_size().is_some()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Pomodoro {
    pub started_at: i64,
    pub focus_minutes: u32,
    pub break_minutes: u32,
    pub sessions: u32,
    #[serde(default)]
    pub block_during_rest: bool,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum PomodoroKind {
    Focus,
    Break,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PomodoroState {
    pub kind: PomodoroKind,
    pub session: u32,
    pub sessions: u32,
    pub phase_start: i64,
    pub phase_end: i64,
    pub end: i64,
    pub focus_minutes: u32,
    pub break_minutes: u32,
    #[serde(default)]
    pub block_during_rest: bool,
}

impl Pomodoro {
    pub fn valid(&self) -> bool {
        (1..=120).contains(&self.focus_minutes)
            && (1..=60).contains(&self.break_minutes)
            && (1..=12).contains(&self.sessions)
    }

    pub fn end(&self) -> i64 {
        let focus = i64::from(self.focus_minutes) * 60;
        let rest = i64::from(self.break_minutes) * 60;
        let count = i64::from(self.sessions);
        self.started_at
            .saturating_add(count.saturating_mul(focus))
            .saturating_add((count - 1).max(0).saturating_mul(rest))
    }

    pub fn state(&self, now: i64) -> Option<PomodoroState> {
        if !self.valid() || now < self.started_at {
            return None;
        }
        let end = self.end();
        if now >= end {
            return None;
        }
        let focus = i64::from(self.focus_minutes) * 60;
        let rest = i64::from(self.break_minutes) * 60;
        let cycle = focus + rest;
        let elapsed = now - self.started_at;
        let index = (elapsed / cycle).min(i64::from(self.sessions) - 1);
        let offset = elapsed - index * cycle;
        let session = (index + 1) as u32;
        let (kind, phase_start, phase_end) = if offset < focus || session == self.sessions {
            let start = self.started_at + index * cycle;
            (PomodoroKind::Focus, start, start + focus)
        } else {
            let start = self.started_at + index * cycle + focus;
            (PomodoroKind::Break, start, start + rest)
        };
        Some(PomodoroState {
            kind,
            session,
            sessions: self.sessions,
            phase_start,
            phase_end,
            end,
            focus_minutes: self.focus_minutes,
            break_minutes: self.break_minutes,
            block_during_rest: self.block_during_rest,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DayRange {
    pub start: u32, // minutes from midnight, 0..1440
    pub end: u32,   // minutes from midnight, 1..=1440; end < start represents overnight
}

impl DayRange {
    pub fn valid(&self) -> bool {
        self.start < 1440 && self.end <= 1440 && self.start != self.end && !(self.end == 0)
    }

    pub fn is_overnight(&self) -> bool {
        self.end < self.start
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DayExclusion {
    pub start: u32,
    pub end: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_ids: Option<Vec<u32>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// True for exclusions migrated from legacy planned social windows;
    /// Strict mode continues to override those exclusions.
    #[serde(default)]
    pub from_planned_window: bool,
}

impl DayExclusion {
    pub fn valid(&self) -> bool {
        self.start < 1440 && self.end <= 1440 && self.start != self.end && self.end > 0
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DaySchedule {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub all_day: bool,
    #[serde(default)]
    pub ranges: Vec<DayRange>,
    #[serde(default)]
    pub exclusions: Vec<DayExclusion>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ScheduleMode {
    #[default]
    Simple,
    Advanced,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FocusAssignment {
    pub group_id: u32,
    pub profile_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FocusTime {
    pub id: String,
    pub name: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub paused: bool,
    #[serde(default = "default_revision")]
    pub revision: u64,
    #[serde(default)]
    pub mode: ScheduleMode,
    #[serde(default)]
    pub days: Vec<DaySchedule>, // 7 entries indexed 0=Monday..6=Sunday
    #[serde(default)]
    pub sync_groups: Vec<Vec<u32>>,
    #[serde(default)]
    pub assignments: Vec<FocusAssignment>,
    #[serde(default)]
    pub skipped_until: i64,
}

impl FocusTime {
    pub fn empty_days() -> Vec<DaySchedule> {
        vec![DaySchedule::default(); 7]
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DailyLimitMode {
    #[default]
    Usage,
    AccessAllowance,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DailyLimit {
    pub id: String,
    pub target: String, // canonical domain (e.g. "instagram.com") or "app:<bundleId>"
    pub limit_minutes: u32,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub mode: DailyLimitMode,
    #[serde(default)]
    pub user_consented_allowance: bool,
    #[serde(default = "default_revision")]
    pub revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_increase_minutes: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_increase_day: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueuedSession {
    pub kind: String, // "normal" | "pomodoro"
    pub profile_id: String,
    #[serde(default)]
    pub group_ids: Vec<u32>,
    #[serde(default)]
    pub targets: Vec<String>,
    #[serde(default)]
    pub minutes: u32,
    #[serde(default)]
    pub focus_minutes: u32,
    #[serde(default)]
    pub break_minutes: u32,
    #[serde(default)]
    pub sessions: u32,
    #[serde(default = "default_true")]
    pub block_during_rest: bool,
}

pub fn validate_target_key(raw: &str) -> Result<String, String> {
    if let Some(bundle_id) = raw.strip_prefix("app:") {
        if bundle_id.is_empty()
            || bundle_id.len() > 180
            || !bundle_id.contains('.')
            || !bundle_id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b".-_".contains(&c))
        {
            return Err("Invalid Mac application identifier.".into());
        }
        Ok(format!("app:{bundle_id}"))
    } else {
        domain(raw)
    }
}

pub fn validate_focus_time(
    ft: &FocusTime,
    groups: &[Group],
    profiles: &[policy::BlockerProfile],
) -> Result<(), String> {
    if !policy::valid_identifier(&ft.id) {
        return Err("Invalid focus time identifier.".into());
    }
    policy::valid_display_name(&ft.name)?;
    if ft.revision == 0 {
        return Err("Focus time revision must be at least 1.".into());
    }
    if ft.days.len() != 7 {
        return Err("Focus time must define exactly 7 days (Monday–Sunday).".into());
    }
    for (idx, day) in ft.days.iter().enumerate() {
        if !day.all_day {
            for r in &day.ranges {
                if !r.valid() {
                    return Err(format!("Invalid time range on day {idx}."));
                }
            }
        }
        for ex in &day.exclusions {
            if !ex.valid() {
                return Err(format!("Invalid exclusion range on day {idx}."));
            }
            if let Some(gids) = &ex.group_ids {
                if gids.is_empty() {
                    return Err("Scoped exclusion must reference at least one group.".into());
                }
                for gid in gids {
                    if !groups.iter().any(|g| g.id == *gid) {
                        return Err(format!("Exclusion references unknown group {gid}."));
                    }
                }
            }
        }
    }
    let mut linked_days = BTreeSet::new();
    for set in &ft.sync_groups {
        if set.len() < 2 {
            return Err("Linked day set must contain at least two days.".into());
        }
        for &d in set {
            if d > 6 || !linked_days.insert(d) {
                return Err("Invalid or overlapping synced days.".into());
            }
        }
    }
    let mut seen_groups = BTreeSet::new();
    for a in &ft.assignments {
        if !seen_groups.insert(a.group_id) {
            return Err(format!(
                "Group {} is already assigned in this schedule.",
                a.group_id
            ));
        }
        if !groups.iter().any(|g| g.id == a.group_id) {
            return Err(format!("Schedule references unknown group {}.", a.group_id));
        }
        if !profiles.iter().any(|p| p.id == a.profile_id) {
            return Err(format!(
                "Schedule references unknown blocker profile '{}'.",
                a.profile_id
            ));
        }
    }
    if ft.enabled && ft.assignments.is_empty() {
        return Err("Assign at least one group and profile to enable this focus time.".into());
    }
    Ok(())
}

pub fn validate_daily_limit(limit: &DailyLimit) -> Result<(), String> {
    if !policy::valid_identifier(&limit.id) {
        return Err("Invalid daily limit identifier.".into());
    }
    let canonical = validate_target_key(&limit.target)?;
    if canonical != limit.target {
        return Err(format!("Use canonical target '{canonical}'."));
    }
    if !(1..=1440).contains(&limit.limit_minutes) {
        return Err("Daily limit must be between 1 and 1440 minutes.".into());
    }
    if limit.revision == 0 {
        return Err("Daily limit revision must be at least 1.".into());
    }
    if limit.mode == DailyLimitMode::AccessAllowance && limit.enabled && !limit.user_consented_allowance {
        return Err("Daily access allowance mode requires explicit user consent.".into());
    }
    if let Some(inc) = limit.pending_increase_minutes {
        if !(1..=1440).contains(&inc) {
            return Err("Scheduled daily limit increase must be between 1 and 1440 minutes.".into());
        }
    }
    Ok(())
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Rules {
    #[serde(default)]
    pub schema_version: u32,
    #[serde(default)]
    pub strict_mode: bool,
    #[serde(default)]
    pub sequence: Vec<Step>,
    #[serde(default = "default_blanks")]
    pub blanks: u8,
    #[serde(default = "default_count")]
    pub questions: u8,
    #[serde(default = "default_level")]
    pub difficulty: u8,
    #[serde(default)]
    pub groups: Vec<Group>,
    pub sites: Vec<String>,
    pub schedule: Schedule,
    #[serde(default)]
    pub planned_windows: Vec<PlannedWindow>,
    #[serde(default)]
    pub profiles: Vec<policy::BlockerProfile>,
    #[serde(default)]
    pub focus_times: Vec<FocusTime>,
    #[serde(default)]
    pub daily_limits: Vec<DailyLimit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manual_profile_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manual_profile_revision: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manual_profile_snapshot: Option<policy::BlockerProfile>,
    #[serde(default)]
    pub manual_group_ids: Vec<u32>,
    #[serde(default)]
    pub manual_targets: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_manual_queue: Option<QueuedSession>,
    #[serde(default)]
    pub pomodoro_block_rest_default: bool,
    #[serde(default)]
    pub skipped_until: i64,
    #[serde(default)]
    pub focus_started_at: i64,
    pub focus_until: i64,
    #[serde(default)]
    pub pomodoro: Option<Pomodoro>,
    pub break_until: i64,
    pub site_breaks: BTreeMap<String, i64>,
    // Legacy grants only have timestamps. New grants also pin the effective
    // profile per target so an easier unlock cannot open a different rule.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub site_break_profiles: BTreeMap<String, (String, u64)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub whole_break_profiles: Option<BTreeMap<String, (String, u64)>>,
}
fn default_blanks() -> u8 {
    8
}
fn default_count() -> u8 {
    3
}
fn default_level() -> u8 {
    7
}
impl Default for Rules {
    fn default() -> Self {
        let groups = groups::starter_groups(None);
        Self {
            schema_version: 0,
            strict_mode: false,
            sequence: vec![],
            blanks: default_blanks(),
            questions: default_count(),
            difficulty: default_level(),
            sites: groups[0].sites.clone(),
            groups,
            schedule: Schedule {
                enabled: true,
                days: (0..5).collect(),
                start: 540,
                end: 1020,
            },
            planned_windows: vec![],
            profiles: vec![],
            focus_times: vec![],
            daily_limits: vec![],
            manual_profile_id: None,
            manual_profile_revision: None,
            manual_profile_snapshot: None,
            manual_group_ids: vec![],
            manual_targets: vec![],
            next_manual_queue: None,
            pomodoro_block_rest_default: false,
            skipped_until: 0,
            focus_started_at: 0,
            focus_until: 0,
            pomodoro: None,
            break_until: 0,
            site_breaks: BTreeMap::new(),
            site_break_profiles: BTreeMap::new(),
            whole_break_profiles: None,
        }
    }
}
pub fn domain(raw: &str) -> Result<String, String> {
    let input = raw.trim();
    let err = || "Enter a website such as example.com.".to_owned();
    if input.len() > 2048 || input.chars().any(|c| c.is_whitespace() || c == '\\') {
        return Err(err());
    }
    let url = url::Url::parse(
        if input.contains("://") {
            input.to_owned()
        } else {
            format!("https://{input}")
        }
        .as_str(),
    )
    .map_err(|_| err())?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(err());
    }
    let Some(url::Host::Domain(host)) = url.host() else {
        return Err(err());
    };
    let host = host
        .trim_end_matches('.')
        .strip_prefix("www.")
        .unwrap_or(host.trim_end_matches('.'));
    if host.len() > 253
        || !host.contains('.')
        || host.ends_with(".localhost")
        || host.ends_with(".local")
        || !host.split('.').all(|s| {
            !s.is_empty()
                && s.len() <= 63
                && !s.starts_with('-')
                && !s.ends_with('-')
                && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
        })
    {
        return Err(err());
    }
    Ok(host.into())
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Action {
    Strict {
        enabled: bool,
    },
    Lock {
        sequence: Vec<Step>,
        difficulty: u8,
        blanks: u8,
    },
    Math {
        questions: u8,
        difficulty: u8,
    },
    Group {
        change: GroupEdit,
    },
    Add {
        site: String,
    },
    Remove {
        site: String,
    },
    Schedule {
        schedule: Schedule,
    },
    PlannedWindows {
        windows: Vec<PlannedWindow>,
    },
    Focus {
        minutes: u32,
    },
    #[serde(rename_all = "camelCase")]
    Pomodoro {
        focus_minutes: u32,
        break_minutes: u32,
        sessions: u32,
        #[serde(default)]
        block_during_rest: bool,
    },
    Break {
        minutes: u32,
        site: Option<String>,
    },
    Resume {
        site: Option<String>,
    },
    EndFocus,
    FinishEarly,
    ResumeHours,
    ProfileSave {
        profile: policy::BlockerProfile,
    },
    ProfileDelete {
        id: String,
    },
    ProfileArchive {
        id: String,
        archived: bool,
    },
    #[serde(rename_all = "camelCase")]
    ProfileDuplicate {
        source_id: String,
        new_id: String,
        new_name: String,
    },
    #[serde(rename_all = "camelCase")]
    FocusTimeSave {
        focus_time: FocusTime,
    },
    FocusTimeDelete {
        id: String,
    },
    FocusTimePause {
        id: String,
        paused: bool,
    },
    #[serde(rename_all = "camelCase")]
    DailyLimitSave {
        limit: DailyLimit,
        #[serde(default)]
        apply_tomorrow: bool,
    },
    DailyLimitDelete {
        id: String,
    },
    #[serde(rename_all = "camelCase")]
    StartManualSession {
        kind: String,
        profile_id: String,
        #[serde(default)]
        group_ids: Vec<u32>,
        #[serde(default)]
        targets: Vec<String>,
        #[serde(default)]
        minutes: u32,
        #[serde(default)]
        focus_minutes: u32,
        #[serde(default)]
        break_minutes: u32,
        #[serde(default)]
        sessions: u32,
        #[serde(default = "default_true")]
        block_during_rest: bool,
        #[serde(default)]
        queue: bool,
    },
}
impl Rules {
    /// Defaults for a brand-new install (existing installs keep their saved rules untouched):
    /// - 1 medium 4×4 Sudoku unlock sequence
    /// - Recurring working hours and Strict mode require explicit opt-in
    /// - Distractions stay blocked during Pomodoro rests by default
    pub fn new_install() -> Self {
        let mut r = Self::default();
        if let Some(first) = r.groups.first_mut() {
            first.sites.clear();
        }
        r.schema_version = SCHEMA_VERSION;
        r.sites.clear();
        r.sequence = policy::suggested_new_user_sequence();
        r.blanks = policy::SUGGESTED_NEW_USER_BLANKS;
        r.difficulty = policy::SUGGESTED_NEW_USER_DIFFICULTY;
        r.questions = r.sequence.len() as u8;
        r.schedule.enabled = false;
        r.strict_mode = false;
        r.pomodoro_block_rest_default = true;
        r.profiles = policy::starter_profiles();
        r.focus_times = vec![];
        r.daily_limits = vec![];
        r
    }

    /// Migrates a legacy v1 configuration into v2 profiles and focus times.
    /// Strictly idempotent: calling it on an already-migrated configuration is a no-op
    /// and never overwrites user edits or resurrects deleted schedules.
    /// Legacy fields (`sequence`, `schedule`, `planned_windows`, `groups`, `sites`,
    /// `strict_mode`, `skipped_until`, `focus_until`, `pomodoro`, `break_until`,
    /// `site_breaks`) are preserved for rollback compatibility with older helpers.
    pub fn migrate_v2(&mut self) -> bool {
        if self.schema_version >= SCHEMA_VERSION {
            return false;
        }
        self.ensure_groups();

        let profile_id = if self
            .profiles
            .iter()
            .any(|p| p.id == policy::MIGRATED_PROFILE_ID)
        {
            policy::MIGRATED_PROFILE_ID.to_owned()
        } else {
            let legacy_steps = self.steps();
            let migrated = policy::migrate_legacy_sequence(
                &legacy_steps,
                self.difficulty,
                self.blanks,
                policy::MIGRATED_PROFILE_ID,
                policy::MIGRATED_PROFILE_NAME,
            );
            self.profiles.push(migrated);
            policy::MIGRATED_PROFILE_ID.to_owned()
        };

        if !self.focus_times.iter().any(|ft| ft.id == MIGRATED_FOCUS_TIME_ID) {
            let mut days = FocusTime::empty_days();
            for &d in &self.schedule.days {
                if let Some(day) = days.get_mut(d as usize) {
                    day.enabled = true;
                    day.all_day = false;
                    day.ranges.push(DayRange {
                        start: self.schedule.start,
                        end: self.schedule.end,
                    });
                }
            }
            for w in &self.planned_windows {
                if !w.enabled || !w.valid() {
                    continue;
                }
                for &d in &w.days {
                    if let Some(day) = days.get_mut(d as usize) {
                        day.exclusions.push(DayExclusion {
                            start: w.start,
                            end: w.end,
                            group_ids: Some(w.group_ids.clone()),
                            label: Some("Planned window".into()),
                            from_planned_window: true,
                        });
                    }
                }
            }

            // Map only groups that are configured as enabled; leave disabled groups out.
            // Group session_choice / choice_until remain untouched on Group for pending protections.
            let assignments: Vec<FocusAssignment> = self
                .groups
                .iter()
                .filter(|g| g.enabled)
                .map(|g| FocusAssignment {
                    group_id: g.id,
                    profile_id: profile_id.clone(),
                })
                .collect();

            let enabled = self.schedule.enabled && !assignments.is_empty();
            self.focus_times.push(FocusTime {
                id: MIGRATED_FOCUS_TIME_ID.into(),
                name: MIGRATED_FOCUS_TIME_NAME.into(),
                enabled,
                paused: false,
                revision: 1,
                mode: ScheduleMode::Simple,
                days,
                sync_groups: vec![],
                assignments,
                skipped_until: self.skipped_until,
            });
        }

        // Preserve any active manual/pomodoro session by pinning it to the migrated profile snapshot.
        let now_has_manual = self.focus_until > 0 || self.pomodoro.is_some();
        if now_has_manual && self.manual_profile_id.is_none() {
            if let Some(p) = self.profile_by_id(&profile_id).cloned() {
                self.manual_profile_id = Some(p.id.clone());
                self.manual_profile_revision = Some(p.revision);
                self.manual_profile_snapshot = Some(p);
            }
        }

        self.schema_version = SCHEMA_VERSION;
        true
    }

    pub fn profile_by_id(&self, id: &str) -> Option<&policy::BlockerProfile> {
        self.profiles.iter().find(|p| p.id == id)
    }

    pub fn focus_time_by_id(&self, id: &str) -> Option<&FocusTime> {
        self.focus_times.iter().find(|ft| ft.id == id)
    }

    pub fn profile_references(&self, profile_id: &str) -> Vec<(String, u32)> {
        let mut refs = Vec::new();
        for ft in &self.focus_times {
            for a in &ft.assignments {
                if a.profile_id == profile_id {
                    refs.push((ft.id.clone(), a.group_id));
                }
            }
        }
        refs
    }

    pub fn effective_profile_for_legacy(&self) -> policy::BlockerProfile {
        if let Some(p) = self.profile_by_id(policy::MIGRATED_PROFILE_ID) {
            return p.clone();
        }
        if let Some(p) = self.profiles.first() {
            return p.clone();
        }
        policy::migrate_legacy_sequence(
            &self.steps(),
            self.difficulty,
            self.blanks,
            policy::MIGRATED_PROFILE_ID,
            policy::MIGRATED_PROFILE_NAME,
        )
    }

    pub fn steps(&self) -> Vec<Step> {
        if self.sequence.is_empty() {
            vec![Step::Math; self.questions.clamp(1, 10) as usize]
        } else {
            self.sequence.clone()
        }
    }
    pub fn apply(&mut self, action: Action, now: i64) -> Result<(), String> {
        let at = Local
            .timestamp_opt(now, 0)
            .single()
            .ok_or("Invalid local time.")?;
        let until = |minutes: u32| {
            if (1..=240).contains(&minutes) {
                Ok(now + i64::from(minutes) * 60)
            } else {
                Err("Choose a duration from 1 to 240 minutes.")
            }
        };
        self.ensure_groups();
        match action {
            Action::Strict { enabled } => self.strict_mode = enabled,
            Action::Lock {
                sequence,
                difficulty,
                blanks,
            } => {
                if !(1..=10).contains(&sequence.len())
                    || !(1..=10).contains(&difficulty)
                    || !matches!(blanks, 6 | 8 | 10)
                {
                    return Err(
                        "Choose 1–10 steps, math level 1–10 and a valid Sudoku size.".into(),
                    );
                }
                self.questions = sequence.len() as u8;
                self.sequence = sequence;
                self.difficulty = difficulty;
                self.blanks = blanks;
            }
            Action::Math {
                questions,
                difficulty,
            } => {
                if !(1..=10).contains(&questions) || !(1..=10).contains(&difficulty) {
                    return Err("Choose values between 1 and 10.".into());
                }
                self.sequence.clear();
                self.questions = questions;
                self.difficulty = difficulty;
            }
            Action::Group { change } => self.edit_group(change, at)?,
            Action::Add { site } => self.edit_group(
                GroupEdit::AddSites {
                    id: self.groups[0].id,
                    sites: vec![site],
                },
                at,
            )?,
            Action::Remove { site } => {
                for group in &mut self.groups {
                    group.sites.retain(|s| s != &site);
                }
                self.site_breaks.remove(&site);
                self.sites = self.enabled_items(now, false);
            }
            Action::Schedule { schedule } => {
                if schedule.start >= 1440
                    || schedule.end >= 1440
                    || schedule.start == schedule.end
                    || schedule.days.is_empty()
                    || schedule.days.len() > 7
                    || schedule.days.iter().any(|d| *d > 6)
                {
                    return Err("Choose at least one day and different start and end times.".into());
                }
                if self.schedule != schedule {
                    for g in &mut self.groups {
                        g.choice_until = 0;
                    }
                    self.schedule = schedule;
                    self.skipped_until = 0;
                    let end = self.session_end(at).unwrap_or(now);
                    self.break_until = self.break_until.min(end);
                    for deadline in self.site_breaks.values_mut() {
                        *deadline = (*deadline).min(end);
                    }
                }
            }
            Action::PlannedWindows { windows } => {
                if windows.len() > 8 {
                    return Err("Add at most 8 planned social windows.".into());
                }
                for w in &windows {
                    if !w.valid() {
                        return Err(
                            "Each planned window needs at least one day, one group, and different start and end times.".into(),
                        );
                    }
                    if w.group_ids
                        .iter()
                        .any(|gid| !self.groups.iter().any(|g| g.id == *gid))
                    {
                        return Err("Planned window references an unknown group.".into());
                    }
                }
                self.planned_windows = windows;
            }
            Action::Focus { minutes } => {
                if !self.focusing(at) {
                    for g in &mut self.groups {
                        g.choice_until = 0;
                    }
                }
                if self.focus_until <= now || self.focus_started_at == 0 {
                    self.focus_started_at = now;
                }
                self.focus_until = until(minutes)?;
                self.pomodoro = None;
                self.break_until = 0;
                self.site_breaks.clear();
            }
            Action::Pomodoro {
                focus_minutes,
                break_minutes,
                sessions,
                block_during_rest,
            } => {
                let next = Pomodoro {
                    started_at: now,
                    focus_minutes,
                    break_minutes,
                    sessions,
                    block_during_rest,
                };
                if !next.valid() {
                    return Err(
                        "Choose 1–120 min focus, 1–60 min breaks, and 1–12 sessions.".into(),
                    );
                }
                if !self.focusing(at) {
                    for g in &mut self.groups {
                        g.choice_until = 0;
                    }
                }
                self.pomodoro_block_rest_default = block_during_rest;
                self.focus_started_at = 0;
                self.focus_until = 0;
                self.pomodoro = Some(next);
                self.break_until = 0;
                self.site_breaks.clear();
            }
            Action::EndFocus => {
                self.focus_started_at = 0;
                self.focus_until = 0;
                self.pomodoro = None;
                if !self.scheduled(at) {
                    for g in &mut self.groups {
                        g.choice_until = 0;
                    }
                    self.break_until = 0;
                    self.site_breaks.clear();
                }
            }
            Action::FinishEarly => {
                if !self.scheduled(at) {
                    return Err("These working hours have already ended.".into());
                }
                if timeline::schedule_coverage(self, at).is_continuous() {
                    return Err("This schedule runs continuously. Edit or pause it through the protected change dialog instead.".into());
                }
                self.skipped_until = self
                    .transition(at)
                    .ok_or("Could not find the end of these working hours.")?;
                self.focus_started_at = 0;
                self.focus_until = 0;
                self.pomodoro = None;
                self.break_until = 0;
                self.site_breaks.clear();
                for g in &mut self.groups {
                    g.choice_until = 0;
                }
            }
            Action::ResumeHours => {
                self.skipped_until = 0;
                for ft in &mut self.focus_times {
                    ft.skipped_until = 0;
                }
            }
            Action::Break { minutes, site } => {
                let raw_end = until(minutes)?;
                let continuous = timeline::schedule_coverage(self, at).is_continuous();
                let end = if continuous {
                    // Keep exception expiry finite even when the underlying rule has no end.
                    raw_end
                } else {
                    raw_end.min(self.session_end(at).ok_or("This session has ended.")?)
                };
                let is_v2 = self.schema_version >= SCHEMA_VERSION || !self.focus_times.is_empty();
                let resolution = is_v2.then(|| timeline::resolve(self, at, &BTreeSet::new(), &BTreeMap::new()));
                if let Some(d) = site {
                    if let Some(snap) = resolution {
                        let Some(res) = snap.targets.iter().find(|t| t.target == d) else {
                            return Err("This site has been removed.".into());
                        };
                        if res.winning_mode == Some(policy::BlockerMode::CompleteBan) {
                            return Err("Complete ban does not allow timed exceptions.".into());
                        }
                        let key = res.profile_key().ok_or("This target is not currently blocked.")?;
                        self.site_break_profiles.insert(d.clone(), key);
                    } else if !self.enabled_items(now, d.starts_with("app:")).contains(&d) {
                        return Err("This site has been removed.".into());
                    }
                    self.site_breaks.insert(d, end);
                } else {
                    if let Some(snap) = resolution {
                        if !snap.complete_ban_targets.is_empty() {
                            return Err("Whole-session breaks are disabled while a Complete ban is active.".into());
                        }
                        self.whole_break_profiles = Some(snap.targets.iter()
                            .filter_map(|t| Some((t.target.clone(), t.profile_key()?)))
                            .collect());
                    }
                    self.break_until = end;
                }
            }
            Action::Resume { site } => {
                if let Some(d) = site {
                    self.site_breaks.remove(&d);
                } else {
                    self.break_until = 0;
                }
            }
            Action::ProfileSave { mut profile } => {
                policy::validate_profile(&profile)?;
                if let Some(idx) = self.profiles.iter().position(|p| p.id == profile.id) {
                    profile.revision = self.profiles[idx].revision.saturating_add(1);
                    self.profiles[idx] = profile;
                } else {
                    if self.profiles.len() >= MAX_PROFILES {
                        return Err("You have reached the maximum number of blocker profiles.".into());
                    }
                    profile.revision = 1;
                    self.profiles.push(profile);
                }
                self.schema_version = SCHEMA_VERSION;
            }
            Action::ProfileDelete { id } => {
                let refs = self.profile_references(&id);
                if !refs.is_empty() {
                    return Err(format!(
                        "This profile is used by {} scheduled assignment(s). Reassign or remove those references before deleting.",
                        refs.len()
                    ));
                }
                if self.manual_end(now) > now && self.manual_profile_id.as_deref() == Some(id.as_str()) {
                    return Err("This profile is pinned to an active session. End the session or wait until it finishes before deleting.".into());
                }
                let before = self.profiles.len();
                self.profiles.retain(|p| p.id != id);
                if self.profiles.len() == before {
                    return Err("Blocker profile not found.".into());
                }
            }
            Action::ProfileArchive { id, archived } => {
                let Some(p) = self.profiles.iter_mut().find(|p| p.id == id) else {
                    return Err("Blocker profile not found.".into());
                };
                p.archived = archived;
                p.revision = p.revision.saturating_add(1);
            }
            Action::ProfileDuplicate {
                source_id,
                new_id,
                new_name,
            } => {
                if !policy::valid_identifier(&new_id) {
                    return Err("Invalid profile identifier.".into());
                }
                if self.profiles.iter().any(|p| p.id == new_id) {
                    return Err("A profile with that ID already exists.".into());
                }
                if self.profiles.len() >= MAX_PROFILES {
                    return Err("You have reached the maximum number of blocker profiles.".into());
                }
                let name = policy::valid_display_name(&new_name)?;
                let Some(source) = self.profile_by_id(&source_id).cloned() else {
                    return Err("Source profile not found.".into());
                };
                self.profiles.push(policy::BlockerProfile {
                    id: new_id,
                    name,
                    revision: 1,
                    mode: source.mode,
                    steps: source.steps,
                    final_wait_secs: source.final_wait_secs,
                    archived: false,
                });
            }
            Action::FocusTimeSave { mut focus_time } => {
                validate_focus_time(&focus_time, &self.groups, &self.profiles)?;
                if let Some(idx) = self.focus_times.iter().position(|ft| ft.id == focus_time.id) {
                    focus_time.revision = self.focus_times[idx].revision.saturating_add(1);
                    self.focus_times[idx] = focus_time;
                } else {
                    if self.focus_times.len() >= MAX_FOCUS_TIMES {
                        return Err("You have reached the maximum number of focus times.".into());
                    }
                    focus_time.revision = 1;
                    self.focus_times.push(focus_time);
                }
                self.schema_version = SCHEMA_VERSION;
            }
            Action::FocusTimeDelete { id } => {
                let before = self.focus_times.len();
                self.focus_times.retain(|ft| ft.id != id);
                if self.focus_times.len() == before {
                    return Err("Focus time not found.".into());
                }
            }
            Action::FocusTimePause { id, paused } => {
                let Some(ft) = self.focus_times.iter_mut().find(|ft| ft.id == id) else {
                    return Err("Focus time not found.".into());
                };
                ft.paused = paused;
                ft.revision = ft.revision.saturating_add(1);
            }
            Action::DailyLimitSave {
                mut limit,
                apply_tomorrow,
            } => {
                validate_daily_limit(&limit)?;
                if let Some(idx) = self
                    .daily_limits
                    .iter()
                    .position(|d| d.id == limit.id || d.target.eq_ignore_ascii_case(&limit.target))
                {
                    let existing = &mut self.daily_limits[idx];
                    if apply_tomorrow && limit.limit_minutes > existing.limit_minutes {
                        let tomorrow = (at.date_naive() + Duration::days(1))
                            .format("%Y-%m-%d")
                            .to_string();
                        existing.pending_increase_minutes = Some(limit.limit_minutes);
                        existing.pending_increase_day = Some(tomorrow);
                        existing.revision = existing.revision.saturating_add(1);
                    } else {
                        limit.id = existing.id.clone();
                        if existing.target.eq_ignore_ascii_case(&limit.target) {
                            limit.target.clone_from(&existing.target);
                        }
                        limit.revision = existing.revision.saturating_add(1);
                        *existing = limit;
                    }
                } else {
                    if self.daily_limits.len() >= MAX_DAILY_LIMITS {
                        return Err("You have reached the maximum number of daily limits.".into());
                    }
                    limit.revision = 1;
                    self.daily_limits.push(limit);
                }
                self.schema_version = SCHEMA_VERSION;
            }
            Action::DailyLimitDelete { id } => {
                let before = self.daily_limits.len();
                self.daily_limits.retain(|d| d.id != id);
                if self.daily_limits.len() == before {
                    return Err("Daily limit not found.".into());
                }
            }
            Action::StartManualSession {
                kind,
                profile_id,
                group_ids,
                targets,
                minutes,
                focus_minutes,
                break_minutes,
                sessions,
                block_during_rest,
                queue,
            } => {
                let Some(profile) = self.profile_by_id(&profile_id).cloned() else {
                    return Err("Choose a saved blocker profile.".into());
                };
                if kind == "quickCompleteBan" {
                    if self.manual_end(now) > now {
                        return Err("Finish your current manual session before starting a Complete ban.".into());
                    }
                    if !profile.is_complete_ban() || profile.archived || !group_ids.is_empty()
                        || targets.len() != 1 || !targets[0].starts_with("app:")
                        || targets[0].eq_ignore_ascii_case("app:io.github.rezayov.nomore")
                        || targets[0].eq_ignore_ascii_case("app:com.apple.finder")
                    {
                        return Err("Choose one app and an active Complete ban profile.".into());
                    }
                }
                if group_ids.is_empty() && targets.is_empty() {
                    return Err("Choose at least one group or target for this session.".into());
                }
                for gid in &group_ids {
                    if !self.groups.iter().any(|g| g.id == *gid) {
                        return Err(format!("Group {gid} does not exist."));
                    }
                }
                let mut clean_targets = Vec::with_capacity(targets.len());
                for t in &targets {
                    clean_targets.push(validate_target_key(t)?);
                }
                if queue && self.manual_end(now) > now {
                    self.next_manual_queue = Some(QueuedSession {
                        kind,
                        profile_id,
                        group_ids,
                        targets: clean_targets,
                        minutes,
                        focus_minutes,
                        break_minutes,
                        sessions,
                        block_during_rest,
                    });
                    return Ok(());
                }
                if kind == "pomodoro" {
                    let next = Pomodoro {
                        started_at: now,
                        focus_minutes,
                        break_minutes,
                        sessions,
                        block_during_rest,
                    };
                    if !next.valid() {
                        return Err("Choose 1–120 min focus, 1–60 min breaks, and 1–12 sessions.".into());
                    }
                    self.pomodoro_block_rest_default = block_during_rest;
                    self.focus_started_at = 0;
                    self.focus_until = 0;
                    self.pomodoro = Some(next);
                } else {
                    self.focus_started_at = now;
                    self.focus_until = until(minutes)?;
                    self.pomodoro = None;
                }
                self.manual_profile_id = Some(profile.id.clone());
                self.manual_profile_revision = Some(profile.revision);
                self.manual_profile_snapshot = Some(profile);
                self.manual_group_ids = group_ids;
                self.manual_targets = clean_targets;
                self.break_until = 0;
                self.site_breaks.clear();
            }
        }
        self.site_breaks.retain(|_, t| *t > now);
        self.site_break_profiles.retain(|key, _| self.site_breaks.contains_key(key));
        if self.break_until <= now {
            self.whole_break_profiles = None;
        }
        Ok(())
    }
    pub fn active_pomodoro(&self, now: i64) -> Option<PomodoroState> {
        self.pomodoro.as_ref()?.state(now)
    }
    /// Returns true when Pomodoro is in a rest phase that ALLOWS access.
    /// When `block_during_rest` is true, distractions remain blocked during rests.
    pub fn in_pomodoro_break(&self, now: i64) -> bool {
        self.active_pomodoro(now)
            .is_some_and(|p| p.kind == PomodoroKind::Break && !p.block_during_rest)
    }

    /// Group IDs currently allowed by a planned social window.
    /// Planned windows NEVER weaken Strict mode.
    pub fn planned_open_groups<T: TimeZone>(&self, at: DateTime<T>) -> BTreeSet<u32> {
        if self.strict_mode {
            return BTreeSet::new();
        }
        let mut open = BTreeSet::new();
        for w in &self.planned_windows {
            if w.active(at.clone()) {
                open.extend(w.group_ids.iter().copied());
            }
        }
        open
    }

    pub fn enabled_items_at(&self, at: DateTime<Local>, apps: bool) -> Vec<String> {
        let now = at.timestamp();
        let open_groups = self.planned_open_groups(at);
        if self.groups.is_empty() {
            return if apps { vec![] } else { self.sites.clone() };
        }
        let mut items = Vec::new();
        let mut seen = BTreeSet::new();
        for g in &self.groups {
            if !g.enabled_at(now) || open_groups.contains(&g.id) {
                continue;
            }
            if apps {
                for a in &g.apps {
                    let key = format!("app:{}", a.id);
                    if seen.insert(key.clone()) {
                        items.push(key);
                    }
                }
            } else {
                for s in &g.sites {
                    if seen.insert(s.clone()) {
                        items.push(s.clone());
                    }
                }
            }
        }
        items
    }
    pub fn manual_end(&self, now: i64) -> i64 {
        let pomo_end = self.active_pomodoro(now).map(|p| p.end).unwrap_or(0);
        self.focus_until.max(pomo_end)
    }
    pub fn focusing(&self, at: DateTime<Local>) -> bool {
        let now = at.timestamp();
        self.scheduled(at) || self.manual_end(now) > now
    }
    pub fn strict_until(&self, at: DateTime<Local>) -> Option<i64> {
        self.strict_mode.then(|| self.session_end(at)).flatten()
    }
    pub fn strict_active(&self, at: DateTime<Local>) -> bool {
        self.strict_mode && self.focusing(at)
    }
    pub fn strict_continuous(&self, at: DateTime<Local>) -> bool {
        self.strict_mode && timeline::schedule_coverage(self, at).is_continuous()
    }
    pub fn scheduled(&self, at: DateTime<Local>) -> bool {
        timeline::scheduled_any_active(self, at)
    }
    /// Stable identifier for the active focus session.
    ///
    /// During overlap, manual or Pomodoro sessions take precedence over scheduled hours.
    /// Persists across exceptions, app relaunches, helper restarts, and overnight midnight crossings.
    /// Continuous schedules use a local-day key (`today:YYYY-MM-DD`).
    pub fn active_session_id(&self, at: DateTime<Local>) -> Option<String> {
        timeline::active_session_id(self, at)
    }
    pub fn session_end(&self, at: DateTime<Local>) -> Option<i64> {
        let now = at.timestamp();
        let manual = self.manual_end(now);
        if manual > now {
            let end = Local.timestamp_opt(manual, 0).single()?;
            return match timeline::schedule_coverage(self, end) {
                timeline::CoverageState::ActiveContinuous => None,
                timeline::CoverageState::ActiveUntil { end: sched_end } => Some(sched_end),
                timeline::CoverageState::Inactive => Some(manual),
            };
        }
        timeline::schedule_coverage(self, at).end_timestamp()
    }
    pub fn blocked(&self, at: DateTime<Local>) -> Vec<String> {
        if self.schema_version >= SCHEMA_VERSION || !self.focus_times.is_empty() {
            return timeline::resolve(self, at, &BTreeSet::new(), &BTreeMap::new()).blocked_sites;
        }
        let now = at.timestamp();
        if !self.focusing(at) || self.break_until > now || self.in_pomodoro_break(now) {
            return vec![];
        }
        self.enabled_items_at(at, false)
            .iter()
            .filter(|s| self.site_breaks.get(*s).copied().unwrap_or(0) <= now)
            .cloned()
            .collect()
    }
    // Walk real minutes so clock changes and overnight shifts use the system's local timezone.
    pub fn transition(&self, at: DateTime<Local>) -> Option<i64> {
        if self.schema_version >= SCHEMA_VERSION || !self.focus_times.is_empty() {
            return timeline::next_schedule_transition(self, at);
        }
        let active = self.schedule.active(at);
        if !self.schedule.enabled {
            return None;
        }
        let minute = at.with_second(0)?.with_nanosecond(0)?;
        (1..=8 * 1440)
            .map(|m| minute + Duration::minutes(m))
            .find(|t| self.schedule.active(*t) != active)
            .map(|t| t.timestamp())
    }
}
pub fn hostnames(sites: &[String]) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    for s in sites {
        names.insert(s.clone());
        names.insert(format!("www.{s}"));
        let aliases: &[&str] = match s.as_str() {
            "x.com" | "twitter.com" => &[
                "x.com",
                "www.x.com",
                "twitter.com",
                "www.twitter.com",
                "mobile.twitter.com",
                "mobile.x.com",
                "api.x.com",
                "api.twitter.com",
            ],
            "reddit.com" => &[
                "old.reddit.com",
                "new.reddit.com",
                "sh.reddit.com",
                "np.reddit.com",
                "m.reddit.com",
                "oauth.reddit.com",
                "i.reddit.com",
                "redd.it",
            ],
            "instagram.com" => &[
                "m.instagram.com",
                "i.instagram.com",
                "instagr.am",
                "www.instagr.am",
            ],
            _ => &[],
        };
        names.extend(aliases.iter().map(|s| s.to_string()));
    }
    names
}
const START: &str = "# >>> Nomore website blocking >>>";
const END: &str = "# <<< Nomore website blocking <<<";
pub fn hosts_content(original: &str, sites: &[String]) -> Result<String, String> {
    let mut kept = String::new();
    let mut inside = false;
    for line in original.split_inclusive('\n') {
        match line.trim_end_matches(['\r', '\n']) {
            START if !inside => inside = true,
            END if inside => inside = false,
            START | END => return Err("Conflicting Nomore markers in the hosts file.".into()),
            _ if !inside => kept.push_str(line),
            _ => {}
        }
    }
    if inside {
        return Err("Incomplete Nomore section in the hosts file.".into());
    }
    if !sites.is_empty() {
        if !kept.is_empty() && !kept.ends_with('\n') {
            kept.push('\n');
        }
        kept += START;
        kept.push('\n');
        for name in hostnames(sites) {
            kept += &format!("0.0.0.0 {name}\n:: {name}\n");
        }
        kept += END;
        kept.push('\n');
    }
    Ok(kept)
}
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let temp = path.with_extension(format!("fokus-{}.tmp", std::process::id()));
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temp)?;
    let result = (|| {
        if let Ok(meta) = fs::metadata(path) {
            f.set_permissions(meta.permissions())?;
        }
        f.write_all(bytes)?;
        f.sync_all()?;
        fs::rename(&temp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}
pub fn load_rules(path: &Path) -> Result<Rules, String> {
    let data = fs::read(path).map_err(|e| e.to_string())?;
    if data.len() > 256_000 {
        return Err("Rules file is too large.".into());
    }
    let mut rules: Rules = serde_json::from_slice(&data).map_err(|e| e.to_string())?;
    if rules.sites.len() > 256 || rules.sites.iter().any(|s| domain(s).as_ref() != Ok(s)) {
        return Err("Invalid website list.".into());
    }
    if rules.sequence.len() > 10 || !matches!(rules.blanks, 6 | 8 | 10) {
        return Err("Invalid lock sequence.".into());
    }
    let mut check = Rules::default();
    check.apply(
        Action::Schedule {
            schedule: rules.schedule.clone(),
        },
        0,
    )?;
    rules.ensure_groups();
    if rules.profiles.len() > MAX_PROFILES {
        return Err("Too many blocker profiles.".into());
    }
    let mut profile_ids = BTreeSet::new();
    for p in &rules.profiles {
        policy::validate_profile(p)?;
        if !profile_ids.insert(p.id.as_str()) {
            return Err(format!("Duplicate blocker profile identifier '{}'.", p.id));
        }
    }
    if rules.focus_times.len() > MAX_FOCUS_TIMES {
        return Err("Too many focus times.".into());
    }
    let mut ft_ids = BTreeSet::new();
    for ft in &rules.focus_times {
        validate_focus_time(ft, &rules.groups, &rules.profiles)?;
        if !ft_ids.insert(ft.id.as_str()) {
            return Err(format!("Duplicate focus time identifier '{}'.", ft.id));
        }
    }
    if rules.daily_limits.len() > MAX_DAILY_LIMITS {
        return Err("Too many daily limits.".into());
    }
    let mut dl_ids = BTreeSet::new();
    let mut dl_targets = BTreeSet::new();
    for dl in &rules.daily_limits {
        validate_daily_limit(dl)?;
        if !dl_ids.insert(dl.id.as_str()) {
            return Err(format!("Duplicate daily limit identifier '{}'.", dl.id));
        }
        if !dl_targets.insert(dl.target.as_str()) {
            return Err(format!("Duplicate daily limit for '{}'.", dl.target));
        }
    }
    rules.migrate_v2();
    Ok(rules)
}
pub fn snapshot(rules: &Rules, ready: bool, problem: Option<String>) -> serde_json::Value {
    snapshot_with_stats(rules, ready, problem, None)
}

pub fn snapshot_with_stats(
    rules: &Rules,
    ready: bool,
    problem: Option<String>,
    stats_view: Option<&stats::StatsView>,
) -> serde_json::Value {
    snapshot_with_state(rules, ready, problem, stats_view, &BTreeSet::new(), &BTreeMap::new())
}

pub fn snapshot_with_state(
    rules: &Rules,
    ready: bool,
    problem: Option<String>,
    stats_view: Option<&stats::StatsView>,
    exhausted_targets: &BTreeSet<String>,
    limit_remaining_secs: &BTreeMap<String, u64>,
) -> serde_json::Value {
    let now = Local::now();
    let res = timeline::resolve(rules, now, exhausted_targets, limit_remaining_secs);
    snapshot_from_resolution(rules, now, &res, ready, problem, stats_view)
}

/// Use the same instant and resolution for enforcement, overlays and the UI.
pub fn snapshot_from_resolution(
    rules: &Rules,
    now: DateTime<Local>,
    res: &timeline::ResolutionSnapshot,
    ready: bool,
    problem: Option<String>,
    stats_view: Option<&stats::StatsView>,
) -> serde_json::Value {
    let scheduled = res.scheduled_active;
    let skipped = rules.skipped_until > now.timestamp() && rules.schedule.active(now);
    let transition = rules.transition(now);
    let next_start = if skipped {
        Local
            .timestamp_opt(rules.skipped_until, 0)
            .single()
            .and_then(|end| rules.transition(end))
    } else if !scheduled {
        transition
    } else {
        None
    };
    let mut view = rules.clone();
    view.ensure_groups();
    view.sites = view.enabled_items(now.timestamp(), false);
    let pomodoro = rules.active_pomodoro(now.timestamp());
    let active_ok = ready && problem.is_none();
    let apps: Vec<String> = if ready {
        res.blocked_apps.clone()
    } else {
        vec![]
    };
    let blocked_sites: Vec<String> = if active_ok {
        res.blocked_sites.clone()
    } else {
        vec![]
    };
    let planned_open: Vec<u32> = rules.planned_open_groups(now).into_iter().collect();
    let policy_preview = policy::preview_rules(rules).ok();
    let profile_previews: BTreeMap<String, policy::ProfilePreview> = rules
        .profiles
        .iter()
        .filter_map(|p| policy::preview_profile(p).ok().map(|pv| (p.id.clone(), pv)))
        .collect();
    let session_id = rules.active_session_id(now);
    let fallback = stats_view.is_none().then(|| {
        stats::StatsStore::default().view(session_id.as_deref(), &now)
    });
    let stats_json = stats_view.or(fallback.as_ref());
    let strict_active = ready && res.strict_active;
    let strict_continuous = ready && res.strict_continuous;
    let strict_until = if ready { res.strict_until } else { None };
    serde_json::json!({
        "version": PROTOCOL_VERSION,
        "schemaVersion": rules.schema_version,
        "policy": policy_preview,
        "profilePreviews": profile_previews,
        "sessionId": session_id,
        "reportingPeriodLabel": res.reporting_period_label,
        "stats": stats_json,
        "plannedOpenGroups": planned_open,
        "coverage": res.coverage,
        "continuous": res.coverage.is_continuous(),
        "strictActive": strict_active,
        "strictContinuous": strict_continuous,
        "strictUntil": strict_until,
        "nextRuleChange": res.next_rule_change,
        "accessAvailableAt": res.access_available_at,
        "resolvedTargets": res.targets,
        "resolved": {
            "activeFocusTimeIds": res.active_focus_time_ids,
            "completeBanTargets": res.complete_ban_targets,
            "exhaustedTargets": res.exhausted_targets,
            "blockedSites": blocked_sites,
            "blockedApps": apps,
        },
        "blockedApps": apps,
        "rules": view,
        "pomodoro": pomodoro,
        "ready": ready,
        "problem": problem,
        "now": now.timestamp(),
        "scheduled": scheduled,
        "skipped": skipped,
        "nextStart": next_start,
        "sessionEnd": res.coverage.end_timestamp(),
        "transition": transition,
        "blocked": blocked_sites
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::FixedOffset;

    #[test]
    fn status_replies_are_read_in_chunks_and_bounded() {
        struct Counted<'a> {
            bytes: &'a [u8],
            calls: usize,
        }
        impl Read for Counted<'_> {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                self.calls += 1;
                self.bytes.read(buf)
            }
        }
        let mut bytes = b"{}".to_vec();
        bytes.resize(MAX_RESPONSE_BYTES as usize, b' ');
        let mut source = Counted { bytes: &bytes, calls: 0 };
        assert_eq!(read_response(&mut source).unwrap(), serde_json::json!({}));
        assert!(source.calls < 100, "made {} reads", source.calls);
        bytes.push(b' ');
        assert!(read_response(bytes.as_slice()).unwrap_err().contains("size limit"));
        assert!(read_response(&b"{}x"[..]).is_err());
        assert_eq!(read_response(&br#"{"error":"offline"}"#[..]).unwrap_err(), "offline");
    }

    #[test]
    fn overnight_shift_belongs_to_start_day() {
        let s = Schedule {
            enabled: true,
            days: vec![4],
            start: 1320,
            end: 360,
        };
        let tz = FixedOffset::east_opt(0).unwrap();
        for (day, h, active) in [
            (6, 21, false),
            (6, 22, true),
            (7, 5, true),
            (7, 6, false),
            (7, 22, false),
        ] {
            assert_eq!(
                s.active(tz.with_ymd_and_hms(2026, 11, day, h, 0, 0).unwrap()),
                active
            );
        }
    }
    #[test]
    fn rules_cannot_inject_host_entries() {
        for bad in [
            "localhost",
            "127.0.0.1",
            "x.com\nanything",
            "http://foo@x.com",
            "file:///tmp",
            "*.example.com",
            "https://-bad.com",
        ] {
            assert!(domain(bad).is_err(), "{bad}");
        }
        assert_eq!(
            domain("HTTPS://www.Reddit.com/r/work").unwrap(),
            "reddit.com"
        );
        let mut r = Rules::default();
        assert!(r
            .apply(
                Action::Add {
                    site: "www.x.com".into()
                },
                0
            )
            .is_err());
    }
    #[test]
    fn only_the_owned_hosts_section_changes() {
        let original = "# custom\r\n127.0.0.1 localhost\n";
        let blocked = hosts_content(original, &["reddit.com".into()]).unwrap();
        assert!(blocked.contains(":: old.reddit.com\n"));
        assert_eq!(
            hosts_content(&blocked, &["reddit.com".into()]).unwrap(),
            blocked
        );
        assert_eq!(hosts_content(&blocked, &[]).unwrap(), original);
        assert!(hosts_content(&format!("{START}\n"), &[]).is_err());
    }
    #[test]
    fn early_finish_applies_to_one_overnight_shift() {
        let mut r = Rules::default();
        r.schedule = Schedule {
            enabled: true,
            days: vec![0, 1],
            start: 22 * 60,
            end: 6 * 60,
        };
        let t = Local.with_ymd_and_hms(2026, 11, 10, 1, 0, 0).unwrap();
        assert!(r.scheduled(t));
        r.apply(Action::FinishEarly, t.timestamp()).unwrap();
        assert_eq!(r.skipped_until, (t + Duration::hours(5)).timestamp());
        assert!(r.blocked(t).is_empty());
        assert_eq!(r.blocked(t + Duration::hours(21)), r.sites);
        r.apply(Action::ResumeHours, t.timestamp()).unwrap();
        assert_eq!(r.blocked(t), r.sites);
    }
    #[test]
    fn short_session_caps_break_and_preserves_other_exceptions() {
        let t = Local.with_ymd_and_hms(2026, 11, 9, 16, 58, 0).unwrap();
        let mut r = Rules::default();
        r.apply(
            Action::Break {
                minutes: 30,
                site: Some("x.com".into()),
            },
            t.timestamp(),
        )
        .unwrap();
        assert_eq!(r.site_breaks["x.com"], t.timestamp() + 120);
        r.apply(
            Action::Break {
                minutes: 30,
                site: None,
            },
            t.timestamp(),
        )
        .unwrap();
        assert_eq!(r.break_until, t.timestamp() + 120);
        r.apply(Action::Resume { site: None }, t.timestamp())
            .unwrap();
        assert_eq!(
            r.blocked(t),
            r.sites
                .iter()
                .filter(|s| *s != "x.com")
                .cloned()
                .collect::<Vec<_>>()
        );
        assert!(r
            .apply(
                Action::Add {
                    site: "twitter.com".into()
                },
                t.timestamp()
            )
            .is_err());
    }

    #[test]
    fn breaks_expire_without_a_window_or_restart() {
        let t = Local::now();
        let mut r = Rules::default();
        r.schedule.enabled = false;
        r.focus_until = t.timestamp() + 3600;
        r.apply(
            Action::Break {
                minutes: 5,
                site: Some("x.com".into()),
            },
            t.timestamp(),
        )
        .unwrap();
        assert_eq!(
            r.blocked(t),
            r.sites
                .iter()
                .filter(|s| *s != "x.com")
                .cloned()
                .collect::<Vec<_>>()
        );
        assert_eq!(r.blocked(t + Duration::minutes(5)), r.sites);
        r.apply(
            Action::Break {
                minutes: 10,
                site: None,
            },
            t.timestamp(),
        )
        .unwrap();
        assert!(r.blocked(t + Duration::minutes(9)).is_empty());
        assert_eq!(r.blocked(t + Duration::minutes(10)), r.sites);
        assert!(r.blocked(t + Duration::hours(1)).is_empty());
    }

    #[test]
    fn pomodoro_alternates_focus_and_break_phases_until_completion() {
        let t = Local.with_ymd_and_hms(2026, 11, 9, 10, 0, 0).unwrap();
        let mut r = Rules::default();
        r.schedule.enabled = false;
        assert!(r
            .apply(
                Action::Pomodoro {
                    focus_minutes: 0,
                    break_minutes: 5,
                    sessions: 4,
                    block_during_rest: false,
                },
                t.timestamp(),
            )
            .is_err());
        r.apply(
            Action::Pomodoro {
                focus_minutes: 25,
                break_minutes: 5,
                sessions: 3,
                block_during_rest: false,
            },
            t.timestamp(),
        )
        .unwrap();

        // Session 1 focus: [0, 25)
        let s1 = r.active_pomodoro(t.timestamp()).unwrap();
        assert_eq!(s1.kind, PomodoroKind::Focus);
        assert_eq!(s1.session, 1);
        assert_eq!(s1.sessions, 3);
        assert_eq!(r.blocked(t), r.sites);
        assert_eq!(r.blocked(t + Duration::minutes(24)), r.sites);

        // Break 1 between session 1 and 2: [25, 30)
        let b1 = r
            .active_pomodoro((t + Duration::minutes(25)).timestamp())
            .unwrap();
        assert_eq!(b1.kind, PomodoroKind::Break);
        assert_eq!(b1.session, 1);
        assert!(r.blocked(t + Duration::minutes(25)).is_empty());
        assert!(r.blocked(t + Duration::minutes(29)).is_empty());

        // Session 2 focus: [30, 55)
        let s2 = r
            .active_pomodoro((t + Duration::minutes(30)).timestamp())
            .unwrap();
        assert_eq!(s2.kind, PomodoroKind::Focus);
        assert_eq!(s2.session, 2);
        assert_eq!(r.blocked(t + Duration::minutes(30)), r.sites);

        // Break 2 between session 2 and 3: [55, 60)
        let b2 = r
            .active_pomodoro((t + Duration::minutes(55)).timestamp())
            .unwrap();
        assert_eq!(b2.kind, PomodoroKind::Break);
        assert_eq!(b2.session, 2);
        assert!(r.blocked(t + Duration::minutes(55)).is_empty());

        // Session 3 focus (final, no trailing break): [60, 85)
        let s3 = r
            .active_pomodoro((t + Duration::minutes(60)).timestamp())
            .unwrap();
        assert_eq!(s3.kind, PomodoroKind::Focus);
        assert_eq!(s3.session, 3);
        assert_eq!(r.blocked(t + Duration::minutes(84)), r.sites);

        // Complete at minute 85
        assert!(r
            .active_pomodoro((t + Duration::minutes(85)).timestamp())
            .is_none());
        assert!(r.blocked(t + Duration::minutes(85)).is_empty());
        assert!(!r.focusing(t + Duration::minutes(85)));
    }

    #[test]
    fn scoped_breaks_keep_unrelated_targets_and_adjacent_schedules_protected() {
        // Schedule starts at 12:00; manual focus runs 11:50–11:58.
        let t = Local.with_ymd_and_hms(2026, 11, 9, 11, 55, 0).unwrap();
        let mut r = Rules::default();
        r.schedule = Schedule {
            enabled: true,
            days: vec![0],
            start: 12 * 60,
            end: 17 * 60,
        };
        r.focus_started_at = (t - Duration::minutes(5)).timestamp();
        r.focus_until = (t + Duration::minutes(3)).timestamp(); // 11:58

        // Requesting a 10-minute break for x.com at 11:55 is capped at 11:58 (session end)
        // and does NOT spill into the 12:00 scheduled session or unblock reddit.com.
        r.apply(
            Action::Break {
                minutes: 10,
                site: Some("x.com".into()),
            },
            t.timestamp(),
        )
        .unwrap();
        assert_eq!(r.site_breaks["x.com"], (t + Duration::minutes(3)).timestamp());
        assert_eq!(r.break_until, 0, "site break must not expand scope to whole session");
        assert!(r.blocked(t).contains(&"reddit.com".to_owned()));
        assert!(!r.blocked(t).contains(&"x.com".to_owned()));

        // At 12:00 when the adjacent schedule starts, x.com is blocked again.
        let sched_start = Local.with_ymd_and_hms(2026, 11, 9, 12, 0, 0).unwrap();
        assert!(r.blocked(sched_start).contains(&"x.com".to_owned()));

        // Early return (Block now) restores blocking immediately.
        r.apply(
            Action::Break {
                minutes: 5,
                site: Some("x.com".into()),
            },
            sched_start.timestamp(),
        )
        .unwrap();
        assert!(!r.blocked(sched_start).contains(&"x.com".to_owned()));
        r.apply(Action::Resume { site: Some("x.com".into()) }, sched_start.timestamp() + 10)
            .unwrap();
        assert!(r.blocked(sched_start + Duration::seconds(10)).contains(&"x.com".to_owned()));
    }

    #[test]
    fn fresh_vs_upgraded_profiles_pomodoro_rest_blocking_and_planned_windows() {
        // Fresh install defaults: 1 medium 4x4 Sudoku, explicit schedule & strict opt-in,
        // no pre-selected sites, Pomodoro rests keep distractions blocked by default.
        let fresh = Rules::new_install();
        assert_eq!(fresh.sequence, vec![Step::Sudoku]);
        assert_eq!(fresh.blanks, 8);
        assert!(!fresh.schedule.enabled);
        assert!(!fresh.strict_mode);
        assert!(fresh.pomodoro_block_rest_default);
        assert!(fresh.sites.is_empty());
        assert!(fresh.groups[0].sites.is_empty());
        let t0 = Local.with_ymd_and_hms(2026, 11, 9, 10, 0, 0).unwrap();
        assert!(fresh.blocked(t0).is_empty());

        // Upgraded profile preserves existing legacy rules without overwriting sequence or schedule.
        let upgraded: Rules = serde_json::from_str(
            r#"{
                "sites": ["x.com"],
                "schedule": {"enabled": true, "days": [0, 1, 2, 3, 4], "start": 540, "end": 1020},
                "focusUntil": 0,
                "breakUntil": 0,
                "siteBreaks": {}
            }"#,
        )
        .unwrap();
        assert!(upgraded.schedule.enabled);
        assert!(upgraded.sequence.is_empty());
        assert!(!upgraded.pomodoro_block_rest_default);

        // Fresh setup with only user-selected sites blocks exactly those sites.
        let t = Local.with_ymd_and_hms(2026, 11, 9, 10, 0, 0).unwrap();
        let mut r = Rules::new_install();
        r.apply(
            Action::Group {
                change: GroupEdit::AddSites {
                    id: 1,
                    sites: vec!["x.com".into(), "reddit.com".into()],
                },
            },
            t.timestamp(),
        )
        .unwrap();
        assert_eq!(r.blocked(t), Vec::<String>::new(), "nothing blocked before a session starts");
        r.apply(
            Action::Pomodoro {
                focus_minutes: 25,
                break_minutes: 5,
                sessions: 2,
                block_during_rest: true,
            },
            t.timestamp(),
        )
        .unwrap();
        let mut active_blocked = r.blocked(t);
        active_blocked.sort();
        assert_eq!(active_blocked, vec!["reddit.com".to_string(), "x.com".to_string()]);
        let rest_time = t + Duration::minutes(27);
        assert_eq!(r.active_pomodoro(rest_time.timestamp()).unwrap().kind, PomodoroKind::Break);
        assert!(!r.in_pomodoro_break(rest_time.timestamp()));
        assert!(!r.blocked(rest_time).is_empty(), "distractions must remain blocked during rest");

        // Planned social window: scoped only to selected group (group 1), supports overnight,
        // leaves unselected enabled group (group 2) blocked, and NEVER weakens Strict mode.
        r.schema_version = 0; // Test legacy v1 schedule + planned windows path directly.
        r.groups[1].enabled = true; // Enable Gaming (twitch.tv) alongside Social media (x.com)
        r.schedule = Schedule {
            enabled: true,
            days: vec![0, 1, 2, 3, 4],
            start: 22 * 60,
            end: 6 * 60,
        };
        r.pomodoro = None;
        let overnight = Local.with_ymd_and_hms(2026, 11, 10, 0, 30, 0).unwrap(); // Tuesday 00:30 (Monday overnight)
        r.apply(
            Action::PlannedWindows {
                windows: vec![PlannedWindow {
                    enabled: true,
                    days: vec![0], // Monday 23:30 -> Tuesday 01:00
                    start: 23 * 60 + 30,
                    end: 60,
                    group_ids: vec![1],
                }],
            },
            overnight.timestamp(),
        )
        .unwrap();
        let blocked_standard = r.blocked(overnight);
        assert!(!blocked_standard.contains(&"x.com".to_owned()), "group 1 open in planned window");
        assert!(blocked_standard.contains(&"twitch.tv".to_owned()), "group 2 remains blocked");

        // Strict mode active: planned window must NOT weaken Strict mode!
        r.strict_mode = true;
        let blocked_strict = r.blocked(overnight);
        assert!(blocked_strict.contains(&"x.com".to_owned()), "strict mode overrides planned window");
        assert!(blocked_strict.contains(&"twitch.tv".to_owned()));

        // Gate protects edits to planned windows during focus and in Strict mode.
        let mut g = gate::Gate::default();
        let edit_req = serde_json::json!({
            "type": "plannedWindows",
            "windows": [{
                "enabled": true, "days": [0], "start": 600, "end": 660, "groupIds": [1]
            }]
        });
        assert!(g.check(edit_req.clone(), &r, overnight.timestamp()).is_err());
        r.strict_mode = false;
        assert!(
            matches!(g.check(edit_req, &r, overnight.timestamp()), Err(e) if e.contains("Protected session"))
        );
    }

    #[test]
    fn migration_v2_is_idempotent_preserves_state_and_supports_older_helper_rollback() {
        // Legacy v1 configuration with mixed sequence, enabled + disabled groups,
        // planned window, strict mode, pending session choice, and active manual session.
        let mut r: Rules = serde_json::from_str(
            r#"{
                "strictMode": true,
                "sequence": ["math", "sudoku", "math"],
                "blanks": 6,
                "questions": 3,
                "difficulty": 8,
                "groups": [
                    {"id": 1, "name": "Social", "sites": ["x.com"], "apps": [], "enabled": true, "sessionChoice": false, "choiceUntil": 2000000000},
                    {"id": 2, "name": "Gaming", "sites": ["twitch.tv"], "apps": [], "enabled": false, "sessionChoice": null, "choiceUntil": 0},
                    {"id": 3, "name": "Video", "sites": ["youtube.com"], "apps": [], "enabled": true, "sessionChoice": null, "choiceUntil": 0}
                ],
                "sites": ["x.com", "youtube.com"],
                "schedule": {"enabled": true, "days": [0, 1, 2, 3, 4], "start": 540, "end": 1020},
                "plannedWindows": [
                    {"enabled": true, "days": [0, 2], "start": 720, "end": 780, "groupIds": [1]}
                ],
                "skippedUntil": 1800000000,
                "focusStartedAt": 1799990000,
                "focusUntil": 1799999000,
                "breakUntil": 0,
                "siteBreaks": {}
            }"#,
        )
        .unwrap();

        assert_eq!(r.schema_version, 0);
        assert!(r.migrate_v2());
        assert_eq!(r.schema_version, SCHEMA_VERSION);
        assert_eq!(r.profiles.len(), 1);
        let p = &r.profiles[0];
        assert_eq!(p.id, policy::MIGRATED_PROFILE_ID);
        let preview = policy::preview_profile(p).unwrap();
        // Progressive math levels: 8 -> sudoku 4x4 tier 6 -> 9
        assert_eq!(preview.steps[0].level, Some(8));
        assert_eq!(preview.steps[1].size, Some(policy::SudokuSize::Mini));
        assert_eq!(preview.steps[1].tier, Some(6));
        assert_eq!(preview.steps[2].level, Some(9));

        // Only enabled groups (1 and 3) mapped; disabled group (2) excluded.
        assert_eq!(r.focus_times.len(), 1);
        let ft = &r.focus_times[0];
        assert!(ft.enabled);
        assert_eq!(
            ft.assignments.iter().map(|a| a.group_id).collect::<Vec<_>>(),
            vec![1, 3]
        );
        assert_eq!(ft.skipped_until, 1800000000);
        // Planned window migrated as scoped exclusion preserving strict override marker.
        assert_eq!(ft.days[0].exclusions.len(), 1);
        assert_eq!(ft.days[0].exclusions[0].group_ids, Some(vec![1]));
        assert!(ft.days[0].exclusions[0].from_planned_window);
        assert!(ft.days[1].exclusions.is_empty());
        assert_eq!(ft.days[2].exclusions.len(), 1);

        // Strict mode, pending group session choice, and manual session snapshot preserved.
        assert!(r.strict_mode);
        assert_eq!(r.groups[0].session_choice, Some(false));
        assert_eq!(r.groups[0].choice_until, 2000000000);
        assert_eq!(r.manual_profile_id.as_deref(), Some(policy::MIGRATED_PROFILE_ID));
        assert!(r.manual_profile_snapshot.is_some());

        // Repeated migration is a strict no-op and never resurrects deleted focus times.
        r.focus_times.clear();
        r.profiles[0].name = "Custom name".into();
        assert!(!r.migrate_v2());
        assert!(r.focus_times.is_empty());
        assert_eq!(r.profiles[0].name, "Custom name");

        // Disabled schedule stays disabled after migration.
        let mut disabled = Rules::default();
        disabled.schedule.enabled = false;
        assert!(disabled.migrate_v2());
        assert!(!disabled.focus_times[0].enabled);

        // Rollback compatibility: an older helper without v2 fields can deserialize v2 JSON.
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct LegacyHelperRules {
            strict_mode: bool,
            sequence: Vec<Step>,
            blanks: u8,
            difficulty: u8,
            groups: Vec<Group>,
            sites: Vec<String>,
            schedule: Schedule,
            planned_windows: Vec<PlannedWindow>,
            skipped_until: i64,
        }
        let mut rollback_source = Rules::default();
        rollback_source.schedule.enabled = true;
        rollback_source.strict_mode = true;
        rollback_source.sequence = vec![Step::Sudoku, Step::Math];
        rollback_source.blanks = 8;
        rollback_source.difficulty = 5;
        rollback_source.migrate_v2();
        let v2_json = serde_json::to_string(&rollback_source).unwrap();
        let parsed_by_old_helper: LegacyHelperRules = serde_json::from_str(&v2_json).unwrap();
        assert!(parsed_by_old_helper.strict_mode);
        assert_eq!(parsed_by_old_helper.sequence, vec![Step::Sudoku, Step::Math]);
        assert_eq!(parsed_by_old_helper.blanks, 8);
        assert_eq!(parsed_by_old_helper.difficulty, 5);
        assert!(parsed_by_old_helper.schedule.enabled);
        assert_eq!(parsed_by_old_helper.sites, rollback_source.sites);
        assert_eq!(parsed_by_old_helper.groups.len(), rollback_source.groups.len());
        assert_eq!(parsed_by_old_helper.planned_windows, rollback_source.planned_windows);
        assert_eq!(parsed_by_old_helper.skipped_until, rollback_source.skipped_until);
    }

    #[test]
    fn focus_time_and_daily_limit_validation_reject_invalid_configs() {
        let mut r = Rules::new_install();
        let mut ft = FocusTime {
            id: "deep-work".into(),
            name: "Deep work".into(),
            enabled: true,
            paused: false,
            revision: 1,
            mode: ScheduleMode::Simple,
            days: FocusTime::empty_days(),
            sync_groups: vec![],
            assignments: vec![
                FocusAssignment {
                    group_id: 1,
                    profile_id: policy::QUICK_PAUSE_PROFILE_ID.into(),
                },
                FocusAssignment {
                    group_id: 1,
                    profile_id: policy::COMPLETE_BAN_PROFILE_ID.into(),
                },
            ],
            skipped_until: 0,
        };
        assert!(validate_focus_time(&ft, &r.groups, &r.profiles).is_err(), "duplicate groupId rejected");
        ft.assignments.pop();
        assert!(validate_focus_time(&ft, &r.groups, &r.profiles).is_ok());

        ft.assignments[0].profile_id = "missing-profile".into();
        assert!(validate_focus_time(&ft, &r.groups, &r.profiles).is_err(), "missing profile rejected");
        ft.assignments[0].profile_id = policy::QUICK_PAUSE_PROFILE_ID.into();
        ft.assignments[0].group_id = 999;
        assert!(validate_focus_time(&ft, &r.groups, &r.profiles).is_err(), "missing group rejected");
        ft.assignments.clear();
        assert!(validate_focus_time(&ft, &r.groups, &r.profiles).is_err(), "enabled schedule needs assignment");
        ft.enabled = false;
        assert!(validate_focus_time(&ft, &r.groups, &r.profiles).is_ok());

        // Equal start and end rejected (all-day must be explicit).
        ft.days[0].enabled = true;
        ft.days[0].ranges.push(DayRange { start: 540, end: 540 });
        assert!(validate_focus_time(&ft, &r.groups, &r.profiles).is_err());

        // Daily limit validation.
        let mut dl = DailyLimit {
            id: "ig-limit".into(),
            target: "instagram.com".into(),
            limit_minutes: 20,
            enabled: true,
            mode: DailyLimitMode::Usage,
            user_consented_allowance: false,
            revision: 1,
            pending_increase_minutes: None,
            pending_increase_day: None,
        };
        assert!(validate_daily_limit(&dl).is_ok());
        dl.target = "www.instagram.com".into();
        assert!(validate_daily_limit(&dl).is_err(), "non-canonical target rejected");
        dl.target = "instagram.com".into();
        dl.mode = DailyLimitMode::AccessAllowance;
        assert!(validate_daily_limit(&dl).is_err(), "allowance mode needs explicit consent");
        dl.user_consented_allowance = true;
        assert!(validate_daily_limit(&dl).is_ok());
        dl.limit_minutes = 0;
        assert!(validate_daily_limit(&dl).is_err());
        r.daily_limits.push(DailyLimit { limit_minutes: 20, ..dl });
        assert_eq!(r.daily_limits.len(), 1);
    }
}
