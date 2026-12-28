//! Scheduled automation with human approval (wave 13).
//!
//! The owner defines recurring actions for his own chats (announcement,
//! pin, analytics digest, member-count snapshot). A due slot only ever
//! creates a *proposal* in the pending queue — nothing is sent until a
//! human approves that exact occurrence, approval expires, execution
//! is exactly-once, and sends pass the proactive flood guard plus
//! 429-only retry. There is no bulk/unsolicited sending path: rules
//! target one registered chat each, announcement intervals have a
//! one-hour floor, missed slots never burst (at most one catch-up),
//! and a rule can cap its total occurrences and expiry.

use crate::analytics::Analytics;
use crate::bot_api::{ApiError, BackoffPolicy, BotApi, SendRateLimiter, Transport};
use crate::evidence::redact_tokens;
use serde::{Deserialize, Serialize};
use std::time::Duration;

pub const MAX_RULES: usize = 200;
pub const MAX_OCCURRENCES_KEPT: usize = 1_000;
/// Announcement/digest floor: scheduled sends to one chat can never
/// be more frequent than hourly, whatever the rule says.
pub const MIN_SEND_INTERVAL_SECS: i64 = 3_600;
/// Approval validity: an approved occurrence must execute within
/// this window or it expires back to a human decision.
pub const APPROVAL_TTL_SECS: i64 = 3_600;
const DAY: i64 = 86_400;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum ScheduledAction {
    /// Send an owner-written announcement to the rule's chat.
    Announcement { text: String },
    /// Pin an existing message in the rule's chat.
    PinMessage { message_id: i64 },
    /// Send the English analytics digest for the rule's chat.
    AnalyticsDigest,
    /// Refresh the member-count snapshot (read-only Bot API call).
    MemberCountSnapshot,
}

impl ScheduledAction {
    pub fn name(&self) -> &'static str {
        match self {
            ScheduledAction::Announcement { .. } => "announcement",
            ScheduledAction::PinMessage { .. } => "pin_message",
            ScheduledAction::AnalyticsDigest => "analytics_digest",
            ScheduledAction::MemberCountSnapshot => "member_count_snapshot",
        }
    }
    fn is_send(&self) -> bool {
        matches!(self, ScheduledAction::Announcement { .. } | ScheduledAction::AnalyticsDigest)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum Recurrence {
    Once { at_unix: i64 },
    /// Every `interval_secs` from `start_unix` (floored for sends).
    Interval { start_unix: i64, interval_secs: i64 },
    /// Daily at `minute_of_day_utc` (0..1440), from `start_unix`.
    Daily { start_unix: i64, minute_of_day_utc: u32 },
    /// Weekly on `weekday_utc` (0 = Sunday .. 6 = Saturday).
    Weekly { start_unix: i64, weekday_utc: u32, minute_of_day_utc: u32 },
}

impl Recurrence {
    fn start(&self) -> i64 {
        match *self {
            Recurrence::Once { at_unix } => at_unix,
            Recurrence::Interval { start_unix, .. }
            | Recurrence::Daily { start_unix, .. }
            | Recurrence::Weekly { start_unix, .. } => start_unix,
        }
    }
    /// Smallest slot time `>= from` and `>= start`, if any.
    fn next_slot(&self, from: i64, min_interval: i64) -> Option<i64> {
        match *self {
            Recurrence::Once { at_unix } => (at_unix >= from).then_some(at_unix),
            Recurrence::Interval { start_unix, interval_secs } => {
                // i128 throughout: extreme start/from values from a
                // tampered state must not overflow-panic the slot
                // math (debug) or wrap to a bogus past slot (release).
                let step = i128::from(interval_secs.max(min_interval).max(60));
                if from <= start_unix {
                    Some(start_unix)
                } else {
                    let k = (i128::from(from) - i128::from(start_unix) + step - 1) / step;
                    i64::try_from(i128::from(start_unix) + k * step).ok()
                }
            }
            Recurrence::Daily { start_unix, minute_of_day_utc } => {
                let base = i128::from(from.max(start_unix));
                let day = base.div_euclid(i128::from(DAY)) * i128::from(DAY);
                let slot = day + i128::from(minute_of_day_utc.min(1439)) * 60;
                let slot = if slot >= base { slot } else { slot + i128::from(DAY) };
                // A daily send respects the hourly floor trivially.
                i64::try_from(slot.max(i128::from(start_unix))).ok()
            }
            Recurrence::Weekly { start_unix, weekday_utc, minute_of_day_utc } => {
                let base = i128::from(from.max(start_unix));
                let day = base.div_euclid(i128::from(DAY)) * i128::from(DAY);
                // 1970-01-01 was a Thursday (weekday 4 with Sunday=0).
                let current_wd = ((day / i128::from(DAY)) + 4).rem_euclid(7);
                let delta_days =
                    (i128::from(weekday_utc.min(6)) - current_wd).rem_euclid(7);
                let slot = day + delta_days * i128::from(DAY)
                    + i128::from(minute_of_day_utc.min(1439)) * 60;
                let slot = if slot >= base { slot } else { slot + 7 * i128::from(DAY) };
                i64::try_from(slot).ok()
            }
        }
    }
    /// Latest slot in `[from, now]`, computed arithmetically.
    /// Walking slot-by-slot with a step cap silently killed
    /// short-interval rules after a long offline gap: the walk
    /// stopped thousands of slots before the fresh one, so the
    /// fresh slot was never proposed (or stale slots trickled out
    /// one per call as catch-ups).
    fn latest_slot(&self, from: i64, now: i64, min_interval: i64) -> Option<i64> {
        let first = self.next_slot(from, min_interval)?;
        if first > now {
            return None;
        }
        let period: i128 = match *self {
            Recurrence::Once { .. } => return Some(first),
            Recurrence::Interval { interval_secs, .. } => {
                i128::from(interval_secs.max(min_interval).max(60))
            }
            Recurrence::Daily { .. } => i128::from(DAY),
            Recurrence::Weekly { .. } => i128::from(7 * DAY),
        };
        let steps = (i128::from(now) - i128::from(first)) / period;
        i64::try_from(i128::from(first) + steps * period).ok()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduleRule {
    pub id: String,
    pub chat_id: i64,
    pub action: ScheduledAction,
    pub recurrence: Recurrence,
    pub enabled: bool,
    /// Stop proposing after this time (0 = no expiry).
    #[serde(default)]
    pub expires_at_unix: i64,
    /// Cap on total proposed occurrences (0 = uncapped).
    #[serde(default)]
    pub max_occurrences: u64,
    /// Missed slots while offline: propose only the latest one
    /// (never a burst). `false` = skip missed slots entirely.
    #[serde(default)]
    pub catch_up_once: bool,
    pub created_at_unix: i64,
}

impl ScheduleRule {
    pub fn validate(&self) -> Result<(), String> {
        if self.id.trim().is_empty() || self.id.len() > 64 {
            return Err("schedule rule id must be 1..=64 characters".into());
        }
        if self.chat_id == 0 {
            return Err("schedule rule chat_id must not be 0".into());
        }
        validate_action(&self.action)?;
        match self.recurrence {
            Recurrence::Interval { interval_secs, .. } if interval_secs < 60 => {
                return Err("interval must be at least 60 seconds".into());
            }
            Recurrence::Daily { minute_of_day_utc, .. } if minute_of_day_utc >= 1440 => {
                return Err("minute_of_day_utc must be 0..1440".into());
            }
            Recurrence::Weekly { weekday_utc, minute_of_day_utc, .. }
                if weekday_utc >= 7 || minute_of_day_utc >= 1440 =>
            {
                return Err("weekday_utc must be 0..7 and minute 0..1440".into());
            }
            _ => {}
        }
        if self.expires_at_unix > 0 && self.expires_at_unix <= self.recurrence.start() {
            return Err("expiry must be after the first slot".into());
        }
        Ok(())
    }
    fn min_interval(&self) -> i64 {
        if self.action.is_send() { MIN_SEND_INTERVAL_SECS } else { 60 }
    }
}

fn validate_action(action: &ScheduledAction) -> Result<(), String> {
    match action {
        ScheduledAction::Announcement { text } => {
            if text.trim().is_empty() || text.chars().count() > 4096 {
                return Err("announcement text must be 1..=4096 characters".into());
            }
            if redact_tokens(text) != *text {
                return Err("announcement text must not contain a bot token".into());
            }
        }
        ScheduledAction::PinMessage { message_id } if *message_id <= 0 => {
            return Err("pin message_id must be positive".into());
        }
        _ => {}
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OccurrenceStatus {
    PendingApproval,
    Approved,
    Rejected,
    Expired,
    Executed,
    Failed,
}

/// One due slot awaiting / having received a human decision.
/// Carries the rule snapshot so later rule edits cannot change what
/// the human approved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Occurrence {
    /// Deterministic: `{rule_id}@{scheduled_at_unix}` — re-running
    /// `propose_due`, clock skew or a restart can never duplicate it.
    pub id: String,
    pub rule_id: String,
    pub chat_id: i64,
    pub action: ScheduledAction,
    pub scheduled_at_unix: i64,
    pub proposed_at_unix: i64,
    pub status: OccurrenceStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_at_unix: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub executed_at_unix: Option<i64>,
    /// Stable failure/defer code (no message text, no token).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome_code: Option<String>,
    #[serde(default)]
    pub attempts: u32,
}

/// Consistency checks for an occurrence loaded from saved state.
/// The deterministic id must match its parts, the action must pass
/// the same validation as a rule's, and a status that implies a
/// human decision (or an execution) must carry that record —
/// otherwise a hand-edited state file could send without approval.
fn validate_occurrence(occ: &Occurrence) -> Result<(), String> {
    if occ.rule_id.trim().is_empty() || occ.rule_id.len() > 64 {
        return Err("occurrence rule_id must be 1..=64 characters".into());
    }
    if occ.id != format!("{}@{}", occ.rule_id, occ.scheduled_at_unix) {
        return Err(format!("occurrence id {} does not match its rule/slot", occ.id));
    }
    if occ.chat_id == 0 {
        return Err("occurrence chat_id must not be 0".into());
    }
    validate_action(&occ.action)?;
    let decided = occ.decided_at_unix.is_some();
    if decided
        && occ.decided_by.as_deref().map(|b| b.trim().is_empty() || b.chars().count() > 128).unwrap_or(true)
    {
        return Err(format!(
            "occurrence {} has a decision time but no named decider",
            occ.id
        ));
    }
    let consistent = match occ.status {
        OccurrenceStatus::PendingApproval => !decided && occ.executed_at_unix.is_none(),
        OccurrenceStatus::Approved | OccurrenceStatus::Rejected | OccurrenceStatus::Failed => {
            decided && occ.executed_at_unix.is_none()
        }
        OccurrenceStatus::Executed => decided && occ.executed_at_unix.is_some(),
        // Expired: approval TTL (decided) or stale proposal (not).
        OccurrenceStatus::Expired => occ.executed_at_unix.is_none(),
    };
    if !consistent {
        return Err(format!(
            "occurrence {} status does not match its decision/execution record",
            occ.id
        ));
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExecuteOutcome {
    Executed,
    /// Flood guard: retry at/after this unix time; still Approved.
    Deferred { retry_at_unix: i64 },
    /// Not approved / already executed / expired: nothing was sent.
    Refused { code: &'static str },
    Failed { code: String },
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ScheduleState {
    pub rules: Vec<ScheduleRule>,
    pub occurrences: Vec<Occurrence>,
}

/// Rules + occurrence queue. Persist via [`Schedule::export_state`]
/// in the caller's store; this module owns no files and no token.
#[derive(Debug, Default)]
pub struct Schedule {
    rules: Vec<ScheduleRule>,
    occurrences: Vec<Occurrence>,
    limiter: SendRateLimiter,
}

impl Schedule {
    pub fn new() -> Schedule {
        Schedule::default()
    }
    pub fn rules(&self) -> &[ScheduleRule] {
        &self.rules
    }
    pub fn occurrences(&self) -> &[Occurrence] {
        &self.occurrences
    }
    pub fn pending(&self) -> Vec<&Occurrence> {
        self.occurrences
            .iter()
            .filter(|o| o.status == OccurrenceStatus::PendingApproval)
            .collect()
    }
    pub fn add_rule(&mut self, rule: ScheduleRule) -> Result<(), String> {
        rule.validate()?;
        if self.rules.iter().any(|r| r.id == rule.id) {
            return Err(format!("schedule rule {} already exists", rule.id));
        }
        if self.rules.len() >= MAX_RULES {
            return Err("too many schedule rules".into());
        }
        self.rules.push(rule);
        Ok(())
    }
    pub fn set_enabled(&mut self, rule_id: &str, enabled: bool) -> bool {
        match self.rules.iter_mut().find(|r| r.id == rule_id) {
            Some(rule) => {
                rule.enabled = enabled;
                true
            }
            None => false,
        }
    }
    pub fn export_state(&self) -> ScheduleState {
        ScheduleState { rules: self.rules.clone(), occurrences: self.occurrences.clone() }
    }
    pub fn import_state(state: ScheduleState) -> Result<Schedule, String> {
        // Fail closed on a tampered/corrupt state file: execute()
        // trusts an occurrence's status, so an imported "approved"
        // occurrence with no recorded human decision, a
        // token-bearing announcement, a mismatched deterministic
        // id, or duplicate ids must never load. Silently truncating
        // rules past the cap would lose owner rules without a word.
        if state.rules.len() > MAX_RULES {
            return Err("too many schedule rules in saved state".into());
        }
        let mut schedule = Schedule::new();
        for rule in state.rules {
            schedule.add_rule(rule)?;
        }
        let mut seen = std::collections::HashSet::new();
        for occ in state.occurrences {
            validate_occurrence(&occ)?;
            if !seen.insert(occ.id.clone()) {
                return Err(format!("duplicate occurrence {} in saved state", occ.id));
            }
            schedule.occurrences.push(occ);
        }
        schedule.prune_occurrences();
        Ok(schedule)
    }
    fn prune_occurrences(&mut self) {
        if self.occurrences.len() > MAX_OCCURRENCES_KEPT {
            // Drop oldest decided first; pending/approved are kept.
            let mut excess = self.occurrences.len() - MAX_OCCURRENCES_KEPT;
            self.occurrences.retain(|o| {
                if excess > 0
                    && matches!(
                        o.status,
                        OccurrenceStatus::Rejected
                            | OccurrenceStatus::Expired
                            | OccurrenceStatus::Executed
                            | OccurrenceStatus::Failed
                    )
                {
                    excess -= 1;
                    false
                } else {
                    true
                }
            });
        }
    }

    /// Propose occurrences due at `now_unix`. Returns the newly
    /// proposed ones. Exactly one proposal per (rule, slot) ever;
    /// missed slots collapse to at most one catch-up proposal, and
    /// only when the rule opted in. Expired approvals are swept.
    pub fn propose_due(&mut self, now_unix: i64) -> Vec<Occurrence> {
        for occ in self.occurrences.iter_mut() {
            if occ.status == OccurrenceStatus::Approved
                && occ
                    .decided_at_unix
                    .map(|d| now_unix > d.saturating_add(APPROVAL_TTL_SECS))
                    .unwrap_or(false)
            {
                occ.status = OccurrenceStatus::Expired;
                occ.outcome_code = Some("approval_expired".into());
            }
            if occ.status == OccurrenceStatus::PendingApproval
                && now_unix > occ.scheduled_at_unix.saturating_add(7 * DAY)
            {
                occ.status = OccurrenceStatus::Expired;
                occ.outcome_code = Some("proposal_stale".into());
            }
        }
        let mut created = Vec::new();
        for rule in self.rules.clone() {
            if !rule.enabled {
                continue;
            }
            let proposed_count =
                self.occurrences.iter().filter(|o| o.rule_id == rule.id).count() as u64;
            if rule.max_occurrences > 0 && proposed_count >= rule.max_occurrences {
                continue;
            }
            // Latest slot at or before now, after the last proposed
            // slot (or from the rule start), computed arithmetically
            // so a long offline gap cannot strand the rule.
            let last_proposed = self
                .occurrences
                .iter()
                .filter(|o| o.rule_id == rule.id)
                .map(|o| o.scheduled_at_unix)
                .max();
            let from = last_proposed
                .map(|t| t.saturating_add(1))
                .unwrap_or_else(|| rule.recurrence.start());
            let Some(due) = rule.recurrence.latest_slot(from, now_unix, rule.min_interval())
            else {
                continue;
            };
            if rule.expires_at_unix > 0 && due > rule.expires_at_unix {
                continue;
            }
            // Fresh slot (within one interval / a day) always
            // proposes; older missed slots only as one catch-up.
            let fresh_window = match rule.recurrence {
                Recurrence::Interval { interval_secs, .. } => {
                    interval_secs.max(rule.min_interval())
                }
                Recurrence::Once { .. } => 7 * DAY,
                _ => DAY,
            };
            if now_unix.saturating_sub(due) > fresh_window && !rule.catch_up_once {
                continue;
            }
            let id = format!("{}@{}", rule.id, due);
            if self.occurrences.iter().any(|o| o.id == id) {
                continue;
            }
            let occ = Occurrence {
                id,
                rule_id: rule.id.clone(),
                chat_id: rule.chat_id,
                action: rule.action.clone(),
                scheduled_at_unix: due,
                proposed_at_unix: now_unix,
                status: OccurrenceStatus::PendingApproval,
                decided_by: None,
                decided_at_unix: None,
                executed_at_unix: None,
                outcome_code: None,
                attempts: 0,
            };
            self.occurrences.push(occ.clone());
            created.push(occ);
        }
        self.prune_occurrences();
        created
    }

    /// Human approval of one exact occurrence.
    pub fn approve(&mut self, occurrence_id: &str, approved_by: &str, now_unix: i64) -> bool {
        if approved_by.trim().is_empty() || approved_by.chars().count() > 128 {
            return false;
        }
        match self.occurrences.iter_mut().find(|o| o.id == occurrence_id) {
            Some(occ) if occ.status == OccurrenceStatus::PendingApproval => {
                // A proposal that went stale without a propose_due
                // sweep in between must not be resurrectable by a
                // late approval; expire it exactly as the sweep does.
                if now_unix > occ.scheduled_at_unix.saturating_add(7 * DAY) {
                    occ.status = OccurrenceStatus::Expired;
                    occ.outcome_code = Some("proposal_stale".into());
                    return false;
                }
                occ.status = OccurrenceStatus::Approved;
                occ.decided_by = Some(redact_tokens(approved_by));
                occ.decided_at_unix = Some(now_unix);
                true
            }
            _ => false,
        }
    }
    pub fn reject(&mut self, occurrence_id: &str, rejected_by: &str, now_unix: i64) -> bool {
        if rejected_by.trim().is_empty() || rejected_by.chars().count() > 128 {
            return false;
        }
        match self.occurrences.iter_mut().find(|o| o.id == occurrence_id) {
            Some(occ) if occ.status == OccurrenceStatus::PendingApproval => {
                occ.status = OccurrenceStatus::Rejected;
                occ.decided_by = Some(redact_tokens(rejected_by));
                occ.decided_at_unix = Some(now_unix);
                true
            }
            _ => false,
        }
    }

    /// Execute one approved occurrence exactly once. Sends pass the
    /// flood guard (defer, never burst) and 429-only retry.
    /// `analytics` supplies digest text / receives member-count
    /// snapshots. Nothing executes without a live human approval.
    pub fn execute<T: Transport>(
        &mut self,
        api: &BotApi<T>,
        occurrence_id: &str,
        now_unix: i64,
        analytics: Option<&mut Analytics>,
        sleep: &mut dyn FnMut(Duration),
    ) -> ExecuteOutcome {
        let Some(index) = self.occurrences.iter().position(|o| o.id == occurrence_id) else {
            return ExecuteOutcome::Refused { code: "occurrence_not_found" };
        };
        let occ = self.occurrences[index].clone();
        match occ.status {
            OccurrenceStatus::Approved => {}
            OccurrenceStatus::Executed => {
                return ExecuteOutcome::Refused { code: "already_executed" }
            }
            OccurrenceStatus::PendingApproval => {
                return ExecuteOutcome::Refused { code: "not_approved" }
            }
            _ => return ExecuteOutcome::Refused { code: "not_executable" },
        }
        if now_unix < occ.scheduled_at_unix {
            // Approved early (or imported/clock-skewed): a slot must
            // never execute before its scheduled time.
            return ExecuteOutcome::Refused { code: "not_due_yet" };
        }
        if occ
            .decided_at_unix
            .map(|d| now_unix > d.saturating_add(APPROVAL_TTL_SECS))
            .unwrap_or(true)
        {
            self.occurrences[index].status = OccurrenceStatus::Expired;
            self.occurrences[index].outcome_code = Some("approval_expired".into());
            return ExecuteOutcome::Refused { code: "approval_expired" };
        }
        if occ.action.is_send() {
            if let Err(wait_ms) = self.limiter.check(occ.chat_id, now_unix.saturating_mul(1_000)) {
                let retry_at = now_unix.saturating_add((wait_ms + 999) / 1_000);
                self.occurrences[index].outcome_code =
                    Some(format!("flood_guard_deferred:{retry_at}"));
                return ExecuteOutcome::Deferred { retry_at_unix: retry_at };
            }
        }
        let policy = BackoffPolicy::default();
        let result: Result<(), ApiError> = match &occ.action {
            ScheduledAction::Announcement { text } => api
                .with_rate_limit_retry(3, &policy, sleep, |a| {
                    a.send_message(occ.chat_id, text).map(|_| ())
                }),
            ScheduledAction::PinMessage { message_id } => api
                .with_rate_limit_retry(3, &policy, sleep, |a| {
                    a.pin_chat_message(occ.chat_id, *message_id, true).map(|_| ())
                }),
            ScheduledAction::AnalyticsDigest => {
                let text = match analytics.as_deref() {
                    Some(a) => {
                        let snap = a.snapshot(occ.chat_id);
                        let ins = a.insights(occ.chat_id, now_unix);
                        format!(
                            "Group digest: {} members, {} messages in 7 days, {} joins and {} leaves in 7 days, {} active senders in 7 days.",
                            snap.member_count, ins.messages_7d, ins.joins_7d,
                            ins.leaves_7d, ins.active_users_7d
                        )
                    }
                    None => {
                        return ExecuteOutcome::Refused { code: "analytics_unavailable" };
                    }
                };
                api.with_rate_limit_retry(3, &policy, sleep, |a| {
                    a.send_message(occ.chat_id, &text).map(|_| ())
                })
            }
            ScheduledAction::MemberCountSnapshot => {
                match api.with_rate_limit_retry(3, &policy, sleep, |a| {
                    a.get_chat_member_count(occ.chat_id)
                }) {
                    Ok(count) => {
                        if let Some(a) = analytics {
                            a.set_member_count_at(occ.chat_id, count, now_unix);
                        }
                        Ok(())
                    }
                    Err(e) => Err(e),
                }
            }
        };
        let entry = &mut self.occurrences[index];
        entry.attempts = entry.attempts.saturating_add(1);
        match result {
            Ok(()) => {
                if occ.action.is_send() {
                    self.limiter.record(occ.chat_id, now_unix.saturating_mul(1_000));
                }
                entry.status = OccurrenceStatus::Executed;
                entry.executed_at_unix = Some(now_unix);
                entry.outcome_code = Some("executed".into());
                ExecuteOutcome::Executed
            }
            Err(e) => {
                // A 429 after retries or a transport failure: outcome
                // may be unknown for transport, so never auto-retry
                // the occurrence — a human re-approves a new slot.
                entry.status = OccurrenceStatus::Failed;
                entry.outcome_code = Some(e.cause_code());
                ExecuteOutcome::Failed { code: e.cause_code() }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bot_api::MockTransport;
    use crate::model::BotToken;
    use serde_json::json;

    fn api(mock: MockTransport) -> BotApi<MockTransport> {
        BotApi::new(
            BotToken::new("123456789:AAEexampleTokenValue_1234567890abc").unwrap(),
            mock,
        )
    }
    fn announcement_rule() -> ScheduleRule {
        ScheduleRule {
            id: "rules-reminder".into(),
            chat_id: -1001,
            action: ScheduledAction::Announcement { text: "Please read the group rules.".into() },
            recurrence: Recurrence::Daily { start_unix: 1_699_920_000, minute_of_day_utc: 540 },
            enabled: true,
            expires_at_unix: 0,
            max_occurrences: 0,
            catch_up_once: false,
            created_at_unix: 1_699_920_000,
        }
    }

    #[test]
    fn due_slot_proposes_once_and_needs_human_approval() {
        let mut s = Schedule::new();
        s.add_rule(announcement_rule()).unwrap();
        let slot = 1_699_920_000 + 540 * 60;
        assert!(s.propose_due(slot - 1).is_empty());
        let created = s.propose_due(slot);
        assert_eq!(created.len(), 1);
        assert_eq!(created[0].status, OccurrenceStatus::PendingApproval);
        // Re-running, and running after a state round-trip, dedups.
        assert!(s.propose_due(slot).is_empty());
        let mut restored = Schedule::import_state(s.export_state()).unwrap();
        assert!(restored.propose_due(slot + 60).is_empty());
        // Unapproved execution sends nothing.
        let mock = MockTransport::new();
        let api = api(mock);
        let id = created[0].id.clone();
        assert_eq!(
            restored.execute(&api, &id, slot + 60, None, &mut |_| {}),
            ExecuteOutcome::Refused { code: "not_approved" }
        );
        assert_eq!(api.transport().call_count(), 0);
        // Approve, execute exactly once; second execute refused.
        assert!(restored.approve(&id, "owner", slot + 60));
        api.transport().expect_ok(
            "sendMessage",
            json!({"message_id": 5, "date": slot, "chat": {"id": -1001, "type": "supergroup"}}),
        );
        assert_eq!(
            restored.execute(&api, &id, slot + 120, None, &mut |_| {}),
            ExecuteOutcome::Executed
        );
        assert_eq!(
            restored.execute(&api, &id, slot + 180, None, &mut |_| {}),
            ExecuteOutcome::Refused { code: "already_executed" }
        );
        assert_eq!(api.transport().call_count(), 1);
    }

    #[test]
    fn missed_slots_never_burst_and_approval_expires() {
        let mut rule = announcement_rule();
        rule.recurrence = Recurrence::Interval { start_unix: 1_000_000, interval_secs: 60 };
        // Send floor: effective interval is one hour, not 60s.
        let mut s = Schedule::new();
        s.add_rule(rule.clone()).unwrap();
        // Offline 30 days: 720 hourly slots came due, but only the
        // latest (fresh) one is ever proposed — never a burst.
        let created = s.propose_due(1_000_000 + 30 * 86_400);
        assert_eq!(created.len(), 1, "missed slots collapse to the latest only");
        assert_eq!(created[0].scheduled_at_unix, 1_000_000 + 30 * 86_400);
        rule.catch_up_once = true;
        rule.id = "catch".into();
        let mut s2 = Schedule::new();
        s2.add_rule(rule).unwrap();
        let created = s2.propose_due(1_000_000 + 30 * 86_400);
        assert_eq!(created.len(), 1, "at most one catch-up proposal");
        let id = created[0].id.clone();
        assert!(s2.approve(&id, "owner", 1_000_000 + 30 * 86_400));
        let mock = MockTransport::new();
        let api = api(mock);
        let late = 1_000_000 + 30 * 86_400 + APPROVAL_TTL_SECS + 1;
        assert_eq!(
            s2.execute(&api, &id, late, None, &mut |_| {}),
            ExecuteOutcome::Refused { code: "approval_expired" }
        );
        assert_eq!(api.transport().call_count(), 0);
    }

    #[test]
    fn flood_guard_defers_second_send_and_429_retries() {
        let mut s = Schedule::new();
        for (id, at) in [("a", 2_000_000), ("b", 2_000_000)] {
            s.add_rule(ScheduleRule {
                id: id.into(),
                chat_id: -1001,
                action: ScheduledAction::Announcement { text: "hello".into() },
                recurrence: Recurrence::Once { at_unix: at },
                enabled: true,
                expires_at_unix: 0,
                max_occurrences: 0,
                catch_up_once: false,
                created_at_unix: at,
            })
            .unwrap();
        }
        let created = s.propose_due(2_000_000);
        assert_eq!(created.len(), 2);
        for occ in &created {
            assert!(s.approve(&occ.id, "owner", 2_000_000));
        }
        let mock = MockTransport::new();
        mock.expect_rate_limited("sendMessage", 2);
        mock.expect_ok(
            "sendMessage",
            json!({"message_id": 1, "date": 2_000_000, "chat": {"id": -1001, "type": "supergroup"}}),
        );
        mock.expect_ok(
            "sendMessage",
            json!({"message_id": 2, "date": 2_000_001, "chat": {"id": -1001, "type": "supergroup"}}),
        );
        let api = api(mock);
        let mut sleeps = Vec::new();
        assert_eq!(
            s.execute(&api, &created[0].id, 2_000_000, None, &mut |d| sleeps.push(d)),
            ExecuteOutcome::Executed
        );
        assert_eq!(sleeps, vec![Duration::from_secs(2)], "429 retry_after honoured");
        // Same chat, same second: deferred by the flood guard.
        assert!(matches!(
            s.execute(&api, &created[1].id, 2_000_000, None, &mut |_| {}),
            ExecuteOutcome::Deferred { .. }
        ));
        assert_eq!(
            s.execute(&api, &created[1].id, 2_000_001, None, &mut |_| {}),
            ExecuteOutcome::Executed
        );
    }

    #[test]
    fn long_offline_interval_rule_still_proposes_latest_slot() {
        // Regression: the due-slot search used to walk slot by slot
        // with a 10_000-step cap. A 60-second (non-send) interval
        // rule offline for 30 days never reached its fresh slot:
        // with catch-up off it proposed nothing ever again, and
        // with catch-up on it proposed one stale slot per call.
        for catch_up_once in [false, true] {
            let mut s = Schedule::new();
            s.add_rule(ScheduleRule {
                id: "snapshot".into(),
                chat_id: -1001,
                action: ScheduledAction::MemberCountSnapshot,
                recurrence: Recurrence::Interval { start_unix: 1_000_000, interval_secs: 60 },
                enabled: true,
                expires_at_unix: 0,
                max_occurrences: 0,
                catch_up_once,
                created_at_unix: 1_000_000,
            })
            .unwrap();
            let now = 1_000_000 + 30 * DAY;
            let created = s.propose_due(now);
            assert_eq!(created.len(), 1, "catch_up_once={catch_up_once}");
            assert_eq!(created[0].scheduled_at_unix, now, "latest slot, not a stale one");
            assert!(s.propose_due(now).is_empty(), "no duplicate / no stale burst");
            // And it keeps working afterwards.
            let created = s.propose_due(now + 60);
            assert_eq!(created.len(), 1);
            assert_eq!(created[0].scheduled_at_unix, now + 60);
        }
        // Hourly send floor, offline ~500 days (>10_000 hourly slots).
        let mut rule = announcement_rule();
        rule.recurrence = Recurrence::Interval { start_unix: 1_000_000, interval_secs: 60 };
        let mut s = Schedule::new();
        s.add_rule(rule).unwrap();
        let now = 1_000_000 + 500 * DAY;
        let created = s.propose_due(now);
        assert_eq!(created.len(), 1);
        assert_eq!(created[0].scheduled_at_unix, now);
    }

    #[test]
    fn validation_rejects_token_text_and_bad_bounds() {
        let mut rule = announcement_rule();
        rule.action = ScheduledAction::Announcement {
            text: "token 123456789:AAEabcdefghijklmnopqrstuvwxyz0123456789".into(),
        };
        assert!(Schedule::new().add_rule(rule).is_err());
        let mut rule = announcement_rule();
        rule.recurrence = Recurrence::Weekly {
            start_unix: 0,
            weekday_utc: 7,
            minute_of_day_utc: 0,
        };
        assert!(Schedule::new().add_rule(rule).is_err());
        // Weekly slot math: 2023-11-14 (Tue) -> next Sunday 09:00 UTC.
        let rec = Recurrence::Weekly {
            start_unix: 1_699_920_000,
            weekday_utc: 0,
            minute_of_day_utc: 540,
        };
        assert_eq!(rec.next_slot(1_699_920_000, 60), Some(1_700_384_400));
    }

    fn occurrence(status: OccurrenceStatus) -> Occurrence {
        Occurrence {
            id: "rules-reminder@1700000000".into(),
            rule_id: "rules-reminder".into(),
            chat_id: -1001,
            action: ScheduledAction::Announcement { text: "hello".into() },
            scheduled_at_unix: 1_700_000_000,
            proposed_at_unix: 1_700_000_000,
            status,
            decided_by: None,
            decided_at_unix: None,
            executed_at_unix: None,
            outcome_code: None,
            attempts: 0,
        }
    }

    #[test]
    fn import_state_fails_closed_on_tampered_occurrences() {
        // A state file must not smuggle in an "approved" occurrence
        // no human approved, a token-bearing announcement, a
        // mismatched deterministic id, or duplicate ids that
        // disagree — execute() trusts the status it is handed.
        let approved_no_decision = ScheduleState {
            rules: vec![],
            occurrences: vec![occurrence(OccurrenceStatus::Approved)],
        };
        assert!(Schedule::import_state(approved_no_decision).is_err());

        let mut token = occurrence(OccurrenceStatus::PendingApproval);
        token.action = ScheduledAction::Announcement {
            text: "token 123456789:AAEabcdefghijklmnopqrstuvwxyz0123456789".into(),
        };
        assert!(Schedule::import_state(ScheduleState {
            rules: vec![],
            occurrences: vec![token],
        })
        .is_err());

        let mut mismatched = occurrence(OccurrenceStatus::PendingApproval);
        mismatched.id = "other@1700000000".into();
        assert!(Schedule::import_state(ScheduleState {
            rules: vec![],
            occurrences: vec![mismatched],
        })
        .is_err());

        let dup = occurrence(OccurrenceStatus::PendingApproval);
        assert!(Schedule::import_state(ScheduleState {
            rules: vec![],
            occurrences: vec![dup.clone(), dup],
        })
        .is_err());

        // More rules than the cap is an error, never silent loss.
        let rules: Vec<ScheduleRule> = (0..=MAX_RULES)
            .map(|i| {
                let mut rule = announcement_rule();
                rule.id = format!("rule-{i}");
                rule
            })
            .collect();
        assert!(Schedule::import_state(ScheduleState { rules, occurrences: vec![] }).is_err());

        // A consistent state still round-trips.
        let mut ok = occurrence(OccurrenceStatus::Approved);
        ok.decided_by = Some("owner".into());
        ok.decided_at_unix = Some(1_700_000_060);
        assert!(Schedule::import_state(ScheduleState {
            rules: vec![announcement_rule()],
            occurrences: vec![ok],
        })
        .is_ok());
    }

    #[test]
    fn stale_proposal_cannot_be_approved_and_extreme_times_do_not_overflow() {
        let mut s = Schedule::new();
        s.add_rule(ScheduleRule {
            id: "once".into(),
            chat_id: -1001,
            action: ScheduledAction::Announcement { text: "hello".into() },
            recurrence: Recurrence::Once { at_unix: 2_000_000 },
            enabled: true,
            expires_at_unix: 0,
            max_occurrences: 0,
            catch_up_once: false,
            created_at_unix: 2_000_000,
        })
        .unwrap();
        let created = s.propose_due(2_000_000);
        let id = created[0].id.clone();
        // Approving long after the proposal went stale (without a
        // propose_due sweep in between) must not resurrect it.
        assert!(!s.approve(&id, "owner", 2_000_000 + 8 * DAY));
        assert_eq!(s.occurrences()[0].status, OccurrenceStatus::Expired);
        // Extreme timestamps from a tampered state / clock must not
        // panic on overflow in the sweeps or slot math.
        let mut extreme = occurrence(OccurrenceStatus::Approved);
        extreme.decided_at_unix = Some(i64::MAX - 10);
        extreme.decided_by = Some("owner".into());
        extreme.scheduled_at_unix = i64::MAX - 10;
        extreme.id = format!("rules-reminder@{}", i64::MAX - 10);
        let mut s2 = Schedule::import_state(ScheduleState {
            rules: vec![],
            occurrences: vec![extreme],
        })
        .unwrap();
        let _ = s2.propose_due(i64::MAX);
        let rec = Recurrence::Interval { start_unix: i64::MIN, interval_secs: 60 };
        let _ = rec.next_slot(i64::MAX, 60);
        let rec = Recurrence::Daily { start_unix: i64::MAX - 10, minute_of_day_utc: 1439 };
        let _ = rec.next_slot(i64::MAX - 10, 60);
        let rec = Recurrence::Weekly {
            start_unix: i64::MAX - 10,
            weekday_utc: 6,
            minute_of_day_utc: 1439,
        };
        let _ = rec.next_slot(i64::MAX - 10, 60);
    }
}
