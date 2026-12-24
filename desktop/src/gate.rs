//! One pending request per helper. Answers never leave this process.
use crate::{liveness, pending_edits, policy, sudoku, timeline, Action, GroupEdit, Rules, Step};
use chrono::{Local, TimeZone};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ChallengePhase {
    Puzzle,
    EarlyCorrect,
    Penalty,
    Wait,
    Confirm,
    Terminal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TerminalOutcome {
    Granted,
    Cancelled,
    Failed,
    Expired,
    Invalidated,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum GateEvent {
    RequestAccepted {
        request_id: String,
        session_id: String,
        target_kind: String,
        requested_minutes: u32,
        timestamp: i64,
    },
    StepResult {
        request_id: String,
        session_id: String,
        step: Step,
        math_level: Option<u8>,
        sudoku_blanks: Option<u8>,
        solve_secs: u64,
        timed_out: bool,
        wrong_answer: bool,
        succeeded: bool,
        timestamp: i64,
    },
    RequestTerminal {
        request_id: String,
        session_id: String,
        outcome: TerminalOutcome,
        granted_secs: u64,
        timestamp: i64,
    },
}

#[derive(Default)]
pub struct Gate {
    pending: Option<Challenge>,
    /// Monotonic retry penalty deadline (milliseconds) preserved across reopening.
    penalty_until_mono_ms: u64,
    change: Option<(Value, i64)>,
    pub pending_edits: pending_edits::PendingStore,
    events: Vec<GateEvent>,
}

struct Challenge {
    action: Value,
    target: Option<String>,
    requested_minutes: u32,
    request_id: String,
    idempotency_key: Option<String>,
    session_id: String,
    /// `None` when the underlying protection runs continuously (no finite end).
    session_end: Option<i64>,
    profile_id: String,
    profile_name: String,
    profile_revision: u64,
    profile_min_secs: u64,
    id: String,
    question: String,
    answer: i64,
    level: i64,
    solved: usize,
    steps: Vec<Step>,
    profile_steps: Vec<policy::ProfileStepPreview>,
    blanks_tier: u8,
    puzzle: Option<sudoku::Puzzle>,
    liveness: liveness::ForegroundTracker,
    /// Monotonic challenge lifetime cap (milliseconds).
    expires_mono_ms: u64,
    phase: ChallengePhase,
    /// Current step timing policy.
    step_timing: policy::StepTiming,
    /// Current wait step duration (secs) when `phase == Wait`.
    current_wait_secs: u64,
    /// True when the active Wait phase is the required final wait.
    current_wait_is_final: bool,
    /// True when the profile has no puzzle rows (wait-only reducer).
    wait_only: bool,
    /// Monotonic ms when the current step became visible and ready (starts deadline).
    step_started_mono_ms: Option<u64>,
    /// Eligible foreground ms accumulated on the current step (for minimum).
    step_credited_ms: u64,
    /// Failed submissions or timeouts on the current step (max 2 -> end request).
    step_failures: u8,
    /// Whether the current step puzzle has been rolled and is ready to display.
    step_rolled: bool,
    /// Locked solve duration (secs) when EarlyCorrect was entered.
    early_solve_secs: u64,
    /// Sum of minimums of successfully completed steps (determines mandatory final wait).
    completed_minimum_secs: u64,
    /// Mandatory wait duration in seconds once all puzzles are solved.
    final_wait_secs: u64,
    /// Original monotonic confirmation deadline (ms); never extended by focus interruptions.
    confirm_deadline_mono_ms: Option<u64>,
    /// Last user-facing reason explaining a reset, penalty, or terminal state.
    status_note: Option<String>,
    terminal_outcome: Option<TerminalOutcome>,
    terminal_emitted: bool,
}

impl Challenge {
    fn roll(&mut self, blanks: u8) -> Result<(), String> {
        self.id = format!("{:016x}", fastrand::u64(..));
        let pstep = self.profile_steps.get(self.solved).cloned();
        if let Some(ps) = pstep {
            match ps.step_type.as_str() {
                "wait" => {
                    self.puzzle = None;
                    self.question.clear();
                    self.answer = 0;
                    self.step_rolled = false;
                    self.current_wait_secs = ps.minimum_secs.max(1);
                    self.current_wait_is_final = ps.is_final_wait;
                    self.phase = ChallengePhase::Wait;
                    self.liveness.reset_continuous();
                    self.step_timing = policy::StepTiming {
                        minimum_secs: self.current_wait_secs,
                        deadline_secs: self.current_wait_secs,
                    };
                    self.step_credited_ms = 0;
                    self.step_started_mono_ms = None;
                    self.early_solve_secs = 0;
                    return Ok(());
                }
                "sudoku" => {
                    let size = ps
                        .size
                        .map(|s| s.to_sudoku_size())
                        .unwrap_or(sudoku::Size::Mini);
                    let tier = ps.tier.unwrap_or(blanks);
                    self.step_timing = policy::sudoku_timing(size, tier)?;
                    let puzzle = sudoku::try_generate(size, tier).map_err(|e| e.to_string())?;
                    self.puzzle = Some(puzzle);
                    self.question.clear();
                    self.answer = 0;
                    self.blanks_tier = tier;
                    self.step_rolled = true;
                    self.step_credited_ms = 0;
                    self.step_started_mono_ms = None;
                    self.early_solve_secs = 0;
                    return Ok(());
                }
                "math" => {
                    let level_u8 = ps
                        .level
                        .unwrap_or_else(|| u8::try_from(self.level.clamp(1, 10)).unwrap_or(1));
                    self.level = i64::from(level_u8);
                    self.step_timing = policy::math_timing(level_u8)?;
                    self.puzzle = None;
                    let (question, answer) = policy::generate_math(level_u8)?;
                    self.question = question;
                    self.answer = answer;
                    self.step_rolled = true;
                    self.step_credited_ms = 0;
                    self.step_started_mono_ms = None;
                    self.early_solve_secs = 0;
                    return Ok(());
                }
                _ => {}
            }
        }
        let step = self.steps[self.solved];
        let level_u8 = u8::try_from(self.level.clamp(1, 10)).unwrap_or(1);
        self.step_timing = policy::step_timing(step, level_u8, blanks)?;
        if let Some(size) = step.sudoku_size() {
            let puzzle = sudoku::try_generate(size, blanks).map_err(|e| e.to_string())?;
            self.puzzle = Some(puzzle);
            self.question.clear();
            self.answer = 0;
        } else {
            self.puzzle = None;
            let (question, answer) = policy::generate_math(level_u8)?;
            self.question = question;
            self.answer = answer;
        }
        self.step_rolled = true;
        self.step_credited_ms = 0;
        self.step_started_mono_ms = None;
        self.early_solve_secs = 0;
        Ok(())
    }

    fn current_step_deadline_mono_ms(&self) -> Option<u64> {
        self.step_started_mono_ms
            .map(|start| start.saturating_add(self.step_timing.deadline_secs.saturating_mul(1000)))
    }
}

pub enum Decision {
    Apply(Action),
    Prompt(Value),
}

fn target_kind(site: &Option<String>) -> String {
    match site {
        None => "all".into(),
        Some(s) if s.starts_with("app:") => "app".into(),
        Some(_) => "site".into(),
    }
}

impl Gate {
    pub fn drain_events(&mut self) -> Vec<GateEvent> {
        std::mem::take(&mut self.events)
    }

    pub fn pending_request_id(&self) -> Option<&str> {
        self.pending.as_ref().map(|q| q.request_id.as_str())
    }

    fn emit_terminal(&mut self, outcome: TerminalOutcome, granted_secs: u64, now: i64) {
        if let Some(q) = self.pending.as_mut() {
            if !q.terminal_emitted {
                q.terminal_emitted = true;
                q.terminal_outcome = Some(outcome);
                q.phase = ChallengePhase::Terminal;
                self.events.push(GateEvent::RequestTerminal {
                    request_id: q.request_id.clone(),
                    session_id: q.session_id.clone(),
                    outcome,
                    granted_secs,
                    timestamp: now,
                });
            }
        }
    }

    pub fn invalidate_pending(&mut self, now: i64) {
        if self.pending.is_some() {
            self.emit_terminal(TerminalOutcome::Invalidated, 0, now);
            self.pending = None;
        }
    }

    pub fn record_foreground(
        &mut self,
        signal: &liveness::ForegroundSignal,
        mono_ms: u64,
    ) -> Result<Value, String> {
        let q = self.pending.as_mut().ok_or("Request access again.")?;
        let (delta_ms, _) = q.liveness.record(signal, mono_ms)?;
        if matches!(q.phase, ChallengePhase::Puzzle | ChallengePhase::EarlyCorrect) {
            q.step_credited_ms = q.step_credited_ms.saturating_add(delta_ms);
        }
        Ok(json!({
            "requestId": q.request_id,
            "foreground": q.liveness.snapshot(mono_ms),
        }))
    }

    pub fn record_foreground_with_rules(
        &mut self,
        signal: &liveness::ForegroundSignal,
        rules: &Rules,
        now: i64,
        mono_ms: u64,
    ) -> Result<Value, String> {
        let (delta_ms, invalidated) = {
            let q = self.pending.as_mut().ok_or("Request access again.")?;
            q.liveness.record(signal, mono_ms)?
        };
        if let Some(q) = self.pending.as_mut() {
            if matches!(q.phase, ChallengePhase::Puzzle | ChallengePhase::EarlyCorrect) {
                q.step_credited_ms = q.step_credited_ms.saturating_add(delta_ms);
            }
            if invalidated {
                if let Some(reason) = q.liveness.snapshot(mono_ms).explanation {
                    q.status_note = Some(reason);
                }
            }
        }
        let terminal = self.reconcile_pilot(rules, now, mono_ms)?;
        if let Some(term_val) = terminal {
            return Ok(json!({
                "requestId": signal.challenge_id,
                "foreground": { "eligible": false },
                "challenge": term_val,
            }));
        }
        let payload = self.build_pilot_prompt(now, mono_ms);
        let fg = self
            .pending
            .as_mut()
            .map(|q| q.liveness.snapshot(mono_ms));
        Ok(json!({
            "requestId": signal.challenge_id,
            "foreground": fg,
            "challenge": payload,
        }))
    }

    pub fn check(&mut self, req: Value, rules: &Rules, now: i64) -> Result<Decision, String> {
        let mono_ms = (now.max(0) as u64).saturating_mul(1000);
        self.check_with_clock(req, rules, now, mono_ms)
    }

    pub fn check_with_clock(
        &mut self,
        req: Value,
        rules: &Rules,
        now: i64,
        mono_ms: u64,
    ) -> Result<Decision, String> {
        let req_type = req["type"].as_str().unwrap_or("");
        if req_type == "cancelChallenge" {
            let requested_id = req["requestId"].as_str();
            if let Some(q) = self.pending.as_ref() {
                if requested_id.is_none() || requested_id == Some(q.request_id.as_str()) {
                    self.emit_terminal(TerminalOutcome::Cancelled, 0, now);
                    self.pending = None;
                }
            }
            return Ok(Decision::Prompt(json!({
                "challenge": Value::Null,
                "cancelled": true
            })));
        }

        if req_type == "challengeStatus" {
            if self.pending.is_none() {
                return Ok(Decision::Prompt(json!({"challenge": Value::Null})));
            }
            if let Some(rid) = req["requestId"].as_str() {
                if self.pending.as_ref().is_some_and(|q| q.request_id != rid) {
                    return Err("Challenge expired. Request access again.".into());
                }
            }
            if let Some(term) = self.reconcile_pilot(rules, now, mono_ms)? {
                return Ok(Decision::Prompt(json!({"challenge": term})));
            }
            return Ok(Decision::Prompt(json!({
                "challenge": self.build_pilot_prompt(now, mono_ms)
            })));
        }

        if req_type == "confirmBreak" {
            return self.handle_confirm(req, rules, now, mono_ms);
        }

        if req_type == "answer" {
            return self.handle_pilot_answer(req, rules, now, mono_ms);
        }

        if req_type == "pendingEdits" {
            return Ok(Decision::Prompt(json!({
                "pendingEdits": self.pending_edits.view(rules, now),
                "now": now,
            })));
        }

        if req_type == "editChoice" {
            let draft_id = req["draftId"]
                .as_str()
                .ok_or("Missing draft identifier.")?;
            let choice = req["choice"].as_str().ok_or("Missing choice.")?;
            let mut result = self.pending_edits.commit_choice(draft_id, choice, now)?;
            result["pendingEdits"] = json!(self.pending_edits.view(rules, now));
            return Ok(Decision::Prompt(result));
        }

        if req_type == "cancelPendingEdit" {
            let edit_id = req["editId"]
                .as_str()
                .ok_or("Missing pending edit identifier.")?;
            let cancelled = self.pending_edits.cancel_edit(edit_id)?;
            return Ok(Decision::Prompt(json!({
                "cancelled": cancelled,
                "editId": edit_id,
                "pendingEdits": self.pending_edits.view(rules, now),
            })));
        }

        if req_type == "confirmPendingEdit" {
            let edit_id = req["editId"]
                .as_str()
                .ok_or("Missing pending edit identifier.")?;
            let action = self.pending_edits.confirm_edit(edit_id, rules, now)?;
            self.invalidate_pending(now);
            return Ok(Decision::Apply(action));
        }

        let parse = |v| serde_json::from_value::<Action>(v).map_err(|e| e.to_string());
        let action = parse(req.clone())?;
        let at = Local.timestamp_opt(now, 0).single().ok_or("Invalid time")?;

        // Route v2 and dialog-aware edits through the persistent two-choice protected-edit flow.
        let is_v2_action = matches!(
            action,
            Action::ProfileSave { .. }
                | Action::ProfileDelete { .. }
                | Action::ProfileArchive { .. }
                | Action::FocusTimeSave { .. }
                | Action::FocusTimeDelete { .. }
                | Action::FocusTimePause { .. }
                | Action::DailyLimitSave { .. }
                | Action::DailyLimitDelete { .. }
        );
        let use_protected_dialog = is_v2_action
            || (req["supportsProtectedDialog"] == true && !matches!(action, Action::Break { .. }))
            || (matches!(action, Action::Strict { enabled: false })
                && rules.schema_version >= crate::SCHEMA_VERSION);
        if use_protected_dialog {
            if is_v2_action {
                let mut check = rules.clone();
                check.apply(action.clone(), now)?;
            }
            if let Some(draft) = pending_edits::evaluate_action(&action, &req, rules, now) {
                return Ok(Decision::Prompt(self.pending_edits.stage_draft(draft)));
            }
            if is_v2_action || rules.schema_version >= crate::SCHEMA_VERSION {
                self.invalidate_pending(now);
                return Ok(Decision::Apply(action));
            }
        }

        if let Action::Break { minutes, ref site } = action {
            let mut preview_rules = rules.clone();
            preview_rules.apply(
                Action::Break {
                    minutes,
                    site: site.clone(),
                },
                now,
            )?;
            let is_v2 = rules.schema_version >= crate::SCHEMA_VERSION || !rules.focus_times.is_empty();
            let resolution = timeline::resolve(rules, at, &BTreeSet::new(), &BTreeMap::new());
            let (session_end, winning_profile) = if is_v2 {
                if let Some(target) = site {
                    let Some(tres) = resolution.targets.iter().find(|t| &t.target == target) else {
                        return Err("This target is not currently blocked.".into());
                    };
                    if tres.daily_limit_exhausted {
                        return Err("Today’s daily limit has been reached. Access resets at midnight.".into());
                    }
                    if tres.winning_mode == Some(policy::BlockerMode::CompleteBan) {
                        return Err("Complete ban is active for this target. No unlock or timed break is offered.".into());
                    }
                    let Some(profile) = tres.winning_profile_snapshot.clone() else {
                        return Err("This target is not currently blocked.".into());
                    };
                    (tres.coverage.end_timestamp(), profile)
                } else {
                    if !resolution.exhausted_targets.is_empty() {
                        return Err("Whole-session breaks cannot lift an exhausted daily limit.".into());
                    }
                    if !resolution.complete_ban_targets.is_empty() {
                        return Err("Whole-session breaks are disabled while a Complete ban is active.".into());
                    }
                    // Pick the strongest active reducer profile across all covered targets so an
                    // easier profile can never unlock harder targets.
                    let strictest = resolution
                        .targets
                        .iter()
                        .filter(|t| t.blocked && t.winning_profile_snapshot.is_some())
                        .max_by(|a, b| {
                            a.winning_minimum_secs
                                .unwrap_or(0)
                                .cmp(&b.winning_minimum_secs.unwrap_or(0))
                                .then_with(|| {
                                    a.winning_final_wait_secs
                                        .unwrap_or(0)
                                        .cmp(&b.winning_final_wait_secs.unwrap_or(0))
                                })
                                .then_with(|| b.winning_profile_id.cmp(&a.winning_profile_id))
                        })
                        .and_then(|t| t.winning_profile_snapshot.clone())
                        .ok_or("No active blocks to unlock.")?;
                    (resolution.coverage.end_timestamp(), strictest)
                }
            } else {
                let end = rules.session_end(at).ok_or("This session has ended.")?;
                let legacy_profile = policy::migrate_legacy_sequence(
                    &rules.steps(),
                    rules.difficulty.clamp(1, 10),
                    rules.blanks,
                    policy::MIGRATED_PROFILE_ID,
                    policy::MIGRATED_PROFILE_NAME,
                );
                (Some(end), legacy_profile)
            };

            let profile_preview = policy::preview_profile(&winning_profile)?;
            if profile_preview.mode == policy::BlockerMode::CompleteBan {
                return Err("Complete ban is active. No unlock or timed break is offered.".into());
            }
            let session_id = rules
                .active_session_id(at)
                .ok_or("This session has ended.")?;
            let idempotency_key = req["idempotencyKey"].as_str().map(String::from);

            // Idempotency deduplication: repeated delivery of the same active request
            // returns the existing challenge without counting a second attempt.
            if let Some(key) = idempotency_key.as_deref() {
                if self.pending.as_ref().is_some_and(|q| {
                    q.idempotency_key.as_deref() == Some(key)
                        && q.session_id == session_id
                        && q.target == *site
                        && q.requested_minutes == minutes
                }) {
                    if let Some(term) = self.reconcile_pilot(rules, now, mono_ms)? {
                        return Ok(Decision::Prompt(json!({"challenge": term})));
                    }
                    return Ok(Decision::Prompt(json!({
                        "challenge": self.build_pilot_prompt(now, mono_ms)
                    })));
                }
            }

            // Replace any earlier pending request cleanly.
            if self.pending.is_some() {
                self.invalidate_pending(now);
            }

            let legacy_steps: Vec<Step> = profile_preview
                .steps
                .iter()
                .filter_map(|s| match s.step_type.as_str() {
                    "math" => Some(Step::Math),
                    "sudoku" => s.size.map(|sz| sz.to_step()),
                    _ => None,
                })
                .collect();
            let wait_only = legacy_steps.is_empty();
            let request_id = format!("{:016x}", fastrand::u64(..));
            let in_penalty = !wait_only && self.penalty_until_mono_ms > mono_ms;
            let first_step = &profile_preview.steps[0];
            let mut q = Challenge {
                action: json!({"type": "break", "minutes": minutes, "site": site}),
                target: site.clone(),
                requested_minutes: minutes,
                liveness: liveness::ForegroundTracker::new(request_id.clone()),
                request_id: request_id.clone(),
                idempotency_key,
                session_id: session_id.clone(),
                session_end,
                profile_id: winning_profile.id.clone(),
                profile_name: winning_profile.name.clone(),
                profile_revision: winning_profile.revision,
                profile_min_secs: profile_preview.total_minimum_secs,
                id: String::new(),
                question: String::new(),
                answer: 0,
                level: i64::from(first_step.level.unwrap_or(rules.difficulty.clamp(1, 10))),
                solved: 0,
                steps: legacy_steps,
                profile_steps: profile_preview.steps.clone(),
                blanks_tier: first_step.tier.unwrap_or(rules.blanks),
                puzzle: None,
                expires_mono_ms: mono_ms
                    .saturating_add(profile_preview.max_challenge_lifetime_secs.saturating_mul(1000)),
                phase: if in_penalty {
                    ChallengePhase::Penalty
                } else if first_step.step_type == "wait" {
                    ChallengePhase::Wait
                } else {
                    ChallengePhase::Puzzle
                },
                step_timing: policy::StepTiming {
                    minimum_secs: first_step.minimum_secs,
                    deadline_secs: first_step.deadline_secs,
                },
                current_wait_secs: if first_step.step_type == "wait" {
                    first_step.minimum_secs
                } else {
                    profile_preview.final_wait_secs
                },
                current_wait_is_final: first_step.is_final_wait,
                wait_only,
                step_started_mono_ms: None,
                step_credited_ms: 0,
                step_failures: 0,
                step_rolled: false,
                early_solve_secs: 0,
                completed_minimum_secs: 0,
                final_wait_secs: profile_preview.final_wait_secs,
                confirm_deadline_mono_ms: None,
                status_note: in_penalty
                    .then(|| "Wait for the 15-second retry penalty before starting.".into()),
                terminal_outcome: None,
                terminal_emitted: false,
            };
            if !in_penalty {
                q.roll(rules.blanks)?;
            }
            self.pending = Some(q);
            self.events.push(GateEvent::RequestAccepted {
                request_id,
                session_id,
                target_kind: target_kind(site),
                requested_minutes: minutes,
                timestamp: now,
            });

            return Ok(Decision::Prompt(json!({
                "challenge": self.build_pilot_prompt(now, mono_ms)
            })));
        }

        let changes_lock = match &action {
            Action::Lock {
                sequence,
                difficulty,
                blanks,
            } => {
                !sequence.starts_with(&rules.steps())
                    || *difficulty < rules.difficulty
                    || *blanks < rules.blanks
            }
            Action::Math {
                questions,
                difficulty,
            } => {
                rules.steps().iter().any(|s| s.is_sudoku())
                    || *questions < rules.questions
                    || *difficulty < rules.difficulty
            }
            _ => false,
        };
        let weakens = changes_lock
            || matches!(
                action,
                Action::FinishEarly
                    | Action::EndFocus
                    | Action::Schedule { .. }
                    | Action::PlannedWindows { .. }
                    | Action::Group {
                        change: GroupEdit::Delete { .. }
                            | GroupEdit::Toggle { enabled: false, .. }
                            | GroupEdit::SetDefault { enabled: false, .. }
                            | GroupEdit::RemoveSite { .. }
                            | GroupEdit::RemoveApp { .. }
                    }
                    | Action::Remove { .. }
            )
            || matches!(action, Action::Focus { minutes } if now + i64::from(minutes) * 60 < rules.manual_end(now))
            || matches!(action, Action::Pomodoro { focus_minutes, break_minutes, sessions, block_during_rest } if {
                let next = crate::Pomodoro { started_at: now, focus_minutes, break_minutes, sessions, block_during_rest };
                rules.focusing(at) && (next.end() < rules.manual_end(now) || (sessions > 1 && !block_during_rest))
            });
        if rules.strict_until(at).is_some()
            && (weakens || matches!(action, Action::Strict { enabled: false }))
        {
            return Err("This change is locked until the strict session ends.".into());
        }
        if weakens && rules.focusing(at) {
            let when = match &self.change {
                Some((old, deadline)) if *old == req && now < deadline + 600 => *deadline,
                _ => now + 1800,
            };
            if now < when {
                self.change = Some((req, when));
                return Err(format!(
                    "Protected session. Repeat this change in {} min, within a 10-minute window. A different protected request resets the wait.",
                    (when - now + 59) / 60
                ));
            }
        }
        self.change = None;
        self.invalidate_pending(now);
        Ok(Decision::Apply(action))
    }

    fn handle_pilot_answer(
        &mut self,
        req: Value,
        rules: &Rules,
        now: i64,
        mono_ms: u64,
    ) -> Result<Decision, String> {
        if self.pending.is_none() {
            return Err("Request access again.".into());
        }
        if let Some(rid) = req["requestId"].as_str() {
            if self.pending.as_ref().is_some_and(|q| q.request_id != rid) {
                return Err("Challenge expired. Request access again.".into());
            }
        }
        if let Some(term) = self.reconcile_pilot(rules, now, mono_ms)? {
            return Ok(Decision::Prompt(json!({"challenge": term})));
        }

        let phase = self.pending.as_ref().unwrap().phase;
        if phase != ChallengePhase::Puzzle {
            return Ok(Decision::Prompt(json!({
                "challenge": self.build_pilot_prompt(now, mono_ms)
            })));
        }

        let q = self.pending.as_mut().unwrap();
        if !q.step_rolled || req["id"].as_str() != Some(q.id.as_str()) {
            return Err("Question expired. Request access again.".into());
        }
        if q.step_started_mono_ms.is_none() {
            q.step_started_mono_ms = Some(mono_ms);
        }
        if let Some(deadline) = q.current_step_deadline_mono_ms() {
            if mono_ms >= deadline {
                if let Some(term) = self.fail_current_step(now, mono_ms, true) {
                    return Ok(Decision::Prompt(json!({"challenge": term})));
                }
                return Ok(Decision::Prompt(json!({
                    "challenge": self.build_pilot_prompt(now, mono_ms)
                })));
            }
        }

        let correct = match &q.puzzle {
            Some(p) => req["answer"] == json!(p.solution),
            None => req["answer"].as_i64().ok_or("Enter a whole number.")? == q.answer,
        };

        if !correct {
            if let Some(term) = self.fail_current_step(now, mono_ms, false) {
                return Ok(Decision::Prompt(json!({"challenge": term})));
            }
            return Ok(Decision::Prompt(json!({
                "challenge": self.build_pilot_prompt(now, mono_ms)
            })));
        }

        let solve_secs = q
            .step_started_mono_ms
            .map_or(0, |s| mono_ms.saturating_sub(s) / 1000);
        let min_ms = q.step_timing.minimum_secs.saturating_mul(1000);
        if q.step_credited_ms < min_ms {
            q.phase = ChallengePhase::EarlyCorrect;
            q.early_solve_secs = solve_secs;
            q.status_note = Some("Correct. Hold steady until the step minimum completes.".into());
            return Ok(Decision::Prompt(json!({
                "challenge": self.build_pilot_prompt(now, mono_ms)
            })));
        }

        self.complete_current_step(rules, now, mono_ms, solve_secs)?;
        Ok(Decision::Prompt(json!({
            "challenge": self.build_pilot_prompt(now, mono_ms)
        })))
    }

    fn handle_confirm(
        &mut self,
        req: Value,
        rules: &Rules,
        now: i64,
        mono_ms: u64,
    ) -> Result<Decision, String> {
        let Some(rid) = req["requestId"].as_str() else {
            return Err("Missing request ID.".into());
        };
        if self
            .pending
            .as_ref()
            .is_none_or(|q| q.request_id != rid)
        {
            return Err("This access request is no longer active. Request access again.".into());
        }
        if let Some(term) = self.reconcile_pilot(rules, now, mono_ms)? {
            return Ok(Decision::Prompt(json!({"challenge": term})));
        }

        let q = self.pending.as_mut().unwrap();
        if q.phase != ChallengePhase::Confirm {
            return Err("Finish the mandatory wait before starting your break.".into());
        }
        if !q.liveness.is_eligible(mono_ms) {
            q.phase = ChallengePhase::Wait;
            q.liveness.reset_continuous();
            q.status_note = Some(
                q.liveness
                    .snapshot(mono_ms)
                    .explanation
                    .unwrap_or_else(|| {
                        "Focus was lost before confirmation. Restarting the mandatory wait.".into()
                    }),
            );
            return Ok(Decision::Prompt(json!({
                "challenge": self.build_pilot_prompt(now, mono_ms)
            })));
        }
        if q.confirm_deadline_mono_ms.is_some_and(|d| mono_ms >= d) {
            let term = self.terminate_pending(
                TerminalOutcome::Expired,
                "Confirmation window expired. Request access again.",
                now,
            );
            return Ok(Decision::Prompt(json!({"challenge": term})));
        }

        // Revalidate session, block status, winning profile, target, and expiry right before applying access.
        let at = Local.timestamp_opt(now, 0).single().ok_or("Invalid time")?;
        let current_session_id = rules.active_session_id(at);
        let current_session_end = rules.session_end(at);
        let is_v2 = rules.schema_version >= crate::SCHEMA_VERSION || !rules.focus_times.is_empty();
        let session_expired = if let Some(orig_end) = q.session_end {
            current_session_id.as_deref() != Some(q.session_id.as_str())
                || current_session_end.is_some_and(|end| now >= end)
                || now >= orig_end
        } else {
            // Continuous protection: only invalidate if no longer focusing at all.
            !rules.focusing(at)
        };
        if session_expired {
            let term = self.terminate_pending(
                TerminalOutcome::Expired,
                "The focus session ended before access was granted.",
                now,
            );
            return Ok(Decision::Prompt(json!({"challenge": term})));
        }

        if is_v2 {
            let res = timeline::resolve(rules, at, &BTreeSet::new(), &BTreeMap::new());
            if let Some(target) = &q.target {
                let unchanged = res.targets.iter().find(|t| &t.target == target).is_some_and(|t| {
                    t.winning_mode == Some(policy::BlockerMode::Reducer)
                        && t.winning_profile_id.as_ref() == Some(&q.profile_id)
                        && t.winning_profile_revision == Some(q.profile_revision)
                });
                if !unchanged {
                    let term = self.terminate_pending(
                        TerminalOutcome::Invalidated,
                        "The active blocker changed before access was granted. Request access again.",
                        now,
                    );
                    return Ok(Decision::Prompt(json!({"challenge": term})));
                }
            } else if !res.complete_ban_targets.is_empty() || !res.exhausted_targets.is_empty()
                || res.targets.iter().any(|t| t.blocked && (
                    t.winning_minimum_secs.unwrap_or(0), t.winning_final_wait_secs.unwrap_or(0)
                ) > (q.profile_min_secs, q.final_wait_secs))
            {
                let term = self.terminate_pending(
                    TerminalOutcome::Invalidated,
                    "A stronger blocker took effect before access was granted.",
                    now,
                );
                return Ok(Decision::Prompt(json!({"challenge": term})));
            }
        }

        let action: Action = serde_json::from_value(q.action.clone()).map_err(|e| e.to_string())?;
        let mut preview = rules.clone();
        if preview
            .apply(
                Action::Break {
                    minutes: q.requested_minutes,
                    site: q.target.clone(),
                },
                now,
            )
            .is_err()
        {
            let term = self.terminate_pending(
                TerminalOutcome::Invalidated,
                "The target is no longer blocked in this session.",
                now,
            );
            return Ok(Decision::Prompt(json!({"challenge": term})));
        }

        let raw_end = now + i64::from(q.requested_minutes) * 60;
        let effective_end = match current_session_end {
            Some(end) => raw_end.min(end),
            None => raw_end,
        };
        let granted_secs = (effective_end - now).max(0) as u64;
        self.emit_terminal(TerminalOutcome::Granted, granted_secs, now);
        self.pending = None;
        Ok(Decision::Apply(action))
    }

    fn complete_current_step(
        &mut self,
        rules: &Rules,
        now: i64,
        mono_ms: u64,
        solve_secs: u64,
    ) -> Result<(), String> {
        let q = self.pending.as_mut().unwrap();
        let current_ps = q.profile_steps.get(q.solved).cloned();
        let step_enum = match current_ps.as_ref().map(|ps| ps.step_type.as_str()) {
            Some("sudoku") => current_ps
                .as_ref()
                .and_then(|ps| ps.size)
                .map(|sz| sz.to_step())
                .unwrap_or(Step::Sudoku),
            _ => Step::Math,
        };
        let is_puzzle = current_ps
            .as_ref()
            .is_some_and(|ps| ps.step_type == "math" || ps.step_type == "sudoku");
        if is_puzzle {
            let math_level = if step_enum.is_sudoku() {
                None
            } else {
                Some(
                    current_ps
                        .as_ref()
                        .and_then(|ps| ps.level)
                        .unwrap_or_else(|| u8::try_from(q.level.clamp(1, 10)).unwrap_or(1)),
                )
            };
            let sudoku_blanks = if step_enum.is_sudoku() {
                Some(
                    current_ps
                        .as_ref()
                        .and_then(|ps| ps.tier)
                        .unwrap_or(q.blanks_tier),
                )
            } else {
                None
            };
            self.events.push(GateEvent::StepResult {
                request_id: q.request_id.clone(),
                session_id: q.session_id.clone(),
                step: step_enum,
                math_level,
                sudoku_blanks,
                solve_secs,
                timed_out: false,
                wrong_answer: false,
                succeeded: true,
                timestamp: now,
            });
            q.completed_minimum_secs = q
                .completed_minimum_secs
                .saturating_add(q.step_timing.minimum_secs);
        }

        q.solved += 1;
        q.step_failures = 0;
        q.status_note = None;

        if q.solved >= q.profile_steps.len() {
            q.final_wait_secs = q
                .final_wait_secs
                .max(policy::final_wait_secs(q.completed_minimum_secs));
            q.current_wait_secs = q.final_wait_secs;
            q.current_wait_is_final = true;
            q.confirm_deadline_mono_ms = Some(
                mono_ms.saturating_add(policy::CONFIRMATION_WINDOW_SECS.saturating_mul(1000)),
            );
            q.phase = ChallengePhase::Confirm;
            q.puzzle = None;
            q.question.clear();
            q.step_rolled = false;
            return Ok(());
        }

        q.phase = ChallengePhase::Puzzle;
        q.roll(rules.blanks)?;
        if q.phase == ChallengePhase::Puzzle && q.liveness.is_eligible(mono_ms) {
            q.step_started_mono_ms = Some(mono_ms);
        }
        Ok(())
    }

    fn fail_current_step(&mut self, now: i64, mono_ms: u64, timed_out: bool) -> Option<Value> {
        let q = self.pending.as_mut()?;
        let current_ps = q.profile_steps.get(q.solved).cloned();
        let step = match current_ps.as_ref().map(|ps| ps.step_type.as_str()) {
            Some("sudoku") => current_ps
                .as_ref()
                .and_then(|ps| ps.size)
                .map(|sz| sz.to_step())
                .unwrap_or(Step::Sudoku),
            _ => Step::Math,
        };
        let math_level = if step.is_sudoku() {
            None
        } else {
            Some(
                current_ps
                    .as_ref()
                    .and_then(|ps| ps.level)
                    .unwrap_or_else(|| u8::try_from(q.level.clamp(1, 10)).unwrap_or(1)),
            )
        };
        let sudoku_blanks = if step.is_sudoku() {
            Some(
                current_ps
                    .as_ref()
                    .and_then(|ps| ps.tier)
                    .unwrap_or(q.blanks_tier),
            )
        } else {
            None
        };
        let solve_secs = q
            .step_started_mono_ms
            .map_or(0, |s| mono_ms.saturating_sub(s) / 1000);
        self.events.push(GateEvent::StepResult {
            request_id: q.request_id.clone(),
            session_id: q.session_id.clone(),
            step,
            math_level,
            sudoku_blanks,
            solve_secs,
            timed_out,
            wrong_answer: !timed_out,
            succeeded: false,
            timestamp: now,
        });

        q.step_failures = q.step_failures.saturating_add(1);
        self.penalty_until_mono_ms =
            mono_ms.saturating_add(policy::RETRY_PENALTY_SECS.saturating_mul(1000));

        if q.step_failures >= policy::MAX_STEP_FAILURES {
            let outcome = if timed_out {
                TerminalOutcome::Expired
            } else {
                TerminalOutcome::Failed
            };
            let msg = if timed_out {
                "Step timed out twice. Request ended — return to work or start a new request."
            } else {
                "Two failed attempts on this step. Request ended — return to work or start a new request."
            };
            return Some(self.terminate_pending(outcome, msg, now));
        }

        // First failure: replace only this step, keep completed steps and math level unchanged,
        // wait out the 15-second penalty before serving the replacement puzzle.
        q.phase = ChallengePhase::Penalty;
        q.step_rolled = false;
        q.puzzle = None;
        q.question.clear();
        q.step_started_mono_ms = None;
        q.step_credited_ms = 0;
        q.status_note = Some(if timed_out {
            "Time expired. Wait 15 seconds for one final try on this step.".into()
        } else {
            "Incorrect answer. Wait 15 seconds for one final try on this step.".into()
        });
        None
    }

    fn terminate_pending(&mut self, outcome: TerminalOutcome, message: &str, now: i64) -> Value {
        let (request_id, solved, count, target, minutes) = self
            .pending
            .as_ref()
            .map(|q| {
                (
                    q.request_id.clone(),
                    q.solved,
                    q.steps.len(),
                    q.target.clone(),
                    q.requested_minutes,
                )
            })
            .unwrap_or_default();
        self.emit_terminal(outcome, 0, now);
        self.pending = None;
        json!({
            "requestId": request_id,
            "phase": ChallengePhase::Terminal,
            "outcome": outcome,
            "message": message,
            "solved": solved,
            "count": count,
            "target": target,
            "minutes": minutes,
        })
    }

    /// Reconciles monotonic timers, liveness, step deadlines, mandatory wait,
    /// confirmation expiry, and session boundaries.
    fn reconcile_pilot(
        &mut self,
        rules: &Rules,
        now: i64,
        mono_ms: u64,
    ) -> Result<Option<Value>, String> {
        let Some(q) = self.pending.as_mut() else {
            return Ok(None);
        };

        // 1. Evaluate liveness expiration first.
        let liveness_expired = q.liveness.evaluate(mono_ms);
        let eligible = q.liveness.is_eligible(mono_ms);

        // 2. Session boundary & scope checks.
        let at = Local.timestamp_opt(now, 0).single().ok_or("Invalid time")?;
        let expired_by_session = if let Some(end) = q.session_end {
            now >= end
                || rules.active_session_id(at).as_deref() != Some(q.session_id.as_str())
                || !rules.focusing(at)
        } else {
            !rules.focusing(at)
        };
        if expired_by_session {
            return Ok(Some(self.terminate_pending(
                TerminalOutcome::Expired,
                "The focus session ended.",
                now,
            )));
        }
        if let Some(target) = q.target.as_ref() {
            let is_v2 = rules.schema_version >= crate::SCHEMA_VERSION || !rules.focus_times.is_empty();
            let still_valid = if is_v2 {
                let res = timeline::resolve(rules, at, &BTreeSet::new(), &BTreeMap::new());
                res.targets.iter().find(|t| &t.target == target).is_some_and(|t| {
                    !t.unrestricted
                        && !t.daily_limit_exhausted
                        && t.winning_mode != Some(policy::BlockerMode::CompleteBan)
                })
            } else {
                rules
                    .enabled_items(now, target.starts_with("app:"))
                    .contains(target)
            };
            if !still_valid {
                return Ok(Some(self.terminate_pending(
                    TerminalOutcome::Invalidated,
                    "This target is no longer eligible for timed unlock.",
                    now,
                )));
            }
        }
        if mono_ms >= q.expires_mono_ms {
            return Ok(Some(self.terminate_pending(
                TerminalOutcome::Expired,
                "This access request expired. Request access again.",
                now,
            )));
        }

        // 3. State-specific transitions.
        let phase = q.phase;
        match phase {
            ChallengePhase::Penalty => {
                if mono_ms >= self.penalty_until_mono_ms && eligible {
                    let blanks = rules.blanks;
                    q.roll(blanks)?;
                    q.phase = ChallengePhase::Puzzle;
                    q.step_started_mono_ms = Some(mono_ms);
                    q.status_note = None;
                }
            }
            ChallengePhase::Puzzle => {
                if q.step_started_mono_ms.is_none() && eligible && q.step_rolled {
                    q.step_started_mono_ms = Some(mono_ms);
                }
                if let Some(deadline) = q.current_step_deadline_mono_ms() {
                    if mono_ms >= deadline {
                        if let Some(term) = self.fail_current_step(now, mono_ms, true) {
                            return Ok(Some(term));
                        }
                    }
                }
            }
            ChallengePhase::EarlyCorrect => {
                let min_ms = q.step_timing.minimum_secs.saturating_mul(1000);
                if q.step_credited_ms >= min_ms {
                    let solve_secs = q.early_solve_secs;
                    self.complete_current_step(rules, now, mono_ms, solve_secs)?;
                }
            }
            ChallengePhase::Wait => {
                if let Some(deadline) = q.confirm_deadline_mono_ms {
                    if mono_ms >= deadline {
                        return Ok(Some(self.terminate_pending(
                            TerminalOutcome::Expired,
                            "Confirmation window expired before the wait finished.",
                            now,
                        )));
                    }
                }
                let needed_ms = q.current_wait_secs.saturating_mul(1000);
                if eligible && q.liveness.continuous_ms(mono_ms) >= needed_ms {
                    if q.current_wait_is_final {
                        if q.confirm_deadline_mono_ms.is_none() {
                            q.confirm_deadline_mono_ms = Some(
                                mono_ms.saturating_add(
                                    policy::CONFIRMATION_WINDOW_SECS.saturating_mul(1000),
                                ),
                            );
                        }
                        q.phase = ChallengePhase::Confirm;
                        q.status_note = None;
                    } else {
                        // Middle custom wait completed -> advance to next step without losing progress!
                        let wait_secs = q.current_wait_secs;
                        self.complete_current_step(rules, now, mono_ms, wait_secs)?;
                    }
                } else if liveness_expired {
                    q.status_note = q.liveness.snapshot(mono_ms).explanation;
                }
            }
            ChallengePhase::Confirm => {
                if q.confirm_deadline_mono_ms.is_some_and(|d| mono_ms >= d) {
                    return Ok(Some(self.terminate_pending(
                        TerminalOutcome::Expired,
                        "Confirmation window expired. Request access again.",
                        now,
                    )));
                }
                if !eligible {
                    // Losing focus during confirmation invalidates readiness and restarts
                    // the FULL wait while keeping the ORIGINAL confirmation expiry.
                    q.phase = ChallengePhase::Wait;
                    q.liveness.reset_continuous();
                    q.status_note = q.liveness.snapshot(mono_ms).explanation.or_else(|| {
                        Some("Focus was lost during confirmation. Restarting the full wait.".into())
                    });
                }
            }
            ChallengePhase::Terminal => {}
        }

        Ok(None)
    }

    fn build_pilot_prompt(&mut self, _now: i64, mono_ms: u64) -> Value {
        let q = self.pending.as_mut().unwrap();
        let fg = q.liveness.snapshot(mono_ms);
        let penalty_remaining_secs = self
            .penalty_until_mono_ms
            .saturating_sub(mono_ms)
            .div_ceil(1000);
        let min_ms = q.step_timing.minimum_secs.saturating_mul(1000);
        let min_remaining_secs = min_ms.saturating_sub(q.step_credited_ms).div_ceil(1000);
        let deadline_remaining_secs = q
            .current_step_deadline_mono_ms()
            .map(|d| d.saturating_sub(mono_ms).div_ceil(1000))
            .unwrap_or(q.step_timing.deadline_secs);
        let wait_total_ms = q.current_wait_secs.saturating_mul(1000);
        let wait_remaining_secs = if q.phase == ChallengePhase::Wait {
            if fg.eligible {
                wait_total_ms.saturating_sub(fg.continuous_ms).div_ceil(1000)
            } else {
                q.current_wait_secs
            }
        } else {
            0
        };
        let confirm_remaining_secs = q
            .confirm_deadline_mono_ms
            .map(|d| d.saturating_sub(mono_ms).div_ceil(1000))
            .unwrap_or(0);

        let current_ps = q.profile_steps.get(q.solved);
        let current_kind = current_ps.and_then(|ps| match ps.step_type.as_str() {
            "math" => Some(Step::Math),
            "sudoku" => ps.size.map(|sz| sz.to_step()),
            _ => None,
        });
        let puzzle_solved = q.profile_steps[..q.solved.min(q.profile_steps.len())]
            .iter()
            .filter(|ps| ps.step_type != "wait")
            .count();
        let mut prompt = json!({
            "requestId": q.request_id,
            "sessionId": q.session_id,
            "sessionEnd": q.session_end,
            "continuous": q.session_end.is_none(),
            "profileId": q.profile_id,
            "profileName": q.profile_name,
            "profileRevision": q.profile_revision,
            "target": q.target,
            "minutes": q.requested_minutes,
            "phase": q.phase,
            "id": q.id,
            "solved": puzzle_solved,
            "count": q.steps.len(),
            "stepIndex": q.solved,
            "totalProfileSteps": q.profile_steps.len(),
            "waitOnly": q.wait_only,
            "isFinalWait": q.current_wait_is_final,
            "currentWaitSecs": q.current_wait_secs,
            "steps": q.steps,
            "kind": current_kind,
            "stepMinimumSecs": q.step_timing.minimum_secs,
            "stepDeadlineSecs": q.step_timing.deadline_secs,
            "stepMinRemainingSecs": min_remaining_secs,
            "stepDeadlineRemainingSecs": deadline_remaining_secs,
            "stepFailures": q.step_failures,
            "maxStepFailures": policy::MAX_STEP_FAILURES,
            "answerLocked": q.phase == ChallengePhase::EarlyCorrect,
            "wait": penalty_remaining_secs,
            "penaltyRemainingSecs": penalty_remaining_secs,
            "finalWaitSecs": q.final_wait_secs,
            "waitRemainingSecs": wait_remaining_secs,
            "confirmRemainingSecs": confirm_remaining_secs,
            "foreground": fg,
            "statusNote": q.status_note,
        });

        if q.step_rolled && matches!(q.phase, ChallengePhase::Puzzle | ChallengePhase::EarlyCorrect) {
            if let Some(p) = &q.puzzle {
                prompt["board"] = json!(p.clues);
                prompt["size"] = json!(p.size.side());
                prompt["boxRows"] = json!(p.size.box_rows());
                prompt["boxCols"] = json!(p.size.box_cols());
            } else {
                prompt["question"] = json!(q.question);
                prompt["level"] = json!(q.level);
            }
        }
        prompt
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::liveness::{ForegroundSignal, IneligibilityReason};

    fn session() -> Rules {
        let mut r = Rules::default();
        r.schedule.enabled = false;
        r.focus_started_at = 1;
        r.focus_until = 5000;
        r
    }
    fn begin() -> Value {
        json!({"type":"break","site":null,"minutes":5})
    }
    fn answer(g: &Gate) -> Value {
        let q = g.pending.as_ref().unwrap();
        match &q.puzzle {
            Some(p) => json!({"type":"answer","requestId":q.request_id,"id":q.id,"answer":p.solution}),
            None => json!({"type":"answer","requestId":q.request_id,"id":q.id,"answer":q.answer}),
        }
    }
    fn drive_foreground(
        g: &mut Gate,
        r: &Rules,
        seq: &mut u64,
        now: i64,
        start_ms: u64,
        duration_ms: u64,
        step_ms: u64,
    ) -> u64 {
        let rid = g.pending_request_id().unwrap().to_owned();
        let mut t = start_ms;
        let end = start_ms + duration_ms;
        while t <= end {
            *seq += 1;
            let sig = ForegroundSignal {
                challenge_id: rid.clone(),
                seq: *seq,
                eligible: true,
                reason: None,
            };
            g.record_foreground_with_rules(&sig, r, now, t).unwrap();
            if t == end {
                break;
            }
            t = (t + step_ms).min(end);
        }
        end
    }

    #[test]
    fn penalty_survives_reopen_and_answers_are_single_use() {
        let mut g = Gate::default();
        let r = session();
        let mut seq = 0;
        g.check_with_clock(begin(), &r, 100, 1_000).unwrap();
        let mut mono = drive_foreground(&mut g, &r, &mut seq, 101, 1_000, 1_000, 500);
        let mut wrong = answer(&g);
        wrong["answer"] = json!(999999);
        g.check_with_clock(wrong, &r, 102, mono).unwrap();
        assert_eq!(g.pending.as_ref().unwrap().level, 7);
        assert_eq!(g.pending.as_ref().unwrap().phase, ChallengePhase::Penalty);

        // Reopen preserves the 15s penalty.
        g.check_with_clock(begin(), &r, 103, mono + 1_000).unwrap();
        assert_eq!(g.pending.as_ref().unwrap().phase, ChallengePhase::Penalty);
        seq = 0;
        mono = drive_foreground(&mut g, &r, &mut seq, 120, mono + 15_000, 1_000, 500);
        assert_eq!(g.pending.as_ref().unwrap().phase, ChallengePhase::Puzzle);

        // Step 1 (level 7, min 9s): answer is single-use.
        mono = drive_foreground(&mut g, &r, &mut seq, 130, mono + 500, 9_000, 500);
        let first = answer(&g);
        g.check_with_clock(first.clone(), &r, 131, mono).unwrap();
        assert_eq!(g.pending.as_ref().unwrap().solved, 1);
        assert!(g.check_with_clock(first, &r, 132, mono + 100).is_err());

        // Step 2 (level 8, min 10s) and Step 3 (level 9, min 11s).
        mono = drive_foreground(&mut g, &r, &mut seq, 145, mono + 500, 10_000, 500);
        let second = answer(&g);
        g.check_with_clock(second, &r, 146, mono).unwrap();
        mono = drive_foreground(&mut g, &r, &mut seq, 160, mono + 500, 11_000, 500);
        let last = answer(&g);
        g.check_with_clock(last.clone(), &r, 161, mono).unwrap();
        assert_eq!(g.pending.as_ref().unwrap().phase, ChallengePhase::Wait);
        assert_eq!(g.pending.as_ref().unwrap().final_wait_secs, 12);

        // Complete 12s mandatory foreground wait and confirm.
        mono = drive_foreground(&mut g, &r, &mut seq, 175, mono + 500, 12_000, 500);
        let rid = g.pending_request_id().unwrap().to_owned();
        assert!(matches!(
            g.check_with_clock(json!({"type":"confirmBreak","requestId":rid}), &r, 176, mono),
            Ok(Decision::Apply(Action::Break {
                minutes: 5,
                site: None
            }))
        ));
        assert!(g
            .check_with_clock(json!({"type":"confirmBreak","requestId":rid}), &r, 177, mono + 100)
            .is_err());
    }

    #[test]
    fn delayed_changes_and_expired_questions() {
        let r = session();
        let mut g = Gate::default();
        g.check_with_clock(begin(), &r, 2, 2_000).unwrap();
        let a = answer(&g);
        let Ok(Decision::Prompt(exp)) = g.check_with_clock(a, &r, 602, 2_000_000) else {
            panic!();
        };
        assert_eq!(exp["challenge"]["phase"], "terminal");
        assert_eq!(exp["challenge"]["outcome"], "expired");

        let stop = json!({"type":"endFocus"});
        assert!(g.check(stop.clone(), &r, 100).is_err());
        assert!(g.check(stop.clone(), &r, 1899).is_err());
        assert!(matches!(
            g.check(stop, &r, 1900),
            Ok(Decision::Apply(Action::EndFocus))
        ));
    }

    #[test]
    fn strict_session_rejects_weakening_until_end_even_during_a_break() {
        let mut r = session();
        r.strict_mode = true;
        r.break_until = 3500;
        let mut g = Gate::default();
        for action in [
            json!({"type":"strict","enabled":false}),
            json!({"type":"endFocus"}),
            json!({"type":"group","change":{"op":"toggle","id":1,"enabled":false}}),
            json!({"type":"math","questions":1,"difficulty":1}),
        ] {
            for now in [100, 2000, 4999] {
                assert!(
                    matches!(g.check(action.clone(), &r, now), Err(error) if error.contains("strict session"))
                );
            }
        }
        let focus = json!({"type":"focus","minutes":1});
        assert!(
            matches!(g.check(focus.clone(), &r, 2000), Err(error) if error.contains("strict session"))
        );
        assert!(matches!(
            g.check(focus, &r, 4999),
            Ok(Decision::Apply(Action::Focus { minutes: 1 }))
        ));
        assert!(matches!(
            g.check(begin(), &r, 2000),
            Ok(Decision::Prompt(_))
        ));
        assert!(matches!(
            g.check(json!({"type":"strict","enabled":false}), &r, 5000),
            Ok(Decision::Apply(Action::Strict { enabled: false }))
        ));
        let pomo = json!({"type":"pomodoro","focusMinutes":25,"breakMinutes":5,"sessions":4});
        assert!(
            matches!(g.check(pomo.clone(), &r, 2000), Err(error) if error.contains("strict session"))
        );
        assert!(matches!(
            g.check(pomo, &r, 5000),
            Ok(Decision::Apply(Action::Pomodoro {
                focus_minutes: 25,
                break_minutes: 5,
                sessions: 4,
                block_during_rest: false,
            }))
        ));
    }

    #[test]
    fn configured_count_and_level() {
        let mut r = session();
        assert!(r
            .apply(
                Action::Math {
                    questions: 0,
                    difficulty: 8
                },
                1
            )
            .is_err());
        r.apply(
            Action::Math {
                questions: 1,
                difficulty: 10,
            },
            1,
        )
        .unwrap();
        let mut g = Gate::default();
        let mut seq = 0;
        g.check_with_clock(begin(), &r, 10, 1_000).unwrap();
        assert_eq!(g.pending.as_ref().unwrap().level, 10);
        let mono = drive_foreground(&mut g, &r, &mut seq, 25, 1_000, 12_000, 500);
        let a = answer(&g);
        g.check_with_clock(a, &r, 26, mono).unwrap();
        assert_eq!(g.pending.as_ref().unwrap().phase, ChallengePhase::Wait);
        let mono = drive_foreground(&mut g, &r, &mut seq, 45, mono + 500, 15_000, 500);
        let rid = g.pending_request_id().unwrap().to_owned();
        assert!(matches!(
            g.check_with_clock(json!({"type":"confirmBreak","requestId":rid}), &r, 46, mono),
            Ok(Decision::Apply(_))
        ));
    }

    #[test]
    fn mixed_lock_is_atomic_and_wrong_grid_retains_progress() {
        let mut r = session();
        let mut g = Gate::default();
        for sequence in [vec![], vec![Step::Sudoku; 11]] {
            assert!(r
                .apply(
                    Action::Lock {
                        sequence,
                        difficulty: 7,
                        blanks: 8
                    },
                    1
                )
                .is_err());
        }
        r.apply(
            Action::Lock {
                sequence: vec![Step::Math, Step::Sudoku, Step::Sudoku],
                difficulty: 7,
                blanks: 10,
            },
            1,
        )
        .unwrap();
        assert!(g
            .check(json!({"type":"math","questions":3,"difficulty":7}), &r, 1)
            .is_err());
        assert!(g
            .check(
                json!({"type":"lock","sequence":["sudoku"],"difficulty":7,"blanks":6}),
                &r,
                1
            )
            .is_err());
        let mut seq = 0;
        g.check_with_clock(begin(), &r, 10, 1_000).unwrap();
        let mut mono = drive_foreground(&mut g, &r, &mut seq, 20, 1_000, 9_000, 500);
        let first = answer(&g);
        let Ok(Decision::Prompt(v)) = g.check_with_clock(first, &r, 21, mono) else {
            panic!()
        };
        let q = &v["challenge"];
        assert_eq!(q["kind"], "sudoku");
        assert!(q.get("solution").is_none() && q.get("answer").is_none());

        let bad = json!({"type":"answer","requestId":q["requestId"],"id":q["id"],"answer":[1,2]});
        let Ok(Decision::Prompt(v)) = g.check_with_clock(bad, &r, 22, mono + 500) else {
            panic!()
        };
        assert_eq!(v["challenge"]["phase"], "penalty");
        assert_eq!(v["challenge"]["penaltyRemainingSecs"], 15);
        assert_eq!(v["challenge"]["solved"], 1);

        mono = drive_foreground(&mut g, &r, &mut seq, 40, mono + 15_500, 1_000, 500);
        assert_eq!(g.pending.as_ref().unwrap().phase, ChallengePhase::Puzzle);
        mono = drive_foreground(&mut g, &r, &mut seq, 60, mono + 500, 16_000, 500);
        let second = answer(&g);
        g.check_with_clock(second.clone(), &r, 61, mono).unwrap();
        assert!(g.check_with_clock(second, &r, 62, mono + 100).is_err());
        mono = drive_foreground(&mut g, &r, &mut seq, 80, mono + 500, 16_000, 500);
        let last = answer(&g);
        g.check_with_clock(last, &r, 81, mono).unwrap();
        assert_eq!(g.pending.as_ref().unwrap().phase, ChallengePhase::Wait);
        assert_eq!(g.pending.as_ref().unwrap().final_wait_secs, 12);
        mono = drive_foreground(&mut g, &r, &mut seq, 95, mono + 500, 12_000, 500);
        let rid = g.pending_request_id().unwrap().to_owned();
        assert!(matches!(
            g.check_with_clock(json!({"type":"confirmBreak","requestId":rid}), &r, 96, mono),
            Ok(Decision::Apply(Action::Break {
                minutes: 5,
                site: None
            }))
        ));
    }

    #[test]
    fn bigger_sudoku_steps_return_sized_boards_and_enforce_weakening_protection() {
        let mut r = session();
        let mut g = Gate::default();
        r.apply(
            Action::Lock {
                sequence: vec![Step::Sudoku6, Step::Sudoku9],
                difficulty: 7,
                blanks: 10,
            },
            1,
        )
        .unwrap();
        assert!(g
            .check(json!({"type":"math","questions":2,"difficulty":7}), &r, 1)
            .is_err());
        assert!(g
            .check(
                json!({"type":"lock","sequence":["sudoku","sudoku6"],"difficulty":7,"blanks":10}),
                &r,
                1
            )
            .is_err());

        let mut seq = 0;
        let Ok(Decision::Prompt(v)) = g.check_with_clock(begin(), &r, 10, 1_000) else {
            panic!()
        };
        let q = &v["challenge"];
        assert_eq!(q["kind"], "sudoku6");
        assert_eq!(q["size"], 6);
        assert_eq!(q["boxRows"], 2);
        assert_eq!(q["boxCols"], 3);
        assert_eq!(q["board"].as_array().unwrap().len(), 36);

        let mut mono = drive_foreground(&mut g, &r, &mut seq, 60, 1_000, 45_000, 1_000);
        let first = answer(&g);
        let Ok(Decision::Prompt(v)) = g.check_with_clock(first, &r, 61, mono) else {
            panic!()
        };
        let q = &v["challenge"];
        assert_eq!(q["kind"], "sudoku9");
        assert_eq!(q["size"], 9);
        assert_eq!(q["boxRows"], 3);
        assert_eq!(q["boxCols"], 3);
        assert_eq!(q["board"].as_array().unwrap().len(), 81);

        mono = drive_foreground(&mut g, &r, &mut seq, 190, mono + 500, 120_000, 1_000);
        let second = answer(&g);
        g.check_with_clock(second, &r, 191, mono).unwrap();
        assert_eq!(g.pending.as_ref().unwrap().phase, ChallengePhase::Wait);
        assert_eq!(g.pending.as_ref().unwrap().final_wait_secs, 10);
        mono = drive_foreground(&mut g, &r, &mut seq, 205, mono + 500, 10_000, 500);
        let rid = g.pending_request_id().unwrap().to_owned();
        assert!(matches!(
            g.check_with_clock(json!({"type":"confirmBreak","requestId":rid}), &r, 206, mono),
            Ok(Decision::Apply(Action::Break {
                minutes: 5,
                site: None
            }))
        ));
    }

    // --- Task 03 deterministic clock tests for the pilot timed-unlock gate ---

    #[test]
    fn pilot_early_answer_locks_input_and_advances_only_after_foreground_minimum_and_wait() {
        let mut r = session();
        r.apply(
            Action::Lock {
                sequence: vec![Step::Sudoku],
                difficulty: 5,
                blanks: 8, // 4x4 medium: 12s min, 45s deadline, 15s mandatory final wait
            },
            1,
        )
        .unwrap();
        let mut g = Gate::default();
        let mut seq = 0;

        // Idempotent break request emits RequestAccepted once.
        let req = json!({"type":"break","site":"x.com","minutes":5,"idempotencyKey":"k1"});
        let Ok(Decision::Prompt(p1)) = g.check_with_clock(req.clone(), &r, 100, 1_000) else {
            panic!();
        };
        let rid = p1["challenge"]["requestId"].as_str().unwrap().to_owned();
        let Ok(Decision::Prompt(p1_dup)) = g.check_with_clock(req, &r, 101, 1_200) else {
            panic!();
        };
        assert_eq!(p1_dup["challenge"]["requestId"], rid);
        let evs = g.drain_events();
        assert_eq!(evs.len(), 1);
        assert!(matches!(&evs[0], GateEvent::RequestAccepted { request_id, .. } if request_id == &rid));

        // 4 seconds of eligible foreground time, then submit correct answer early (< 12s min).
        let mut mono = drive_foreground(&mut g, &r, &mut seq, 105, 1_000, 4_000, 500);
        let ans = answer(&g);
        let Ok(Decision::Prompt(early)) = g.check_with_clock(ans, &r, 105, mono) else {
            panic!();
        };
        assert_eq!(early["challenge"]["phase"], "earlyCorrect");
        assert_eq!(early["challenge"]["answerLocked"], true);
        assert_eq!(early["challenge"]["stepMinRemainingSecs"], 8);
        assert!(early["challenge"].get("solution").is_none());

        // Switching away during EarlyCorrect does NOT advance the minimum.
        seq += 1;
        g.record_foreground_with_rules(
            &ForegroundSignal {
                challenge_id: rid.clone(),
                seq,
                eligible: false,
                reason: Some(IneligibilityReason::AppSwitched),
            },
            &r,
            120,
            mono + 15_000,
        )
        .unwrap();
        assert_eq!(g.pending.as_ref().unwrap().phase, ChallengePhase::EarlyCorrect);

        // Return and accumulate the remaining 8s of foreground time -> transitions to Wait (15s).
        mono = drive_foreground(&mut g, &r, &mut seq, 125, mono + 15_500, 8_000, 500);
        assert_eq!(g.pending.as_ref().unwrap().phase, ChallengePhase::Wait);
        assert_eq!(g.pending.as_ref().unwrap().final_wait_secs, 15);

        // Trying to confirm before the 15s wait finishes is rejected.
        assert!(g
            .check_with_clock(
                json!({"type":"confirmBreak","requestId":rid}),
                &r,
                130,
                mono
            )
            .is_err());

        // Accumulate 10s of wait, then lose focus -> resets wait to full 15s.
        mono = drive_foreground(&mut g, &r, &mut seq, 135, mono + 500, 10_000, 500);
        assert_eq!(g.pending.as_ref().unwrap().phase, ChallengePhase::Wait);
        seq += 1;
        mono += 400;
        let reset = g
            .record_foreground_with_rules(
                &ForegroundSignal {
                    challenge_id: rid.clone(),
                    seq,
                    eligible: false,
                    reason: Some(IneligibilityReason::Obscured),
                },
                &r,
                140,
                mono,
            )
            .unwrap();
        assert_eq!(reset["challenge"]["waitRemainingSecs"], 15);

        // Complete full 15s uninterrupted wait -> enters Confirm (60s window).
        mono = drive_foreground(&mut g, &r, &mut seq, 160, mono + 500, 15_000, 500);
        assert_eq!(g.pending.as_ref().unwrap().phase, ChallengePhase::Confirm);
        let original_confirm_deadline = g.pending.as_ref().unwrap().confirm_deadline_mono_ms.unwrap();

        // Focus loss during Confirm invalidates readiness and restarts FULL 15s wait,
        // keeping the ORIGINAL confirmation deadline.
        seq += 1;
        mono += 400;
        g.record_foreground_with_rules(
            &ForegroundSignal {
                challenge_id: rid.clone(),
                seq,
                eligible: false,
                reason: Some(IneligibilityReason::WindowNotKey),
            },
            &r,
            162,
            mono,
        )
        .unwrap();
        assert_eq!(g.pending.as_ref().unwrap().phase, ChallengePhase::Wait);
        assert_eq!(
            g.pending.as_ref().unwrap().confirm_deadline_mono_ms,
            Some(original_confirm_deadline)
        );
        // Confirming now is rejected because readiness was invalidated.
        assert!(g
            .check_with_clock(
                json!({"type":"confirmBreak","requestId":rid}),
                &r,
                163,
                mono
            )
            .is_err());

        // Complete the restarted 15s wait -> back in Confirm with the SAME original deadline.
        mono = drive_foreground(&mut g, &r, &mut seq, 180, mono + 500, 15_000, 500);
        assert_eq!(g.pending.as_ref().unwrap().phase, ChallengePhase::Confirm);
        assert_eq!(
            g.pending.as_ref().unwrap().confirm_deadline_mono_ms,
            Some(original_confirm_deadline)
        );

        // Fresh Start break confirms and applies the break.
        let decision = g
            .check_with_clock(
                json!({"type":"confirmBreak","requestId":rid}),
                &r,
                180,
                mono,
            )
            .unwrap();
        assert!(matches!(
            decision,
            Decision::Apply(Action::Break {
                minutes: 5,
                site: Some(ref s)
            }) if s == "x.com"
        ));

        // Duplicate confirmation is rejected!
        assert!(g
            .check_with_clock(
                json!({"type":"confirmBreak","requestId":rid}),
                &r,
                181,
                mono + 100
            )
            .is_err());

        // Exactly one terminal event emitted.
        let evs = g.drain_events();
        let terminals: Vec<_> = evs
            .iter()
            .filter(|e| matches!(e, GateEvent::RequestTerminal { .. }))
            .collect();
        assert_eq!(terminals.len(), 1);
        assert!(matches!(
            terminals[0],
            GateEvent::RequestTerminal {
                outcome: TerminalOutcome::Granted,
                granted_secs: 300,
                ..
            }
        ));
    }

    #[test]
    fn pilot_wrong_answers_keep_math_level_apply_penalty_once_and_end_on_second_failure() {
        let mut r = session();
        r.apply(
            Action::Lock {
                sequence: vec![Step::Math, Step::Math],
                difficulty: 5,
                blanks: 8,
            },
            1,
        )
        .unwrap();
        let mut g = Gate::default();
        let mut seq = 0;

        g.check_with_clock(begin(), &r, 100, 1_000).unwrap();
        let rid = g.pending_request_id().unwrap().to_owned();
        let mut mono = drive_foreground(&mut g, &r, &mut seq, 102, 1_000, 2_000, 500);
        assert_eq!(g.pending.as_ref().unwrap().level, 5);

        // 1st wrong answer -> Penalty phase (15s), level stays 5 (no easier puzzle!).
        let mut wrong = answer(&g);
        wrong["answer"] = json!(-999999);
        let Ok(Decision::Prompt(p)) = g.check_with_clock(wrong, &r, 103, mono) else {
            panic!();
        };
        assert_eq!(p["challenge"]["phase"], "penalty");
        assert_eq!(p["challenge"]["penaltyRemainingSecs"], 15);
        assert_eq!(g.pending.as_ref().unwrap().level, 5);

        // Reopening while penalty is active preserves the penalty.
        let Ok(Decision::Prompt(reopened)) = g.check_with_clock(begin(), &r, 105, mono + 5_000) else {
            panic!();
        };
        assert_eq!(reopened["challenge"]["phase"], "penalty");
        assert_eq!(reopened["challenge"]["penaltyRemainingSecs"], 10);

        // Wait out the remaining 10s penalty while foreground eligible -> serves step 0 at level 5.
        let rid2 = g.pending_request_id().unwrap().to_owned();
        assert_ne!(rid2, rid);
        seq = 0;
        mono = drive_foreground(&mut g, &r, &mut seq, 120, mono + 15_000, 1_000, 500);
        assert_eq!(g.pending.as_ref().unwrap().phase, ChallengePhase::Puzzle);
        assert_eq!(g.pending.as_ref().unwrap().level, 5);

        // Two wrong answers on the same step end the request.
        let mut w1 = answer(&g);
        w1["answer"] = json!(-1);
        g.check_with_clock(w1, &r, 121, mono).unwrap();
        assert_eq!(g.pending.as_ref().unwrap().phase, ChallengePhase::Penalty);

        // Stay in foreground past 15s penalty -> second attempt served.
        mono = drive_foreground(&mut g, &r, &mut seq, 140, mono + 15_000, 500, 500);
        assert_eq!(g.pending.as_ref().unwrap().phase, ChallengePhase::Puzzle);
        assert_eq!(g.pending.as_ref().unwrap().level, 5);

        let mut w2 = answer(&g);
        w2["answer"] = json!(-2);
        let Ok(Decision::Prompt(ended)) = g.check_with_clock(w2, &r, 141, mono) else {
            panic!();
        };
        assert_eq!(ended["challenge"]["phase"], "terminal");
        assert_eq!(ended["challenge"]["outcome"], "failed");
        assert!(g.pending.is_none());
    }

    #[test]
    fn pilot_deadline_runs_in_background_and_two_timeouts_end_request() {
        let mut r = session();
        r.apply(
            Action::Lock {
                sequence: vec![Step::Math],
                difficulty: 1, // 3s min, 12s deadline
                blanks: 8,
            },
            1,
        )
        .unwrap();
        let mut g = Gate::default();
        let mut seq = 0;

        g.check_with_clock(begin(), &r, 100, 1_000).unwrap();
        let rid = g.pending_request_id().unwrap().to_owned();
        // Become visible at mono=1_000 (deadline = 13_000).
        drive_foreground(&mut g, &r, &mut seq, 100, 1_000, 500, 500);
        // Switch away and stay away past 12s deadline!
        seq += 1;
        let res = g
            .record_foreground_with_rules(
                &ForegroundSignal {
                    challenge_id: rid.clone(),
                    seq,
                    eligible: false,
                    reason: Some(IneligibilityReason::AppSwitched),
                },
                &r,
                115,
                14_000,
            )
            .unwrap();
        assert_eq!(res["challenge"]["phase"], "penalty");

        // Stay away for 20s after penalty ends -> no unattended puzzle started!
        seq += 1;
        g.record_foreground_with_rules(
            &ForegroundSignal {
                challenge_id: rid.clone(),
                seq,
                eligible: false,
                reason: Some(IneligibilityReason::AppSwitched),
            },
            &r,
            145,
            40_000,
        )
        .unwrap();
        assert_eq!(g.pending.as_ref().unwrap().phase, ChallengePhase::Penalty);

        // Return to foreground -> replacement puzzle starts at 41_000 (deadline = 53_000).
        seq += 1;
        g.record_foreground_with_rules(
            &ForegroundSignal {
                challenge_id: rid.clone(),
                seq,
                eligible: true,
                reason: None,
            },
            &r,
            146,
            41_000,
        )
        .unwrap();
        assert_eq!(g.pending.as_ref().unwrap().phase, ChallengePhase::Puzzle);

        // Second timeout ends the request.
        seq += 1;
        let ended = g
            .record_foreground_with_rules(
                &ForegroundSignal {
                    challenge_id: rid,
                    seq,
                    eligible: false,
                    reason: Some(IneligibilityReason::AppSwitched),
                },
                &r,
                160,
                54_000,
            )
            .unwrap();
        assert_eq!(ended["challenge"]["phase"], "terminal");
        assert_eq!(ended["challenge"]["outcome"], "expired");
        assert!(g.pending.is_none());
    }

    #[test]
    fn pilot_immune_to_wall_clock_jumps_expires_at_session_end_and_handles_restart_cancel_and_routes() {
        let mut r = session();
        r.apply(
            Action::Lock {
                sequence: vec![Step::Math],
                difficulty: 1, // 3s min, 15s wait
                blanks: 8,
            },
            1,
        )
        .unwrap();
        r.apply(
            Action::Group {
                change: GroupEdit::AddApp {
                    id: 1,
                    app: crate::MacApp {
                        id: "com.example.Chat".into(),
                        name: "Chat".into(),
                    },
                },
            },
            1,
        )
        .unwrap();

        // 1. Cancellation & helper restart (stale IDs).
        let mut g = Gate::default();
        g.check_with_clock(
            json!({"type":"break","site":"app:com.example.Chat","minutes":5}),
            &r,
            100,
            1_000,
        )
        .unwrap();
        let rid = g.pending_request_id().unwrap().to_owned();
        let cancel = g
            .check_with_clock(json!({"type":"cancelChallenge","requestId":rid}), &r, 101, 1_500)
            .unwrap();
        assert!(matches!(cancel, Decision::Prompt(v) if v["cancelled"] == true));
        assert!(g.pending.is_none());
        let evs = g.drain_events();
        assert!(evs.iter().any(|e| matches!(
            e,
            GateEvent::RequestTerminal {
                outcome: TerminalOutcome::Cancelled,
                ..
            }
        )));

        // Simulated helper restart: fresh Gate rejects old requestId.
        let mut restarted = Gate::default();
        assert!(restarted
            .check_with_clock(
                json!({"type":"confirmBreak","requestId":rid}),
                &r,
                102,
                2_000
            )
            .is_err());

        // 2. Wall-clock jump backward/forward does NOT bypass minimum or wait.
        let mut g2 = Gate::default();
        let mut seq = 0;
        g2.check_with_clock(
            json!({"type":"break","site":"app:com.example.Chat","minutes":5}),
            &r,
            100,
            1_000,
        )
        .unwrap();
        let rid2 = g2.pending_request_id().unwrap().to_owned();
        // Jump wall clock +4000s forward while monotonic clock only advances 1s!
        let mono = drive_foreground(&mut g2, &r, &mut seq, 4_100, 1_000, 1_000, 500);
        let ans = answer(&g2);
        let Ok(Decision::Prompt(p)) = g2.check_with_clock(ans, &r, 4_100, mono) else {
            panic!();
        };
        assert_eq!(p["challenge"]["phase"], "earlyCorrect");
        assert_eq!(p["challenge"]["stepMinRemainingSecs"], 2);

        // 3. Session boundary expires the challenge even during Confirm.
        let mono = drive_foreground(&mut g2, &r, &mut seq, 4_200, mono + 500, 2_000, 500);
        let mono = drive_foreground(&mut g2, &r, &mut seq, 4_220, mono + 500, 15_000, 500);
        assert_eq!(g2.pending.as_ref().unwrap().phase, ChallengePhase::Confirm);
        // Session ends at 5000 -> confirm at wall clock 5000 expires instead of granting!
        let Ok(Decision::Prompt(exp)) = g2.check_with_clock(
            json!({"type":"confirmBreak","requestId":rid2}),
            &r,
            5_000,
            mono + 100,
        ) else {
            panic!();
        };
        assert_eq!(exp["challenge"]["phase"], "terminal");
        assert_eq!(exp["challenge"]["outcome"], "expired");
        assert!(g2.pending.is_none());
    }

    #[test]
    fn v2_wait_only_middle_wait_merged_final_wait_and_complete_ban_execution() {
        let now_dt = Local.with_ymd_and_hms(2026, 11, 10, 10, 0, 0).unwrap();
        let now = now_dt.timestamp();
        let mut r = Rules::new_install();
        r.groups = vec![
            crate::Group {
                id: 1,
                name: "Social".into(),
                sites: vec!["x.com".into()],
                apps: vec![],
                enabled: true,
                session_choice: None,
                choice_until: 0,
            },
            crate::Group {
                id: 2,
                name: "Video".into(),
                sites: vec!["youtube.com".into()],
                apps: vec![],
                enabled: true,
                session_choice: None,
                choice_until: 0,
            },
            crate::Group {
                id: 3,
                name: "News".into(),
                sites: vec!["news.ycombinator.com".into()],
                apps: vec![],
                enabled: true,
                session_choice: None,
                choice_until: 0,
            },
        ];
        r.profiles = vec![
            policy::BlockerProfile {
                id: "wait-only".into(),
                name: "Quick pause".into(),
                revision: 1,
                mode: policy::BlockerMode::Reducer,
                steps: vec![policy::ProfileStep {
                    id: "w1".into(),
                    kind: policy::ProfileStepKind::Wait { duration_secs: 15 },
                }],
                final_wait_secs: None,
                archived: false,
            },
            policy::BlockerProfile {
                id: "mid-wait".into(),
                name: "Pause then math".into(),
                revision: 1,
                mode: policy::BlockerMode::Reducer,
                steps: vec![
                    policy::ProfileStep {
                        id: "w1".into(),
                        kind: policy::ProfileStepKind::Wait { duration_secs: 5 },
                    },
                    policy::ProfileStep {
                        id: "m1".into(),
                        kind: policy::ProfileStepKind::Math { level: 1 },
                    },
                    policy::ProfileStep {
                        id: "w2".into(),
                        kind: policy::ProfileStepKind::Wait { duration_secs: 10 },
                    },
                ],
                final_wait_secs: None,
                archived: false,
            },
            policy::BlockerProfile {
                id: "ban".into(),
                name: "No scrolling".into(),
                revision: 1,
                mode: policy::BlockerMode::CompleteBan,
                steps: vec![],
                final_wait_secs: None,
                archived: false,
            },
        ];
        let mut days = crate::FocusTime::empty_days();
        for d in &mut days {
            *d = crate::DaySchedule {
                enabled: true,
                all_day: true,
                ranges: vec![],
                exclusions: vec![],
            };
        }
        r.focus_times = vec![crate::FocusTime {
            id: "all-day".into(),
            name: "24/7".into(),
            enabled: true,
            paused: false,
            revision: 1,
            mode: crate::ScheduleMode::Simple,
            days,
            sync_groups: vec![],
            assignments: vec![
                crate::FocusAssignment { group_id: 1, profile_id: "wait-only".into() },
                crate::FocusAssignment { group_id: 2, profile_id: "mid-wait".into() },
                crate::FocusAssignment { group_id: 3, profile_id: "ban".into() },
            ],
            skipped_until: 0,
        }];

        let mut g = Gate::default();
        // Complete ban rejects targeted break AND whole-session break.
        assert!(g.check_with_clock(
            json!({"type":"break","site":"news.ycombinator.com","minutes":5}),
            &r, now, 1_000
        ).is_err());
        assert!(g.check_with_clock(
            json!({"type":"break","site":null,"minutes":5}),
            &r, now, 1_000
        ).is_err());

        // Wait-only reducer on continuous 24/7 starts directly in Wait phase and grants finite break.
        let Ok(Decision::Prompt(wp)) = g.check_with_clock(
            json!({"type":"break","site":"x.com","minutes":5}),
            &r, now, 1_000
        ) else { panic!("expected wait-only prompt"); };
        assert_eq!(wp["challenge"]["phase"], "wait");
        assert_eq!(wp["challenge"]["waitOnly"], true);
        assert_eq!(wp["challenge"]["continuous"], true);
        assert_eq!(wp["challenge"]["currentWaitSecs"], 15);
        let rid = wp["challenge"]["requestId"].as_str().unwrap().to_owned();
        let mut seq = 0;
        let mono = drive_foreground(&mut g, &r, &mut seq, now + 15, 1_000, 15_000, 500);
        assert_eq!(g.pending.as_ref().unwrap().phase, ChallengePhase::Confirm);
        let Ok(Decision::Apply(Action::Break { site, minutes })) = g.check_with_clock(
            json!({"type":"confirmBreak","requestId":rid}),
            &r, now + 16, mono
        ) else { panic!("expected finite grant"); };
        assert_eq!(site.as_deref(), Some("x.com"));
        assert_eq!(minutes, 5);

        // Middle wait -> math -> merged trailing wait (10s raised to 15s floor).
        let mut g2 = Gate::default();
        let Ok(Decision::Prompt(mp)) = g2.check_with_clock(
            json!({"type":"break","site":"youtube.com","minutes":5}),
            &r, now, 1_000
        ) else { panic!("expected middle-wait prompt"); };
        assert_eq!(mp["challenge"]["phase"], "wait");
        assert_eq!(mp["challenge"]["isFinalWait"], false);
        assert_eq!(mp["challenge"]["currentWaitSecs"], 5);
        let mut seq2 = 0;
        let mono2 = drive_foreground(&mut g2, &r, &mut seq2, now + 5, 1_000, 5_000, 500);
        // After 5s middle wait, advances directly to Math level 1!
        assert_eq!(g2.pending.as_ref().unwrap().phase, ChallengePhase::Puzzle);
        assert_eq!(g2.pending.as_ref().unwrap().level, 1);
        let mono2 = drive_foreground(&mut g2, &r, &mut seq2, now + 8, mono2 + 500, 3_500, 500);
        let ans = answer(&g2);
        let Ok(Decision::Prompt(after_math)) = g2.check_with_clock(ans, &r, now + 9, mono2) else {
            panic!("expected final wait prompt");
        };
        assert_eq!(after_math["challenge"]["phase"], "wait");
        assert_eq!(after_math["challenge"]["isFinalWait"], true);
        // Math level 1 minimum is 3s (< 15s), so trailing 10s wait MUST be raised to 15s floor!
        assert_eq!(after_math["challenge"]["currentWaitSecs"], 15);
    }
}
