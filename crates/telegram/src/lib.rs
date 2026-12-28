//! Telegram section core of the unified native Rust tool (v0.1).
//!
//! This absorbs the TMA (Telegram Management & Automation) scope
//! natively into the unified binary — no separate service. Lawful
//! Bot-API-only management of the owner's own groups/channels where
//! his bot is an administrator:
//!
//! - [`bot_api`] — Bot API client (getMe, getChat, member count,
//!   administrators, send/delete message, restrict/ban/unban behind a
//!   human-confirmation gate, polling + webhook updates) over a mockable
//!   transport; real HTTPS via rustls.
//! - [`analytics`] — member/message aggregation within Bot API limits
//!   (no member lists, phone numbers or online status exist in the Bot
//!   API, and none are faked here).
//! - [`automation`] — keyword/link/flood/spam-score rules with dry-run
//!   and a human review queue, plus the in-memory Reporting Center
//!   (Telegram decides on bans; never mass/fake reports).
//! - [`evidence`] + [`reporting`] — the wave-10 Reporting Center
//!   proper: hash-verified evidence bundles, the audited case status
//!   machine, duplicate detection and anti-scam flagging with human
//!   review. This is the persisted/canonical reporting model the
//!   binary wires to CLI/MCP/console; `automation`'s reporting types
//!   remain as the in-memory engine API. The two models deliberately
//!   keep separate names where they would collide (see the re-export
//!   aliases below) and convert losslessly via `From` impls, so both
//!   APIs keep compiling with no behaviour loss.
//! - [`antispam`] — anti-spam/anti-scam scoring (English + Persian scam
//!   phrases as data) with named signals for human review.
//! - [`model`] — Bot API types, managed-chat registry, redacted token,
//!   human-confirmation gate, monitor events for the one `bugs.jsonl`.
//! - [`ingestion`] — wave-11 update ingestion: long polling with
//!   persisted offset + webhook receiver (secret-token validation),
//!   exactly-once `update_id` dedup with journal-first commit ordering,
//!   routing into analytics/antispam/automation/reporting human-review
//!   queues. Never auto-bans, auto-reports or auto-approves. Wave 12
//!   hardens it: full `retry_after` flood waits with interruptible
//!   chunked sleep, batch disorder/duplicate/invalid normalization,
//!   out-of-order late arrivals, and forward-only offset recovery.
//! - [`schedule`] — wave-13 scheduled automation: recurring
//!   announcement/pin/digest/member-count rules whose due slots only
//!   ever propose occurrences for human approval (exactly-once,
//!   approval expiry, flood-guard deferral, no burst catch-up).
//! - [`mock_live`] — wave-14 live mock end-to-end scenario over the
//!   real library paths (polling + webhook, flag, human review,
//!   approved automation, scheduled automation, evidence bundle)
//!   with fault injection and a token-leak scan; mock-proven only.
//! - [`ingest_cli`] — wave-15 CLI ingestion surface
//!   (`telegram ingest|webhook|review ...`): bounded polling,
//!   webhook ingest/info/set/delete and the human review queue over
//!   the ingestion core, transport-generic so the binary (HTTPS) and
//!   the mock harness share one entry point. Secrets are
//!   environment-only; destructive proposals approve+execute in one
//!   explicit command or not at all.
//! - [`mock_cli`] — wave-15 live mock scenario for that CLI surface
//!   (exactly-once across polling/webhook/restarts, human review,
//!   leak scan); mock-proven only.
//! - wave-16 depth: analytics trend/rollup with figure-backed
//!   anomaly and attention notes, automation rule validation
//!   (fail-safe: invalid rules never match), pure rule explanation,
//!   warn-escalation proposals for human review, review-queue
//!   aging, ingestion health/pending aging and suppressed-duplicate
//!   surfacing — plus [`mock_depth`], the mock end-to-end proof.
//! - wave-20 depth: validated webhook registration options
//!   (HTTPS/port/secret/max-connections/allowed-updates, explicit
//!   drop-pending), sanitized webhook health, media albums
//!   (`sendMediaGroup` mixing rules) + sanitized `getFile` (the
//!   token-bearing download path is never carried), dashboard
//!   webhook/schedule/reporting sections, and [`mock_wave20`], the
//!   mock end-to-end proof. Mock-proven only.
//! - [`readiness`] — wave-12 readiness self-check: token presence
//!   (boolean only), bot identity, polling/webhook 409 conflict,
//!   journal writability, ingestion/human-review state and bot-admin
//!   checks as one text/JSON report, with a mock-proven sample run.
//!   `real_telegram_proven` stays false until the owner's bot proof.
//!
//! Hard boundaries, by construction: no spam, no forced member adding,
//! no mass/fake reporting, no artificial views/reactions, no
//! user-session scraping or private-data extraction, no unban/limit
//! bypass. The bot token comes only from the environment/secure config
//! and is redacted from every log, error and monitor event; message
//! text is never written to monitor events. UI/strings are English;
//! Persian/Pashto appears only as message/evidence data.
//!
//! Not yet proven: real Telegram. That needs the owner's bot and test
//! group through a secure route (token via environment, never in chat).

pub mod analytics;
pub mod dashboard;
pub mod media;
pub mod antispam;
pub mod mock_depth;
pub mod mock_live;
pub mod mock_wave20;
pub mod options;
pub mod automation;
pub mod bot_api;
pub mod evidence;
pub mod ingest_cli;
pub mod ingestion;
pub mod mock_cli;
pub mod model;
pub mod readiness;
pub mod reporting;
pub mod schedule;

pub use analytics::{
    Analytics, AnalyticsRollup, ChatAnalytics, ChatAttention, ChatInsights, ChatTrend,
    DayBucket, TrendDirection, MAX_TRACKED_CHATS, MAX_TRACKED_SENDERS_PER_CHAT,
};
pub use antispam::{normalize_scam_text, score_message, ScoreContext, SpamScore};
pub use automation::{
    AutomationEngine, Decision, ReportCategory, ReportStatus, ReportingCenter, ReviewQueue,
    ReviewQueueStats, Rule, RuleAction, RuleExplanation, Trigger, MAX_KEYWORDS_PER_RULE,
    MAX_RULES, MAX_TRACKED_WARNING_SENDERS,
};
pub use bot_api::{
    validate_webhook_registration, ApiError, BackoffPolicy, BotApi, HttpTransport,
    InvalidUpdateElement, MockTransport, MultipartCall, SendRateLimiter, SetWebhookOptions,
    Transport, UpdatesBatch, WebhookHealth, WebhookInfo, ALLOWED_UPDATES,
};
pub use mock_wave20::run_mock_wave20;
pub use dashboard::{
    dashboard_snapshot, mock_dashboard, mock_media_completeness, render_dashboard_html,
    DashboardInputs,
};
pub use media::{
    sanitize_filename, FileInfo, MediaGroupItem, MediaKind, MediaSource, SendMediaOptions,
};
pub use schedule::{
    ExecuteOutcome, Occurrence, OccurrenceStatus, Recurrence, Schedule, ScheduleRule,
    ScheduleState, ScheduledAction,
};
pub use readiness::{
    mock_readiness_report, readiness_report, CheckStatus, ReadinessCheck, ReadinessInputs,
    ReadinessMode, ReadinessReport, ReadinessVerdict,
};
// Evidence/reporting (lane 16). Names that collide with the
// automation engine's reporting types are re-exported under explicit
// aliases; the module paths (`evidence::ReportCategory`,
// `automation::ReportCategory`, ...) stay the unambiguous forms.
pub use evidence::{
    CompletenessCheck, CompletenessReport, EvidenceBundle, EvidenceError, MessageRef, TargetType,
    EvidenceKind as BundleEvidenceKind,
    ReportCategory as EvidenceReportCategory,
    normalize_target as normalize_evidence_target,
};
pub use reporting::{
    draft_from_review, find_duplicates, flag_message, flag_score, CaseStatus, ReportCase,
    ReportingError, ReviewState, ScamFlag, Transition, OFFICIAL_ROUTE_GUIDANCE,
    MonitorEvent as TelegramMonitorEvent,
    ReviewItem as ScamReviewItem,
    ReviewQueue as ScamReviewQueue,
};
pub use model::{
    monitor_event, BotToken, Chat, HumanConfirmation, ManagedChat, ModerationAction, Update, User,
    TOKEN_ENV,
};
pub use ingest_cli::{
    run_ingest_cli, IngestCliContext, INGEST_HELP, MAX_POLL_ROUNDS, WEBHOOK_PRESENTED_ENV,
};
pub use ingestion::{
    AutomationApproval, FileStore, GlobalMonitorSink, IngestConfig, IngestError, IngestHealth,
    IngestOutcome, IngestSource, PendingSummary,
    IngestStats, IngestStore, Ingestor, MemoryStore, MonitorSink, PendingJoinRequest,
    PollLoopOutcome, PollOutcome, UpdateKind, VecMonitorSink, WebhookReceiver, WebhookSecret,
    MAX_CONTEXT_TIMESTAMPS, MAX_JOURNAL_ENTRIES, MAX_JOURNAL_LINE_BYTES,
    MAX_JOURNAL_LOAD_BYTES, MAX_JOURNAL_WRITE_BYTES, MAX_SENDER_CONTEXT_ENTRIES,
    MAX_SNAPSHOT_LOAD_BYTES, MAX_SNAPSHOT_WRITE_BYTES, MAX_WEBHOOK_BODY_BYTES,
    WEBHOOK_SECRET_ENV, WEBHOOK_SECRET_HEADER,
};

use unified_core::bug_monitor::Outcome;

/// Canonical `unified telegram <subcommand>` catalogue (wave 21).
/// The unified binary's monitor operation naming must come from
/// here: its hand-kept list missed `health`, so a real health run
/// was logged as `telegram_cli_unknown`.
pub const TELEGRAM_CLI_SUBCOMMANDS: &[&str] = &[
    "status",
    "doctor",
    "chats",
    "analytics",
    "health",
    "automation",
    "reporting",
    "scam-review",
    "ingest",
    "webhook",
    "review",
    "help",
];

/// Monitor operation name for one telegram CLI subcommand:
/// `telegram_cli_health` for health, `telegram_cli_unknown` only
/// for a subcommand that really is not in the catalogue. The
/// subcommand name only — never arguments or free text.
pub fn telegram_cli_operation_name(subcommand: &str) -> String {
    if TELEGRAM_CLI_SUBCOMMANDS.contains(&subcommand) {
        format!("telegram_cli_{}", subcommand.replace('-', "_"))
    } else {
        "telegram_cli_unknown".to_string()
    }
}


// ---------------------------------------------------------------------------
// Lossless conversions between the two reporting models.
// `automation` (in-memory engine) and `evidence`/`reporting`
// (persisted bundles + audited cases) describe the same domain; these
// impls are the one bridge so callers never hand-map variants.
// ---------------------------------------------------------------------------

impl From<automation::ReportCategory> for evidence::ReportCategory {
    fn from(c: automation::ReportCategory) -> Self {
        use automation::ReportCategory as A;
        match c {
            A::ScamFraud => Self::ScamFraud,
            A::Impersonation => Self::Impersonation,
            A::Spam => Self::Spam,
            A::Harassment => Self::Harassment,
            A::Violence => Self::Violence,
            A::Pornography => Self::Pornography,
            A::Copyright => Self::Copyright,
            A::Other => Self::Other,
        }
    }
}

impl From<evidence::ReportCategory> for automation::ReportCategory {
    fn from(c: evidence::ReportCategory) -> Self {
        use evidence::ReportCategory as E;
        match c {
            E::ScamFraud => Self::ScamFraud,
            E::Impersonation => Self::Impersonation,
            E::Spam => Self::Spam,
            E::Harassment => Self::Harassment,
            E::Violence => Self::Violence,
            E::Pornography => Self::Pornography,
            E::Copyright => Self::Copyright,
            E::Other => Self::Other,
        }
    }
}

impl From<automation::ReportTargetType> for evidence::TargetType {
    fn from(t: automation::ReportTargetType) -> Self {
        use automation::ReportTargetType as A;
        match t {
            A::Username => Self::Username,
            A::Link => Self::Link,
            A::Chat => Self::Chat,
            A::User => Self::User,
            A::Bot => Self::Bot,
            A::Channel => Self::Channel,
        }
    }
}

impl From<evidence::TargetType> for automation::ReportTargetType {
    fn from(t: evidence::TargetType) -> Self {
        use evidence::TargetType as E;
        match t {
            E::Username => Self::Username,
            E::Link => Self::Link,
            E::Chat => Self::Chat,
            E::User => Self::User,
            E::Bot => Self::Bot,
            E::Channel => Self::Channel,
        }
    }
}

impl From<automation::EvidenceKind> for evidence::EvidenceKind {
    fn from(k: automation::EvidenceKind) -> Self {
        use automation::EvidenceKind as A;
        match k {
            A::MessageLink => Self::MessageLink,
            A::Quote => Self::Quote,
            A::Note => Self::Note,
            A::Timestamp => Self::Timestamp,
        }
    }
}

impl From<evidence::EvidenceKind> for automation::EvidenceKind {
    fn from(k: evidence::EvidenceKind) -> Self {
        use evidence::EvidenceKind as E;
        match k {
            E::MessageLink => Self::MessageLink,
            E::Quote => Self::Quote,
            E::Note => Self::Note,
            E::Timestamp => Self::Timestamp,
        }
    }
}

impl From<automation::ReportStatus> for reporting::CaseStatus {
    fn from(s: automation::ReportStatus) -> Self {
        use automation::ReportStatus as A;
        match s {
            A::Draft => Self::Draft,
            A::Ready => Self::Ready,
            A::Submitted => Self::Submitted,
            A::UnderReview => Self::UnderReview,
            A::ActionTaken => Self::ActionTaken,
            A::Rejected => Self::Rejected,
        }
    }
}

impl From<reporting::CaseStatus> for automation::ReportStatus {
    fn from(s: reporting::CaseStatus) -> Self {
        use reporting::CaseStatus as C;
        match s {
            C::Draft => Self::Draft,
            C::Ready => Self::Ready,
            C::Submitted => Self::Submitted,
            C::UnderReview => Self::UnderReview,
            C::ActionTaken => Self::ActionTaken,
            C::Rejected => Self::Rejected,
        }
    }
}

/// Register a chat for management: fetch chat info + member count and
/// verify the bot itself is administrator/creator there. Returns a
/// clear English error when the bot lacks admin rights instead of
/// registering a chat that cannot actually be managed. Records one
/// monitor event (ids/counts only) into the unified `bugs.jsonl`.
pub fn register_chat<T: Transport>(
    api: &BotApi<T>,
    bot_user_id: i64,
    chat_id: i64,
    now: i64,
) -> Result<ManagedChat, String> {
    let result = register_chat_inner(api, bot_user_id, chat_id, now);
    let event = match &result {
        Ok(chat) => monitor_event(
            "telegram_register_chat",
            Outcome::Ok,
            None,
            Some(chat_id),
            &[("member_count", chat.member_count)],
        ),
        Err(_) => monitor_event(
            "telegram_register_chat",
            Outcome::Failed,
            Some("TELEGRAM_REGISTER_CHAT_FAILED"),
            Some(chat_id),
            &[],
        ),
    };
    if !cfg!(test) {
        unified_core::bug_monitor::global().record_event_lossy(event);
    }
    result
}

/// Register a **public** chat by `@username` (TMA parity), then run
/// the same bot-admin verification as [`register_chat`]. Private
/// chats have no username; register those by numeric id.
pub fn register_chat_by_username<T: Transport>(
    api: &BotApi<T>,
    bot_user_id: i64,
    username: &str,
    now: i64,
) -> Result<ManagedChat, String> {
    let chat = api
        .get_chat_by_username(username)
        .map_err(|e| e.to_string())?;
    register_chat(api, bot_user_id, chat.id, now)
}

fn register_chat_inner<T: Transport>(
    api: &BotApi<T>,
    bot_user_id: i64,
    chat_id: i64,
    now: i64,
) -> Result<ManagedChat, String> {
    let chat = api.get_chat(chat_id).map_err(|e| e.to_string())?;
    let member_count = api.get_chat_member_count(chat_id).map_err(|e| e.to_string())?;
    let me = api.get_chat_member(chat_id, bot_user_id).map_err(|e| e.to_string())?;
    if !me.is_admin() {
        return Err(format!(
            "The bot is not an administrator in this chat (status: {}). \
             Promote the bot to administrator in Telegram, then register again.",
            me.status
        ));
    }
    Ok(ManagedChat::from_api(&chat, member_count, me.permissions(), now))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn token() -> BotToken {
        BotToken::new("123456789:AAEexampleTokenValue_1234567890abc").unwrap()
    }

    #[test]
    fn register_chat_requires_bot_admin() {
        let mock = MockTransport::new();
        mock.expect_ok("getChat", json!({"id": -1001, "type": "supergroup", "title": "Group"}));
        mock.expect_ok("getChatMemberCount", json!(128));
        mock.expect_ok("getChatMember", json!({
            "user": {"id": 777, "is_bot": true, "first_name": "Guard"},
            "status": "member"
        }));
        let api = BotApi::new(token(), mock);
        let err = register_chat(&api, 777, -1001, 100).unwrap_err();
        assert!(err.contains("not an administrator"), "{err}");
    }

    #[test]
    fn register_chat_success_defaults_to_safe_automation() {
        let mock = MockTransport::new();
        mock.expect_ok("getChat", json!({"id": -1001, "type": "supergroup", "title": "Group"}));
        mock.expect_ok("getChatMemberCount", json!(128));
        mock.expect_ok("getChatMember", json!({
            "user": {"id": 777, "is_bot": true, "first_name": "Guard"},
            "status": "administrator",
            "can_delete_messages": true,
            "can_restrict_members": true
        }));
        let api = BotApi::new(token(), mock);
        let chat = register_chat(&api, 777, -1001, 100).unwrap();
        assert_eq!(chat.member_count, 128);
        assert!(!chat.automation_enabled && chat.dry_run, "safe defaults");
        assert!(chat.capability_notes()[0].contains("permissions needed"));
    }

    #[test]
    fn register_chat_by_username_resolves_then_verifies_admin() {
        let mock = MockTransport::new();
        // Resolution by @username, then the normal registration path.
        mock.expect_ok("getChat", json!({"id": -1001, "type": "channel", "title": "News"}));
        mock.expect_ok("getChat", json!({"id": -1001, "type": "channel", "title": "News"}));
        mock.expect_ok("getChatMemberCount", json!(55));
        mock.expect_ok("getChatMember", json!({
            "user": {"id": 777, "is_bot": true, "first_name": "Guard"},
            "status": "administrator",
            "can_delete_messages": true
        }));
        let api = BotApi::new(token(), mock);
        let chat = register_chat_by_username(&api, 777, "@ali_news", 100).unwrap();
        assert_eq!(chat.member_count, 55);
        assert!(!chat.automation_enabled && chat.dry_run, "safe defaults");
    }

    #[test]
    fn monitor_event_carries_no_token_or_message_text() {
        let event = monitor_event(
            "telegram_register_chat",
            Outcome::Failed,
            Some("TELEGRAM_API_401"),
            Some(-1001),
            &[("member_count", 3)],
        );
        assert_eq!(event.operation, "telegram_register_chat");
        let details = format!("{:?}", event.details());
        assert!(details.contains("chat_id"), "{details}");
        assert!(!details.contains("AAEexample"));
    }

    #[test]
    fn reporting_models_convert_losslessly_and_both_apis_live() {
        // Automation (in-memory) <-> evidence/reporting (persisted).
        let cat: evidence::ReportCategory = automation::ReportCategory::ScamFraud.into();
        assert_eq!(cat, evidence::ReportCategory::ScamFraud);
        let back: automation::ReportCategory = cat.into();
        assert_eq!(back, automation::ReportCategory::ScamFraud);
        let tt: evidence::TargetType = automation::ReportTargetType::Channel.into();
        assert_eq!(tt, evidence::TargetType::Channel);
        let kind: evidence::EvidenceKind = automation::EvidenceKind::MessageLink.into();
        assert_eq!(kind, evidence::EvidenceKind::MessageLink);
        let status: reporting::CaseStatus = automation::ReportStatus::UnderReview.into();
        assert_eq!(status, reporting::CaseStatus::UnderReview);
        // Both review queues coexist under unambiguous names.
        let _engine_queue = automation::ReviewQueue::new();
        let _scam_queue = ScamReviewQueue::default();
        assert_eq!(normalize_evidence_target("@Suspect"), "suspect");
        assert_eq!(automation::normalize_target("@Suspect"), "suspect");
        assert!(OFFICIAL_ROUTE_GUIDANCE.contains("no ban is guaranteed"));
    }
}
