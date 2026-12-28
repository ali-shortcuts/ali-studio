//! Automation engine and the evidence-based Reporting Center.
//!
//! Automation rules (keyword / link / flood / spam-score) can warn or
//! delete automatically in the owner's own chats, but anything
//! destructive (restrict/ban) is only ever *proposed* into the human
//! review queue; executing it needs a [`HumanConfirmation`]. Dry-run
//! mode evaluates everything and applies nothing.
//!
//! The Reporting Center prepares genuine, evidence-based reports about
//! scammers for Telegram's official report flow. It never mass-reports,
//! never files fake reports, and never promises a ban: whether an
//! account is shut down is Telegram's decision.

use crate::antispam::{score_message, ScoreContext, SpamScore};
use crate::model::{redact_token_like, HumanConfirmation, Message, ModerationAction};
use serde::{Deserialize, Serialize};

// ---------------------------------------------------------------------------
// Automation rules
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Trigger {
    /// Message contains any of these words/phrases (case-insensitive;
    /// Persian keywords are data and match as substrings).
    Keyword(Vec<String>),
    /// Message contains at least this many links.
    LinkCount(u32),
    /// Sender posted at least this many messages in the last minute.
    Flood(u32),
    /// Anti-spam/anti-scam score at or above this value.
    SpamScoreAtLeast(u32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleAction {
    /// Post a warning in the chat (counted; escalation is a rule too).
    Warn,
    /// Delete the offending message.
    Delete,
    /// Propose a restriction into the human review queue.
    ProposeRestrict,
    /// Propose a ban into the human review queue.
    ProposeBan,
    /// Queue for human review with no proposed action.
    QueueReview,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Rule {
    pub id: String,
    pub chat_id: i64,
    pub trigger: Trigger,
    pub action: RuleAction,
    pub enabled: bool,
}


/// Most rules one engine may hold (bounded configuration surface).
pub const MAX_RULES: usize = 200;
/// Most keywords one keyword rule may hold.
pub const MAX_KEYWORDS_PER_RULE: usize = 64;
/// Most (chat, sender) warning counters tracked. Past the cap the
/// lowest counter is evicted for a new sender, so a flood of
/// distinct warned senders cannot grow the map without bound.
pub const MAX_TRACKED_WARNING_SENDERS: usize = 10_000;

impl Rule {
    /// Wave-16 fail-safe validation. An invalid rule is *skipped* by
    /// `evaluate`/`explain` instead of matching everything: a
    /// `LinkCount(0)` / `Flood(0)` / `SpamScoreAtLeast(0)` rule or an
    /// empty keyword list must never warn/delete/propose against
    /// every member. Problems are English and never echo a keyword
    /// (a keyword could itself be a pasted secret).
    pub fn validate(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.id.trim().is_empty() || self.id.len() > 64 {
            out.push("rule id must be 1..=64 characters".to_string());
        }
        if self.id.chars().any(|c| c.is_control()) || redact_token_like(&self.id) != self.id {
            out.push("rule id must not contain control characters or a bot token".to_string());
        }
        if self.chat_id == 0 {
            out.push("rule chat_id must be a real chat id, not 0".to_string());
        }
        match &self.trigger {
            Trigger::Keyword(words) => {
                // Any blank keyword invalidates the rule: a lone
                // " " beside a real keyword would otherwise match
                // every message containing a space.
                if words.is_empty() || words.iter().any(|w| w.trim().is_empty()) {
                    out.push("keyword rule needs at least one non-empty keyword".to_string());
                }
                if words.len() > MAX_KEYWORDS_PER_RULE {
                    out.push(format!("keyword rule holds more than {MAX_KEYWORDS_PER_RULE} keywords"));
                }
                if words.iter().any(|w| w.chars().count() > 128) {
                    out.push("a keyword is longer than 128 characters".to_string());
                }
                if words.iter().any(|w| redact_token_like(w) != *w) {
                    out.push("a keyword looks like a bot token; secrets never belong in rules".to_string());
                }
            }
            Trigger::LinkCount(0) => out.push("link-count threshold must be at least 1".to_string()),
            Trigger::Flood(0) => out.push("flood threshold must be at least 1".to_string()),
            Trigger::SpamScoreAtLeast(0) => {
                out.push("spam-score threshold must be at least 1".to_string())
            }
            Trigger::SpamScoreAtLeast(n) if *n > 100 => {
                out.push("spam-score threshold must be at most 100 (the score range)".to_string())
            }
            _ => {}
        }
        out
    }
    pub fn is_valid(&self) -> bool { self.validate().is_empty() }
}

impl Rule {
    fn matches(&self, message: &Message, ctx: &ScoreContext, score: &SpamScore) -> bool {
        if !self.enabled || message.chat.id != self.chat_id || !self.is_valid() {
            return false;
        }
        match &self.trigger {
            Trigger::Keyword(words) => {
                // Plain substring alone is trivially evaded by
                // spacing, punctuation, leetspeak, look-alike
                // letters or letter-stretching; match through the
                // same normalization antispam/reporting use, so a
                // keyword rule and the scorers cannot disagree.
                // A punctuation-only keyword normalizes to empty
                // and keeps plain matching only (an empty needle
                // would match every message).
                let lower = message.body().to_lowercase();
                let normalized = crate::antispam::normalize_scam_text(message.body());
                let collapsed = crate::antispam::collapse_repeats(&normalized);
                words.iter().any(|w| {
                    let w = w.trim();
                    !w.is_empty()
                        && (lower.contains(&w.to_lowercase())
                            || crate::antispam::scam_phrase_matches(
                                &normalized, &collapsed, w,
                            ))
                })
            }
            Trigger::LinkCount(min) => {
                let raw = message.body().to_lowercase();
                let raw_urls = raw.matches("http://").count() + raw.matches("https://").count();
                message.link_count().max(raw_urls) as u32 >= *min
            }
            Trigger::Flood(min) => ctx.sender_messages_last_minute >= *min,
            Trigger::SpamScoreAtLeast(min) => score.value >= *min,
        }
    }
}

/// What the engine decided for one message. In dry-run every variant is
/// reported as `would_*` and nothing is executed or queued as approved.
///
/// Wave 21: [`Decision::WouldQueueForReview`] is the preview-only
/// form ([`AutomationEngine::preview`]): a dry-run preview queues
/// nothing, so it must never report `QueuedForReview` or a pending
/// count the persistent review list will not show. A live ingestion
/// run still queues proposals for a human even in dry-run (dry-run
/// there means warn/delete are not executed), and reports the real
/// `QueuedForReview` with its journaled id.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    NoMatch,
    Warn { chat_id: i64, user_id: i64, rule_id: String },
    Delete { chat_id: i64, message_id: i64, rule_id: String },
    QueuedForReview { review_id: u64, rule_id: String },
    WouldQueueForReview { rule_id: String },
}

impl Decision {
    /// True only when an item really entered the review queue.
    pub fn is_queued(&self) -> bool {
        matches!(self, Decision::QueuedForReview { .. })
    }
    /// True for the preview-only would-queue outcome.
    pub fn would_queue(&self) -> bool {
        matches!(self, Decision::WouldQueueForReview { .. })
    }
    /// One-line English wording that cannot be misread as applied
    /// or queued when it was only previewed.
    pub fn summary_en(&self, dry_run: bool) -> String {
        match self {
            Decision::NoMatch => {
                "No rule matched; nothing was applied or queued.".to_string()
            }
            Decision::Warn { rule_id, .. } if dry_run => format!(
                "Dry-run preview: rule {rule_id} would warn the sender; \
                 no warning was sent or counted."
            ),
            Decision::Warn { rule_id, .. } => {
                format!("Rule {rule_id} warned the sender.")
            }
            Decision::Delete { rule_id, .. } if dry_run => format!(
                "Dry-run preview: rule {rule_id} would delete the message; \
                 nothing was deleted."
            ),
            Decision::Delete { rule_id, .. } => {
                format!("Rule {rule_id} deleted the message.")
            }
            Decision::QueuedForReview { review_id, rule_id } => format!(
                "Rule {rule_id} queued review item {review_id} for a human; \
                 nothing was auto-applied."
            ),
            Decision::WouldQueueForReview { rule_id } => format!(
                "Dry-run preview: rule {rule_id} would queue this for human \
                 review in a live ingestion run; this preview queued \
                 nothing, so the review list will not show it."
            ),
        }
    }
}

/// One item awaiting a human decision. Carries ids and signal codes
/// only — never message text.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReviewItem {
    pub id: u64,
    pub chat_id: i64,
    pub message_id: i64,
    pub user_id: i64,
    pub rule_id: String,
    pub proposed: Option<ModerationAction>,
    pub spam_score: u32,
    pub signal_codes: Vec<String>,
    pub created_at: i64,
    pub status: ReviewStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewStatus {
    Pending,
    Approved,
    Rejected,
}

/// Human review queue. Approving a destructive proposal returns the
/// action plus a confirmation bound to it, ready for
/// `BotApi::moderate`; rejecting simply closes the item.
#[derive(Clone)]
pub struct ReviewQueue {
    items: Vec<ReviewItem>,
    next_id: u64,
}

impl Default for ReviewQueue {
    fn default() -> Self {
        ReviewQueue::new()
    }
}

impl ReviewQueue {
    pub fn new() -> ReviewQueue {
        ReviewQueue { items: Vec::new(), next_id: 1 }
    }
    pub fn pending(&self) -> Vec<&ReviewItem> {
        self.items.iter().filter(|i| i.status == ReviewStatus::Pending).collect()
    }
    pub fn get(&self, id: u64) -> Option<&ReviewItem> {
        self.items.iter().find(|i| i.id == id)
    }
    /// All items (pending and decided), for ingestion journal snapshots.
    pub fn items(&self) -> &[ReviewItem] {
        &self.items
    }
    pub fn next_id(&self) -> u64 {
        self.next_id
    }
    /// Restore queue state rebuilt from the ingestion journal/snapshot.
    pub fn restore(&mut self, items: Vec<ReviewItem>, next_id: u64) {
        self.next_id = next_id.max(items.iter().map(|i| i.id.saturating_add(1)).max().unwrap_or(1)).max(1);
        self.items = items;
    }
    /// Insert one already-journaled item during replay/apply. Returns
    /// false when an item with this id already exists (no duplicate).
    pub fn restore_item(&mut self, item: ReviewItem) -> bool {
        if self.items.iter().any(|i| i.id == item.id) {
            return false;
        }
        self.next_id = self.next_id.max(item.id.saturating_add(1));
        self.items.push(item);
        true
    }
    fn push(&mut self, mut item: ReviewItem) -> u64 {
        item.id = self.next_id.max(1);
        self.next_id = item.id.saturating_add(1);
        let id = item.id;
        self.items.push(item);
        id
    }

    /// Wave-16 queue aging/stats for the review dashboard. Ages are
    /// seconds against the caller's clock; future-dated items age 0.
    pub fn stats(&self, now: i64) -> ReviewQueueStats {
        let mut st = ReviewQueueStats::default();
        for i in &self.items {
            match i.status {
                ReviewStatus::Pending => {
                    st.pending += 1;
                    let age = now.saturating_sub(i.created_at).max(0);
                    st.oldest_pending_age_secs = st.oldest_pending_age_secs.max(age);
                    if age > 86_400 { st.pending_over_24h += 1; }
                    match i.proposed {
                        Some(ModerationAction::Ban { .. }) => st.pending_propose_ban += 1,
                        Some(ModerationAction::Restrict { .. }) => st.pending_propose_restrict += 1,
                        _ => st.pending_review_only += 1,
                    }
                }
                ReviewStatus::Approved => st.approved += 1,
                ReviewStatus::Rejected => st.rejected += 1,
            }
        }
        st
    }
    /// Ids of pending items older than `secs`, oldest first.
    pub fn pending_older_than(&self, now: i64, secs: i64) -> Vec<u64> {
        let mut v: Vec<&ReviewItem> = self.items.iter()
            .filter(|i| i.status == ReviewStatus::Pending && now.saturating_sub(i.created_at) > secs)
            .collect();
        v.sort_by_key(|i| i.created_at);
        v.iter().map(|i| i.id).collect()
    }
    /// Bound decided-item history: keep the newest `keep` decided
    /// items, never drop a pending one. Returns how many were pruned.
    pub fn prune_decided(&mut self, keep: usize) -> usize {
        let decided: Vec<u64> = self.items.iter()
            .filter(|i| i.status != ReviewStatus::Pending).map(|i| i.id).collect();
        if decided.len() <= keep { return 0; }
        let drop_ids: std::collections::HashSet<u64> =
            decided[..decided.len() - keep].iter().copied().collect();
        let before = self.items.len();
        self.items.retain(|i| !drop_ids.contains(&i.id));
        before - self.items.len()
    }
    /// Approve a pending item. For destructive proposals the caller
    /// (the human at the UI) gets back the action and its bound
    /// confirmation; nothing is executed here.
    pub fn approve(
        &mut self,
        id: u64,
        approved_by: &str,
        now: i64,
    ) -> Result<Option<(ModerationAction, HumanConfirmation)>, String> {
        if approved_by.trim().is_empty() || approved_by.chars().count() > 128 {
            return Err("approver identity must be a non-empty name".to_string());
        }
        let item = self
            .items
            .iter_mut()
            .find(|i| i.id == id)
            .ok_or_else(|| format!("review item {id} not found"))?;
        if item.status != ReviewStatus::Pending {
            return Err(format!("review item {id} is not pending"));
        }
        // A restored/crafted item whose proposal targets a different
        // chat/user than the item itself must never be approved as if
        // it were the proposal the human reviewed.
        if let Some(action) = item.proposed {
            if action.chat_id() != item.chat_id || action.user_id() != item.user_id {
                return Err(format!(
                    "review item {id} proposal does not match its chat/user; refusing to approve"
                ));
            }
        }
        item.status = ReviewStatus::Approved;
        Ok(item
            .proposed
            .map(|action| (action, HumanConfirmation::confirm(action, approved_by, now))))
    }
    pub fn reject(&mut self, id: u64) -> Result<(), String> {
        let item = self
            .items
            .iter_mut()
            .find(|i| i.id == id)
            .ok_or_else(|| format!("review item {id} not found"))?;
        if item.status != ReviewStatus::Pending {
            return Err(format!("review item {id} is not pending"));
        }
        item.status = ReviewStatus::Rejected;
        Ok(())
    }
}


/// Wave-16 review-queue counters (ids/counts only).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewQueueStats {
    pub pending: u64,
    pub approved: u64,
    pub rejected: u64,
    pub pending_propose_ban: u64,
    pub pending_propose_restrict: u64,
    pub pending_review_only: u64,
    pub oldest_pending_age_secs: i64,
    pub pending_over_24h: u64,
}

/// Wave-16 pure rule explanation: what *would* happen to one
/// message, with no state mutated (no warning counted, nothing
/// queued). Rule ids and signal codes only — never message text or
/// keyword values.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RuleExplanation {
    pub spam_score: u32,
    pub signal_codes: Vec<String>,
    /// Every enabled, valid rule for this chat that matches.
    pub matched_rule_ids: Vec<String>,
    /// The first matching rule, which is the one `evaluate` applies.
    pub chosen_rule_id: Option<String>,
    pub would_action_en: String,
    pub dry_run: bool,
    /// Enabled rules for this chat skipped as invalid (fail-safe).
    pub invalid_rule_ids: Vec<String>,
    /// Warnings this sender already has in this chat.
    pub sender_warnings: u32,
    /// True when one more warning would reach the escalation
    /// threshold and propose a restriction for human review.
    pub next_warning_escalates: bool,
}

/// The rule engine for one deployment (all managed chats).
pub struct AutomationEngine {
    pub rules: Vec<Rule>,
    pub dry_run: bool,
    /// Wave-16 warn escalation: every Nth warning for the same
    /// sender in the same chat also queues a *proposed* restriction
    /// for human review (never an automatic restriction). 0 = off
    /// (the default, so existing behaviour is unchanged).
    pub warn_escalation_threshold: u32,
    pub queue: ReviewQueue,
    /// Warnings issued per (chat, user), for escalation rules/UI.
    warnings: std::collections::HashMap<(i64, i64), u32>,
}

impl Clone for AutomationEngine {
    fn clone(&self) -> Self {
        AutomationEngine {
            rules: self.rules.clone(),
            dry_run: self.dry_run,
            warn_escalation_threshold: self.warn_escalation_threshold,
            queue: self.queue.clone(),
            warnings: self.warnings.clone(),
        }
    }
}

impl AutomationEngine {
    pub fn new(rules: Vec<Rule>, dry_run: bool) -> AutomationEngine {
        AutomationEngine { rules, dry_run, warn_escalation_threshold: 0, queue: ReviewQueue::new(), warnings: Default::default() }
    }

    pub fn warning_count(&self, chat_id: i64, user_id: i64) -> u32 {
        self.warnings.get(&(chat_id, user_id)).copied().unwrap_or(0)
    }

    /// Warning counters for ingestion journal snapshots: (chat, user, n).
    pub fn warnings_snapshot(&self) -> Vec<(i64, i64, u32)> {
        let mut out: Vec<(i64, i64, u32)> =
            self.warnings.iter().map(|((c, u), n)| (*c, *u, *n)).collect();
        out.sort_unstable();
        out
    }

    /// Restore queue + warnings rebuilt from the ingestion journal.
    /// Rules and dry-run stay caller configuration, never persisted state.
    pub fn restore_state(
        &mut self,
        items: Vec<ReviewItem>,
        next_id: u64,
        warnings: Vec<(i64, i64, u32)>,
    ) {
        self.queue.restore(items, next_id);
        // Saved state is untrusted: keep the highest counters.
        let mut warnings = warnings;
        warnings.sort_by(|a, b| b.2.cmp(&a.2).then(a.0.cmp(&b.0)).then(a.1.cmp(&b.1)));
        warnings.dedup_by_key(|w| (w.0, w.1));
        warnings.truncate(MAX_TRACKED_WARNING_SENDERS);
        self.warnings = warnings.into_iter().map(|(c, u, n)| ((c, u), n)).collect();
    }

    /// Make room for one new warning counter, evicting the lowest
    /// existing counter (deterministic tie-break) at the cap.
    fn make_warning_room(&mut self, key: (i64, i64)) {
        if self.warnings.contains_key(&key)
            || self.warnings.len() < MAX_TRACKED_WARNING_SENDERS
        {
            return;
        }
        if let Some(victim) = self
            .warnings
            .iter()
            .min_by(|a, b| a.1.cmp(b.1).then(b.0.cmp(a.0)))
            .map(|(k, _)| *k)
        {
            self.warnings.remove(&victim);
        }
    }

    /// Count one journaled warning during replay (live path counts via
    /// `evaluate`; replay must not re-evaluate rules).
    pub fn record_warning(&mut self, chat_id: i64, user_id: i64) {
        self.make_warning_room((chat_id, user_id));
        let e = self.warnings.entry((chat_id, user_id)).or_default();
        *e = e.saturating_add(1);
    }


    /// Wave-16 whole-engine validation: per-rule problems plus
    /// duplicate (chat, id) pairs and the rule-count bound. The same
    /// rule id in *different* chats is legitimate (the CLI builds
    /// one rule set per registered chat).
    pub fn validate_rules(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.rules.len() > MAX_RULES {
            out.push(format!("more than {MAX_RULES} rules configured"));
        }
        let mut seen = std::collections::HashSet::new();
        for r in &self.rules {
            for problem in r.validate() {
                out.push(format!("rule {} (chat {}): {problem}", redact_token_like(&r.id), r.chat_id));
            }
            if !seen.insert((r.chat_id, r.id.clone())) {
                out.push(format!("duplicate rule id {} for chat {}", redact_token_like(&r.id), r.chat_id));
            }
        }
        out
    }

    /// Wave-16 pure explanation of one message against the rules:
    /// every match, the chosen one, invalid rules skipped, and
    /// whether the next warning would escalate. Mutates nothing, so
    /// the owner can preview a rule set before enabling it.
    pub fn explain(&self, message: &Message, ctx: &ScoreContext) -> RuleExplanation {
        let score = score_message(message, ctx);
        let mut matched = Vec::new();
        let mut invalid = Vec::new();
        let mut chosen: Option<&Rule> = None;
        for r in &self.rules {
            if !r.enabled || r.chat_id != message.chat.id { continue; }
            if !r.is_valid() { invalid.push(r.id.clone()); continue; }
            if r.matches(message, ctx, &score) {
                matched.push(r.id.clone());
                if chosen.is_none() { chosen = Some(r); }
            }
        }
        let sender_warnings = message.from.as_ref()
            .map(|u| self.warning_count(message.chat.id, u.id)).unwrap_or(0);
        let would_action_en = match chosen {
            None => "No rule matches; nothing would happen.".to_string(),
            Some(r) => {
                let verb = match r.action {
                    RuleAction::Warn => "warn the sender",
                    RuleAction::Delete => "delete the message",
                    RuleAction::ProposeRestrict => "propose a restriction for human review",
                    RuleAction::ProposeBan => "propose a ban for human review",
                    RuleAction::QueueReview => "queue the message for human review",
                };
                if self.dry_run {
                    format!(
                        "Dry-run preview: rule {} would {verb} in a live run; \
                         this preview applies and queues nothing, so the \
                         review list will not show it.",
                        r.id
                    )
                } else {
                    format!("Rule {} would {verb}.", r.id)
                }
            }
        };
        RuleExplanation {
            spam_score: score.value,
            signal_codes: score.signals.iter().map(|s| s.code.to_string()).collect(),
            matched_rule_ids: matched,
            chosen_rule_id: chosen.map(|r| r.id.clone()),
            would_action_en,
            dry_run: self.dry_run,
            invalid_rule_ids: invalid,
            sender_warnings,
            next_warning_escalates: self.warn_escalation_threshold > 0
                && matches!(chosen.map(|r| r.action), Some(RuleAction::Warn))
                && sender_warnings.saturating_add(1) % self.warn_escalation_threshold == 0,
        }
    }

    /// Evaluate one message. Returns the decision and the spam score
    /// (for flagging). In dry-run, `Warn`/`Delete` decisions are still
    /// returned so the owner can preview, but no warning is counted and
    /// review items are queued as proposals only — the caller must not
    /// execute `Warn`/`Delete` when `self.dry_run` is true.
    pub fn evaluate(&mut self, message: &Message, ctx: &ScoreContext, now: i64) -> (Decision, SpamScore) {
        let score = score_message(message, ctx);
        let Some(user_id) = message.from.as_ref().map(|u| u.id) else {
            return (Decision::NoMatch, score);
        };
        let matched = self
            .rules
            .iter()
            .find(|r| r.matches(message, ctx, &score))
            .map(|r| (r.id.clone(), r.action));
        let Some((rule_id, action)) = matched else {
            return (Decision::NoMatch, score);
        };
        let decision = match action {
            RuleAction::Warn => {
                if !self.dry_run {
                    let count = {
                        self.make_warning_room((message.chat.id, user_id));
                        let e = self.warnings.entry((message.chat.id, user_id)).or_default();
                        *e = e.saturating_add(1);
                        *e
                    };
                    // Wave-16 escalation: every Nth warning proposes
                    // (never applies) a restriction, at most one
                    // pending escalation per chat+sender, so a flood
                    // cannot bury the reviewer. Human decides.
                    let threshold = self.warn_escalation_threshold;
                    if threshold > 0 && count % threshold == 0 {
                        let esc_rule = format!("{rule_id}:escalation");
                        let already = self.queue.pending().iter().any(|i| {
                            i.chat_id == message.chat.id && i.user_id == user_id
                                && i.rule_id == esc_rule
                        });
                        if !already {
                            self.queue.push(ReviewItem {
                                id: 0,
                                chat_id: message.chat.id,
                                message_id: message.message_id,
                                user_id,
                                rule_id: esc_rule,
                                proposed: Some(ModerationAction::Restrict {
                                    chat_id: message.chat.id,
                                    user_id,
                                    until_date: now.saturating_add(86_400),
                                }),
                                spam_score: score.value,
                                signal_codes: score.signals.iter()
                                    .map(|s| s.code.to_string()).collect(),
                                created_at: now,
                                status: ReviewStatus::Pending,
                            });
                        }
                    }
                }
                Decision::Warn { chat_id: message.chat.id, user_id, rule_id }
            }
            RuleAction::Delete => Decision::Delete {
                chat_id: message.chat.id,
                message_id: message.message_id,
                rule_id,
            },
            RuleAction::ProposeRestrict | RuleAction::ProposeBan | RuleAction::QueueReview => {
                let proposed = match action {
                    RuleAction::ProposeRestrict => Some(ModerationAction::Restrict {
                        chat_id: message.chat.id,
                        user_id,
                        until_date: now.saturating_add(86_400),
                    }),
                    RuleAction::ProposeBan => Some(ModerationAction::Ban {
                        chat_id: message.chat.id,
                        user_id,
                        until_date: 0,
                    }),
                    _ => None,
                };
                let review_id = self.queue.push(ReviewItem {
                    id: 0,
                    chat_id: message.chat.id,
                    message_id: message.message_id,
                    user_id,
                    rule_id: rule_id.clone(),
                    proposed,
                    spam_score: score.value,
                    signal_codes: score.signals.iter().map(|s| s.code.to_string()).collect(),
                    created_at: now,
                    status: ReviewStatus::Pending,
                });
                Decision::QueuedForReview { review_id, rule_id }
            }
        };
        (decision, score)
    }

    /// Wave-21 dry-run preview: exactly what `evaluate` would
    /// decide, with zero state change — no warning counted, nothing
    /// queued. Queue outcomes come back as
    /// [`Decision::WouldQueueForReview`], never `QueuedForReview`,
    /// so a preview cannot claim a pending item the persistent
    /// review list will not show.
    pub fn preview(
        &self,
        message: &Message,
        ctx: &ScoreContext,
        now: i64,
    ) -> (Decision, SpamScore) {
        let mut clone = self.clone();
        clone.dry_run = true;
        let (decision, score) = clone.evaluate(message, ctx, now);
        let decision = match decision {
            Decision::QueuedForReview { rule_id, .. } => {
                Decision::WouldQueueForReview { rule_id }
            }
            other => other,
        };
        (decision, score)
    }

    /// JSON shape for the automation dry-run command: applied and
    /// queued are explicit booleans, `review_queue_pending` is the
    /// real (unchanged) queue, and the wording says a preview item
    /// will not appear in the review list.
    pub fn preview_json(
        &self,
        message: &Message,
        ctx: &ScoreContext,
        now: i64,
    ) -> serde_json::Value {
        let explanation = self.explain(message, ctx);
        let (decision, score) = self.preview(message, ctx, now);
        serde_json::json!({
            "dry_run": true,
            "applied": false,
            "queued": false,
            "would_queue": decision.would_queue(),
            "decision": decision,
            "decision_wording_en": decision.summary_en(true),
            "spam_score": score.value,
            "spam_band": score.band(),
            "spam_summary_en": score.summary_en(),
            "spam_signals": score.signals.iter().map(|s| serde_json::json!({
                "code": s.code, "points": s.points, "note": s.note,
            })).collect::<Vec<_>>(),
            "review_queue_pending": self.queue.pending().len(),
            "rule_validation_problems": self.validate_rules(),
            "explanation": explanation,
            "note": "dry-run preview only: nothing was warned, deleted, queued, \
                     reported or sent, and the review list will not show this \
                     preview; destructive actions are only ever proposed for \
                     human review in a live ingestion run",
        })
    }
}

// ---------------------------------------------------------------------------
// Reporting Center (evidence-based; Telegram decides)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReportTargetType {
    Username,
    Link,
    Chat,
    User,
    Bot,
    Channel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReportCategory {
    ScamFraud,
    Impersonation,
    Spam,
    Harassment,
    Violence,
    Pornography,
    Copyright,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReportStatus {
    Draft,
    Ready,
    Submitted,
    UnderReview,
    ActionTaken,
    Rejected,
}

impl ReportStatus {
    /// Allowed transitions; anything else is rejected so the history
    /// stays truthful.
    pub fn can_transition_to(self, next: ReportStatus) -> bool {
        use ReportStatus::*;
        matches!(
            (self, next),
            (Draft, Ready)
                | (Ready, Draft)
                | (Ready, Submitted)
                | (Submitted, UnderReview)
                | (Submitted, ActionTaken)
                | (Submitted, Rejected)
                | (UnderReview, ActionTaken)
                | (UnderReview, Rejected)
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceKind {
    MessageLink,
    Quote,
    Note,
    Timestamp,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EvidenceItem {
    pub kind: EvidenceKind,
    /// Link, quoted text (data, any language), or note.
    pub content: String,
    pub observed_at: i64,
}

/// One genuine report about a scammer/abusive account, prepared for
/// Telegram's official in-app Report flow / abuse channels.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Report {
    pub id: u64,
    pub target_type: ReportTargetType,
    pub target_value: String,
    pub category: ReportCategory,
    /// Exact category name when `category` is `Other`.
    pub category_detail: Option<String>,
    pub title: String,
    pub description: String,
    pub evidence: Vec<EvidenceItem>,
    pub status: ReportStatus,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Normalize a target for duplicate detection: strip `https://t.me/`
/// and `@`, lowercase.
pub fn normalize_target(value: &str) -> String {
    let v = value.trim().to_lowercase();
    let v = v
        .strip_prefix("https://t.me/")
        .or_else(|| v.strip_prefix("http://t.me/"))
        .or_else(|| v.strip_prefix("t.me/"))
        .unwrap_or(&v);
    v.strip_prefix('@').unwrap_or(v).trim_end_matches('/').to_string()
}

/// In-memory Reporting Center store (persistence belongs to the unified
/// tool's store; this is the validated domain logic).
pub struct ReportingCenter {
    reports: Vec<Report>,
    next_id: u64,
}

impl Default for ReportingCenter {
    fn default() -> Self {
        ReportingCenter::new()
    }
}

impl ReportingCenter {
    pub fn new() -> ReportingCenter {
        ReportingCenter { reports: Vec::new(), next_id: 1 }
    }

    /// Existing reports about the same normalized target (duplicate
    /// warning before creating/submitting another).
    pub fn duplicates_of(&self, target_value: &str) -> Vec<u64> {
        let norm = normalize_target(target_value);
        self.reports
            .iter()
            .filter(|r| normalize_target(&r.target_value) == norm)
            .map(|r| r.id)
            .collect()
    }

    #[allow(clippy::too_many_arguments)]
    pub fn create(
        &mut self,
        target_type: ReportTargetType,
        target_value: impl Into<String>,
        category: ReportCategory,
        category_detail: Option<String>,
        title: impl Into<String>,
        description: impl Into<String>,
        now: i64,
    ) -> Result<u64, String> {
        let target_value = target_value.into();
        if normalize_target(&target_value).is_empty() {
            return Err("report target must not be empty".to_string());
        }
        if category == ReportCategory::Other
            && category_detail.as_deref().map(str::trim).unwrap_or("").is_empty()
        {
            return Err("category Other must name the exact genuine category".to_string());
        }
        let title = title.into();
        let description = description.into();
        if target_value.chars().count() > 512
            || category_detail.as_deref().map(|d| d.chars().count() > 200).unwrap_or(false)
            || title.chars().count() > 500 || description.chars().count() > 10_000 {
            return Err("report title or description is too long".to_string());
        }
        let id = self.next_id.max(1);
        self.next_id = id.saturating_add(1);
        // Token-shaped text is redacted on the way in, exactly like
        // evidence bundles: it must never reach storage or exports.
        self.reports.push(Report {
            id,
            target_type,
            target_value: redact_token_like(&target_value),
            category,
            category_detail: category_detail.map(|d| redact_token_like(&d)),
            title: redact_token_like(&title),
            description: redact_token_like(&description),
            evidence: Vec::new(),
            status: ReportStatus::Draft,
            created_at: now,
            updated_at: now,
        });
        Ok(id)
    }

    pub fn get(&self, id: u64) -> Option<&Report> {
        self.reports.iter().find(|r| r.id == id)
    }

    pub fn add_evidence(&mut self, id: u64, item: EvidenceItem, now: i64) -> Result<(), String> {
        let report = self
            .reports
            .iter_mut()
            .find(|r| r.id == id)
            .ok_or_else(|| format!("report {id} not found"))?;
        if item.content.trim().is_empty() {
            return Err("evidence content must not be empty".to_string());
        }
        if item.content.chars().count() > 4096 || report.evidence.len() >= 200 {
            return Err("evidence item is too long or the bundle is full".to_string());
        }
        // Once submitted, the bundle Telegram received is fixed;
        // late evidence belongs in a new draft, not this record.
        if !matches!(report.status, ReportStatus::Draft | ReportStatus::Ready) {
            return Err("evidence can only be added before submission".to_string());
        }
        let mut item = item;
        item.content = redact_token_like(&item.content);
        report.evidence.push(item);
        report.updated_at = now;
        Ok(())
    }

    pub fn set_status(&mut self, id: u64, next: ReportStatus, now: i64) -> Result<(), String> {
        let report = self
            .reports
            .iter_mut()
            .find(|r| r.id == id)
            .ok_or_else(|| format!("report {id} not found"))?;
        if !report.status.can_transition_to(next) {
            return Err(format!(
                "invalid report status transition {:?} -> {:?}",
                report.status, next
            ));
        }
        if next == ReportStatus::Ready && report.evidence.is_empty() {
            return Err("a report needs at least one evidence item before it is ready".to_string());
        }
        report.status = next;
        report.updated_at = now;
        Ok(())
    }

    /// Export the evidence bundle as JSON + Markdown, ready to attach
    /// to Telegram's official report flow. Includes the honest notice:
    /// Telegram decides; no ban is guaranteed.
    pub fn export_bundle(&self, id: u64) -> Result<(String, String), String> {
        let report = self.get(id).ok_or_else(|| format!("report {id} not found"))?;
        let json = serde_json::to_string_pretty(report)
            .map_err(|e| format!("export failed: {e}"))?;
        let mut md = String::new();
        md.push_str(&format!("# Telegram abuse report: {}\n\n", report.title));
        md.push_str(&format!("- Target: {} ({:?})\n", report.target_value, report.target_type));
        md.push_str(&format!("- Category: {:?}", report.category));
        if let Some(detail) = &report.category_detail {
            md.push_str(&format!(" ({detail})"));
        }
        md.push_str(&format!("\n- Status: {:?}\n\n## Description\n\n{}\n\n## Evidence\n\n",
            report.status, report.description));
        for (i, item) in report.evidence.iter().enumerate() {
            md.push_str(&format!(
                "{}. [{:?}] {} (observed_at {})\n",
                i + 1, item.kind, item.content, item.observed_at
            ));
        }
        md.push_str(&format!(
            "\n## Submission\n\n{}\nTelegram reviews the evidence and decides; \
             no ban is guaranteed. Never submit mass or fake reports.\n",
            submission_guidance(report.category)
        ));
        Ok((json, md))
    }
}

/// English submission guidance per category (official routes only).
pub fn submission_guidance(category: ReportCategory) -> &'static str {
    match category {
        ReportCategory::Copyright => {
            "Submit through Telegram's official in-app Report flow, or email dmca@telegram.org with ownership details and message links."
        }
        ReportCategory::ScamFraud | ReportCategory::Impersonation => {
            "Submit through Telegram's official in-app Report flow on the exact message/account, attaching this evidence bundle; abuse@telegram.org is the official abuse channel."
        }
        ReportCategory::Violence => {
            "Submit through Telegram's official in-app Report flow; for credible real-world threats also contact local authorities."
        }
        _ => {
            "Submit through Telegram's official in-app Report flow on the exact message/account, attaching this evidence bundle."
        }
    }
}

/// Guidance for the most serious category, which is never stored as
/// evidence copies: report immediately through official channels.
pub const CHILD_SAFETY_GUIDANCE: &str =
    "Child abuse: report in-app immediately and contact local authorities / a national hotline.      Store only the message link and a factual note; never download or copy the material.";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Chat, ChatType, User};

    fn msg(text: &str) -> Message {
        Message {
            message_id: 9,
            date: 1_700_000_000,
            chat: Chat {
                id: -1001,
                chat_type: ChatType::Supergroup,
                title: None,
                username: None,
                description: None,
                member_count: None,
            },
            from: Some(User {
                id: 42,
                is_bot: false,
                first_name: "A".into(),
                last_name: None,
                username: None,
                language_code: None,
            }),
            text: Some(text.to_string()),
            caption: None,
            entities: vec![],
            new_chat_members: vec![],
            left_chat_member: None,
            forward_origin: None,
            reply_to_message: None,
            ..Default::default()
        }
    }

    #[test]
    fn keyword_rule_warns_and_dry_run_counts_nothing() {
        let rules = vec![Rule {
            id: "no-ads".into(),
            chat_id: -1001,
            trigger: Trigger::Keyword(vec!["تبلیغ".into()]),
            action: RuleAction::Warn,
            enabled: true,
        }];
        let mut engine = AutomationEngine::new(rules.clone(), true);
        let (decision, _) = engine.evaluate(&msg("این یک تبلیغ است"), &ScoreContext::default(), 100);
        assert!(matches!(decision, Decision::Warn { .. }));
        assert_eq!(engine.warning_count(-1001, 42), 0, "dry-run must not count warnings");

        let mut engine = AutomationEngine::new(rules, false);
        engine.evaluate(&msg("تبلیغ"), &ScoreContext::default(), 100);
        assert_eq!(engine.warning_count(-1001, 42), 1);
        let (decision, _) = engine.evaluate(&msg("سلام"), &ScoreContext::default(), 100);
        assert_eq!(decision, Decision::NoMatch);
    }

    #[test]
    fn scam_score_proposes_ban_to_review_queue_only() {
        let rules = vec![Rule {
            id: "scam-ban".into(),
            chat_id: -1001,
            trigger: Trigger::SpamScoreAtLeast(40),
            action: RuleAction::ProposeBan,
            enabled: true,
        }];
        let mut engine = AutomationEngine::new(rules, false);
        let (decision, score) = engine.evaluate(
            &msg("guaranteed profit, double your money, send to wallet"),
            &ScoreContext::default(),
            1_700_000_000,
        );
        assert!(score.flagged());
        let Decision::QueuedForReview { review_id, .. } = decision else {
            panic!("expected queue decision, got {decision:?}");
        };
        // Nothing executed: only a pending proposal exists.
        assert_eq!(engine.queue.pending().len(), 1);
        let (action, confirmation) = engine
            .queue
            .approve(review_id, "owner", 1_700_000_100)
            .unwrap()
            .expect("destructive proposal");
        assert!(confirmation.authorizes(action));
        assert!(engine.queue.approve(review_id, "owner", 0).is_err(), "double approve rejected");
    }

    #[test]
    fn flood_rule_deletes_and_reject_closes_review() {
        let rules = vec![
            Rule {
                id: "flood".into(),
                chat_id: -1001,
                trigger: Trigger::Flood(10),
                action: RuleAction::Delete,
                enabled: true,
            },
            Rule {
                id: "links".into(),
                chat_id: -1001,
                trigger: Trigger::LinkCount(2),
                action: RuleAction::QueueReview,
                enabled: true,
            },
        ];
        let mut engine = AutomationEngine::new(rules, false);
        let ctx = ScoreContext { sender_messages_last_minute: 15, ..Default::default() };
        let (decision, _) = engine.evaluate(&msg("spam"), &ctx, 0);
        assert!(matches!(decision, Decision::Delete { message_id: 9, .. }));
        let (decision, _) = engine.evaluate(
            &msg("see https://a.example and https://b.example"),
            &ScoreContext::default(),
            0,
        );
        let Decision::QueuedForReview { review_id, .. } = decision else {
            panic!("{decision:?}")
        };
        engine.queue.reject(review_id).unwrap();
        assert!(engine.queue.pending().is_empty());
    }

    #[test]
    fn reporting_center_workflow_duplicates_and_export() {
        let mut center = ReportingCenter::new();
        let id = center
            .create(
                ReportTargetType::Username,
                "https://t.me/Scam_Account",
                ReportCategory::ScamFraud,
                None,
                "Investment scam",
                "Promises guaranteed profit and asks for wallet transfers.",
                100,
            )
            .unwrap();
        assert_eq!(center.duplicates_of("@scam_account"), vec![id]);
        // Cannot become ready without evidence; cannot skip states.
        assert!(center.set_status(id, ReportStatus::Ready, 101).is_err());
        assert!(center.set_status(id, ReportStatus::Submitted, 101).is_err());
        center
            .add_evidence(id, EvidenceItem {
                kind: EvidenceKind::MessageLink,
                content: "https://t.me/example_group/123".into(),
                observed_at: 100,
            }, 102)
            .unwrap();
        center.set_status(id, ReportStatus::Ready, 103).unwrap();
        center.set_status(id, ReportStatus::Submitted, 104).unwrap();
        center.set_status(id, ReportStatus::UnderReview, 105).unwrap();
        center.set_status(id, ReportStatus::ActionTaken, 106).unwrap();
        assert!(center.set_status(id, ReportStatus::Draft, 107).is_err());

        let (json, md) = center.export_bundle(id).unwrap();
        assert!(json.contains("scam_fraud"));
        assert!(md.contains("Telegram decides") || md.contains("Telegram reviews"));
        assert!(md.contains("no ban is guaranteed"));
        assert_eq!(normalize_target("https://t.me/@Foo/"), "foo");
    }

    #[test]
    fn wave16_invalid_rules_never_match_and_explain_is_pure() {
        let rules = vec![
            Rule { id: "bad-links".into(), chat_id: -1001,
                   trigger: Trigger::LinkCount(0), action: RuleAction::Delete, enabled: true },
            Rule { id: "bad-kw".into(), chat_id: -1001,
                   trigger: Trigger::Keyword(vec!["  ".into()]),
                   action: RuleAction::ProposeBan, enabled: true },
            Rule { id: "token-kw".into(), chat_id: -1001,
                   trigger: Trigger::Keyword(vec![
                       "123456789:AAEexampleTokenValue_1234567890abc".into()]),
                   action: RuleAction::Warn, enabled: true },
            Rule { id: "ok".into(), chat_id: -1001,
                   trigger: Trigger::Keyword(vec!["prize".into()]),
                   action: RuleAction::Warn, enabled: true },
            // Same id in another chat is legitimate, not a duplicate.
            Rule { id: "ok".into(), chat_id: -1002,
                   trigger: Trigger::Keyword(vec!["prize".into()]),
                   action: RuleAction::Warn, enabled: true },
        ];
        let mut engine = AutomationEngine::new(rules, false);
        let problems = engine.validate_rules();
        assert_eq!(problems.len(), 3, "{problems:?}");
        assert!(!problems.join(" ").contains("AAEexample"), "keyword never echoed");
        let ex = engine.explain(&msg("prize for you"), &ScoreContext::default());
        assert_eq!(ex.invalid_rule_ids.len(), 3);
        assert_eq!(ex.chosen_rule_id.as_deref(), Some("ok"));
        assert!(engine.queue.pending().is_empty() && engine.warning_count(-1001, 42) == 0);
        // A clean message matches nothing despite LinkCount(0) first.
        let (decision, _) = engine.evaluate(&msg("hello"), &ScoreContext::default(), 0);
        assert_eq!(decision, Decision::NoMatch);
    }

    #[test]
    fn wave16_warn_escalation_and_queue_stats_prune() {
        let mut engine = AutomationEngine::new(
            vec![Rule { id: "w".into(), chat_id: -1001,
                        trigger: Trigger::Keyword(vec!["prize".into()]),
                        action: RuleAction::Warn, enabled: true }],
            false,
        );
        engine.warn_escalation_threshold = 2;
        for i in 0..4 {
            let (decision, _) =
                engine.evaluate(&msg("prize"), &ScoreContext::default(), 1_000 + i);
            assert!(matches!(decision, Decision::Warn { .. }));
        }
        // Crossings at warnings 2 and 4, but one pending proposal max.
        assert_eq!(engine.queue.pending().len(), 1);
        assert_eq!(engine.queue.pending()[0].rule_id, "w:escalation");
        let stats = engine.queue.stats(1_000 + 90_000);
        assert_eq!(stats.pending, 1);
        assert_eq!(stats.pending_propose_restrict, 1);
        assert_eq!(stats.pending_over_24h, 1);
        assert_eq!(engine.queue.pending_older_than(1_000 + 90_000, 86_400).len(), 1);
        // Prune never drops pending; decided history is bounded.
        let id = engine.queue.pending()[0].id;
        assert_eq!(engine.queue.prune_decided(0), 0);
        engine.queue.reject(id).unwrap();
        assert_eq!(engine.queue.prune_decided(0), 1);
        assert!(engine.queue.items().is_empty());
        // Dry-run: no warnings counted, no escalation queued.
        let mut dry = AutomationEngine::new(engine.rules.clone(), true);
        dry.warn_escalation_threshold = 1;
        dry.evaluate(&msg("prize"), &ScoreContext::default(), 0);
        assert_eq!(dry.warning_count(-1001, 42), 0);
        assert!(dry.queue.pending().is_empty());
    }

    #[test]
    fn whitespace_keyword_never_matches_and_report_store_guards() {
        // A whitespace-only keyword beside a real one must not turn
        // the rule into "matches every message with a space".
        let rules = vec![Rule {
            id: "kw".into(), chat_id: -1001,
            trigger: Trigger::Keyword(vec!["prize".into(), " ".into()]),
            action: RuleAction::Delete, enabled: true,
        }];
        assert!(!rules[0].is_valid());
        let mut engine = AutomationEngine::new(rules, false);
        let (decision, _) = engine.evaluate(&msg("hello world"), &ScoreContext::default(), 0);
        assert_eq!(decision, Decision::NoMatch);
        // Reporting store: token-shaped text is redacted on the way
        // in, Other needs its exact category, and a submitted report
        // no longer accepts new evidence.
        let mut center = ReportingCenter::default();
        assert!(center.create(ReportTargetType::Username, "@suspect",
            ReportCategory::Other, None, "t", "d", 100).is_err());
        let id = center.create(ReportTargetType::Username, "@suspect",
            ReportCategory::ScamFraud, None,
            "leak 123456789:AAEexampleTokenValue_1234567890abc", "d", 100).unwrap();
        assert_eq!(id, 1, "default store ids start at 1");
        assert!(!center.get(id).unwrap().title.contains("AAEexample"));
        center.add_evidence(id, EvidenceItem {
            kind: EvidenceKind::Quote, content: "quote".into(), observed_at: 100,
        }, 101).unwrap();
        center.set_status(id, ReportStatus::Ready, 102).unwrap();
        center.set_status(id, ReportStatus::Submitted, 103).unwrap();
        assert!(center.add_evidence(id, EvidenceItem {
            kind: EvidenceKind::Quote, content: "late".into(), observed_at: 104,
        }, 104).is_err());
    }

    #[test]
    fn warning_counters_are_capped_and_keyword_evasion_matches() {
        let mut engine = AutomationEngine::new(vec![], true);
        for user in 0..(MAX_TRACKED_WARNING_SENDERS as i64 + 5) {
            engine.record_warning(-1001, user);
        }
        assert!(engine.warnings_snapshot().len() <= MAX_TRACKED_WARNING_SENDERS);
        // Keyword rules match through spacing/leetspeak/stretching.
        let rule = Rule {
            id: "kw".into(), chat_id: -1001,
            trigger: Trigger::Keyword(vec!["guaranteed profit".into()]),
            action: RuleAction::QueueReview, enabled: true,
        };
        let mut engine = AutomationEngine::new(vec![rule], true);
        for text in ["guaranteed-profit", "gu4ranteed pr0fit", "guaranteeeed profit"] {
            let (decision, _) = engine.evaluate(
                &msg(text), &ScoreContext::default(), 1_700_000_000);
            assert!(decision.is_queued() || decision.would_queue(),
                "{text} evaded the keyword rule: {decision:?}");
        }
    }
}
