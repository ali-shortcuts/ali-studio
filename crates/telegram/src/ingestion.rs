//! Telegram update ingestion (wave 11): long polling + webhook receiver
//! with exactly-once routing into analytics, anti-spam/automation and
//! the human-review queues (automation proposals, anti-scam flags, join
//! requests).
//!
//! ## Exactly-once and crash-safe commit ordering
//!
//! Every update is processed in this order, with no exceptions:
//!
//! 1. **Dedup check** against the persisted `update_id` set (plus a
//!    pruned-horizon watermark, see [`IngestConfig::dedup_retention`]).
//!    A replayed update is reported as a duplicate and routed *nowhere*
//!    a second time.
//! 2. **Classify + score + decide on clones.** Analytics contribution,
//!    anti-spam score, automation decision and any review-queue items
//!    are computed without mutating live state, into one
//!    [`IngestRecord`] (ids, counts, rule/signal codes only — never
//!    message text, never the bot token).
//! 3. **Journal commit.** The record is appended to the store and
//!    fsynced ([`FileStore`]). This is the commit point. If it fails,
//!    live state is untouched and the same update can be retried.
//! 4. **Apply** the record to live state through the exact same
//!    `apply_record` path used for crash-recovery replay, then advance
//!    the polling offset to `update_id + 1`.
//! 5. **Monitor events** (ids/counts/codes only) into the one unified
//!    monitor file. Monitor writes are lossy by design and never roll
//!    back a committed update.
//!
//! Consequences: a crash before step 3 loses only in-memory work and
//! Telegram redelivers (polling offset was never confirmed / webhook
//! got no 200), so the update is routed once after restart. A crash
//! after step 3 replays from the journal and the redelivered update is
//! deduped. The offset is only ever confirmed to Telegram by the next
//! `getUpdates` call, which happens after the journal commit.
//!
//! Human-review decisions (scam confirm/dismiss, automation
//! approve/reject, join-request resolution, member-count snapshots)
//! use the same journal-first ordering, so a decided item never
//! reappears as pending after a restart.
//!
//! ## Hard boundaries
//!
//! Lawful Bot API only, in chats where the owner's bot is admin.
//! Ingestion never bans, restricts, deletes, warns, reports, approves
//! or declines anything by itself: flags and proposals go to human
//! review queues, destructive actions still need a
//! [`crate::model::HumanConfirmation`], a report is a human-prepared
//! draft for Telegram's official flow, and whether an account is shut
//! down is Telegram's decision. No spam, forced member adding,
//! mass/fake reporting, artificial engagement, private scraping or
//! unban bypass exists here. The bot token comes only from
//! [`crate::model::TOKEN_ENV`]/secure config and the webhook secret
//! only from [`WEBHOOK_SECRET_ENV`]/secure config; neither is ever
//! logged, journaled or monitored. Shipped strings are English;
//! Persian/Pashto message content is data, scored in memory and never
//! stored in the journal or monitor.

use crate::analytics::{Analytics, AnalyticsState, RecordedEvent};
use crate::antispam::{score_message, text_fingerprint, ScoreContext};
use crate::automation::{AutomationEngine, Decision, ReviewItem as AutomationReviewItem};
use crate::bot_api::{verify_webhook_secret, ApiError, BackoffPolicy, BotApi, Transport};
use crate::model::{monitor_event, redact_token_like, Message, Update};
use crate::reporting::{
    flag_message, flag_score, ReviewItem as ScamReviewItem, ReviewQueue as ScamReviewQueue,
    FLAG_THRESHOLD,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use unified_core::bug_monitor::{BugEvent, Outcome};

/// Environment variable for the webhook secret token (the value passed
/// to `setWebhook` as `secret_token` and echoed back by Telegram in
/// the `X-Telegram-Bot-Api-Secret-Token` header). Never logged.
pub const WEBHOOK_SECRET_ENV: &str = "UNIFIED_TELEGRAM_WEBHOOK_SECRET";
/// Header Telegram sends the webhook secret in.
pub const WEBHOOK_SECRET_HEADER: &str = "X-Telegram-Bot-Api-Secret-Token";
/// Largest webhook body accepted. Real Bot API updates are far smaller;
/// anything bigger is rejected before parsing.
pub const MAX_WEBHOOK_BODY_BYTES: usize = 1_048_576;
/// Most entries in each sender-context map (recent senders, joined
/// senders, text fingerprints). Past the cap the stalest entry is
/// evicted, so distinct-sender floods cannot grow memory without
/// bound inside the scoring window.
pub const MAX_SENDER_CONTEXT_ENTRIES: usize = 8_192;
/// Most timestamps kept per sender/fingerprint (flood and
/// duplicate thresholds are capped at this in the options registry).
pub const MAX_CONTEXT_TIMESTAMPS: usize = 512;

// ---------------------------------------------------------------------------
// Configuration and small public types
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IngestConfig {
    /// How many processed `update_id`s are retained for dedup. Older
    /// ids fall behind a horizon watermark and are treated as stale
    /// duplicates if redelivered (Telegram redelivery windows are far
    /// smaller than the default; this bounds journal/snapshot growth).
    pub dedup_retention: usize,
    /// Long-poll timeout passed to `getUpdates` (seconds, 0..=50).
    pub poll_timeout_secs: i64,
    /// A sender who joined within this window counts as a new member
    /// for anti-spam scoring.
    pub new_member_window_secs: i64,
    /// Polling backoff: exponential with jitter for transport/5xx,
    /// Telegram's `retry_after` honoured exactly for 429 flood
    /// control (see [`BackoffPolicy`]).
    pub backoff: BackoffPolicy,
}

impl Default for IngestConfig {
    fn default() -> Self {
        IngestConfig {
            dedup_retention: 10_000,
            poll_timeout_secs: 25,
            new_member_window_secs: 86_400,
            backoff: BackoffPolicy::default(),
        }
    }
}

/// Where an update arrived from (monitor/reporting label only; dedup
/// and routing are identical for every source).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IngestSource {
    Polling,
    Webhook,
    /// Operator/test replay of a recorded update.
    Replay,
}

impl IngestSource {
    pub fn as_str(&self) -> &'static str {
        match self {
            IngestSource::Polling => "polling",
            IngestSource::Webhook => "webhook",
            IngestSource::Replay => "replay",
        }
    }
}

/// Primary kind of an update. Unknown future Telegram kinds classify
/// as `Other`: they are still deduped and the offset still advances,
/// so a new Telegram field can never stall ingestion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateKind {
    Message,
    EditedMessage,
    ChannelPost,
    EditedChannelPost,
    MessageReaction,
    MessageReactionCount,
    CallbackQuery,
    Poll,
    PollAnswer,
    ChatMember,
    MyChatMember,
    ChatJoinRequest,
    Other,
}

impl UpdateKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            UpdateKind::Message => "message",
            UpdateKind::EditedMessage => "edited_message",
            UpdateKind::ChannelPost => "channel_post",
            UpdateKind::EditedChannelPost => "edited_channel_post",
            UpdateKind::MessageReaction => "message_reaction",
            UpdateKind::MessageReactionCount => "message_reaction_count",
            UpdateKind::CallbackQuery => "callback_query",
            UpdateKind::Poll => "poll",
            UpdateKind::PollAnswer => "poll_answer",
            UpdateKind::ChatMember => "chat_member",
            UpdateKind::MyChatMember => "my_chat_member",
            UpdateKind::ChatJoinRequest => "chat_join_request",
            UpdateKind::Other => "other",
        }
    }
    fn code(&self) -> i64 {
        match self {
            UpdateKind::Message => 1,
            UpdateKind::EditedMessage => 2,
            UpdateKind::ChannelPost => 3,
            UpdateKind::EditedChannelPost => 7,
            UpdateKind::MessageReaction => 8,
            UpdateKind::MessageReactionCount => 9,
            UpdateKind::CallbackQuery => 10,
            UpdateKind::Poll => 11,
            UpdateKind::PollAnswer => 12,
            UpdateKind::ChatMember => 4,
            UpdateKind::MyChatMember => 5,
            UpdateKind::ChatJoinRequest => 6,
            UpdateKind::Other => 0,
        }
    }
}

/// A join request awaiting a human. Ingestion never auto-approves or
/// auto-declines; the owner decides and calls the Bot API.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingJoinRequest {
    pub chat_id: i64,
    pub user_id: i64,
    pub update_id: i64,
    pub at_unix: i64,
}

/// Cumulative ingestion counters (persisted in snapshots; duplicate /
/// rejection counters are session-scoped between compactions because
/// rejected/duplicate updates are deliberately not journaled).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct IngestStats {
    pub processed: u64,
    pub duplicates: u64,
    pub stale: u64,
    pub scam_flags: u64,
    pub automation_queued: u64,
    pub join_requests_queued: u64,
    pub webhook_rejected: u64,
    pub poll_failures: u64,
    /// Late arrivals processed exactly once despite arriving below
    /// the current offset (webhook reordering, replay). Wave 12;
    /// `serde(default)` keeps wave-11 snapshots loadable.
    #[serde(default)]
    pub out_of_order: u64,
    /// Missing `update_id`s observed between the offset and a newly
    /// processed update. Informational: `allowed_updates` filtering
    /// makes gaps normal, so this never blocks or rewinds the offset.
    #[serde(default)]
    pub gaps_observed: u64,
    /// Structurally invalid updates skipped inside a poll batch so
    /// one bad element can never stall the whole stream.
    #[serde(default)]
    pub invalid_skipped: u64,
    /// Poll rounds rejected with 429 flood control.
    #[serde(default)]
    pub rate_limited_polls: u64,
    // --- wave 13 per-kind counters (replay-safe: counted in
    // apply_record from the journaled kind) ---
    #[serde(default)]
    pub edited_channel_posts: u64,
    #[serde(default)]
    pub reactions: u64,
    #[serde(default)]
    pub callback_queries: u64,
    #[serde(default)]
    pub poll_updates: u64,
    #[serde(default)]
    pub poll_answers: u64,
    #[serde(default)]
    pub service_events: u64,
    /// Malformed batch elements confirmed away (wave 13 tolerant
    /// getUpdates parsing; subset of invalid_skipped).
    #[serde(default)]
    pub malformed_elements: u64,
    /// Wave-16: automation proposals suppressed because a pending
    /// item already covered the message/sender+rule (journaled on
    /// the record, so replay counts identically).
    #[serde(default)]
    pub automation_suppressed_duplicates: u64,
    /// Wave-16: warn-escalation proposals queued for human review.
    #[serde(default)]
    pub escalation_proposals: u64,
}

/// What happened to one update. Serializable for CLI/console/MCP
/// surfaces and mock-proof evidence; carries no message text.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IngestOutcome {
    pub update_id: i64,
    pub kind: UpdateKind,
    pub source: IngestSource,
    pub chat_id: Option<i64>,
    pub message_id: Option<i64>,
    pub sender_id: Option<i64>,
    /// True when this `update_id` was already committed; nothing was
    /// routed again.
    pub duplicate: bool,
    /// True when the id is at/below the pruned dedup horizon.
    pub stale: bool,
    /// True when a never-seen update arrived below the current
    /// offset (out-of-order delivery). It is still routed exactly
    /// once; the offset never rewinds for it.
    #[serde(default)]
    pub out_of_order: bool,
    pub spam_score: Option<u32>,
    pub signal_codes: Vec<String>,
    /// Automation decision for message-like updates. `Warn`/`Delete`
    /// are *decisions returned to the caller*; ingestion itself never
    /// executes them (see module docs).
    pub automation_decision: Option<Decision>,
    pub automation_review_id: Option<u64>,
    /// True when a pending automation item already covers this
    /// chat/message, so no second proposal was queued (e.g. an edit).
    pub automation_suppressed_duplicate: bool,
    /// Wave-16: when a proposal was suppressed, the pending review
    /// item that already covers it, so the UI can point the human
    /// at the existing item instead of a dead end.
    #[serde(default)]
    pub existing_pending_review_id: Option<u64>,
    /// Wave-16: warn-escalation proposal queued by this update.
    #[serde(default)]
    pub escalation_review_id: Option<u64>,
    pub scam_flagged: bool,
    pub scam_score: u32,
    pub scam_rules: Vec<String>,
    pub join_request_queued: bool,
    pub joins: u64,
    pub leaves: u64,
    /// Bot's new status in the chat (`my_chat_member` updates).
    pub bot_status: Option<String>,
    /// Polling offset after this update (confirm on next getUpdates).
    pub next_offset: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PollOutcome {
    pub received: usize,
    pub processed: usize,
    pub duplicates: usize,
    pub next_offset: i64,
    pub outcomes: Vec<IngestOutcome>,
    /// Structurally invalid elements skipped in this batch (counted
    /// and monitored, never allowed to stall the stream).
    #[serde(default)]
    pub invalid_skipped: usize,
    /// Adjacent descents in the batch as received, before sorting:
    /// direct evidence of out-of-order delivery in this round.
    #[serde(default)]
    pub batch_disorder: usize,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PollLoopOutcome {
    pub rounds: usize,
    pub received: usize,
    pub processed: usize,
    pub duplicates: usize,
    pub failures: usize,
    pub next_offset: i64,
    /// Rounds rejected with 429 flood control (subset of failures).
    #[serde(default)]
    pub rate_limited: usize,
    /// Invalid batch elements skipped across the loop.
    #[serde(default)]
    pub invalid_skipped: usize,
    /// Total seconds actually slept in backoff (interruptible chunks
    /// count only the chunks that ran).
    #[serde(default)]
    pub backoff_secs_total: u64,
}


/// Wave-16 pending-work aging across all three human queues.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingSummary {
    pub automation_pending: u64,
    pub scam_pending: u64,
    pub join_requests_pending: u64,
    pub oldest_automation_age_secs: i64,
    pub oldest_scam_age_secs: i64,
    pub oldest_join_age_secs: i64,
    /// Pending items (all queues) waiting more than 24 hours.
    pub pending_over_24h: u64,
}

/// Wave-16 ingestion health for the dashboard/readiness surface:
/// counters, queue aging and figure-backed English warnings. Ids,
/// counts and codes only — never text, never a secret.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct IngestHealth {
    pub next_offset: i64,
    pub dedup_retained: u64,
    pub dedup_horizon: Option<i64>,
    pub stats: IngestStats,
    pub pending: PendingSummary,
    pub warnings_en: Vec<String>,
    pub summary_en: String,
}

impl IngestHealth {
    /// Wave-21 one-line health status for CLI/doctor wording:
    /// `ok`, `attention` (warnings or items waiting over 24h) or
    /// `waiting` (items pending for a human, nothing wrong). Never
    /// a placeholder — the figures travel with the status.
    pub fn status_en(&self) -> String {
        let pending_total = self.pending.automation_pending
            .saturating_add(self.pending.scam_pending)
            .saturating_add(self.pending.join_requests_pending);
        if !self.warnings_en.is_empty() || self.pending.pending_over_24h > 0 {
            format!(
                "attention: {} warning(s), {} item(s) waiting for a human \
                 ({} over 24 hours). {}",
                self.warnings_en.len(),
                pending_total,
                self.pending.pending_over_24h,
                self.summary_en
            )
        } else if pending_total > 0 {
            format!(
                "waiting: {pending_total} item(s) wait for a human; \
                 ingestion itself is healthy. {}",
                self.summary_en
            )
        } else {
            format!("ok: ingestion healthy, nothing waiting. {}", self.summary_en)
        }
    }
}

/// Result of a human automation-review approval.
#[derive(Debug)]
pub enum AutomationApproval {
    /// No pending item with that id; nothing journaled.
    NotPending,
    /// Approved; the proposal had no destructive action attached.
    ApprovedNoAction,
    /// Approved destructive proposal: execute only via
    /// `BotApi::moderate(action, &confirmation)`.
    ApprovedAction {
        action: crate::model::ModerationAction,
        confirmation: crate::model::HumanConfirmation,
    },
}

/// Typed ingestion failure. Messages are English and never contain the
/// bot token, the webhook secret or message text.
#[derive(Debug, Clone, PartialEq)]
pub enum IngestError {
    /// Journal/snapshot store failure. Nothing was applied; retrying
    /// the same update is safe.
    Store(String),
    /// Webhook body was not a valid Bot API update.
    Parse(String),
    /// Webhook secret missing/wrong. Body was not parsed, nothing stored.
    WebhookRejected,
    /// Structurally invalid update (e.g. non-positive `update_id`).
    InvalidUpdate(String),
    /// Bot API failure during polling.
    Api(ApiError),
}

impl std::fmt::Display for IngestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            IngestError::Store(m) => write!(f, "telegram ingestion store failed: {m}"),
            IngestError::Parse(m) => write!(f, "invalid Telegram update: {m}"),
            IngestError::WebhookRejected => {
                write!(f, "webhook rejected: missing or wrong secret token")
            }
            IngestError::InvalidUpdate(m) => write!(f, "invalid Telegram update: {m}"),
            IngestError::Api(e) => write!(f, "{e}"),
        }
    }
}
impl std::error::Error for IngestError {}

impl IngestError {
    /// Stable monitor cause code (no free text, no secrets).
    pub fn cause_code(&self) -> String {
        match self {
            IngestError::Store(_) => "TELEGRAM_INGEST_STORE_FAILED".to_string(),
            IngestError::Parse(_) => "TELEGRAM_UPDATE_PARSE_FAILED".to_string(),
            IngestError::WebhookRejected => "TELEGRAM_WEBHOOK_SECRET_REJECTED".to_string(),
            IngestError::InvalidUpdate(_) => "TELEGRAM_UPDATE_INVALID".to_string(),
            IngestError::Api(e) => e.cause_code(),
        }
    }
    /// Suggested HTTP status for a webhook receiver surface. Never
    /// answer 200 on a store failure: Telegram must retry, and dedup
    /// makes the retry safe.
    pub fn webhook_http_status(&self) -> u16 {
        match self {
            IngestError::WebhookRejected => 401,
            IngestError::Parse(_) | IngestError::InvalidUpdate(_) => 400,
            IngestError::Store(_) | IngestError::Api(_) => 500,
        }
    }
}

// ---------------------------------------------------------------------------
// Monitor sink (the one unified bugs.jsonl, injectable for proof)
// ---------------------------------------------------------------------------

pub trait MonitorSink: Send {
    fn record(&mut self, event: BugEvent);
}

/// Production sink: the process-wide unified monitor file.
#[derive(Debug, Default, Clone, Copy)]
pub struct GlobalMonitorSink;

impl MonitorSink for GlobalMonitorSink {
    fn record(&mut self, event: BugEvent) {
        unified_core::bug_monitor::global().record_event_lossy(event);
    }
}

/// Collecting sink for tests and the mock-proof harness, so monitor
/// events can be compared against what actually happened
/// (monitor-cycle rule). Clone the handle before boxing it.
#[derive(Debug, Default, Clone)]
pub struct VecMonitorSink {
    events: Arc<Mutex<Vec<BugEvent>>>,
}

impl VecMonitorSink {
    pub fn new() -> VecMonitorSink {
        VecMonitorSink::default()
    }
    pub fn events(&self) -> Vec<BugEvent> {
        self.events.lock().map(|v| v.clone()).unwrap_or_default()
    }
    pub fn operations(&self) -> Vec<String> {
        self.events().into_iter().map(|e| e.operation).collect()
    }
}

impl MonitorSink for VecMonitorSink {
    fn record(&mut self, event: BugEvent) {
        if let Ok(mut v) = self.events.lock() {
            v.push(event);
        }
    }
}

// ---------------------------------------------------------------------------
// Journal records, snapshot and store
// ---------------------------------------------------------------------------

/// One committed update: everything needed to rebuild live state by
/// replay, and nothing else. No message text, no usernames, no token.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IngestRecord {
    pub update_id: i64,
    pub kind: UpdateKind,
    pub chat_id: Option<i64>,
    pub message_id: Option<i64>,
    pub sender_id: Option<i64>,
    pub at_unix: i64,
    /// Analytics contribution (None for kinds analytics ignores, e.g.
    /// `my_chat_member` and unknown kinds).
    pub recorded: Option<RecordedEvent>,
    pub spam_score: Option<u32>,
    #[serde(default)]
    pub signal_codes: Vec<String>,
    pub automation_decision: Option<Decision>,
    /// Review item queued by automation for this update, if any.
    pub automation_item: Option<AutomationReviewItem>,
    /// Wave-16 extra items queued by the same update (warn
    /// escalation). `serde(default)`: older journals replay as-is.
    #[serde(default)]
    pub automation_items: Vec<AutomationReviewItem>,
    #[serde(default)]
    pub automation_suppressed_duplicate: bool,
    /// Warning to count on apply/replay (live `evaluate` counted it on
    /// the clone; replay must not re-evaluate rules).
    pub warning_for: Option<(i64, i64)>,
    /// Anti-scam review item queued for this update, if any.
    pub scam_item: Option<ScamReviewItem>,
    pub scam_score: u32,
    pub join_request: Option<PendingJoinRequest>,
    #[serde(default)]
    pub joined_user_ids: Vec<i64>,
    #[serde(default)]
    pub left_user_ids: Vec<i64>,
    /// Hash of the message text for duplicate detection context.
    /// The text itself is never stored.
    pub text_fingerprint: Option<u64>,
    /// True for regular messages that feed flood/duplicate context.
    pub context_message: bool,
    pub bot_status: Option<String>,
}

/// One journal line's payload. Human decisions are journaled with the
/// same commit ordering as updates.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "entry", rename_all = "snake_case")]
pub enum JournalEntry {
    Update { record: Box<IngestRecord> },
    MemberCount {
        chat_id: i64,
        count: i64,
        /// Wave 13: snapshot time for member-count history.
        /// `serde(default)` keeps wave-11/12 journal lines loadable.
        #[serde(default)]
        at_unix: i64,
    },
    JoinResolved { chat_id: i64, user_id: i64 },
    ScamReviewDecided {
        chat_id: i64,
        message_id: i64,
        confirm: bool,
        reviewer: String,
    },
    AutomationReviewDecided {
        review_id: u64,
        approved: bool,
        reviewer: String,
        at_unix: i64,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct JournalLine {
    /// Compaction generation this line was written under. Lines older
    /// than the snapshot generation are already reflected in the
    /// snapshot and are ignored on load (crash-during-compaction safe).
    generation: u64,
    entry: JournalEntry,
}

/// Compacted state: aggregates, queues, dedup window and sender
/// context, so the journal can be truncated without losing
/// exactly-once or human-review state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IngestSnapshot {
    pub version: u32,
    pub generation: u64,
    pub next_offset: i64,
    pub processed_ids: Vec<i64>,
    pub dedup_horizon: Option<i64>,
    pub analytics: AnalyticsState,
    pub automation_items: Vec<AutomationReviewItem>,
    pub automation_next_id: u64,
    pub warnings: Vec<(i64, i64, u32)>,
    pub scam_items: Vec<ScamReviewItem>,
    pub join_requests: Vec<PendingJoinRequest>,
    pub recent_messages: Vec<(i64, i64, Vec<i64>)>,
    pub joined_at: Vec<(i64, i64, i64)>,
    pub fingerprints: Vec<(i64, u64, Vec<i64>)>,
    pub stats: IngestStats,
}

pub struct LoadedState {
    pub snapshot: Option<IngestSnapshot>,
    pub entries: Vec<JournalEntry>,
}

/// Persistence for the ingestion journal. Implementations must make
/// `commit_entry` durable before returning Ok (fsync for files): the
/// ingestor applies live state only after a successful commit.
pub trait IngestStore: Send {
    fn load(&mut self) -> Result<LoadedState, IngestError>;
    fn commit_entry(&mut self, entry: &JournalEntry) -> Result<(), IngestError>;
    /// Persist a snapshot as the new base state and truncate the
    /// journal. Returns the new generation. Crash-safe ordering is the
    /// implementation's job (snapshot durable before journal truncate;
    /// generation filtering covers the window between them).
    fn compact(&mut self, snapshot: IngestSnapshot) -> Result<u64, IngestError>;
}

/// In-memory store for tests and ephemeral runs. Exactly-once holds
/// for the life of the process only; production uses [`FileStore`].
#[derive(Debug, Default)]
pub struct MemoryStore {
    snapshot: Option<IngestSnapshot>,
    lines: Vec<JournalLine>,
    generation: u64,
    fail_next_commit: bool,
    keep_journal_on_compact: bool,
}

impl MemoryStore {
    pub fn new() -> MemoryStore {
        MemoryStore::default()
    }
    /// Test hook: make the next commit fail (crash/store-failure proof).
    pub fn fail_next_commit(&mut self) {
        self.fail_next_commit = true;
    }
    /// Test hook: simulate a crash after the compaction snapshot is
    /// durable but before the journal was truncated.
    pub fn set_keep_journal_on_compact(&mut self, keep: bool) {
        self.keep_journal_on_compact = keep;
    }
    pub fn journal_len(&self) -> usize {
        self.lines.len()
    }
}

impl IngestStore for MemoryStore {
    fn load(&mut self) -> Result<LoadedState, IngestError> {
        let gen = self.snapshot.as_ref().map(|s| s.generation).unwrap_or(0);
        self.generation = gen;
        Ok(LoadedState {
            snapshot: self.snapshot.clone(),
            entries: self
                .lines
                .iter()
                .filter(|l| l.generation >= gen)
                .map(|l| l.entry.clone())
                .collect(),
        })
    }
    fn commit_entry(&mut self, entry: &JournalEntry) -> Result<(), IngestError> {
        if self.fail_next_commit {
            self.fail_next_commit = false;
            return Err(IngestError::Store("simulated commit failure".to_string()));
        }
        self.lines.push(JournalLine {
            generation: self.generation,
            entry: entry.clone(),
        });
        Ok(())
    }
    fn compact(&mut self, mut snapshot: IngestSnapshot) -> Result<u64, IngestError> {
        snapshot.generation = self.generation.checked_add(1).ok_or_else(|| {
            IngestError::Store("journal generation exhausted".to_string())
        })?;
        self.generation = snapshot.generation;
        self.snapshot = Some(snapshot);
        if !self.keep_journal_on_compact {
            self.lines.clear();
        }
        Ok(self.generation)
    }
}

/// Largest journal/snapshot accepted on load. Loading is bounded
/// (streamed, never an unbounded read into memory): a hostile or
/// runaway state file fails closed instead of exhausting memory.
/// Write caps are smaller, so a journal this build wrote can
/// always be loaded and compacted again.
pub const MAX_JOURNAL_LOAD_BYTES: u64 = 256 * 1024 * 1024;
pub const MAX_SNAPSHOT_LOAD_BYTES: u64 = 256 * 1024 * 1024;
pub const MAX_JOURNAL_WRITE_BYTES: u64 = 64 * 1024 * 1024;
pub const MAX_SNAPSHOT_WRITE_BYTES: u64 = 64 * 1024 * 1024;
/// Largest single journal line accepted or written. A real entry
/// carries ids/counts/codes only and is far smaller.
pub const MAX_JOURNAL_LINE_BYTES: usize = 1024 * 1024;
/// Most journal entries replayed on load.
pub const MAX_JOURNAL_ENTRIES: usize = 1_000_000;

/// Open a state file without following a symlink/reparse point at
/// the final component: a planted link must never redirect a
/// journal append, snapshot read or lock onto another file.
fn open_nofollow(
    path: &Path,
    opts: &mut std::fs::OpenOptions,
) -> std::io::Result<std::fs::File> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        #[cfg(any(target_os = "macos", target_os = "ios", target_os = "freebsd"))]
        const O_NOFOLLOW: i32 = 0x0100;
        #[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "freebsd")))]
        const O_NOFOLLOW: i32 = 0o400_000;
        opts.custom_flags(O_NOFOLLOW);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_OPEN_REPARSE_POINT: open the link itself, then
        // refuse it below instead of following it.
        opts.custom_flags(0x0020_0000);
    }
    let file = opts.open(path)?;
    let meta = file.metadata()?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "state path is not a plain file (symlink refused)",
        ));
    }
    Ok(file)
}

fn owner_only(opts: &mut std::fs::OpenOptions) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let _ = opts;
}

/// File-backed journal + snapshot in one directory
/// (`journal.jsonl`, `snapshot.json`), fsynced on every commit.
///
/// One live `FileStore` per directory, enforced by an exclusive
/// lock file held for the store's lifetime: two processes (or two
/// stores in one process) appending/compacting the same journal
/// would interleave generations and break exactly-once, so the
/// second opener fails closed. Symlinked state files/directory,
/// group/other-accessible directories and oversized state files
/// are likewise refused. Directory/file permissions are
/// owner-only on Unix.
#[derive(Debug)]
pub struct FileStore {
    dir: PathBuf,
    generation: u64,
    /// Held only for its lock; released when the store drops.
    _lock: std::fs::File,
}

impl FileStore {
    pub fn open(dir: impl AsRef<Path>) -> Result<FileStore, IngestError> {
        let dir = dir.as_ref().to_path_buf();
        match std::fs::symlink_metadata(&dir) {
            Ok(meta) if meta.file_type().is_symlink() => {
                return Err(IngestError::Store(
                    "journal directory is a symlink, refusing to follow it".to_string(),
                ));
            }
            Ok(meta) if !meta.is_dir() => {
                return Err(IngestError::Store(
                    "journal directory path exists and is not a directory".to_string(),
                ));
            }
            _ => {}
        }
        std::fs::create_dir_all(&dir)
            .map_err(|e| IngestError::Store(format!("cannot create journal directory: {e}")))?;
        // Re-check after creation (a link could have raced in).
        match std::fs::symlink_metadata(&dir) {
            Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => {}
            _ => {
                return Err(IngestError::Store(
                    "journal directory is not a plain directory".to_string(),
                ))
            }
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
            let mode = std::fs::metadata(&dir)
                .map(|m| m.permissions().mode())
                .unwrap_or(0o777);
            if mode & 0o077 != 0 {
                return Err(IngestError::Store(
                    "journal directory must be owner-only (mode 0700)".to_string(),
                ));
            }
        }
        // Exclusive lock, fail closed if another store holds it.
        let lock_path = dir.join(".journal.lock");
        let mut opts = std::fs::OpenOptions::new();
        opts.read(true).write(true).create(true);
        owner_only(&mut opts);
        let lock = open_nofollow(&lock_path, &mut opts).map_err(|e| {
            IngestError::Store(format!("cannot open journal lock file: {e}"))
        })?;
        lock.try_lock().map_err(|e| {
            IngestError::Store(format!(
                "journal directory is already in use by another process or store; \
                 refusing a second writer ({e})"
            ))
        })?;
        Ok(FileStore { dir, generation: 0, _lock: lock })
    }
    pub fn dir(&self) -> &Path {
        &self.dir
    }
    fn journal_path(&self) -> PathBuf {
        self.dir.join("journal.jsonl")
    }
    fn snapshot_path(&self) -> PathBuf {
        self.dir.join("snapshot.json")
    }
    fn sync_dir(&self) -> Result<(), IngestError> {
        #[cfg(unix)]
        {
            let f = std::fs::File::open(&self.dir)
                .map_err(|e| IngestError::Store(format!("cannot open journal directory: {e}")))?;
            f.sync_all()
                .map_err(|e| IngestError::Store(format!("cannot sync journal directory: {e}")))?;
        }
        Ok(())
    }
    /// Bounded read of one state file; `Ok(None)` when absent.
    fn read_bounded(
        &self,
        path: &Path,
        cap: u64,
        label: &str,
    ) -> Result<Option<Vec<u8>>, IngestError> {
        use std::io::Read;
        let mut opts = std::fs::OpenOptions::new();
        opts.read(true);
        let file = match open_nofollow(path, &mut opts) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => {
                return Err(IngestError::Store(format!("cannot read {label}: {e}")));
            }
        };
        if file.metadata().map(|m| m.len()).unwrap_or(0) > cap {
            return Err(IngestError::Store(format!(
                "{label} exceeds the {cap}-byte load cap, refusing to load it"
            )));
        }
        let mut bytes = Vec::new();
        file.take(cap + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| IngestError::Store(format!("cannot read {label}: {e}")))?;
        if bytes.len() as u64 > cap {
            return Err(IngestError::Store(format!(
                "{label} exceeds the {cap}-byte load cap, refusing to load it"
            )));
        }
        Ok(Some(bytes))
    }
}

impl IngestStore for FileStore {
    fn load(&mut self) -> Result<LoadedState, IngestError> {
        let snapshot = match self.read_bounded(
            &self.snapshot_path(),
            MAX_SNAPSHOT_LOAD_BYTES,
            "snapshot",
        )? {
            Some(bytes) => Some(serde_json::from_slice::<IngestSnapshot>(&bytes).map_err(|e| {
                IngestError::Store(format!("snapshot is corrupt, refusing to guess: {e}"))
            })?),
            None => None,
        };
        let gen = snapshot.as_ref().map(|s| s.generation).unwrap_or(0);
        self.generation = gen;
        let mut entries = Vec::new();
        let mut repair_newline = false;
        // Stream the journal line by line under byte/entry caps
        // instead of reading it whole into memory.
        let mut opts = std::fs::OpenOptions::new();
        opts.read(true);
        match open_nofollow(&self.journal_path(), &mut opts) {
            Ok(file) => {
                if file.metadata().map(|m| m.len()).unwrap_or(0)
                    > MAX_JOURNAL_LOAD_BYTES
                {
                    return Err(IngestError::Store(format!(
                        "journal exceeds the {MAX_JOURNAL_LOAD_BYTES}-byte load cap, \
                         refusing to load it"
                    )));
                }
                use std::io::{BufRead, Read};
                let mut reader = std::io::BufReader::new(file);
                let mut total_bytes: u64 = 0;
                let mut valid_bytes: u64 = 0;
                let mut line_no: usize = 0;
                loop {
                    let mut chunk = Vec::new();
                    let read = reader
                        .by_ref()
                        .take(MAX_JOURNAL_LINE_BYTES as u64 + 2)
                        .read_until(b'\n', &mut chunk)
                        .map_err(|e| {
                            IngestError::Store(format!("cannot read journal: {e}"))
                        })?;
                    if read == 0 {
                        break;
                    }
                    line_no += 1;
                    total_bytes = total_bytes.saturating_add(read as u64);
                    if total_bytes > MAX_JOURNAL_LOAD_BYTES {
                        return Err(IngestError::Store(format!(
                            "journal exceeds the {MAX_JOURNAL_LOAD_BYTES}-byte load cap, \
                             refusing to load it"
                        )));
                    }
                    let ends_with_newline = chunk.last() == Some(&b'\n');
                    if chunk.len() > MAX_JOURNAL_LINE_BYTES + 1 {
                        return Err(IngestError::Store(format!(
                            "journal line {line_no} exceeds the \
                             {MAX_JOURNAL_LINE_BYTES}-byte line cap, refusing to guess"
                        )));
                    }
                    let line = String::from_utf8_lossy(&chunk);
                    let line = line.trim_end_matches(['\n', '\r']);
                    if line.trim().is_empty() {
                        valid_bytes += read as u64;
                        continue;
                    }
                    match serde_json::from_str::<JournalLine>(line) {
                        Ok(parsed) => {
                            valid_bytes += read as u64;
                            if !ends_with_newline {
                                // Complete record, torn only before
                                // its newline: it parses, so it
                                // counts as committed; repair the
                                // terminator so the next append
                                // starts on a fresh line.
                                repair_newline = true;
                            }
                            if parsed.generation >= gen {
                                if entries.len() >= MAX_JOURNAL_ENTRIES {
                                    return Err(IngestError::Store(format!(
                                        "journal holds more than {MAX_JOURNAL_ENTRIES} \
                                         entries, refusing to load it"
                                    )));
                                }
                                entries.push(parsed.entry);
                            }
                        }
                        Err(e) => {
                            if !ends_with_newline {
                                // Torn tail from a crash mid-append:
                                // the commit never returned, so the
                                // update was never applied. Truncate
                                // it so the next append starts clean.
                                let mut wopts = std::fs::OpenOptions::new();
                                wopts.write(true);
                                let f = open_nofollow(&self.journal_path(), &mut wopts)
                                    .map_err(|e| {
                                        IngestError::Store(format!(
                                            "cannot repair torn journal tail: {e}"
                                        ))
                                    })?;
                                f.set_len(valid_bytes).map_err(|e| {
                                    IngestError::Store(format!(
                                        "cannot repair torn journal tail: {e}"
                                    ))
                                })?;
                                f.sync_all().map_err(|e| {
                                    IngestError::Store(format!(
                                        "cannot sync repaired journal: {e}"
                                    ))
                                })?;
                                break;
                            }
                            return Err(IngestError::Store(format!(
                                "journal line {line_no} is corrupt, refusing to guess: {e}"
                            )));
                        }
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(IngestError::Store(format!("cannot read journal: {e}"))),
        }
        if repair_newline {
            let mut opts = std::fs::OpenOptions::new();
            opts.append(true);
            let mut f = open_nofollow(&self.journal_path(), &mut opts)
                .map_err(|e| IngestError::Store(format!("cannot repair journal: {e}")))?;
            f.write_all(b"\n")
                .map_err(|e| IngestError::Store(format!("cannot repair journal: {e}")))?;
            f.sync_all()
                .map_err(|e| IngestError::Store(format!("cannot sync repaired journal: {e}")))?;
        }
        Ok(LoadedState { snapshot, entries })
    }

    fn commit_entry(&mut self, entry: &JournalEntry) -> Result<(), IngestError> {
        let line = JournalLine {
            generation: self.generation,
            entry: entry.clone(),
        };
        let mut text = serde_json::to_string(&line)
            .map_err(|e| IngestError::Store(format!("cannot serialize journal entry: {e}")))?;
        text.push('\n');
        if text.len() > MAX_JOURNAL_LINE_BYTES {
            return Err(IngestError::Store(format!(
                "journal entry exceeds the {MAX_JOURNAL_LINE_BYTES}-byte line cap; \
                 nothing was committed"
            )));
        }
        let path = self.journal_path();
        let existed = std::fs::symlink_metadata(&path).is_ok();
        let mut opts = std::fs::OpenOptions::new();
        opts.create(true).append(true);
        owner_only(&mut opts);
        let mut f = open_nofollow(&path, &mut opts)
            .map_err(|e| IngestError::Store(format!("cannot open journal: {e}")))?;
        let current = f
            .metadata()
            .map(|m| m.len())
            .map_err(|e| IngestError::Store(format!("cannot stat journal: {e}")))?;
        if current.saturating_add(text.len() as u64) > MAX_JOURNAL_WRITE_BYTES {
            return Err(IngestError::Store(format!(
                "journal reached the {MAX_JOURNAL_WRITE_BYTES}-byte write cap; \
                 compact it before committing more (nothing was committed)"
            )));
        }
        f.write_all(text.as_bytes())
            .map_err(|e| IngestError::Store(format!("cannot append to journal: {e}")))?;
        f.sync_all()
            .map_err(|e| IngestError::Store(format!("cannot sync journal: {e}")))?;
        if !existed {
            self.sync_dir()?;
        }
        Ok(())
    }

    fn compact(&mut self, mut snapshot: IngestSnapshot) -> Result<u64, IngestError> {
        snapshot.generation = self.generation.checked_add(1).ok_or_else(|| {
            IngestError::Store("journal generation exhausted".to_string())
        })?;
        let text = serde_json::to_string(&snapshot)
            .map_err(|e| IngestError::Store(format!("cannot serialize snapshot: {e}")))?;
        if text.len() as u64 > MAX_SNAPSHOT_WRITE_BYTES {
            return Err(IngestError::Store(format!(
                "snapshot exceeds the {MAX_SNAPSHOT_WRITE_BYTES}-byte write cap; \
                 journal left untouched"
            )));
        }
        // Unique create_new temp: the fixed snapshot.json.tmp name
        // let a pre-planted symlink redirect the snapshot write,
        // and concurrent compactions clobber each other.
        static TMP_COUNTER: std::sync::atomic::AtomicU64 =
            std::sync::atomic::AtomicU64::new(0);
        let n = TMP_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let tmp = self.dir.join(format!(
            "snapshot.json.tmp.{}-{n}",
            std::process::id()
        ));
        let write_tmp = |tmp: &Path| -> Result<(), IngestError> {
            let mut opts = std::fs::OpenOptions::new();
            opts.create_new(true).write(true);
            owner_only(&mut opts);
            let mut f = opts
                .open(tmp)
                .map_err(|e| IngestError::Store(format!("cannot write snapshot: {e}")))?;
            f.write_all(text.as_bytes())
                .map_err(|e| IngestError::Store(format!("cannot write snapshot: {e}")))?;
            f.sync_all()
                .map_err(|e| IngestError::Store(format!("cannot sync snapshot: {e}")))?;
            Ok(())
        };
        if let Err(e) = write_tmp(&tmp) {
            let _ = std::fs::remove_file(&tmp);
            return Err(e);
        }
        if let Err(e) = std::fs::rename(&tmp, self.snapshot_path()) {
            let _ = std::fs::remove_file(&tmp);
            return Err(IngestError::Store(format!(
                "cannot install snapshot: {e}"
            )));
        }
        // The snapshot is installed from this instant: adopt its
        // generation before any fallible step, or a sync failure
        // would leave later commits stamped with the old generation
        // and filtered out as already-covered on reload.
        self.generation = snapshot.generation;
        self.sync_dir()?;
        let journal = self.journal_path();
        if std::fs::symlink_metadata(&journal).is_ok() {
            let mut opts = std::fs::OpenOptions::new();
            opts.write(true);
            let f = open_nofollow(&journal, &mut opts)
                .map_err(|e| IngestError::Store(format!("cannot truncate journal: {e}")))?;
            f.set_len(0)
                .map_err(|e| IngestError::Store(format!("cannot truncate journal: {e}")))?;
            f.sync_all()
                .map_err(|e| IngestError::Store(format!("cannot sync journal: {e}")))?;
            self.sync_dir()?;
        }
        Ok(self.generation)
    }
}

// ---------------------------------------------------------------------------
// Webhook secret + receiver logic
// ---------------------------------------------------------------------------

/// Webhook secret token. Opaque and redacted in every rendering;
/// validated to the Bot API charset (1-256 chars of `A-Za-z0-9_-`).
#[derive(Clone, PartialEq, Eq)]
pub struct WebhookSecret(String);

impl WebhookSecret {
    pub fn new(raw: impl Into<String>) -> Result<WebhookSecret, String> {
        let raw = raw.into();
        let valid = !raw.is_empty()
            && raw.chars().count() <= 256
            && raw
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
        if !valid {
            return Err(
                "webhook secret is missing or malformed (1-256 chars of A-Za-z0-9_-)".to_string(),
            );
        }
        Ok(WebhookSecret(raw))
    }

    /// Read from [`WEBHOOK_SECRET_ENV`]. The error names the variable,
    /// never any value.
    pub fn from_env() -> Result<WebhookSecret, String> {
        match std::env::var(WEBHOOK_SECRET_ENV) {
            Ok(v) => WebhookSecret::new(v),
            Err(_) => Err(format!("{WEBHOOK_SECRET_ENV} is not set")),
        }
    }

    /// The raw value, only for the `setWebhook` API call. Never log,
    /// store in plain text, or embed in errors/monitor events.
    pub fn expose_for_set_webhook(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for WebhookSecret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("WebhookSecret(<redacted>)")
    }
}
impl std::fmt::Display for WebhookSecret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("<redacted-secret>")
    }
}

/// Webhook receiver logic, transport-agnostic: the unified binary's
/// HTTP layer passes the `X-Telegram-Bot-Api-Secret-Token` header value
/// and the raw body; this verifies the secret (constant time) *before*
/// parsing anything, then parses one update. Pair with
/// [`Ingestor::handle_webhook`] for dedup + routing, and map errors
/// with [`IngestError::webhook_http_status`].
#[derive(Debug, Clone)]
pub struct WebhookReceiver {
    secret: WebhookSecret,
}

impl WebhookReceiver {
    pub fn new(secret: WebhookSecret) -> WebhookReceiver {
        WebhookReceiver { secret }
    }
    pub fn from_env() -> Result<WebhookReceiver, String> {
        Ok(WebhookReceiver::new(WebhookSecret::from_env()?))
    }
    pub fn secret(&self) -> &WebhookSecret {
        &self.secret
    }

    /// Verify secret, enforce the body cap, parse one update. On
    /// secret failure the body is not parsed at all.
    pub fn parse(
        &self,
        presented_secret: Option<&str>,
        body: &[u8],
    ) -> Result<Update, IngestError> {
        if !verify_webhook_secret(self.secret.expose_for_set_webhook(), presented_secret) {
            return Err(IngestError::WebhookRejected);
        }
        if body.len() > MAX_WEBHOOK_BODY_BYTES {
            return Err(IngestError::Parse(format!(
                "webhook body exceeds {MAX_WEBHOOK_BODY_BYTES} bytes"
            )));
        }
        let text = std::str::from_utf8(body)
            .map_err(|_| IngestError::Parse("webhook body is not UTF-8".to_string()))?;
        let update = Update::parse_json(text).map_err(IngestError::Parse)?;
        if update.update_id <= 0 {
            return Err(IngestError::InvalidUpdate(
                "update_id must be positive".to_string(),
            ));
        }
        Ok(update)
    }
}

// ---------------------------------------------------------------------------
// Sender context (flood / new-member / duplicate scoring inputs)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct SenderContext {
    recent: HashMap<(i64, i64), Vec<i64>>,
    joined_at: HashMap<(i64, i64), i64>,
    fingerprints: HashMap<(i64, u64), Vec<i64>>,
    new_member_window_secs: i64,
}

impl Default for SenderContext {
    fn default() -> Self {
        SenderContext {
            recent: HashMap::new(),
            joined_at: HashMap::new(),
            fingerprints: HashMap::new(),
            new_member_window_secs: 86_400,
        }
    }
}

/// Evict the stalest entry when a timestamp map is at its cap and
/// `key` is new. Time-based pruning alone cannot bound these maps:
/// distinct senders inside one scoring window (or with future
/// timestamps) never age out.
fn make_room_times<K: Copy + Eq + std::hash::Hash>(
    map: &mut HashMap<K, Vec<i64>>,
    key: K,
) {
    if map.contains_key(&key) || map.len() < MAX_SENDER_CONTEXT_ENTRIES {
        return;
    }
    if let Some(victim) = map
        .iter()
        .min_by_key(|(_, times)| times.iter().max().copied().unwrap_or(i64::MIN))
        .map(|(k, _)| *k)
    {
        map.remove(&victim);
    }
}

fn make_room_joined(map: &mut HashMap<(i64, i64), i64>, key: (i64, i64)) {
    if map.contains_key(&key) || map.len() < MAX_SENDER_CONTEXT_ENTRIES {
        return;
    }
    // The longest-joined sender is the least likely to still be a
    // new member, so it goes first.
    if let Some(victim) = map.iter().min_by_key(|(_, at)| **at).map(|(k, _)| *k) {
        map.remove(&victim);
    }
}

fn push_timestamp(times: &mut Vec<i64>, at_unix: i64) {
    times.push(at_unix);
    if times.len() > MAX_CONTEXT_TIMESTAMPS {
        times.retain(|t| *t > at_unix.saturating_sub(3_600));
        // A flood inside the window must not grow the vec without
        // bound: keep the newest timestamps.
        if times.len() > MAX_CONTEXT_TIMESTAMPS {
            times.drain(..times.len() - MAX_CONTEXT_TIMESTAMPS);
        }
    }
}

/// Cap a restored timestamp map (saved state is untrusted): newest
/// entries win, each timestamp list keeps its newest values.
fn cap_restored_times<K: Copy + Eq + std::hash::Hash + Ord>(
    entries: Vec<(K, Vec<i64>)>,
) -> HashMap<K, Vec<i64>> {
    let mut entries: Vec<(K, Vec<i64>)> = entries
        .into_iter()
        .map(|(key, mut times)| {
            times.sort_unstable();
            if times.len() > MAX_CONTEXT_TIMESTAMPS {
                times.drain(..times.len() - MAX_CONTEXT_TIMESTAMPS);
            }
            (key, times)
        })
        .collect();
    entries.sort_by(|a, b| {
        b.1.iter().max().cmp(&a.1.iter().max()).then(a.0.cmp(&b.0))
    });
    entries.dedup_by_key(|e| e.0);
    entries.truncate(MAX_SENDER_CONTEXT_ENTRIES);
    entries.into_iter().collect()
}

impl SenderContext {
    fn score_context(
        &self,
        chat_id: i64,
        sender_id: Option<i64>,
        at_unix: i64,
        fingerprint: Option<u64>,
        new_member_window_secs: i64,
    ) -> ScoreContext {
        let (mut last_minute, mut new_member) = (0u32, false);
        if let Some(sender) = sender_id {
            if let Some(times) = self.recent.get(&(chat_id, sender)) {
                last_minute = times
                    .iter()
                    .filter(|t| **t > at_unix.saturating_sub(60) && **t <= at_unix)
                    .count() as u32;
            }
            if let Some(joined) = self.joined_at.get(&(chat_id, sender)) {
                new_member = at_unix.saturating_sub(*joined) >= 0
                    && at_unix.saturating_sub(*joined) <= new_member_window_secs;
            }
        }
        let duplicates = fingerprint
            .and_then(|fp| self.fingerprints.get(&(chat_id, fp)))
            .map(|times| {
                times
                    .iter()
                    .filter(|t| **t > at_unix.saturating_sub(3_600) && **t <= at_unix)
                    .count() as u32
            })
            .unwrap_or(0);
        ScoreContext {
            sender_is_new_member: new_member,
            // Counts include the message being scored.
            sender_messages_last_minute: last_minute + 1,
            duplicate_text_count: duplicates + 1,
        }
    }

    fn apply_record(&mut self, record: &IngestRecord) {
        if let Some(chat_id) = record.chat_id {
            for user in &record.joined_user_ids {
                make_room_joined(&mut self.joined_at, (chat_id, *user));
                self.joined_at.insert((chat_id, *user), record.at_unix);
            }
            for user in &record.left_user_ids {
                self.joined_at.remove(&(chat_id, *user));
            }
            if record.context_message {
                if let Some(sender) = record.sender_id {
                    make_room_times(&mut self.recent, (chat_id, sender));
                    push_timestamp(
                        self.recent.entry((chat_id, sender)).or_default(),
                        record.at_unix,
                    );
                }
                if let Some(fp) = record.text_fingerprint {
                    make_room_times(&mut self.fingerprints, (chat_id, fp));
                    push_timestamp(
                        self.fingerprints.entry((chat_id, fp)).or_default(),
                        record.at_unix,
                    );
                }
            }
        }
        self.prune(record.at_unix);
    }

    /// Bound memory: drop timestamps older than the widest scoring
    /// window relative to the newest event seen. Only sweeps when the
    /// maps are large, so the common path stays O(1).
    fn prune(&mut self, now_unix: i64) {
        if self.recent.len() + self.fingerprints.len() + self.joined_at.len() < 4_096 {
            return;
        }
        let cutoff = now_unix.saturating_sub(3_600);
        let joined_cutoff = now_unix.saturating_sub(self.new_member_window_secs.max(3_600));
        self.joined_at.retain(|_, at| *at > joined_cutoff);
        self.recent.retain(|_, times| {
            times.retain(|t| *t > cutoff);
            !times.is_empty()
        });
        self.fingerprints.retain(|_, times| {
            times.retain(|t| *t > cutoff);
            !times.is_empty()
        });
    }
}

// ---------------------------------------------------------------------------
// Classification (one place; live apply and journal replay share it)
// ---------------------------------------------------------------------------

struct Classified<'a> {
    kind: UpdateKind,
    chat_id: Option<i64>,
    message_id: Option<i64>,
    sender_id: Option<i64>,
    at_unix: i64,
    recorded: Option<RecordedEvent>,
    scoring_message: Option<&'a Message>,
    joins: u64,
    leaves: u64,
    joined_user_ids: Vec<i64>,
    left_user_ids: Vec<i64>,
    join_request: Option<PendingJoinRequest>,
    bot_status: Option<String>,
    context_message: bool,
    /// Poll attribution for poll/poll_answer updates (no chat in the
    /// Bot API payload; resolved against tracked polls at ingest).
    poll_id: Option<String>,
    poll_total_voters: i64,
    poll_votes: u64,
}

/// Classify an update into its analytics contribution and routing
/// inputs. Mirrors `Analytics::ingest` counting exactly (the test
/// suite proves live-ingested and directly-ingested analytics agree);
/// `kind` is the primary field present.
fn classify(update: &Update, now_unix: i64) -> Classified<'_> {
    let mut c = Classified {
        kind: UpdateKind::Other,
        chat_id: update.chat_id(),
        message_id: None,
        sender_id: None,
        at_unix: now_unix,
        recorded: None,
        scoring_message: None,
        joins: 0,
        leaves: 0,
        joined_user_ids: Vec::new(),
        left_user_ids: Vec::new(),
        join_request: None,
        bot_status: None,
        context_message: false,
        poll_id: None,
        poll_total_voters: 0,
        poll_votes: 0,
    };
    let mut recorded = c.chat_id.map(|chat_id| RecordedEvent {
        chat_id,
        at_unix: now_unix,
        ..Default::default()
    });
    let mut first_at: Option<i64> = None;
    let note_at = |at: i64, first: &mut Option<i64>| {
        if at > 0 && first.is_none() {
            *first = Some(at);
        }
    };

    if let Some(m) = &update.message {
        c.kind = UpdateKind::Message;
        c.message_id = Some(m.message_id);
        c.sender_id = m.from.as_ref().map(|u| u.id);
        note_at(m.date, &mut first_at);
        if let Some(r) = recorded.as_mut() {
            if !m.new_chat_members.is_empty() {
                r.joins += m.new_chat_members.len() as u64;
                r.service_events += 1;
                c.joins += m.new_chat_members.len() as u64;
                c.joined_user_ids = m.new_chat_members.iter().map(|u| u.id).collect();
            } else if let Some(left) = &m.left_chat_member {
                r.leaves += 1;
                r.service_events += 1;
                c.leaves += 1;
                c.left_user_ids = vec![left.id];
            } else if m.is_service() {
                // Pin/title/photo/migration/topic notices are not
                // member content: never scored, never a "message".
                r.service_events += 1;
            } else {
                r.messages += 1;
                r.forwarded_messages += u64::from(m.is_forwarded());
                r.messages_with_links += u64::from(m.link_count() > 0);
                r.media_messages += u64::from(m.media_kind().is_some());
                r.sender_id = c.sender_id;
                r.sender_is_bot = m.from.as_ref().map(|u| u.is_bot).unwrap_or(false);
                r.sender_is_anonymous = m.from.is_none() && m.sender_chat.is_some();
                if let Some(poll) = &m.poll {
                    r.polls_seen += 1;
                    r.poll_id = Some(poll.id.clone());
                    r.poll_total_voters = poll.total_voter_count;
                }
                c.scoring_message = Some(m);
                c.context_message = true;
            }
        }
    }
    if let Some(m) = &update.edited_message {
        if c.kind == UpdateKind::Other {
            c.kind = UpdateKind::EditedMessage;
            c.message_id = Some(m.message_id);
            c.sender_id = m.from.as_ref().map(|u| u.id);
        }
        note_at(m.date, &mut first_at);
        if let Some(r) = recorded.as_mut() {
            r.edited_messages += 1;
        }
        if c.scoring_message.is_none() && m.new_chat_members.is_empty() {
            c.scoring_message = Some(m);
        }
    }
    if let Some(m) = &update.channel_post {
        if c.kind == UpdateKind::Other {
            c.kind = UpdateKind::ChannelPost;
            c.message_id = Some(m.message_id);
            c.sender_id = m.from.as_ref().map(|u| u.id);
        }
        note_at(m.date, &mut first_at);
        if let Some(r) = recorded.as_mut() {
            if m.is_service() {
                r.service_events += 1;
            } else {
                r.channel_posts += 1;
                r.media_messages += u64::from(m.media_kind().is_some());
                if let Some(poll) = &m.poll {
                    r.polls_seen += 1;
                    r.poll_id = Some(poll.id.clone());
                    r.poll_total_voters = poll.total_voter_count;
                }
            }
        }
        if c.scoring_message.is_none() && !m.is_service() {
            c.scoring_message = Some(m);
        }
    }
    if let Some(m) = &update.edited_channel_post {
        if c.kind == UpdateKind::Other {
            c.kind = UpdateKind::EditedChannelPost;
            c.message_id = Some(m.message_id);
            c.sender_id = m.from.as_ref().map(|u| u.id);
        }
        note_at(m.date, &mut first_at);
        if let Some(r) = recorded.as_mut() {
            r.edited_channel_posts += 1;
        }
        // An edit can turn a clean post into a scam: score it.
        if c.scoring_message.is_none() && !m.is_service() {
            c.scoring_message = Some(m);
        }
    }
    if let Some(re) = &update.message_reaction {
        if c.kind == UpdateKind::Other {
            c.kind = UpdateKind::MessageReaction;
            c.message_id = Some(re.message_id);
            c.sender_id = re.user.as_ref().map(|u| u.id);
        }
        note_at(re.date, &mut first_at);
        if let Some(r) = recorded.as_mut() {
            r.reactions_added += re.new_reaction.len() as u64;
            r.reactions_removed += re.old_reaction.len() as u64;
        }
    }
    if let Some(rc) = &update.message_reaction_count {
        if c.kind == UpdateKind::Other {
            c.kind = UpdateKind::MessageReactionCount;
            c.message_id = Some(rc.message_id);
        }
        note_at(rc.date, &mut first_at);
        if let Some(r) = recorded.as_mut() {
            r.reaction_count_updates += 1;
        }
    }
    if let Some(q) = &update.callback_query {
        if c.kind == UpdateKind::Other {
            c.kind = UpdateKind::CallbackQuery;
            c.message_id = q.message.as_ref().map(|m| m.message_id);
            c.sender_id = Some(q.from.id);
        }
        if let Some(m) = &q.message {
            note_at(m.date, &mut first_at);
        }
        if let Some(r) = recorded.as_mut() {
            r.callback_queries += 1;
        }
        // q.data is untrusted and deliberately never stored.
    }
    if let Some(poll) = &update.poll {
        if c.kind == UpdateKind::Other {
            c.kind = UpdateKind::Poll;
        }
        c.poll_id = Some(poll.id.clone());
        c.poll_total_voters = poll.total_voter_count;
    }
    if let Some(ans) = &update.poll_answer {
        if c.kind == UpdateKind::Other {
            c.kind = UpdateKind::PollAnswer;
            c.sender_id = ans.user.as_ref().map(|u| u.id);
        }
        c.poll_id = Some(ans.poll_id.clone());
        // Empty option_ids is a retracted vote, not a vote.
        c.poll_votes = u64::from(!ans.option_ids.is_empty());
    }
    if let Some(cm) = &update.chat_member {
        if c.kind == UpdateKind::Other {
            c.kind = UpdateKind::ChatMember;
            c.sender_id = Some(cm.new_chat_member.user.id);
        }
        note_at(cm.date, &mut first_at);
        let was_in = cm.old_chat_member.is_in_chat();
        let is_in = cm.new_chat_member.is_in_chat();
        if let Some(r) = recorded.as_mut() {
            if !was_in && is_in {
                r.joins += 1;
                c.joins += 1;
                c.joined_user_ids.push(cm.new_chat_member.user.id);
            } else if was_in && !is_in {
                r.leaves += 1;
                c.leaves += 1;
                c.left_user_ids.push(cm.new_chat_member.user.id);
            }
        }
    }
    if let Some(cm) = &update.my_chat_member {
        if c.kind == UpdateKind::Other {
            c.kind = UpdateKind::MyChatMember;
            c.sender_id = Some(cm.new_chat_member.user.id);
        }
        note_at(cm.date, &mut first_at);
        c.bot_status = Some(cm.new_chat_member.status.clone());
        // Analytics deliberately ignores the bot's own membership.
        if update.message.is_none()
            && update.edited_message.is_none()
            && update.channel_post.is_none()
            && update.edited_channel_post.is_none()
            && update.message_reaction.is_none()
            && update.message_reaction_count.is_none()
            && update.callback_query.is_none()
            && update.chat_member.is_none()
            && update.chat_join_request.is_none()
        {
            recorded = None;
        }
    }
    if let Some(req) = &update.chat_join_request {
        if c.kind == UpdateKind::Other {
            c.kind = UpdateKind::ChatJoinRequest;
            c.sender_id = Some(req.from.id);
        }
        note_at(req.date, &mut first_at);
        if let Some(r) = recorded.as_mut() {
            r.join_requests += 1;
        }
        c.join_request = Some(PendingJoinRequest {
            chat_id: req.chat.id,
            user_id: req.from.id,
            update_id: update.update_id,
            at_unix: if req.date > 0 { req.date } else { now_unix },
        });
    }
    if c.kind == UpdateKind::Other {
        recorded = None;
    }
    c.at_unix = first_at.unwrap_or(now_unix);
    if let Some(r) = recorded.as_mut() {
        r.at_unix = c.at_unix;
    }
    c.recorded = recorded;
    c
}

fn bot_status_code(status: &str) -> i64 {
    match status {
        "creator" => 1,
        "administrator" => 2,
        "member" => 3,
        "restricted" => 4,
        "left" => 5,
        "kicked" => 6,
        _ => 0,
    }
}

// ---------------------------------------------------------------------------
// The ingestor
// ---------------------------------------------------------------------------

/// Exactly-once Telegram update ingestor over a journal store.
///
/// One ingestor owns one bot's update stream (polling *or* webhook —
/// Telegram allows only one at a time; switching is an operator action
/// via `setWebhook`/`deleteWebhook`, see the wave-11 doc). It is not
/// internally synchronized: the unified binary drives it from one
/// task/thread, which is also what makes the commit ordering above
/// hold without locks.
pub struct Ingestor<S: IngestStore> {
    store: S,
    config: IngestConfig,
    next_offset: i64,
    processed: BTreeSet<i64>,
    dedup_horizon: Option<i64>,
    analytics: Analytics,
    engine: AutomationEngine,
    scam_queue: ScamReviewQueue,
    join_requests: Vec<PendingJoinRequest>,
    context: SenderContext,
    stats: IngestStats,
    monitor: Box<dyn MonitorSink>,
}

impl Ingestor<FileStore> {
    /// Production constructor: file journal in `dir`, global monitor.
    /// `engine` carries the owner's rules; keep `dry_run: true` until
    /// the owner has reviewed proposals in the queue.
    pub fn open_file(
        dir: impl AsRef<Path>,
        engine: AutomationEngine,
        config: IngestConfig,
    ) -> Result<Ingestor<FileStore>, IngestError> {
        Ingestor::open(
            FileStore::open(dir)?,
            engine,
            config,
            Box::new(GlobalMonitorSink),
        )
    }
}

impl<S: IngestStore> Ingestor<S> {
    /// Open over any store: load snapshot, replay journal entries
    /// through the same apply path as live ingestion.
    pub fn open(
        mut store: S,
        engine: AutomationEngine,
        config: IngestConfig,
        monitor: Box<dyn MonitorSink>,
    ) -> Result<Ingestor<S>, IngestError> {
        let loaded = store.load()?;
        let mut ingestor = Ingestor {
            store,
            config: IngestConfig {
                dedup_retention: config.dedup_retention.max(1),
                poll_timeout_secs: config.poll_timeout_secs.clamp(0, 50),
                new_member_window_secs: config.new_member_window_secs.max(0),
                backoff: config.backoff,
            },
            next_offset: 0,
            processed: BTreeSet::new(),
            dedup_horizon: None,
            analytics: Analytics::new(),
            engine,
            scam_queue: ScamReviewQueue::default(),
            join_requests: Vec::new(),
            context: SenderContext {
                new_member_window_secs: config.new_member_window_secs.max(0),
                ..Default::default()
            },
            stats: IngestStats::default(),
            monitor,
        };
        if let Some(snapshot) = loaded.snapshot {
            if snapshot.version != 1 {
                return Err(IngestError::Store(format!(
                    "unsupported ingestion snapshot version {}",
                    snapshot.version
                )));
            }
            ingestor.next_offset = snapshot.next_offset.max(0);
            // Sanitize: only positive ids can ever have been
            // committed, and only the dedup retention is kept
            // (older ids fold into the horizon watermark).
            ingestor.processed = snapshot
                .processed_ids
                .into_iter()
                .filter(|id| *id > 0)
                .collect();
            ingestor.dedup_horizon = snapshot.dedup_horizon.filter(|h| *h > 0);
            while ingestor.processed.len() > ingestor.config.dedup_retention {
                if let Some(oldest) = ingestor.processed.iter().next().copied() {
                    ingestor.processed.remove(&oldest);
                    ingestor.dedup_horizon =
                        Some(ingestor.dedup_horizon.map_or(oldest, |h| h.max(oldest)));
                } else {
                    break;
                }
            }
            ingestor.analytics = Analytics::import_state(snapshot.analytics);
            let mut automation_items = snapshot.automation_items;
            automation_items.sort_by_key(|i| {
                i.status != crate::automation::ReviewStatus::Pending
            });
            automation_items.truncate(100_000);
            ingestor.engine.restore_state(
                automation_items,
                snapshot.automation_next_id,
                snapshot.warnings,
            );
            // Queues and sender context from saved state are
            // capped like the live paths cap them; pending human
            // work is kept ahead of decided history.
            const MAX_RESTORED_QUEUE_ITEMS: usize = 100_000;
            let mut scam_items = snapshot.scam_items;
            scam_items.sort_by_key(|i| {
                i.state != crate::reporting::ReviewState::Pending
            });
            scam_items.truncate(MAX_RESTORED_QUEUE_ITEMS);
            ingestor.scam_queue.items = scam_items;
            let mut join_requests = snapshot.join_requests;
            join_requests.truncate(MAX_RESTORED_QUEUE_ITEMS);
            ingestor.join_requests = join_requests;
            let mut joined: Vec<((i64, i64), i64)> = snapshot
                .joined_at
                .into_iter()
                .map(|(c, u, t)| ((c, u), t))
                .collect();
            joined.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
            joined.dedup_by_key(|e| e.0);
            joined.truncate(MAX_SENDER_CONTEXT_ENTRIES);
            ingestor.context = SenderContext {
                new_member_window_secs: ingestor.config.new_member_window_secs,
                recent: cap_restored_times(
                    snapshot
                        .recent_messages
                        .into_iter()
                        .map(|(c, u, t)| ((c, u), t))
                        .collect(),
                ),
                joined_at: joined.into_iter().collect(),
                fingerprints: cap_restored_times(
                    snapshot
                        .fingerprints
                        .into_iter()
                        .map(|(c, fp, t)| ((c, fp), t))
                        .collect(),
                ),
            };
            ingestor.stats = snapshot.stats;
        }
        for entry in &loaded.entries {
            ingestor.apply_entry(entry);
        }
        // Offset recovery (wave 12): the persisted offset is a hint,
        // never trusted below what the dedup set/horizon prove was
        // already committed. A snapshot written by an older build, a
        // torn compaction, or manual tampering must not rewind the
        // offset and re-confirm already-processed updates to
        // Telegram as if unseen. Recovery only ever moves forward.
        let recovered = ingestor.recover_offset();
        if recovered > 0 {
            ingestor.emit(
                "telegram_offset_recovered",
                Outcome::Observed,
                None,
                None,
                &[
                    ("recovered_by", recovered),
                    ("next_offset", ingestor.next_offset),
                ],
            );
        }
        Ok(ingestor)
    }

    /// Recompute the polling offset from committed evidence (dedup
    /// set + pruned horizon). Returns how far the offset moved
    /// forward (0 when already consistent). Never rewinds: rewinding
    /// would make Telegram redeliver processed updates and, worse,
    /// could re-confirm ids whose effects are already journaled.
    pub fn recover_offset(&mut self) -> i64 {
        let proven = self
            .processed
            .iter()
            .next_back()
            .map(|id| id.saturating_add(1))
            .unwrap_or(0)
            .max(self.dedup_horizon.map(|h| h.saturating_add(1)).unwrap_or(0));
        if proven > self.next_offset {
            let moved = proven - self.next_offset;
            self.next_offset = proven;
            moved
        } else {
            0
        }
    }

    // -- accessors ------------------------------------------------------
    pub fn next_offset(&self) -> i64 {
        self.next_offset
    }
    pub fn stats(&self) -> IngestStats {
        self.stats
    }
    pub fn analytics(&self) -> &Analytics {
        &self.analytics
    }
    pub fn engine(&self) -> &AutomationEngine {
        &self.engine
    }
    pub fn scam_queue(&self) -> &ScamReviewQueue {
        &self.scam_queue
    }
    pub fn pending_join_requests(&self) -> &[PendingJoinRequest] {
        &self.join_requests
    }
    pub fn store(&self) -> &S {
        &self.store
    }
    pub fn store_mut(&mut self) -> &mut S {
        &mut self.store
    }
    /// How many processed ids are retained for exactly-once dedup.
    pub fn dedup_retained(&self) -> usize {
        self.processed.len()
    }
    /// Pruned dedup horizon: ids at/below this are stale duplicates.
    pub fn dedup_horizon(&self) -> Option<i64> {
        self.dedup_horizon
    }
    pub fn config(&self) -> IngestConfig {
        self.config
    }
    /// Replace automation rules/dry-run (configuration, not journaled
    /// state; queued proposals and warnings are preserved).
    pub fn set_automation_config(&mut self, rules: Vec<crate::automation::Rule>, dry_run: bool) {
        self.engine.rules = rules;
        self.engine.dry_run = dry_run;
    }

    /// Wave-16: set the warn-escalation threshold (0 = off).
    /// Configuration, not journaled; queued proposals are preserved.
    pub fn set_warn_escalation_threshold(&mut self, threshold: u32) {
        self.engine.warn_escalation_threshold = threshold;
    }

    /// Wave-16 pending-work aging across the human queues.
    pub fn pending_summary(&self, now_unix: i64) -> PendingSummary {
        let age = |at: i64| now_unix.saturating_sub(at).max(0);
        let mut out = PendingSummary::default();
        for i in self.engine.queue.pending() {
            out.automation_pending += 1;
            out.oldest_automation_age_secs = out.oldest_automation_age_secs.max(age(i.created_at));
            if age(i.created_at) > 86_400 { out.pending_over_24h += 1; }
        }
        for i in self.scam_queue.pending() {
            out.scam_pending += 1;
            out.oldest_scam_age_secs = out.oldest_scam_age_secs.max(age(i.timestamp_unix));
            if age(i.timestamp_unix) > 86_400 { out.pending_over_24h += 1; }
        }
        for r in &self.join_requests {
            out.join_requests_pending += 1;
            out.oldest_join_age_secs = out.oldest_join_age_secs.max(age(r.at_unix));
            if age(r.at_unix) > 86_400 { out.pending_over_24h += 1; }
        }
        out
    }

    /// Wave-16 health view: what ingestion has done, what waits for
    /// a human, and what looks wrong — each warning naming its
    /// figures. Read-only; calling it changes nothing.
    pub fn health(&self, now_unix: i64) -> IngestHealth {
        let pending = self.pending_summary(now_unix);
        let st = self.stats;
        let mut warnings = Vec::new();
        if pending.pending_over_24h > 0 {
            warnings.push(format!(
                "{} item(s) have waited over 24 hours for human review; oldest automation {}s, scam {}s, join {}s.",
                pending.pending_over_24h, pending.oldest_automation_age_secs,
                pending.oldest_scam_age_secs, pending.oldest_join_age_secs));
        }
        if st.poll_failures > 0 {
            warnings.push(format!(
                "{} poll failure(s) recorded ({} rate-limited); check token, webhook conflict and network.",
                st.poll_failures, st.rate_limited_polls));
        }
        if st.invalid_skipped > 0 {
            warnings.push(format!(
                "{} invalid/malformed update element(s) were skipped so the stream could continue.",
                st.invalid_skipped));
        }
        if st.webhook_rejected > 0 {
            warnings.push(format!(
                "{} webhook deliveries rejected for a missing/wrong secret; nothing was stored for them.",
                st.webhook_rejected));
        }
        let total_seen = st.processed.saturating_add(st.duplicates);
        if total_seen >= 20 && st.duplicates.saturating_mul(2) > total_seen {
            warnings.push(format!(
                "Most deliveries are duplicates ({} of {}); polling and webhook may both be active, or the offset is not being confirmed.",
                st.duplicates, total_seen));
        }
        let summary_en = format!(
            "{} updates processed exactly once, {} duplicates ignored, offset {}; {} automation, {} scam and {} join item(s) wait for a human.",
            st.processed, st.duplicates, self.next_offset,
            pending.automation_pending, pending.scam_pending, pending.join_requests_pending);
        IngestHealth {
            next_offset: self.next_offset,
            dedup_retained: self.processed.len() as u64,
            dedup_horizon: self.dedup_horizon,
            stats: st,
            pending,
            warnings_en: warnings,
            summary_en,
        }
    }

    fn emit(
        &mut self,
        operation: &str,
        outcome: Outcome,
        code: Option<&str>,
        chat_id: Option<i64>,
        numbers: &[(&str, i64)],
    ) {
        self.monitor
            .record(monitor_event(operation, outcome, code, chat_id, numbers));
    }

    // -- core ingest ----------------------------------------------------

    /// Ingest one update exactly once. See module docs for ordering.
    pub fn ingest(
        &mut self,
        update: &Update,
        source: IngestSource,
        now_unix: i64,
    ) -> Result<IngestOutcome, IngestError> {
        if update.update_id <= 0 {
            self.emit(
                "telegram_ingest_invalid",
                Outcome::Failed,
                Some("TELEGRAM_UPDATE_INVALID"),
                update.chat_id(),
                &[("update_id", update.update_id)],
            );
            return Err(IngestError::InvalidUpdate(
                "update_id must be positive".to_string(),
            ));
        }
        let classified = classify(update, now_unix);
        let stale = self
            .dedup_horizon
            .map(|h| update.update_id <= h)
            .unwrap_or(false);
        if stale || self.processed.contains(&update.update_id) {
            self.stats.duplicates += 1;
            if stale {
                self.stats.stale += 1;
            }
            self.emit(
                "telegram_ingest_duplicate",
                Outcome::Skipped,
                None,
                classified.chat_id,
                &[
                    ("update_id", update.update_id),
                    ("stale", i64::from(stale)),
                    ("kind_code", classified.kind.code()),
                ],
            );
            return Ok(IngestOutcome {
                update_id: update.update_id,
                kind: classified.kind,
                source,
                chat_id: classified.chat_id,
                message_id: classified.message_id,
                sender_id: classified.sender_id,
                duplicate: true,
                stale,
                out_of_order: false,
                spam_score: None,
                signal_codes: Vec::new(),
                automation_decision: None,
                automation_review_id: None,
                automation_suppressed_duplicate: false,
                existing_pending_review_id: None,
                escalation_review_id: None,
                scam_flagged: false,
                scam_score: 0,
                scam_rules: Vec::new(),
                join_request_queued: false,
                joins: 0,
                leaves: 0,
                bot_status: None,
                next_offset: self.next_offset,
            });
        }

        // Ordering evidence (wave 12). A never-seen id below the
        // offset is a late/out-of-order arrival: route it exactly
        // once like any other update, but never rewind the offset.
        // An id above the offset implies a gap; gaps are normal
        // under allowed_updates filtering, so they are counted for
        // readiness visibility and never block confirmation (holding
        // the offset at a filtered id would redeliver the same batch
        // forever and starve newer updates).
        let out_of_order = self.next_offset > 0 && update.update_id < self.next_offset;
        let gap_observed = if self.next_offset > 0 && update.update_id > self.next_offset {
            (update.update_id - self.next_offset) as u64
        } else {
            0
        };

        // Score + decide without mutating live state.
        let mut spam_score = None;
        let mut signal_codes = Vec::new();
        let mut decision = None;
        let mut automation_item = None;
        let mut automation_items: Vec<AutomationReviewItem> = Vec::new();
        let mut existing_pending_review_id: Option<u64> = None;
        let mut warning_for = None;
        let mut automation_suppressed = false;
        let mut fingerprint = None;
        let mut scam_item = None;
        let mut scam_score = 0u32;
        let mut scam_rules = Vec::new();
        if let Some(message) = classified.scoring_message {
            let body = message.body();
            if !body.is_empty() {
                fingerprint = Some(text_fingerprint(body));
            }
            let ctx = self.context.score_context(
                message.chat.id,
                message.from.as_ref().map(|u| u.id),
                classified.at_unix,
                fingerprint,
                self.config.new_member_window_secs,
            );
            let already_pending_id = self.engine.queue.pending().iter()
                .find(|i| i.chat_id == message.chat.id && i.message_id == message.message_id)
                .map(|i| i.id);
            if let Some(existing) = already_pending_id {
                automation_suppressed = true;
                existing_pending_review_id = Some(existing);
                let score = score_message(message, &ctx);
                spam_score = Some(score.value);
                signal_codes = score.signals.iter().map(|s| s.code.clone()).collect();
            } else {
                let mut clone = self.engine.clone();
                let (dec, score) = clone.evaluate(message, &ctx, now_unix);
                spam_score = Some(score.value);
                signal_codes = score.signals.iter().map(|s| s.code.clone()).collect();
                // Wave 14 flood control for the human queue itself: a
                // sender flooding (or repeating scam posts) must not
                // bury the reviewer under identical proposals. When a
                // pending proposal already covers this chat+user+rule,
                // suppress the duplicate; the message is still scored,
                // scam-flagged per message and counted in analytics,
                // and a fresh proposal queues again once the human has
                // decided the pending one.
                let duplicate_existing_id = match &dec {
                    Decision::QueuedForReview { rule_id, .. } => {
                        message.from.as_ref().map(|u| u.id).and_then(|sender| {
                            self.engine.queue.pending().iter().find(|i| {
                                i.chat_id == message.chat.id
                                    && i.user_id == sender
                                    && &i.rule_id == rule_id
                            }).map(|i| i.id)
                        })
                    }
                    _ => None,
                };
                if let Some(existing) = duplicate_existing_id {
                    automation_suppressed = true;
                    existing_pending_review_id = Some(existing);
                } else {
                    if let Decision::QueuedForReview { review_id, .. } = &dec {
                        automation_item = clone.queue.get(*review_id).cloned();
                    }
                    // Wave-16: any other item the clone queued (warn
                    // escalation) is journaled with this update too,
                    // so replay rebuilds it exactly once.
                    let live_ids: std::collections::HashSet<u64> =
                        self.engine.queue.items().iter().map(|i| i.id).collect();
                    automation_items = clone.queue.items().iter()
                        .filter(|i| !live_ids.contains(&i.id))
                        .filter(|i| Some(i.id) != automation_item.as_ref().map(|a| a.id))
                        .cloned().collect();
                    if matches!(dec, Decision::Warn { .. }) && !self.engine.dry_run {
                        if let Some(sender) = message.from.as_ref().map(|u| u.id) {
                            warning_for = Some((message.chat.id, sender));
                        }
                    }
                    decision = Some(dec);
                }
            }
            // Anti-scam flag -> human review queue only. Never a report,
            // never an action. Mirrors ScamReviewQueue::ingest, but the
            // item is journaled before it is applied.
            let flags = flag_message(body);
            scam_score = flag_score(&flags);
            if scam_score >= FLAG_THRESHOLD
                && !self.scam_queue.items.iter().any(|i| {
                    i.chat_id == message.chat.id && i.message_id == message.message_id
                })
            {
                scam_rules = flags.iter().map(|f| f.rule.clone()).collect();
                scam_item = Some(ScamReviewItem {
                    chat_id: message.chat.id,
                    message_id: message.message_id,
                    sender_id: message.from.as_ref().map(|u| u.id),
                    timestamp_unix: classified.at_unix,
                    flags,
                    score: scam_score,
                    state: crate::reporting::ReviewState::Pending,
                    reviewed_by: None,
                });
            } else if scam_score >= FLAG_THRESHOLD {
                scam_rules = flags.iter().map(|f| f.rule.clone()).collect();
            }
        }

        // Poll / poll-answer updates carry no chat: attribute them to
        // the chat whose tracked poll they reference, when known.
        // The resolved contribution is journaled, so replay agrees.
        let mut recorded = classified.recorded.clone();
        if recorded.is_none() {
            if let Some(poll_id) = &classified.poll_id {
                if let Some(chat_id) = self.analytics.poll_chat(poll_id) {
                    recorded = Some(RecordedEvent {
                        chat_id,
                        at_unix: classified.at_unix,
                        poll_votes: classified.poll_votes,
                        poll_id: Some(poll_id.clone()),
                        poll_total_voters: classified.poll_total_voters,
                        ..Default::default()
                    });
                }
            }
        }
        let join_request = classified.join_request.clone().filter(|req| {
            !self
                .join_requests
                .iter()
                .any(|p| p.chat_id == req.chat_id && p.user_id == req.user_id)
        });
        let record = IngestRecord {
            update_id: update.update_id,
            kind: classified.kind,
            chat_id: classified.chat_id,
            message_id: classified.message_id,
            sender_id: classified.sender_id,
            at_unix: classified.at_unix,
            recorded,
            spam_score,
            signal_codes: signal_codes.clone(),
            automation_decision: decision.clone(),
            automation_item,
            automation_items: automation_items.clone(),
            automation_suppressed_duplicate: automation_suppressed,
            warning_for,
            scam_item: scam_item.clone(),
            scam_score,
            join_request: join_request.clone(),
            joined_user_ids: classified.joined_user_ids.clone(),
            left_user_ids: classified.left_user_ids.clone(),
            text_fingerprint: fingerprint,
            context_message: classified.context_message,
            bot_status: classified.bot_status.clone(),
        };

        // Commit point: journal first, live state only after success.
        let entry = JournalEntry::Update {
            record: Box::new(record.clone()),
        };
        if let Err(e) = self.store.commit_entry(&entry) {
            self.emit(
                "telegram_ingest_store_failed",
                Outcome::Failed,
                Some("TELEGRAM_INGEST_STORE_FAILED"),
                classified.chat_id,
                &[("update_id", update.update_id)],
            );
            return Err(e);
        }
        self.apply_record(&record);
        if out_of_order {
            self.stats.out_of_order += 1;
        }
        self.stats.gaps_observed += gap_observed;

        let automation_review_id = match &decision {
            Some(Decision::QueuedForReview { review_id, .. }) => Some(*review_id),
            _ => None,
        };
        let outcome = IngestOutcome {
            update_id: update.update_id,
            kind: classified.kind,
            source,
            chat_id: classified.chat_id,
            message_id: classified.message_id,
            sender_id: classified.sender_id,
            duplicate: false,
            stale: false,
            out_of_order,
            spam_score,
            signal_codes,
            automation_decision: decision,
            automation_review_id,
            automation_suppressed_duplicate: automation_suppressed,
            existing_pending_review_id,
            escalation_review_id: automation_items.iter()
                .find(|i| i.rule_id.ends_with(":escalation")).map(|i| i.id),
            scam_flagged: scam_item.is_some(),
            scam_score,
            scam_rules,
            join_request_queued: join_request.is_some(),
            joins: classified.joins,
            leaves: classified.leaves,
            bot_status: classified.bot_status.clone(),
            next_offset: self.next_offset,
        };
        self.emit(
            "telegram_ingest_update",
            Outcome::Ok,
            None,
            classified.chat_id,
            &[
                ("update_id", update.update_id),
                ("kind_code", classified.kind.code()),
                ("spam_score", spam_score.map(i64::from).unwrap_or(-1)),
                ("scam_flagged", i64::from(outcome.scam_flagged)),
                (
                    "automation_queued",
                    i64::from(automation_review_id.is_some()),
                ),
                ("out_of_order", i64::from(out_of_order)),
                ("next_offset", self.next_offset),
            ],
        );
        if outcome.scam_flagged {
            self.emit(
                "telegram_scam_flag_raised",
                Outcome::Observed,
                None,
                classified.chat_id,
                &[
                    ("update_id", update.update_id),
                    ("message_id", classified.message_id.unwrap_or(0)),
                    ("score", i64::from(scam_score)),
                ],
            );
        }
        if outcome.join_request_queued {
            self.emit(
                "telegram_join_request_queued",
                Outcome::Observed,
                None,
                classified.chat_id,
                &[("update_id", update.update_id)],
            );
        }
        if let Some(status) = &classified.bot_status {
            self.emit(
                "telegram_bot_status_changed",
                Outcome::Observed,
                None,
                classified.chat_id,
                &[
                    ("update_id", update.update_id),
                    ("status_code", bot_status_code(status)),
                ],
            );
        }
        Ok(outcome)
    }

    fn apply_entry(&mut self, entry: &JournalEntry) {
        match entry {
            JournalEntry::Update { record } => {
                if !self.processed.contains(&record.update_id)
                    && !self
                        .dedup_horizon
                        .map(|h| record.update_id <= h)
                        .unwrap_or(false)
                {
                    self.apply_record(record);
                }
            }
            JournalEntry::MemberCount { chat_id, count, at_unix } => {
                self.analytics.set_member_count_at(*chat_id, *count, *at_unix);
            }
            JournalEntry::JoinResolved { chat_id, user_id } => {
                self.join_requests
                    .retain(|p| !(p.chat_id == *chat_id && p.user_id == *user_id));
            }
            JournalEntry::ScamReviewDecided {
                chat_id,
                message_id,
                confirm,
                reviewer,
            } => {
                self.scam_queue.decide(*chat_id, *message_id, *confirm, reviewer);
            }
            JournalEntry::AutomationReviewDecided {
                review_id,
                approved,
                reviewer,
                at_unix,
            } => {
                if *approved {
                    let _ = self.engine.queue.approve(*review_id, reviewer, *at_unix);
                } else {
                    let _ = self.engine.queue.reject(*review_id);
                }
            }
        }
    }

    /// The one apply path for a committed record, live and replay.
    fn apply_record(&mut self, record: &IngestRecord) {
        if let Some(recorded) = &record.recorded {
            self.analytics.apply_recorded(recorded);
        }
        if let Some(item) = &record.automation_item {
            if self.engine.queue.restore_item(item.clone()) {
                self.stats.automation_queued += 1;
            }
        }
        for item in &record.automation_items {
            if self.engine.queue.restore_item(item.clone()) {
                self.stats.automation_queued += 1;
                if item.rule_id.ends_with(":escalation") {
                    self.stats.escalation_proposals += 1;
                }
            }
        }
        if record.automation_suppressed_duplicate {
            self.stats.automation_suppressed_duplicates += 1;
        }
        if let Some((chat_id, user_id)) = record.warning_for {
            self.engine.record_warning(chat_id, user_id);
        }
        if let Some(item) = &record.scam_item {
            if self.scam_queue.restore_item(item.clone()) {
                self.stats.scam_flags += 1;
            }
        }
        if let Some(req) = &record.join_request {
            if !self
                .join_requests
                .iter()
                .any(|p| p.chat_id == req.chat_id && p.user_id == req.user_id)
            {
                self.join_requests.push(req.clone());
                self.stats.join_requests_queued += 1;
            }
        }
        self.context.apply_record(record);
        match record.kind {
            UpdateKind::EditedChannelPost => self.stats.edited_channel_posts += 1,
            UpdateKind::MessageReaction | UpdateKind::MessageReactionCount => {
                self.stats.reactions += 1
            }
            UpdateKind::CallbackQuery => self.stats.callback_queries += 1,
            UpdateKind::Poll => self.stats.poll_updates += 1,
            UpdateKind::PollAnswer => self.stats.poll_answers += 1,
            _ => {}
        }
        if let Some(r) = &record.recorded {
            self.stats.service_events += r.service_events;
        }
        self.processed.insert(record.update_id);
        while self.processed.len() > self.config.dedup_retention {
            if let Some(oldest) = self.processed.iter().next().copied() {
                self.processed.remove(&oldest);
                self.dedup_horizon = Some(self.dedup_horizon.map_or(oldest, |h| h.max(oldest)));
            } else {
                break;
            }
        }
        self.next_offset = self.next_offset.max(record.update_id.saturating_add(1));
        self.stats.processed += 1;
    }

    // -- polling ----------------------------------------------------------

    /// One long-poll round: `getUpdates` from the persisted offset,
    /// ingest the batch in `update_id` order. The offset confirmed to
    /// Telegram on the *next* call is exactly the journal-committed
    /// offset. A store failure stops the batch mid-way (earlier updates
    /// stay committed; the failed one is redelivered next round).
    pub fn poll_once<T: Transport>(
        &mut self,
        api: &BotApi<T>,
        now_unix: i64,
    ) -> Result<PollOutcome, IngestError> {
        let batch = match api.get_updates_batch(self.next_offset, self.config.poll_timeout_secs) {
            Ok(batch) => batch,
            Err(e) => {
                self.stats.poll_failures += 1;
                if e.is_rate_limited() {
                    self.stats.rate_limited_polls += 1;
                }
                let outcome = if e.is_conflict() {
                    Outcome::Refused
                } else {
                    Outcome::Failed
                };
                let code = e.cause_code();
                self.emit(
                    "telegram_poll_failed",
                    outcome,
                    Some(&code),
                    None,
                    &[
                        ("next_offset", self.next_offset),
                        ("retry_after_secs", e.retry_after_secs().unwrap_or(-1)),
                    ],
                );
                return Err(IngestError::Api(e));
            }
        };
        // Batch normalization (wave 12): measure disorder as
        // received, sort into update_id order (stable, so equal ids
        // keep arrival order and dedup decides), and skip
        // structurally invalid elements instead of letting one bad
        // element stall the stream forever. Valid updates after an
        // invalid one still commit, and the offset advancing past
        // them confirms the invalid element away on the next poll.
        // A store failure still stops the batch mid-way: earlier
        // updates stay committed, the failed one is redelivered.
        let mut updates = batch.updates;
        // Wave 13: malformed elements are counted and confirmed away
        // (bounded offset jump) instead of stalling the stream; the
        // valid updates around them process normally below.
        let malformed = batch.invalid.len();
        if malformed > 0 {
            self.stats.invalid_skipped += malformed as u64;
            self.stats.malformed_elements += malformed as u64;
            for element in &batch.invalid {
                self.emit(
                    if element.reason_code.starts_with("non_positive") {
                        "telegram_ingest_invalid"
                    } else {
                        "telegram_ingest_malformed_element"
                    },
                    Outcome::Failed,
                    Some("TELEGRAM_UPDATE_MALFORMED_ELEMENT"),
                    None,
                    &[("update_id", element.update_id.unwrap_or(0))],
                );
            }
        }
        let malformed_ids: Vec<i64> =
            batch.invalid.iter().filter_map(|e| e.update_id).collect();
        let received = updates.len() + malformed;
        let batch_disorder = updates
            .windows(2)
            .filter(|pair| pair[1].update_id < pair[0].update_id)
            .count();
        updates.sort_by_key(|u| u.update_id);
        let mut outcomes = Vec::with_capacity(updates.len());
        let mut invalid_skipped = malformed;
        for update in &updates {
            if update.update_id <= 0 {
                invalid_skipped += 1;
                self.stats.invalid_skipped += 1;
                self.emit(
                    "telegram_ingest_invalid",
                    Outcome::Failed,
                    Some("TELEGRAM_UPDATE_INVALID"),
                    update.chat_id(),
                    &[("update_id", update.update_id)],
                );
                continue;
            }
            outcomes.push(self.ingest(update, IngestSource::Polling, now_unix)?);
        }
        // Confirm past malformed ids only after the valid batch has
        // committed. getUpdates returns the earliest unconfirmed
        // updates, so this cannot skip an undelivered valid update at
        // or below a malformed id; the jump bound guards against a
        // pathological id parking the offset in the future. On
        // restart the offset recovers from committed ids, the
        // malformed element is redelivered and skipped again — never
        // a stall, never a duplicate route.
        for id in malformed_ids {
            if id >= self.next_offset && id - self.next_offset <= 1_000_000 {
                self.next_offset = self.next_offset.max(id.saturating_add(1));
            }
        }
        let duplicates = outcomes.iter().filter(|o| o.duplicate).count();
        Ok(PollOutcome {
            received,
            processed: outcomes.len() - duplicates,
            duplicates,
            next_offset: self.next_offset,
            outcomes,
            invalid_skipped,
            batch_disorder,
        })
    }

    /// Bounded polling loop with backoff. `sleep` is injected so the
    /// unified binary controls scheduling and tests never really sleep.
    /// Retryable failures back off per [`BackoffPolicy`]: 429 waits
    /// Telegram's full `retry_after` (no early retry), transport/5xx
    /// grow exponentially with jitter. Non-retryable failures (401
    /// bad token, 409 webhook/other poller active) return at once
    /// instead of hammering Telegram. Long waits sleep in chunks of
    /// at most 5 s so `should_stop` stays responsive even during a
    /// long flood-control wait; stopping mid-wait returns the totals
    /// so far and the offset is exactly the last committed offset.
    pub fn poll_loop<T: Transport>(
        &mut self,
        api: &BotApi<T>,
        max_rounds: usize,
        now_unix: &dyn Fn() -> i64,
        should_stop: &dyn Fn() -> bool,
        sleep: &mut dyn FnMut(Duration),
    ) -> Result<PollLoopOutcome, IngestError> {
        let mut total = PollLoopOutcome {
            next_offset: self.next_offset,
            ..Default::default()
        };
        let mut consecutive_failures = 0u32;
        // Cheap xorshift jitter source, seeded per loop from time and
        // pid: enough to de-synchronize retries, no RNG dependency,
        // and never used for anything security-sensitive.
        let mut jitter_state = (now_unix() as u64)
            ^ ((std::process::id() as u64) << 32)
            ^ 0x9e37_79b9_7f4a_7c15;
        let mut next_jitter = move || {
            jitter_state ^= jitter_state << 13;
            jitter_state ^= jitter_state >> 7;
            jitter_state ^= jitter_state << 17;
            (jitter_state % 10_000) as f64 / 10_000.0
        };
        while total.rounds < max_rounds && !should_stop() {
            total.rounds += 1;
            match self.poll_once(api, now_unix()) {
                Ok(round) => {
                    consecutive_failures = 0;
                    total.received += round.received;
                    total.processed += round.processed;
                    total.duplicates += round.duplicates;
                    total.invalid_skipped += round.invalid_skipped;
                    total.next_offset = round.next_offset;
                }
                Err(IngestError::Api(e)) if e.retryable() => {
                    total.failures += 1;
                    if e.is_rate_limited() {
                        total.rate_limited += 1;
                    }
                    consecutive_failures += 1;
                    let delay = self
                        .config
                        .backoff
                        .delay_for(&e, consecutive_failures, next_jitter())
                        .unwrap_or(Duration::from_secs(1));
                    if total.rounds >= max_rounds {
                        break;
                    }
                    // Interruptible chunked sleep.
                    let mut remaining = delay;
                    while remaining > Duration::ZERO && !should_stop() {
                        let chunk = remaining.min(Duration::from_secs(5));
                        sleep(chunk);
                        total.backoff_secs_total += chunk.as_secs();
                        remaining -= chunk;
                    }
                    if should_stop() {
                        break;
                    }
                }
                Err(e) => return Err(e),
            }
        }
        total.next_offset = self.next_offset;
        Ok(total)
    }

    // -- webhook ----------------------------------------------------------

    /// Verify + parse + ingest one webhook delivery. Map `Err` to HTTP
    /// with [`IngestError::webhook_http_status`]; answer 200 only on
    /// `Ok` (including duplicates, which Telegram should stop retrying).
    pub fn handle_webhook(
        &mut self,
        receiver: &WebhookReceiver,
        presented_secret: Option<&str>,
        body: &[u8],
        now_unix: i64,
    ) -> Result<IngestOutcome, IngestError> {
        let update = match receiver.parse(presented_secret, body) {
            Ok(update) => update,
            Err(e) => {
                if matches!(e, IngestError::WebhookRejected) {
                    self.stats.webhook_rejected += 1;
                    self.emit(
                        "telegram_webhook_rejected",
                        Outcome::Refused,
                        Some("TELEGRAM_WEBHOOK_SECRET_REJECTED"),
                        None,
                        &[("body_bytes", body.len() as i64)],
                    );
                } else {
                    let code = e.cause_code();
                    self.emit(
                        "telegram_webhook_parse_failed",
                        Outcome::Failed,
                        Some(&code),
                        None,
                        &[("body_bytes", body.len() as i64)],
                    );
                }
                return Err(e);
            }
        };
        self.ingest(&update, IngestSource::Webhook, now_unix)
    }

    // -- human decisions (journal-first) ----------------------------------

    fn commit_then_apply(&mut self, entry: JournalEntry) -> Result<(), IngestError> {
        self.store.commit_entry(&entry).map_err(|e| {
            self.emit(
                "telegram_ingest_store_failed",
                Outcome::Failed,
                Some("TELEGRAM_INGEST_STORE_FAILED"),
                None,
                &[],
            );
            e
        })?;
        self.apply_entry(&entry);
        Ok(())
    }

    /// Record a member-count snapshot (`getChatMemberCount`) durably.
    pub fn set_member_count(&mut self, chat_id: i64, count: i64) -> Result<(), IngestError> {
        self.set_member_count_at(chat_id, count, 0)
    }

    /// Timestamped variant: feeds member-count history / growth
    /// insights, journaled with the same commit ordering.
    pub fn set_member_count_at(
        &mut self,
        chat_id: i64,
        count: i64,
        at_unix: i64,
    ) -> Result<(), IngestError> {
        self.commit_then_apply(JournalEntry::MemberCount { chat_id, count, at_unix })
    }

    /// Human scam-review decision. Confirming only marks the item;
    /// turning it into a report draft stays a separate human step
    /// (`reporting::draft_from_review`). Returns false when no pending
    /// item matches (nothing journaled).
    pub fn decide_scam_review(
        &mut self,
        chat_id: i64,
        message_id: i64,
        confirm: bool,
        reviewer: &str,
    ) -> Result<bool, IngestError> {
        let pending = self.scam_queue.items.iter().any(|i| {
            i.chat_id == chat_id
                && i.message_id == message_id
                && i.state == crate::reporting::ReviewState::Pending
        });
        if !pending {
            return Ok(false);
        }
        self.commit_then_apply(JournalEntry::ScamReviewDecided {
            chat_id,
            message_id,
            confirm,
            reviewer: redact_token_like(reviewer),
        })?;
        self.emit(
            "telegram_scam_review_decided",
            Outcome::Ok,
            None,
            Some(chat_id),
            &[
                ("message_id", message_id),
                ("confirmed", i64::from(confirm)),
            ],
        );
        Ok(true)
    }

    /// Human automation-review approval. Returns the proposed action
    /// plus its bound confirmation for `BotApi::moderate`; ingestion
    /// executes nothing itself.
    pub fn approve_automation_review(
        &mut self,
        review_id: u64,
        approved_by: &str,
        now_unix: i64,
    ) -> Result<AutomationApproval, IngestError> {
        let item = self
            .engine
            .queue
            .get(review_id)
            .filter(|i| i.status == crate::automation::ReviewStatus::Pending)
            .cloned();
        let Some(item) = item else {
            return Ok(AutomationApproval::NotPending);
        };
        self.commit_then_apply(JournalEntry::AutomationReviewDecided {
            review_id,
            approved: true,
            reviewer: redact_token_like(approved_by),
            at_unix: now_unix,
        })?;
        self.emit(
            "telegram_automation_review_decided",
            Outcome::Ok,
            None,
            Some(item.chat_id),
            &[("review_id", review_id as i64), ("approved", 1)],
        );
        Ok(match item.proposed {
            Some(action) => AutomationApproval::ApprovedAction {
                action,
                confirmation: crate::model::HumanConfirmation::confirm(
                    action,
                    approved_by,
                    now_unix,
                ),
            },
            None => AutomationApproval::ApprovedNoAction,
        })
    }

    pub fn reject_automation_review(
        &mut self,
        review_id: u64,
        reviewer: &str,
    ) -> Result<bool, IngestError> {
        let pending = self
            .engine
            .queue
            .get(review_id)
            .map(|i| i.status == crate::automation::ReviewStatus::Pending)
            .unwrap_or(false);
        if !pending {
            return Ok(false);
        }
        self.commit_then_apply(JournalEntry::AutomationReviewDecided {
            review_id,
            approved: false,
            reviewer: redact_token_like(reviewer),
            at_unix: 0,
        })?;
        Ok(true)
    }

    /// Mark a join request resolved by the human. Call the Bot API
    /// approve/decline *first*, then this: a crash in between leaves
    /// the request pending here (safe to retry) instead of losing it.
    pub fn resolve_join_request(
        &mut self,
        chat_id: i64,
        user_id: i64,
    ) -> Result<bool, IngestError> {
        if !self
            .join_requests
            .iter()
            .any(|p| p.chat_id == chat_id && p.user_id == user_id)
        {
            return Ok(false);
        }
        self.commit_then_apply(JournalEntry::JoinResolved { chat_id, user_id })?;
        Ok(true)
    }

    // -- compaction ---------------------------------------------------------

    /// Snapshot live state and truncate the journal. Safe to call any
    /// time; exactly-once, queues, analytics and offset are preserved.
    /// Decided review items are kept for audit in v0.1, so compaction
    /// bounds the journal, not decided-history growth.
    pub fn compact(&mut self, now_unix: i64) -> Result<u64, IngestError> {
        self.context.prune(now_unix);
        let snapshot = IngestSnapshot {
            version: 1,
            generation: 0, // stamped by the store
            next_offset: self.next_offset,
            processed_ids: self.processed.iter().copied().collect(),
            dedup_horizon: self.dedup_horizon,
            analytics: self.analytics.export_state(),
            automation_items: self.engine.queue.items().to_vec(),
            automation_next_id: self.engine.queue.next_id(),
            warnings: self.engine.warnings_snapshot(),
            scam_items: self.scam_queue.items.clone(),
            join_requests: self.join_requests.clone(),
            recent_messages: self
                .context
                .recent
                .iter()
                .map(|((c, u), t)| (*c, *u, t.clone()))
                .collect(),
            joined_at: self
                .context
                .joined_at
                .iter()
                .map(|((c, u), t)| (*c, *u, *t))
                .collect(),
            fingerprints: self
                .context
                .fingerprints
                .iter()
                .map(|((c, fp), t)| (*c, *fp, t.clone()))
                .collect(),
            stats: self.stats,
        };
        let generation = self.store.compact(snapshot)?;
        self.emit(
            "telegram_ingest_compacted",
            Outcome::Ok,
            None,
            None,
            &[
                ("generation", generation as i64),
                ("next_offset", self.next_offset),
                ("processed_retained", self.processed.len() as i64),
            ],
        );
        Ok(generation)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::automation::{Rule, RuleAction, Trigger};
    use crate::bot_api::MockTransport;
    use crate::model::BotToken;
    use serde_json::{json, Value};

    const CHAT: i64 = -1001;
    const NOW: i64 = 1_760_000_000;

    fn engine() -> AutomationEngine {
        AutomationEngine::new(
            vec![Rule {
                id: "spam-review".to_string(),
                chat_id: CHAT,
                trigger: Trigger::SpamScoreAtLeast(40),
                action: RuleAction::QueueReview,
                enabled: true,
            }],
            true,
        )
    }

    fn ingestor() -> (Ingestor<MemoryStore>, VecMonitorSink) {
        let sink = VecMonitorSink::new();
        let ing = Ingestor::open(
            MemoryStore::new(),
            engine(),
            IngestConfig::default(),
            Box::new(sink.clone()),
        )
        .unwrap();
        (ing, sink)
    }

    fn update(value: Value) -> Update {
        serde_json::from_value(value).unwrap()
    }

    fn message(update_id: i64, message_id: i64, sender: i64, text: &str, date: i64) -> Update {
        update(json!({
            "update_id": update_id,
            "message": {
                "message_id": message_id, "date": date,
                "chat": {"id": CHAT, "type": "supergroup", "title": "Own group"},
                "from": {"id": sender, "is_bot": false, "first_name": "Member"},
                "text": text, "entities": []
            }
        }))
    }

    fn scam_text() -> String {
        // Persian guaranteed-profit phrase as encoded data (english-gate).
        format!(
            "{} guaranteed profit, double your money, send to wallet https://bit.ly/x",
            unified_core::encoded_text::dw("7d167c2d7d0a857d0f7d137c207e297c237e29")
        )
    }

    #[test]
    fn dedup_replay_is_exactly_once_for_queues_and_analytics() {
        let (mut ing, sink) = ingestor();
        let clean = message(1, 10, 42, "hello everyone", NOW);
        let scam = message(2, 11, 99, &scam_text(), NOW + 10);
        let o1 = ing.ingest(&clean, IngestSource::Polling, NOW).unwrap();
        let o2 = ing.ingest(&scam, IngestSource::Polling, NOW).unwrap();
        assert!(!o1.duplicate && o1.spam_score == Some(0));
        assert!(o2.scam_flagged && o2.automation_review_id.is_some(), "{o2:?}");
        assert_eq!(ing.next_offset(), 3);
        // Replay both (crash before offset confirmation / webhook retry).
        for u in [&clean, &scam] {
            let dup = ing.ingest(u, IngestSource::Replay, NOW).unwrap();
            assert!(dup.duplicate && !dup.scam_flagged);
        }
        let snap = ing.analytics().snapshot(CHAT);
        assert_eq!(snap.messages, 2, "analytics counted each update once");
        assert_eq!(ing.scam_queue().pending().len(), 1);
        assert_eq!(ing.engine().queue.pending().len(), 1);
        assert_eq!(ing.stats().processed, 2);
        assert_eq!(ing.stats().duplicates, 2);
        // Monitor reality check: 2 processed + 2 duplicates + 1 scam flag.
        let ops = sink.operations();
        assert_eq!(ops.iter().filter(|o| *o == "telegram_ingest_update").count(), 2);
        assert_eq!(ops.iter().filter(|o| *o == "telegram_ingest_duplicate").count(), 2);
        assert_eq!(ops.iter().filter(|o| *o == "telegram_scam_flag_raised").count(), 1);
        let rendered = format!("{:?}", sink.events());
        assert!(!rendered.contains("guaranteed profit"), "no message text in monitor");
    }

    #[test]
    fn poll_once_advances_offset_and_confirms_on_next_call() {
        let (mut ing, _sink) = ingestor();
        let mock = MockTransport::new();
        mock.expect_ok(
            "getUpdates",
            json!([
                {"update_id": 7, "message": {"message_id": 1, "date": NOW,
                    "chat": {"id": CHAT, "type": "supergroup"},
                    "from": {"id": 42, "is_bot": false, "first_name": "A"},
                    "text": "hi", "entities": []}},
                {"update_id": 8, "message": {"message_id": 2, "date": NOW,
                    "chat": {"id": CHAT, "type": "supergroup"},
                    "new_chat_members": [{"id": 50, "is_bot": false, "first_name": "New"}]}}
            ]),
        );
        mock.expect_ok("getUpdates", json!([]));
        let api = BotApi::new(
            BotToken::new("123456789:AAEexampleTokenValue_1234567890abc").unwrap(),
            mock,
        );
        let round = ing.poll_once(&api, NOW).unwrap();
        assert_eq!((round.received, round.processed, round.next_offset), (2, 2, 9));
        assert_eq!(round.outcomes[1].joins, 1);
        let round2 = ing.poll_once(&api, NOW).unwrap();
        assert_eq!(round2.received, 0);
        let calls = api.transport().calls.lock().unwrap();
        assert_eq!(calls[0].1["offset"], json!(0));
        assert_eq!(calls[1].1["offset"], json!(9), "offset confirmed only after journal commit");
        assert_eq!(ing.analytics().snapshot(CHAT).joins, 1);
    }

    #[test]
    fn webhook_secret_checked_before_parse_and_duplicates_ok() {
        let (mut ing, sink) = ingestor();
        let receiver = WebhookReceiver::new(WebhookSecret::new("s3cret_value-1").unwrap());
        let body = serde_json::to_vec(&json!({
            "update_id": 5, "message": {"message_id": 3, "date": NOW,
                "chat": {"id": CHAT, "type": "supergroup"},
                "from": {"id": 42, "is_bot": false, "first_name": "A"},
                "text": "hello", "entities": []}
        }))
        .unwrap();
        // Wrong/missing secret: rejected, body never parsed or stored.
        for presented in [None, Some("wrong"), Some("s3cret_value-2")] {
            let err = ing.handle_webhook(&receiver, presented, &body, NOW).unwrap_err();
            assert_eq!(err, IngestError::WebhookRejected);
            assert_eq!(err.webhook_http_status(), 401);
        }
        assert_eq!(ing.stats().processed, 0);
        assert_eq!(ing.next_offset(), 0);
        // Garbage body with right secret: parse error, no state change.
        let err = ing
            .handle_webhook(&receiver, Some("s3cret_value-1"), b"not json", NOW)
            .unwrap_err();
        assert_eq!(err.webhook_http_status(), 400);
        // Right secret: processed once; Telegram retry deduped with Ok.
        let ok = ing.handle_webhook(&receiver, Some("s3cret_value-1"), &body, NOW).unwrap();
        assert!(!ok.duplicate);
        let dup = ing.handle_webhook(&receiver, Some("s3cret_value-1"), &body, NOW).unwrap();
        assert!(dup.duplicate);
        assert_eq!(ing.analytics().snapshot(CHAT).messages, 1);
        let ops = sink.operations();
        assert_eq!(ops.iter().filter(|o| *o == "telegram_webhook_rejected").count(), 3);
        assert_eq!(ops.iter().filter(|o| *o == "telegram_webhook_parse_failed").count(), 1);
        let rendered = format!("{:?}", sink.events());
        assert!(!rendered.contains("s3cret_value"), "secret never monitored");
    }

    #[test]
    fn store_failure_applies_nothing_and_retry_succeeds() {
        let (mut ing, sink) = ingestor();
        let scam = message(1, 10, 99, &scam_text(), NOW);
        ing.store_mut().fail_next_commit();
        let err = ing.ingest(&scam, IngestSource::Polling, NOW).unwrap_err();
        assert!(matches!(err, IngestError::Store(_)));
        assert_eq!(ing.next_offset(), 0, "offset must not advance on store failure");
        assert_eq!(ing.analytics().snapshot(CHAT).messages, 0);
        assert!(ing.scam_queue().pending().is_empty());
        assert!(ing.engine().queue.pending().is_empty());
        let ok = ing.ingest(&scam, IngestSource::Polling, NOW).unwrap();
        assert!(ok.scam_flagged);
        assert_eq!(ing.next_offset(), 2);
        assert!(sink.operations().contains(&"telegram_ingest_store_failed".to_string()));
    }

    fn temp_dir(name: &str) -> PathBuf {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static N: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "unified-telegram-ingest-{name}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn file_store_restart_replay_torn_tail_and_human_decisions() {
        let dir = temp_dir("restart");
        let scam = message(1, 10, 99, &scam_text(), NOW);
        let join_req = update(json!({
            "update_id": 2,
            "chat_join_request": {"chat": {"id": CHAT, "type": "supergroup"},
                "from": {"id": 60, "is_bot": false, "first_name": "Ask"}, "date": NOW}
        }));
        {
            let mut ing = Ingestor::open(
                FileStore::open(&dir).unwrap(),
                engine(),
                IngestConfig::default(),
                Box::new(VecMonitorSink::new()),
            )
            .unwrap();
            ing.ingest(&scam, IngestSource::Polling, NOW).unwrap();
            let o = ing.ingest(&join_req, IngestSource::Polling, NOW).unwrap();
            assert!(o.join_request_queued);
            ing.set_member_count(CHAT, 128).unwrap();
            assert!(ing.decide_scam_review(CHAT, 10, false, "owner").unwrap());
            assert!(ing.resolve_join_request(CHAT, 60).unwrap());
        }
        // Simulate a torn journal tail from a crash mid-append.
        {
            let mut f = std::fs::OpenOptions::new()
                .append(true)
                .open(dir.join("journal.jsonl"))
                .unwrap();
            f.write_all(b"{\"generation\":0,\"entry\":{\"entry\":\"upd").unwrap();
        }
        {
            let mut ing = Ingestor::open(
                FileStore::open(&dir).unwrap(),
                engine(),
                IngestConfig::default(),
                Box::new(VecMonitorSink::new()),
            )
            .unwrap();
            assert_eq!(ing.next_offset(), 3);
            assert_eq!(ing.analytics().snapshot(CHAT).member_count, 128);
            assert_eq!(ing.analytics().snapshot(CHAT).messages, 1);
            assert!(ing.scam_queue().pending().is_empty(), "dismissed flag stays dismissed");
            assert!(ing.pending_join_requests().is_empty());
            let dup = ing.ingest(&scam, IngestSource::Replay, NOW).unwrap();
            assert!(dup.duplicate, "replay after restart deduped");
            // Journal still appendable after torn-tail repair.
            ing.ingest(&message(3, 12, 42, "after restart", NOW), IngestSource::Polling, NOW)
                .unwrap();
        }
        let ing = Ingestor::open(
            FileStore::open(&dir).unwrap(),
            engine(),
            IngestConfig::default(),
            Box::new(VecMonitorSink::new()),
        )
        .unwrap();
        assert_eq!(ing.next_offset(), 4);
        assert_eq!(ing.analytics().snapshot(CHAT).messages, 2);
        // Journal carries no message text and no token-shaped string.
        let journal = std::fs::read_to_string(dir.join("journal.jsonl")).unwrap();
        assert!(!journal.contains("guaranteed profit"));
        assert!(!journal.contains("AAEexample"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn compaction_preserves_state_including_crash_window() {
        let sink = VecMonitorSink::new();
        let mut ing = Ingestor::open(
            MemoryStore::new(),
            engine(),
            IngestConfig::default(),
            Box::new(sink.clone()),
        )
        .unwrap();
        let scam = message(1, 10, 99, &scam_text(), NOW);
        ing.ingest(&scam, IngestSource::Polling, NOW).unwrap();
        ing.ingest(&message(2, 11, 42, "hello", NOW), IngestSource::Polling, NOW)
            .unwrap();
        // Crash window: snapshot durable, journal not yet truncated.
        ing.store_mut().set_keep_journal_on_compact(true);
        ing.compact(NOW).unwrap();
        assert!(ing.store().journal_len() > 0);
        let store = std::mem::replace(ing.store_mut(), MemoryStore::new());
        let mut ing2 = Ingestor::open(store, engine(), IngestConfig::default(), Box::new(sink))
            .unwrap();
        assert_eq!(ing2.next_offset(), 3);
        assert_eq!(ing2.analytics().snapshot(CHAT).messages, 2, "no double-apply after compaction");
        assert_eq!(ing2.scam_queue().pending().len(), 1);
        assert!(ing2.ingest(&scam, IngestSource::Replay, NOW).unwrap().duplicate);
        // Normal compaction truncates.
        ing2.store_mut().set_keep_journal_on_compact(false);
        ing2.compact(NOW).unwrap();
        assert_eq!(ing2.store().journal_len(), 0);
    }

    #[test]
    fn join_leave_bot_status_and_unknown_kind_advance_offset() {
        let (mut ing, sink) = ingestor();
        let join = update(json!({
            "update_id": 1, "chat_member": {"chat": {"id": CHAT, "type": "supergroup"},
                "from": {"id": 50, "is_bot": false, "first_name": "New"}, "date": NOW,
                "old_chat_member": {"user": {"id": 50, "is_bot": false, "first_name": "New"}, "status": "left"},
                "new_chat_member": {"user": {"id": 50, "is_bot": false, "first_name": "New"}, "status": "member"}}
        }));
        let bot_demoted = update(json!({
            "update_id": 2, "my_chat_member": {"chat": {"id": CHAT, "type": "supergroup"},
                "from": {"id": 42, "is_bot": false, "first_name": "A"}, "date": NOW,
                "old_chat_member": {"user": {"id": 777, "is_bot": true, "first_name": "Guard"}, "status": "administrator"},
                "new_chat_member": {"user": {"id": 777, "is_bot": true, "first_name": "Guard"}, "status": "member"}}
        }));
        let unknown = update(json!({"update_id": 3, "some_future_kind": {"x": 1}}));
        assert_eq!(ing.ingest(&join, IngestSource::Polling, NOW).unwrap().joins, 1);
        let o = ing.ingest(&bot_demoted, IngestSource::Polling, NOW).unwrap();
        assert_eq!(o.bot_status.as_deref(), Some("member"));
        let o = ing.ingest(&unknown, IngestSource::Polling, NOW).unwrap();
        assert_eq!(o.kind, UpdateKind::Other);
        assert_eq!(ing.next_offset(), 4, "unknown kinds never stall the offset");
        assert!(sink.operations().contains(&"telegram_bot_status_changed".to_string()));
        // New member posting a link scores higher via joined context.
        let link = message(4, 20, 50, "see https://example.com now", NOW + 60);
        let o = ing.ingest(&link, IngestSource::Polling, NOW).unwrap();
        assert!(o.signal_codes.contains(&"NEW_MEMBER_LINK".to_string()), "{o:?}");
    }

    #[test]
    fn analytics_matches_direct_ingest() {
        let updates = vec![
            message(1, 10, 42, "hello https://example.com", NOW),
            update(json!({"update_id": 2, "message": {"message_id": 11, "date": NOW,
                "chat": {"id": CHAT, "type": "supergroup"},
                "new_chat_members": [{"id": 50, "is_bot": false, "first_name": "N"},
                                     {"id": 51, "is_bot": false, "first_name": "M"}]}})),
            update(json!({"update_id": 3, "edited_message": {"message_id": 10, "date": NOW + 5,
                "chat": {"id": CHAT, "type": "supergroup"},
                "from": {"id": 42, "is_bot": false, "first_name": "A"}, "text": "edited"}})),
            update(json!({"update_id": 4, "chat_join_request": {
                "chat": {"id": CHAT, "type": "supergroup"},
                "from": {"id": 60, "is_bot": false, "first_name": "Ask"}, "date": NOW}})),
            update(json!({"update_id": 5, "channel_post": {"message_id": 30, "date": NOW,
                "chat": {"id": CHAT, "type": "channel"}, "text": "post"}})),
        ];
        let mut direct = Analytics::new();
        for u in &updates {
            direct.ingest(u);
        }
        let (mut ing, _sink) = ingestor();
        for u in &updates {
            ing.ingest(u, IngestSource::Polling, NOW).unwrap();
        }
        assert_eq!(ing.analytics().snapshot(CHAT), direct.snapshot(CHAT));
    }

    #[test]
    fn edited_scam_flags_once_and_automation_not_duplicated() {
        let (mut ing, _sink) = ingestor();
        let original = message(1, 10, 99, &scam_text(), NOW);
        ing.ingest(&original, IngestSource::Polling, NOW).unwrap();
        let edited = update(json!({
            "update_id": 2, "edited_message": {"message_id": 10, "date": NOW + 30,
                "chat": {"id": CHAT, "type": "supergroup"},
                "from": {"id": 99, "is_bot": false, "first_name": "S"},
                "text": scam_text(), "entities": []}
        }));
        let o = ing.ingest(&edited, IngestSource::Polling, NOW).unwrap();
        assert!(o.automation_suppressed_duplicate, "{o:?}");
        assert!(!o.scam_flagged, "same message already in scam queue");
        assert_eq!(ing.engine().queue.pending().len(), 1);
        assert_eq!(ing.scam_queue().pending().len(), 1);
        assert_eq!(ing.analytics().snapshot(CHAT).edited_messages, 1);
    }

    #[test]
    fn flood_context_built_from_ingested_messages() {
        let sink = VecMonitorSink::new();
        let flood_engine = AutomationEngine::new(
            vec![Rule {
                id: "flood".to_string(),
                chat_id: CHAT,
                trigger: Trigger::Flood(3),
                action: RuleAction::QueueReview,
                enabled: true,
            }],
            true,
        );
        let mut ing = Ingestor::open(
            MemoryStore::new(),
            flood_engine,
            IngestConfig::default(),
            Box::new(sink),
        )
        .unwrap();
        for i in 0..3 {
            let o = ing
                .ingest(
                    &message(i + 1, 10 + i, 42, "buy now", NOW + i * 5),
                    IngestSource::Polling,
                    NOW,
                )
                .unwrap();
            if i < 2 {
                assert!(o.automation_review_id.is_none(), "message {i}: {o:?}");
            } else {
                assert!(o.automation_review_id.is_some(), "third in a minute queues: {o:?}");
            }
        }
    }

    #[test]
    fn poll_loop_backs_off_on_429_and_stops_on_409() {
        let (mut ing, sink) = ingestor();
        let mock = MockTransport::new();
        mock.expect_err(
            "getUpdates",
            ApiError::Telegram {
                error_code: 429,
                description: "Too Many Requests".to_string(),
                retry_after: Some(7),
            },
        );
        mock.expect_ok("getUpdates", json!([]));
        let api = BotApi::new(
            BotToken::new("123456789:AAEexampleTokenValue_1234567890abc").unwrap(),
            mock,
        );
        let mut sleeps = Vec::new();
        let out = ing
            .poll_loop(&api, 2, &|| NOW, &|| false, &mut |d| sleeps.push(d))
            .unwrap();
        assert_eq!((out.rounds, out.failures), (2, 1));
        assert_eq!(out.rate_limited, 1);
        assert_eq!(
            sleeps,
            vec![Duration::from_secs(5), Duration::from_secs(2)],
            "retry_after honoured in full, slept in interruptible chunks"
        );
        assert_eq!(out.backoff_secs_total, 7);

        let mock = MockTransport::new();
        mock.expect_err(
            "getUpdates",
            ApiError::Telegram {
                error_code: 409,
                description: "Conflict: webhook is active".to_string(),
                retry_after: None,
            },
        );
        let api = BotApi::new(
            BotToken::new("123456789:AAEexampleTokenValue_1234567890abc").unwrap(),
            mock,
        );
        let err = ing
            .poll_loop(&api, 5, &|| NOW, &|| false, &mut |_| panic!("must not sleep/retry 409"))
            .unwrap_err();
        assert_eq!(err.cause_code(), "TELEGRAM_API_409");
        assert_eq!(
            sink.operations().iter().filter(|o| *o == "telegram_poll_failed").count(),
            2
        );
    }

    #[test]
    fn dedup_horizon_treats_pruned_ids_as_stale() {
        let sink = VecMonitorSink::new();
        let config = IngestConfig {
            dedup_retention: 2,
            ..Default::default()
        };
        let mut ing =
            Ingestor::open(MemoryStore::new(), engine(), config, Box::new(sink)).unwrap();
        for id in 1..=3 {
            ing.ingest(&message(id, id, 42, "hi", NOW), IngestSource::Polling, NOW)
                .unwrap();
        }
        let stale = ing
            .ingest(&message(1, 1, 42, "hi", NOW), IngestSource::Replay, NOW)
            .unwrap();
        assert!(stale.duplicate && stale.stale);
        assert_eq!(ing.analytics().snapshot(CHAT).messages, 3);
    }

    #[test]
    fn webhook_secret_validation_and_redaction() {
        assert!(WebhookSecret::new("").is_err());
        assert!(WebhookSecret::new("has space").is_err());
        assert!(WebhookSecret::new("x".repeat(257)).is_err());
        let secret = WebhookSecret::new("valid_secret-123").unwrap();
        assert!(!format!("{secret:?}").contains("valid_secret"));
        assert!(!format!("{secret}").contains("valid_secret"));
    }

    #[test]
    fn automation_approval_is_journaled_and_returns_confirmation() {
        let dir = temp_dir("approve");
        let propose = AutomationEngine::new(
            vec![Rule {
                id: "scam-ban".to_string(),
                chat_id: CHAT,
                trigger: Trigger::SpamScoreAtLeast(40),
                action: RuleAction::ProposeBan,
                enabled: true,
            }],
            true,
        );
        let review_id;
        {
            let mut ing = Ingestor::open(
                FileStore::open(&dir).unwrap(),
                propose.clone(),
                IngestConfig::default(),
                Box::new(VecMonitorSink::new()),
            )
            .unwrap();
            let o = ing
                .ingest(&message(1, 10, 99, &scam_text(), NOW), IngestSource::Polling, NOW)
                .unwrap();
            review_id = o.automation_review_id.expect("ban proposed to queue only");
            let AutomationApproval::ApprovedAction { action, confirmation } = ing
                .approve_automation_review(review_id, "owner", NOW)
                .unwrap()
            else {
                panic!("destructive proposal expected");
            };
            assert!(confirmation.authorizes(action));
            assert!(matches!(
                ing.approve_automation_review(review_id, "owner", NOW).unwrap(),
                AutomationApproval::NotPending
            ));
        }
        let ing = Ingestor::open(
            FileStore::open(&dir).unwrap(),
            propose,
            IngestConfig::default(),
            Box::new(VecMonitorSink::new()),
        )
        .unwrap();
        assert!(ing.engine().queue.pending().is_empty(), "approval survives restart");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn out_of_order_late_arrival_processed_once_offset_never_rewinds() {
        let (mut ing, _sink) = ingestor();
        ing.ingest(&message(10, 10, 42, "first seen", NOW), IngestSource::Webhook, NOW)
            .unwrap();
        assert_eq!(ing.next_offset(), 11);
        let gap = ing
            .ingest(&message(12, 12, 42, "gap ahead", NOW), IngestSource::Webhook, NOW)
            .unwrap();
        assert!(!gap.out_of_order);
        assert_eq!(ing.next_offset(), 13);
        assert_eq!(ing.stats().gaps_observed, 1, "id 11 was missing");
        // Late arrival fills the gap: routed once, offset stays.
        let late = ing
            .ingest(&message(11, 11, 42, "late", NOW), IngestSource::Webhook, NOW)
            .unwrap();
        assert!(late.out_of_order && !late.duplicate, "{late:?}");
        assert_eq!(ing.next_offset(), 13, "offset never rewinds");
        assert_eq!(ing.stats().out_of_order, 1);
        assert_eq!(ing.analytics().snapshot(CHAT).messages, 3);
        // And its replay is a plain duplicate.
        let dup = ing
            .ingest(&message(11, 11, 42, "late", NOW), IngestSource::Replay, NOW)
            .unwrap();
        assert!(dup.duplicate && !dup.out_of_order);
        assert_eq!(ing.analytics().snapshot(CHAT).messages, 3);
    }

    #[test]
    fn poll_batch_disorder_duplicates_and_invalid_never_stall() {
        let (mut ing, sink) = ingestor();
        let mock = MockTransport::new();
        // Received out of order, with an in-batch duplicate and one
        // structurally invalid element.
        mock.expect_ok(
            "getUpdates",
            json!([
                {"update_id": 22, "message": {"message_id": 2, "date": NOW,
                    "chat": {"id": CHAT, "type": "supergroup"},
                    "from": {"id": 42, "is_bot": false, "first_name": "A"},
                    "text": "second", "entities": []}},
                {"update_id": 0, "message": {"message_id": 99, "date": NOW,
                    "chat": {"id": CHAT, "type": "supergroup"},
                    "from": {"id": 42, "is_bot": false, "first_name": "A"},
                    "text": "invalid", "entities": []}},
                {"update_id": 21, "message": {"message_id": 1, "date": NOW,
                    "chat": {"id": CHAT, "type": "supergroup"},
                    "from": {"id": 42, "is_bot": false, "first_name": "A"},
                    "text": "first", "entities": []}},
                {"update_id": 21, "message": {"message_id": 1, "date": NOW,
                    "chat": {"id": CHAT, "type": "supergroup"},
                    "from": {"id": 42, "is_bot": false, "first_name": "A"},
                    "text": "first", "entities": []}}
            ]),
        );
        mock.expect_ok("getUpdates", json!([]));
        let api = BotApi::new(
            BotToken::new("123456789:AAEexampleTokenValue_1234567890abc").unwrap(),
            mock,
        );
        let round = ing.poll_once(&api, NOW).unwrap();
        assert_eq!(round.received, 4);
        assert_eq!(round.processed, 2);
        assert_eq!(round.duplicates, 1, "in-batch duplicate deduped");
        assert_eq!(round.invalid_skipped, 1);
        assert!(round.batch_disorder >= 1, "disorder measured as received");
        assert_eq!(round.next_offset, 23);
        assert_eq!(
            round.outcomes.iter().map(|o| o.update_id).collect::<Vec<_>>(),
            vec![21, 21, 22],
            "valid updates ingested in update_id order"
        );
        assert_eq!(ing.analytics().snapshot(CHAT).messages, 2);
        assert_eq!(ing.stats().invalid_skipped, 1);
        assert!(sink.operations().contains(&"telegram_ingest_invalid".to_string()));
        // Next poll confirms past the invalid element: no stall.
        let round2 = ing.poll_once(&api, NOW).unwrap();
        assert_eq!(round2.received, 0);
        let calls = api.transport().calls.lock().unwrap();
        assert_eq!(calls[1].1["offset"], json!(23));
        assert_eq!(calls[0].1["limit"], json!(100));
    }

    #[test]
    fn offset_recovery_repairs_rewound_snapshot() {
        let sink = VecMonitorSink::new();
        let mut ing = Ingestor::open(
            MemoryStore::new(),
            engine(),
            IngestConfig::default(),
            Box::new(sink.clone()),
        )
        .unwrap();
        for id in 5..=7 {
            ing.ingest(&message(id, id, 42, "hi", NOW), IngestSource::Polling, NOW)
                .unwrap();
        }
        ing.compact(NOW).unwrap();
        assert_eq!(ing.next_offset(), 8);
        // Tamper: snapshot offset rewound (older build / torn write).
        let mut store = std::mem::replace(ing.store_mut(), MemoryStore::new());
        store.snapshot.as_mut().unwrap().next_offset = 0;
        let ing2 = Ingestor::open(store, engine(), IngestConfig::default(), Box::new(sink.clone()))
            .unwrap();
        assert_eq!(ing2.next_offset(), 8, "offset recovered from dedup evidence");
        assert!(sink.operations().contains(&"telegram_offset_recovered".to_string()));
        // recover_offset is idempotent and never rewinds.
        let mut ing2 = ing2;
        assert_eq!(ing2.recover_offset(), 0);
        assert_eq!(ing2.next_offset(), 8);
    }

    #[test]
    fn poll_loop_long_retry_after_interruptible_by_stop() {
        let (mut ing, _sink) = ingestor();
        let mock = MockTransport::new();
        mock.expect_rate_limited("getUpdates", 900);
        let api = BotApi::new(
            BotToken::new("123456789:AAEexampleTokenValue_1234567890abc").unwrap(),
            mock,
        );
        // Stop after the first 5 s chunk: the 900 s flood wait must
        // not park shutdown, and no second poll may fire early.
        let slept = std::cell::Cell::new(0u64);
        let out = ing
            .poll_loop(
                &api,
                10,
                &|| NOW,
                &|| slept.get() >= 5,
                &mut |d| slept.set(slept.get() + d.as_secs()),
            )
            .unwrap();
        assert_eq!(out.rounds, 1);
        assert_eq!(out.rate_limited, 1);
        assert_eq!(out.backoff_secs_total, 5);
        assert_eq!(api.transport().call_count(), 1, "no early retry against flood control");
        assert_eq!(ing.stats().rate_limited_polls, 1);
    }

    #[test]
    fn wave11_snapshot_stats_still_deserialize() {
        // Wave-11 IngestStats JSON has none of the wave-12 counters.
        let old = json!({
            "processed": 3, "duplicates": 1, "stale": 0, "scam_flags": 0,
            "automation_queued": 0, "join_requests_queued": 0,
            "webhook_rejected": 0, "poll_failures": 0
        });
        let stats: IngestStats = serde_json::from_value(old).unwrap();
        assert_eq!(stats.processed, 3);
        assert_eq!(stats.out_of_order, 0);
        assert_eq!(stats.rate_limited_polls, 0);
    }
    #[test]
    fn wave13_malformed_batch_elements_never_stall_or_lose_valid() {
        // Adversarial batch: valid, malformed (missing chat), valid,
        // malformed (update_id wrong type), duplicate flood of one id,
        // malformed with the highest readable id.
        let (mut ing, sink) = ingestor();
        let mock = MockTransport::new();
        let valid = |id: i64| json!({"update_id": id, "message": {
            "message_id": id, "date": NOW,
            "chat": {"id": CHAT, "type": "supergroup"},
            "from": {"id": 42, "is_bot": false, "first_name": "M"},
            "text": "hello", "entities": []}});
        let mut batch = vec![
            valid(10),
            json!({"update_id": 11, "message": {"message_id": 11, "date": NOW}}),
            valid(12),
            json!({"update_id": "thirteen", "message": {}}),
        ];
        for _ in 0..50 {
            batch.push(valid(12)); // duplicate flood
        }
        batch.push(json!({"update_id": 99, "callback_query": {"id": 5}}));
        mock.expect_ok("getUpdates", Value::Array(batch));
        let api = BotApi::new(
            BotToken::new("123456789:AAEexampleTokenValue_1234567890abc").unwrap(),
            mock,
        );
        let out = ing.poll_once(&api, NOW).unwrap();
        assert_eq!(out.received, 55);
        assert_eq!(out.processed, 2, "only the two distinct valid updates");
        assert_eq!(out.duplicates, 50);
        assert_eq!(out.invalid_skipped, 3);
        assert_eq!(ing.stats().malformed_elements, 3);
        assert_eq!(out.next_offset, 100, "confirmed past highest malformed id");
        assert_eq!(ing.analytics().snapshot(CHAT).messages, 2);
        assert!(sink
            .operations()
            .contains(&"telegram_ingest_malformed_element".to_string()));
        // Next poll from offset 100 with a fresh valid update works.
        api.transport().expect_ok("getUpdates", json!([valid(100)]));
        let out = ing.poll_once(&api, NOW).unwrap();
        assert_eq!(out.processed, 1);
        assert_eq!(out.next_offset, 101);
    }

    #[test]
    fn wave13_new_update_kinds_route_exactly_once_out_of_order() {
        let (mut ing, _sink) = ingestor();
        let mut direct = crate::analytics::Analytics::new();
        let updates = vec![
            update(json!({"update_id": 5, "edited_channel_post": {
                "message_id": 1, "date": NOW,
                "chat": {"id": CHAT, "type": "channel"}, "text": "edited"}})),
            update(json!({"update_id": 3, "message_reaction": {
                "chat": {"id": CHAT, "type": "supergroup"}, "message_id": 1,
                "user": {"id": 42, "is_bot": false, "first_name": "M"},
                "date": NOW, "old_reaction": [],
                "new_reaction": [{"type": "emoji", "emoji": "x"}]}})),
            update(json!({"update_id": 4, "callback_query": {
                "id": "q1", "from": {"id": 42, "is_bot": false, "first_name": "M"},
                "message": {"message_id": 1, "date": NOW,
                            "chat": {"id": CHAT, "type": "supergroup"}},
                "data": "secret-callback-payload"}})),
            update(json!({"update_id": 6, "message": {
                "message_id": 2, "date": NOW,
                "chat": {"id": CHAT, "type": "supergroup"},
                "from": {"id": 777, "is_bot": true, "first_name": "Guard"},
                "poll": {"id": "p1", "question": "q?",
                         "options": [{"text": "yes", "voter_count": 2}],
                         "total_voter_count": 2, "is_anonymous": false}}})),
            update(json!({"update_id": 7, "poll_answer": {
                "poll_id": "p1",
                "user": {"id": 42, "is_bot": false, "first_name": "M"},
                "option_ids": [0]}})),
            // Service notice: pinned message, must not score/count.
            update(json!({"update_id": 8, "message": {
                "message_id": 3, "date": NOW,
                "chat": {"id": CHAT, "type": "supergroup"},
                "from": {"id": 42, "is_bot": false, "first_name": "M"},
                "pinned_message": {"message_id": 1, "date": NOW - 10,
                    "chat": {"id": CHAT, "type": "supergroup"},
                    "text": "guaranteed profit double your money"}}})),
        ];
        let mut kinds = Vec::new();
        for u in &updates {
            let outcome = ing.ingest(u, IngestSource::Webhook, NOW).unwrap();
            assert!(!outcome.duplicate);
            kinds.push(outcome.kind);
            direct.ingest(u);
        }
        assert_eq!(
            kinds,
            vec![
                UpdateKind::EditedChannelPost,
                UpdateKind::MessageReaction,
                UpdateKind::CallbackQuery,
                UpdateKind::Message,
                UpdateKind::PollAnswer,
                UpdateKind::Message,
            ]
        );
        // Replay everything: all duplicates, nothing double-counted.
        for u in &updates {
            assert!(ing.ingest(u, IngestSource::Replay, NOW).unwrap().duplicate);
        }
        let snap = ing.analytics().snapshot(CHAT);
        assert_eq!(snap.edited_channel_posts, 1);
        assert_eq!(snap.reactions_added, 1);
        assert_eq!(snap.callback_queries, 1);
        assert_eq!(snap.polls_seen, 1);
        assert_eq!(snap.poll_votes, 1);
        assert_eq!(snap.service_events, 1);
        assert_eq!(snap.messages, 1, "service notice is not a message");
        assert_eq!(ing.scam_queue().pending().len(), 0, "pinned text never scored");
        let stats = ing.stats();
        assert_eq!(
            (stats.edited_channel_posts, stats.reactions, stats.callback_queries,
             stats.poll_answers, stats.service_events),
            (1, 1, 1, 1, 1)
        );
        // Ingested analytics and direct analytics agree.
        assert_eq!(direct.snapshot(CHAT), snap);
        // Journal carries no callback data / poll question text.
        let journal = format!("{:?}", ing.store().lines);
        assert!(!journal.contains("secret-callback"), "callback data journaled");
        assert!(!journal.contains("guaranteed profit"), "message text journaled");
    }

    #[test]
    fn wave13_member_count_history_journaled_and_replayed() {
        let (mut ing, _sink) = ingestor();
        ing.set_member_count_at(CHAT, 100, NOW).unwrap();
        ing.set_member_count_at(CHAT, 130, NOW + 86_400).unwrap();
        let store = std::mem::replace(ing.store_mut(), MemoryStore::new());
        let ing2 = Ingestor::open(store, engine(), IngestConfig::default(),
            Box::new(VecMonitorSink::new())).unwrap();
        let snap = ing2.analytics().snapshot(CHAT);
        assert_eq!(snap.member_count, 130);
        assert_eq!(snap.member_count_history, vec![(NOW, 100), (NOW + 86_400, 130)]);
        assert_eq!(ing2.analytics().insights(CHAT, NOW + 86_400).growth_pct_history, 30.0);
    }

    #[test]
    fn wave16_escalation_suppression_health_and_replay() {
        let sink = VecMonitorSink::new();
        let mut engine = AutomationEngine::new(
            vec![
                Rule { id: "w".into(), chat_id: CHAT,
                       trigger: Trigger::Keyword(vec!["prize-claim".into()]),
                       action: RuleAction::Warn, enabled: true },
                Rule { id: "spam".into(), chat_id: CHAT,
                       trigger: Trigger::SpamScoreAtLeast(40),
                       action: RuleAction::ProposeRestrict, enabled: true },
            ],
            false,
        );
        engine.warn_escalation_threshold = 2;
        let mut ing = Ingestor::open(
            MemoryStore::new(), engine, IngestConfig::default(),
            Box::new(sink.clone()),
        ).unwrap();
        ing.ingest(&message(1, 1, 99, "prize-claim one", NOW), IngestSource::Polling, NOW).unwrap();
        let second = ing.ingest(
            &message(2, 2, 99, "prize-claim two", NOW + 60), IngestSource::Polling, NOW).unwrap();
        assert!(second.escalation_review_id.is_some(), "{second:?}");
        let first_scam = ing.ingest(
            &message(3, 3, 88, &scam_text(), NOW + 120), IngestSource::Polling, NOW).unwrap();
        let dup_scam = ing.ingest(
            &message(4, 4, 88, &scam_text(), NOW + 180), IngestSource::Polling, NOW).unwrap();
        assert!(dup_scam.automation_suppressed_duplicate);
        assert_eq!(dup_scam.existing_pending_review_id, first_scam.automation_review_id);
        let health = ing.health(NOW + 2 * 86_400);
        assert_eq!(health.pending.automation_pending, 2);
        assert_eq!(health.pending.scam_pending, 2);
        assert!(health.warnings_en.iter().any(|w| w.contains("over 24 hours")));
        assert!(health.summary_en.contains("4 updates processed exactly once"), "{}", health.summary_en);
        // Replay from the journal rebuilds escalation + counters.
        let store = std::mem::replace(ing.store_mut(), MemoryStore::new());
        let mut engine2 = AutomationEngine::new(vec![], false);
        engine2.warn_escalation_threshold = 2;
        let ing2 = Ingestor::open(store, engine2, IngestConfig::default(),
            Box::new(VecMonitorSink::new())).unwrap();
        assert_eq!(ing2.stats().escalation_proposals, 1);
        assert_eq!(ing2.stats().automation_suppressed_duplicates, 1);
        assert_eq!(ing2.engine().queue.pending().len(), 2);
        assert_eq!(ing2.engine().warning_count(CHAT, 99), 2);
        // Old journal records without wave-16 fields still parse.
        let old: IngestRecord = serde_json::from_str(
            r#"{"update_id":1,"kind":"message","chat_id":-1001,"message_id":1,
                "sender_id":42,"at_unix":1,"recorded":null,"spam_score":0,
                "automation_decision":null,"automation_item":null,
                "warning_for":null,"scam_item":null,"scam_score":0,
                "join_request":null,"text_fingerprint":null,
                "context_message":true,"bot_status":null}"#,
        ).unwrap();
        assert!(old.automation_items.is_empty() && !old.automation_suppressed_duplicate);
    }

    #[test]
    fn file_store_lock_symlink_and_load_caps_fail_closed() {
        let dir = temp_dir("lock");
        let first = FileStore::open(&dir).unwrap();
        // A second writer on the same journal is refused while the
        // first store lives, and allowed after it drops.
        assert!(FileStore::open(&dir).is_err(),
            "second FileStore on one journal must fail closed");
        drop(first);
        drop(FileStore::open(&dir).unwrap());

        // Symlinked journal/snapshot files are never followed.
        #[cfg(unix)]
        {
            let victim = dir.join("victim.txt");
            std::fs::write(&victim, b"keep me").unwrap();
            std::os::unix::fs::symlink(&victim, dir.join("journal.jsonl")).unwrap();
            let mut store = FileStore::open(&dir).unwrap();
            assert!(store.load().is_err(), "symlinked journal must be refused");
            assert_eq!(std::fs::read(&victim).unwrap(), b"keep me");
            drop(store);
            std::fs::remove_file(dir.join("journal.jsonl")).unwrap();
            std::os::unix::fs::symlink(&victim, dir.join("snapshot.json")).unwrap();
            let mut store = FileStore::open(&dir).unwrap();
            assert!(store.load().is_err(), "symlinked snapshot must be refused");
            assert_eq!(std::fs::read(&victim).unwrap(), b"keep me");
            drop(store);
            std::fs::remove_file(dir.join("snapshot.json")).unwrap();
            // A symlinked journal directory is refused outright.
            let link = temp_dir("lock-link");
            std::os::unix::fs::symlink(&dir, &link).unwrap();
            assert!(FileStore::open(&link).is_err());
            let _ = std::fs::remove_file(&link);
        }

        // Oversized state fails closed on load instead of being
        // read into memory without bound.
        let snap = std::fs::File::create(dir.join("snapshot.json")).unwrap();
        snap.set_len(MAX_SNAPSHOT_LOAD_BYTES + 1).unwrap();
        drop(snap);
        let mut store = FileStore::open(&dir).unwrap();
        assert!(store.load().is_err(), "oversized snapshot must be refused");
        drop(store);
        std::fs::remove_file(dir.join("snapshot.json")).unwrap();
        std::fs::write(
            dir.join("journal.jsonl"),
            vec![b'x'; MAX_JOURNAL_LINE_BYTES + 2],
        )
        .unwrap();
        let mut store = FileStore::open(&dir).unwrap();
        assert!(store.load().is_err(), "oversized journal line must be refused");
        drop(store);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sender_context_maps_are_capped() {
        let mut ctx = SenderContext::default();
        for user in 0..(MAX_SENDER_CONTEXT_ENTRIES as i64 + 5) {
            ctx.apply_record(&IngestRecord {
                update_id: user + 1,
                kind: UpdateKind::Message,
                chat_id: Some(CHAT),
                message_id: Some(user + 1),
                sender_id: Some(user),
                at_unix: NOW,
                recorded: None,
                spam_score: None,
                signal_codes: vec![],
                automation_decision: None,
                automation_item: None,
                automation_items: vec![],
                automation_suppressed_duplicate: false,
                warning_for: None,
                scam_item: None,
                scam_score: 0,
                join_request: None,
                joined_user_ids: vec![user],
                left_user_ids: vec![],
                text_fingerprint: Some(user as u64),
                context_message: true,
                bot_status: None,
            });
        }
        assert!(ctx.recent.len() <= MAX_SENDER_CONTEXT_ENTRIES, "{}", ctx.recent.len());
        assert!(ctx.joined_at.len() <= MAX_SENDER_CONTEXT_ENTRIES);
        assert!(ctx.fingerprints.len() <= MAX_SENDER_CONTEXT_ENTRIES);
    }
}
