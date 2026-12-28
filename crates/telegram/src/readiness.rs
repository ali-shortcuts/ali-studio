//! Telegram readiness self-check (wave 12): one structured report a
//! CLI/console/doctor surface can print before the owner's real bot
//! is connected, plus a fully mock-proven sample run.
//!
//! What it checks: token presence (boolean only, the value is never
//! read into the report), bot identity (`getMe`), delivery-mode
//! conflict (`getWebhookInfo` vs polling: the classic 409 trap),
//! webhook-secret presence, journal-directory writability, ingestion
//! state (offset, dedup, human-review backlogs), automation safety
//! defaults, and bot-admin status in each registered chat.
//!
//! What it never does: print or store the bot token or webhook
//! secret, print the webhook URL (it may embed a secret path),
//! message anyone, change webhook/polling state, or claim real
//! Telegram proof. `real_telegram_proven` is always `false` here:
//! only the owner's bot in his own test group, through the secure
//! token route, can prove that (see `docs/telegram-wave12.md`).
//!
//! Lawful Bot-API only, as everywhere in this crate: own
//! groups/channels where the bot is administrator, human review for
//! every destructive/reporting decision, and a ban is Telegram's
//! decision, never a promise this tool makes.

use crate::automation::AutomationEngine;
use crate::bot_api::{ApiError, BotApi, MockTransport, Transport};
use crate::ingestion::{
    IngestConfig, IngestSource, IngestStats, IngestStore, Ingestor, MemoryStore, VecMonitorSink,
    WEBHOOK_SECRET_ENV,
};
use crate::model::{redact_token_like, BotToken, Update, TOKEN_ENV};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::path::PathBuf;

/// How updates will be delivered. Telegram allows exactly one of
/// polling or webhook at a time; choosing both is the 409 trap this
/// check exists to catch before the first real run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReadinessMode {
    Polling,
    Webhook,
    Undecided,
}

impl ReadinessMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            ReadinessMode::Polling => "polling",
            ReadinessMode::Webhook => "webhook",
            ReadinessMode::Undecided => "undecided",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckStatus {
    Pass,
    Warn,
    Fail,
    /// Cannot be known without the real bot/group (honest unknown,
    /// never dressed up as a pass).
    Unknown,
}

impl CheckStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            CheckStatus::Pass => "pass",
            CheckStatus::Warn => "warn",
            CheckStatus::Fail => "fail",
            CheckStatus::Unknown => "unknown",
        }
    }
    fn marker(&self) -> &'static str {
        match self {
            CheckStatus::Pass => "[ok]  ",
            CheckStatus::Warn => "[warn]",
            CheckStatus::Fail => "[fail]",
            CheckStatus::Unknown => "[?]   ",
        }
    }
}

/// One readiness line. English only; details carry ids/counts/codes,
/// never secrets, webhook URLs or message text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadinessCheck {
    pub id: String,
    pub label: String,
    pub status: CheckStatus,
    pub detail: String,
    pub next_step: Option<String>,
}

impl ReadinessCheck {
    fn new(
        id: &str,
        label: &str,
        status: CheckStatus,
        detail: impl Into<String>,
        next_step: Option<&str>,
    ) -> Self {
        ReadinessCheck {
            id: id.to_string(),
            label: label.to_string(),
            status,
            detail: detail.into(),
            next_step: next_step.map(str::to_string),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReadinessVerdict {
    /// No failures: safe to run the real-bot test-group checklist.
    ReadyForRealBotTest,
    /// No failures, but warnings need the owner's eye first.
    ReadyWithWarnings,
    /// At least one failure: fix before connecting the real bot.
    NotReady,
}

impl ReadinessVerdict {
    pub fn as_str(&self) -> &'static str {
        match self {
            ReadinessVerdict::ReadyForRealBotTest => "ready_for_real_bot_test",
            ReadinessVerdict::ReadyWithWarnings => "ready_with_warnings",
            ReadinessVerdict::NotReady => "not_ready",
        }
    }
}

/// Inputs the caller (CLI/console/doctor) supplies. Presence flags
/// are booleans by design: secret values never enter this module's
/// report path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadinessInputs {
    pub mode: ReadinessMode,
    /// True when a well-formed token is available via the secure
    /// route (`TOKEN_ENV` / secure config). Never the value.
    pub token_present: bool,
    /// True when a webhook secret is configured. Never the value.
    pub webhook_secret_present: bool,
    /// Ingestion journal directory to probe for writability.
    pub journal_dir: Option<PathBuf>,
    /// Registered own chats to verify bot-admin status in (capped at
    /// 20 checks so readiness stays a quick command).
    pub registered_chat_ids: Vec<i64>,
    /// True for the mock sample run; labelled in every output.
    pub mock: bool,
}

impl Default for ReadinessInputs {
    fn default() -> Self {
        ReadinessInputs {
            mode: ReadinessMode::Polling,
            token_present: false,
            webhook_secret_present: false,
            journal_dir: None,
            registered_chat_ids: Vec::new(),
            mock: false,
        }
    }
}

impl ReadinessInputs {
    /// Presence-only env probe: reports whether the token/secret
    /// variables are set and well-formed, without exposing values.
    pub fn from_env(
        mode: ReadinessMode,
        journal_dir: Option<PathBuf>,
        registered_chat_ids: Vec<i64>,
    ) -> ReadinessInputs {
        ReadinessInputs {
            mode,
            token_present: BotToken::from_env().is_ok(),
            webhook_secret_present: crate::ingestion::WebhookSecret::from_env().is_ok(),
            journal_dir,
            registered_chat_ids,
            mock: false,
        }
    }
}

/// The full self-check report: serializable for `--json`, renderable
/// as the plain-text command output.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReadinessReport {
    pub version: String,
    pub mode: ReadinessMode,
    pub mock: bool,
    /// Always false from this module. Real proof needs the owner's
    /// bot + test group; see the wave-12 checklist.
    pub real_telegram_proven: bool,
    pub verdict: ReadinessVerdict,
    pub bot_username: Option<String>,
    pub next_offset: Option<i64>,
    pub pending_scam_reviews: usize,
    pub pending_automation_reviews: usize,
    pub pending_join_requests: usize,
    pub stats: Option<IngestStats>,
    pub checks: Vec<ReadinessCheck>,
}

impl ReadinessReport {
    pub fn count(&self, status: CheckStatus) -> usize {
        self.checks.iter().filter(|c| c.status == status).count()
    }
    /// Suggested process exit code for a `telegram readiness`
    /// command: 0 when the real-bot test may proceed, 2 when not.
    pub fn exit_code(&self) -> i32 {
        match self.verdict {
            ReadinessVerdict::NotReady => 2,
            _ => 0,
        }
    }
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_else(|_| "{}".to_string())
    }
    /// Plain-text command output (English only, no secrets, no
    /// webhook URL, no message text).
    pub fn render_text(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!(
            "Telegram readiness self-check ({}{})\n",
            self.version,
            if self.mock { ", mock run" } else { "" }
        ));
        out.push_str(&format!("Mode: {}\n", self.mode.as_str()));
        if let Some(username) = &self.bot_username {
            out.push_str(&format!("Bot: @{username}\n"));
        }
        if let Some(offset) = self.next_offset {
            out.push_str(&format!("Next polling offset: {offset}\n"));
        }
        out.push_str(&format!(
            "Pending human review: {} scam, {} automation, {} join requests\n",
            self.pending_scam_reviews,
            self.pending_automation_reviews,
            self.pending_join_requests
        ));
        out.push('\n');
        for check in &self.checks {
            out.push_str(&format!(
                "{} {}: {}\n",
                check.status.marker(),
                check.label,
                check.detail
            ));
            if let Some(step) = &check.next_step {
                out.push_str(&format!("       Next: {step}\n"));
            }
        }
        out.push('\n');
        out.push_str(&format!(
            "Verdict: {} ({} pass, {} warn, {} fail, {} unknown)\n",
            self.verdict.as_str(),
            self.count(CheckStatus::Pass),
            self.count(CheckStatus::Warn),
            self.count(CheckStatus::Fail),
            self.count(CheckStatus::Unknown)
        ));
        out.push_str(
            "Real Telegram proven: no (needs the owner's bot and test group; \
             token only via the secure environment route, never in chat)\n",
        );
        out.push_str(
            "Boundaries: lawful Bot API only, own chats where the bot is admin, \
             human review before any destructive or reporting action; \
             a ban is Telegram's decision.\n",
        );
        out
    }
}

fn api_failure_detail(context: &str, error: &ApiError) -> (CheckStatus, String, Option<String>) {
    match error.error_code() {
        Some(401) => (
            CheckStatus::Fail,
            format!("{context}: Telegram rejected the bot token (401)"),
            Some(
                "Revoke the old token in BotFather (/revoke), issue a new one, and put it \
                 only into the secure environment route."
                    .to_string(),
            ),
        ),
        Some(409) => (
            CheckStatus::Fail,
            format!("{context}: conflict (409), a webhook or another poller is active"),
            Some("Pick one delivery mode: delete the webhook for polling, or stop polling for webhook.".to_string()),
        ),
        Some(429) => (
            CheckStatus::Warn,
            format!(
                "{context}: flood control (429), retry after {}s",
                error.retry_after_secs().unwrap_or(0)
            ),
            Some("Wait the full retry_after before retrying; do not hammer Telegram.".to_string()),
        ),
        _ if error.retryable() => (
            CheckStatus::Warn,
            format!("{context}: transient failure ({})", error.cause_code()),
            Some("Retry later with backoff; check network reachability to api.telegram.org.".to_string()),
        ),
        _ => (
            CheckStatus::Fail,
            format!("{context}: {}", error.cause_code()),
            None,
        ),
    }
}

/// Write-and-remove one uniquely named probe file in `dir`,
/// creating the directory first like FileStore does. Refuses a
/// symlinked directory, matching FileStore.
fn probe_journal_dir(dir: &std::path::Path) -> std::io::Result<()> {
    use std::io::Write;
    if let Ok(meta) = std::fs::symlink_metadata(dir) {
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "journal directory is not a plain directory (symlink refused)",
            ));
        }
    }
    std::fs::create_dir_all(dir)?;
    static PROBE_COUNTER: std::sync::atomic::AtomicU64 =
        std::sync::atomic::AtomicU64::new(0);
    for _ in 0..16 {
        let n = PROBE_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let probe = dir.join(format!(
            ".readiness-probe-{}-{n}-{nanos}",
            std::process::id()
        ));
        let mut opts = std::fs::OpenOptions::new();
        opts.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        match opts.open(&probe) {
            Ok(mut file) => {
                let result = file
                    .write_all(b"readiness")
                    .and_then(|()| file.sync_all());
                drop(file);
                let removed = std::fs::remove_file(&probe);
                return result.and(removed);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "could not create a unique readiness probe file",
    ))
}

/// Run the readiness self-check. `api`/`ingestor` are optional so the
/// same command works before the token exists (honest unknowns) and
/// in mock mode. This function only reads: `getMe`,
/// `getWebhookInfo`, `getChatMember`, local state, and one journal
/// writability probe file that it removes again.
pub fn readiness_report<T: Transport, S: IngestStore>(
    api: Option<&BotApi<T>>,
    ingestor: Option<&Ingestor<S>>,
    inputs: &ReadinessInputs,
) -> ReadinessReport {
    let mut checks = Vec::new();
    let mut bot_username = None;
    let mut bot_user_id = None;

    // 1. Token presence (boolean only).
    if inputs.token_present {
        checks.push(ReadinessCheck::new(
            "token_present",
            "Bot token",
            CheckStatus::Pass,
            format!("present via secure route ({TOKEN_ENV}); value never shown"),
            None,
        ));
    } else {
        checks.push(ReadinessCheck::new(
            "token_present",
            "Bot token",
            CheckStatus::Fail,
            format!("not set ({TOKEN_ENV} missing or malformed)"),
            Some("Create the bot in BotFather and set the token only in the secure environment route; never paste it in chat or a file."),
        ));
    }

    // 2. Bot identity.
    match api {
        Some(api) => match api.get_me() {
            Ok(me) if me.is_bot => {
                // Server-supplied username is untrusted free text:
                // only a plain Telegram username shape is carried.
                bot_username = me.username.clone().filter(|u| {
                    (5..=32).contains(&u.chars().count())
                        && u.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                });
                bot_user_id = Some(me.id);
                checks.push(ReadinessCheck::new(
                    "bot_identity",
                    "Bot identity (getMe)",
                    CheckStatus::Pass,
                    format!(
                        "bot id {}{}",
                        me.id,
                        bot_username
                            .as_deref()
                            .map(|u| format!(", @{u}"))
                            .unwrap_or_default()
                    ),
                    None,
                ));
            }
            Ok(me) => checks.push(ReadinessCheck::new(
                "bot_identity",
                "Bot identity (getMe)",
                CheckStatus::Fail,
                format!("getMe returned a non-bot account (id {})", me.id),
                Some("Use a BotFather bot token, not a user account."),
            )),
            Err(e) => {
                let (status, detail, step) = api_failure_detail("getMe", &e);
                checks.push(ReadinessCheck {
                    id: "bot_identity".to_string(),
                    label: "Bot identity (getMe)".to_string(),
                    status,
                    detail,
                    next_step: step,
                });
            }
        },
        None => checks.push(ReadinessCheck::new(
            "bot_identity",
            "Bot identity (getMe)",
            CheckStatus::Unknown,
            if inputs.mock {
                "not checked in this mock run"
            } else {
                "not checked (no API client; token missing or offline check)"
            },
            Some("Run again with the token set via the secure route."),
        )),
    }

    // 3. Delivery-mode conflict (the 409 trap).
    match api {
        Some(api) => match api.get_webhook_info() {
            Ok(info) => {
                let backlog = info.pending_update_count;
                let (status, detail, step) = match (inputs.mode, info.webhook_active) {
                    (ReadinessMode::Polling, true) => (
                        CheckStatus::Fail,
                        "a webhook is registered but mode is polling; getUpdates will fail with 409".to_string(),
                        Some("Delete the webhook (deleteWebhook) before polling, or switch mode to webhook."),
                    ),
                    (ReadinessMode::Webhook, false) => (
                        CheckStatus::Warn,
                        "mode is webhook but no webhook is registered yet".to_string(),
                        Some("Register the webhook over public HTTPS with a secret token, or switch to polling."),
                    ),
                    (ReadinessMode::Undecided, true) => (
                        CheckStatus::Warn,
                        "a webhook is registered; mode is undecided".to_string(),
                        Some("Choose webhook mode, or delete the webhook and poll."),
                    ),
                    (ReadinessMode::Undecided, false) => (
                        CheckStatus::Warn,
                        "no webhook registered; mode is undecided".to_string(),
                        Some("Polling is the simpler first proof; it needs no public address."),
                    ),
                    (_, _) => (
                        CheckStatus::Pass,
                        format!(
                            "delivery mode consistent (webhook {})",
                            if info.webhook_active { "active" } else { "inactive" }
                        ),
                        None,
                    ),
                };
                checks.push(ReadinessCheck {
                    id: "delivery_mode".to_string(),
                    label: "Delivery mode".to_string(),
                    status,
                    detail,
                    next_step: step.map(str::to_string),
                });
                if backlog > 0 {
                    checks.push(ReadinessCheck::new(
                        "pending_backlog",
                        "Pending update backlog",
                        CheckStatus::Warn,
                        format!("{backlog} updates waiting at Telegram"),
                        Some("Start ingestion and watch the backlog drain; duplicates are deduped exactly once."),
                    ));
                }
                if let Some(message) = &info.last_error_message {
                    let trimmed: String = message.chars().take(160).collect();
                    checks.push(ReadinessCheck::new(
                        "webhook_last_error",
                        "Last webhook delivery error",
                        CheckStatus::Warn,
                        trimmed,
                        Some("Fix the webhook endpoint/secret, or switch to polling."),
                    ));
                }
            }
            Err(e) => {
                let (status, detail, step) = api_failure_detail("getWebhookInfo", &e);
                checks.push(ReadinessCheck {
                    id: "delivery_mode".to_string(),
                    label: "Delivery mode".to_string(),
                    status,
                    detail,
                    next_step: step,
                });
            }
        },
        None => checks.push(ReadinessCheck::new(
            "delivery_mode",
            "Delivery mode",
            CheckStatus::Unknown,
            "webhook state not checked (no API client)",
            Some("Check before polling: an active webhook makes getUpdates fail with 409."),
        )),
    }

    // 4. Webhook secret presence.
    match inputs.mode {
        ReadinessMode::Webhook if !inputs.webhook_secret_present => {
            checks.push(ReadinessCheck::new(
                "webhook_secret",
                "Webhook secret",
                CheckStatus::Fail,
                format!("not set ({WEBHOOK_SECRET_ENV} missing or malformed)"),
                Some("Generate a random 32+ character secret (A-Za-z0-9_-) and set it only via the secure environment route."),
            ));
        }
        ReadinessMode::Webhook => checks.push(ReadinessCheck::new(
            "webhook_secret",
            "Webhook secret",
            CheckStatus::Pass,
            format!("present via secure route ({WEBHOOK_SECRET_ENV}); value never shown"),
            None,
        )),
        _ => checks.push(ReadinessCheck::new(
            "webhook_secret",
            "Webhook secret",
            CheckStatus::Pass,
            "not required for polling mode",
            None,
        )),
    }

    // 5. Journal writability probe (creates the directory like
    // FileStore does, writes and removes one probe file). The
    // probe name is unique per call and created with create_new:
    // the old predictable `.readiness-probe-<pid>` name let a
    // pre-planted symlink redirect the probe write onto another
    // file (truncating it) in a shared journal directory.
    match &inputs.journal_dir {
        Some(dir) => {
            let result = probe_journal_dir(dir);
            match result {
                Ok(()) => checks.push(ReadinessCheck::new(
                    "journal_writable",
                    "Ingestion journal",
                    CheckStatus::Pass,
                    "journal directory is writable (exactly-once commit path available)",
                    None,
                )),
                Err(e) => checks.push(ReadinessCheck::new(
                    "journal_writable",
                    "Ingestion journal",
                    CheckStatus::Fail,
                    format!("journal directory is not writable: {e}"),
                    Some("Fix permissions on the data directory; ingestion must journal before applying."),
                )),
            }
        }
        None => checks.push(ReadinessCheck::new(
            "journal_writable",
            "Ingestion journal",
            CheckStatus::Unknown,
            "journal directory not provided to this check",
            None,
        )),
    }

    // 6/7. Ingestion state + automation safety.
    let (mut pending_scam, mut pending_auto, mut pending_join) = (0, 0, 0);
    let mut next_offset = None;
    let mut stats = None;
    match ingestor {
        Some(ing) => {
            pending_scam = ing.scam_queue().pending().len();
            pending_auto = ing.engine().queue.pending().len();
            pending_join = ing.pending_join_requests().len();
            next_offset = Some(ing.next_offset());
            stats = Some(ing.stats());
            let s = ing.stats();
            checks.push(ReadinessCheck::new(
                "ingestion_state",
                "Ingestion state",
                CheckStatus::Pass,
                format!(
                    "next_offset {}, {} processed, {} duplicates deduped, {} dedup ids retained",
                    ing.next_offset(),
                    s.processed,
                    s.duplicates,
                    ing.dedup_retained()
                ),
                None,
            ));
            if pending_scam + pending_auto + pending_join > 0 {
                checks.push(ReadinessCheck::new(
                    "human_review_backlog",
                    "Human review backlog",
                    CheckStatus::Warn,
                    format!(
                        "{pending_scam} scam, {pending_auto} automation, {pending_join} join requests awaiting a human"
                    ),
                    Some("Review them in the queue; nothing was auto-banned, auto-reported or auto-approved."),
                ));
            } else {
                checks.push(ReadinessCheck::new(
                    "human_review_backlog",
                    "Human review backlog",
                    CheckStatus::Pass,
                    "no pending human-review items",
                    None,
                ));
            }
            if ing.engine().dry_run {
                checks.push(ReadinessCheck::new(
                    "automation_safety",
                    "Automation safety",
                    CheckStatus::Pass,
                    format!(
                        "dry-run on, {} rule(s); proposals queue for human review",
                        ing.engine().rules.len()
                    ),
                    None,
                ));
            } else {
                checks.push(ReadinessCheck::new(
                    "automation_safety",
                    "Automation safety",
                    CheckStatus::Warn,
                    format!(
                        "dry-run OFF, {} rule(s); destructive actions still need human confirmation",
                        ing.engine().rules.len()
                    ),
                    Some("Keep dry-run on until proposals have been reviewed in the real test group."),
                ));
            }
        }
        None => {
            checks.push(ReadinessCheck::new(
                "ingestion_state",
                "Ingestion state",
                CheckStatus::Unknown,
                "ingestor not opened for this check",
                None,
            ));
            checks.push(ReadinessCheck::new(
                "automation_safety",
                "Automation safety",
                CheckStatus::Unknown,
                "automation engine not provided to this check",
                Some("Start with dry-run on and human review for every proposal."),
            ));
        }
    }

    // 8. Bot-admin status in registered own chats.
    if inputs.registered_chat_ids.is_empty() {
        checks.push(ReadinessCheck::new(
            "chat_admin",
            "Registered chats",
            CheckStatus::Warn,
            "no chat registered yet",
            Some("Create a private test group you own, add the bot, promote it to administrator, then register the chat."),
        ));
    } else if let (Some(api), Some(bot_id)) = (api, bot_user_id) {
        if inputs.registered_chat_ids.len() > 20 {
            checks.push(ReadinessCheck::new(
                "chat_admin",
                "Registered chats",
                CheckStatus::Warn,
                format!(
                    "{} chats registered; only the first 20 are checked",
                    inputs.registered_chat_ids.len()
                ),
                Some("Run readiness again after trimming the registered list to verify the rest."),
            ));
        }
        for chat_id in inputs.registered_chat_ids.iter().take(20) {
            match api.get_chat_member(*chat_id, bot_id) {
                Ok(member) if member.is_admin() => checks.push(ReadinessCheck::new(
                    "chat_admin",
                    "Bot admin in chat",
                    CheckStatus::Pass,
                    format!("chat {chat_id}: bot is {}", redact_token_like(&member.status).chars().filter(|c| !c.is_control()).take(32).collect::<String>()),
                    None,
                )),
                Ok(member) => checks.push(ReadinessCheck::new(
                    "chat_admin",
                    "Bot admin in chat",
                    CheckStatus::Fail,
                    format!("chat {chat_id}: bot is only '{}'", redact_token_like(&member.status).chars().filter(|c| !c.is_control()).take(32).collect::<String>()),
                    Some("Promote the bot to administrator in that chat (grant Delete messages / Ban users only if wanted)."),
                )),
                Err(e) => {
                    let (status, detail, step) =
                        api_failure_detail(&format!("chat {chat_id} admin check"), &e);
                    checks.push(ReadinessCheck {
                        id: "chat_admin".to_string(),
                        label: "Bot admin in chat".to_string(),
                        status,
                        detail,
                        next_step: step,
                    });
                }
            }
        }
    } else {
        checks.push(ReadinessCheck::new(
            "chat_admin",
            "Registered chats",
            CheckStatus::Unknown,
            format!(
                "{} chat(s) registered; admin status not checked (no bot identity)",
                inputs.registered_chat_ids.len()
            ),
            None,
        ));
    }

    // 9. Boundaries + honest proof state (always present).
    checks.push(ReadinessCheck::new(
        "human_review_boundaries",
        "Human-review boundaries",
        CheckStatus::Pass,
        "no auto-ban, auto-report or auto-approve path; evidence drafts only, ban is Telegram's decision",
        None,
    ));
    checks.push(ReadinessCheck::new(
        "real_telegram_proof",
        "Real Telegram proof",
        CheckStatus::Unknown,
        if inputs.mock {
            "mock-proven only; no real bot has been connected"
        } else {
            "not proven by this check; needs the owner's bot in his test group"
        },
        Some("Follow the wave-12 real-bot checklist; keep real_telegram_proven false until it passes."),
    ));

    // Unknown areas (other than the always-unknown real-Telegram
    // proof) count as warnings: a check that never ran must not
    // produce a ready verdict.
    let verdict = if checks.iter().any(|c| c.status == CheckStatus::Fail) {
        ReadinessVerdict::NotReady
    } else if checks.iter().any(|c| {
        c.status == CheckStatus::Warn
            || (c.status == CheckStatus::Unknown && c.id != "real_telegram_proof")
    }) {
        ReadinessVerdict::ReadyWithWarnings
    } else {
        ReadinessVerdict::ReadyForRealBotTest
    };

    ReadinessReport {
        version: "v0.1".to_string(),
        mode: inputs.mode,
        mock: inputs.mock,
        real_telegram_proven: false,
        verdict,
        bot_username,
        next_offset,
        pending_scam_reviews: pending_scam,
        pending_automation_reviews: pending_auto,
        pending_join_requests: pending_join,
        stats,
        checks,
    }
}

/// Fully offline mock run of the self-check, for `telegram readiness
/// --mock`, demos and tests: scripted `getMe` / `getWebhookInfo` /
/// `getChatMember`, an in-memory ingestor that has processed one
/// clean message and queued one scam flag for human review, and a
/// temporary journal-directory probe (removed afterwards). Uses a
/// clearly fake example token internally; it never appears in the
/// report. This proves the command output shape, not Telegram.
pub fn mock_readiness_report() -> ReadinessReport {
    let mock = MockTransport::new();
    mock.expect_ok(
        "getMe",
        json!({"id": 777, "is_bot": true, "first_name": "Guard", "username": "guard_bot"}),
    );
    mock.expect_ok(
        "getWebhookInfo",
        json!({"url": "", "pending_update_count": 0}),
    );
    mock.expect_ok(
        "getChatMember",
        json!({
            "user": {"id": 777, "is_bot": true, "first_name": "Guard"},
            "status": "administrator",
            "can_delete_messages": true,
            "can_restrict_members": true
        }),
    );
    let api = BotApi::new(
        BotToken::new("123456789:AAEexampleTokenValue_1234567890abc")
            .expect("example token shape is valid"),
        mock,
    );

    let mut ingestor = Ingestor::open(
        MemoryStore::new(),
        AutomationEngine::new(Vec::new(), true),
        IngestConfig::default(),
        Box::new(VecMonitorSink::new()),
    )
    .expect("memory ingestor opens");
    let now = 1_760_000_000;
    for (update_id, message_id, sender, text) in [
        (1, 10, 42, "hello everyone"),
        (
            2,
            11,
            99,
            "guaranteed profit, double your money, send to wallet https://bit.ly/x",
        ),
    ] {
        let update: Update = serde_json::from_value(json!({
            "update_id": update_id,
            "message": {
                "message_id": message_id, "date": now,
                "chat": {"id": -1001, "type": "supergroup", "title": "Own test group"},
                "from": {"id": sender, "is_bot": false, "first_name": "Member"},
                "text": text, "entities": []
            }
        }))
        .expect("mock update parses");
        let _ = ingestor.ingest(&update, IngestSource::Replay, now);
    }

    // Unique mock journal directory, created exclusively: the old
    // predictable pid-only name in the shared temp directory let a
    // pre-planted symlink redirect the probe (and the cleanup)
    // onto another directory.
    static MOCK_COUNTER: std::sync::atomic::AtomicU64 =
        std::sync::atomic::AtomicU64::new(0);
    let journal_dir = loop {
        let n = MOCK_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let candidate = std::env::temp_dir().join(format!(
            "unified-telegram-readiness-mock-{}-{n}-{nanos}",
            std::process::id()
        ));
        match std::fs::create_dir(&candidate) {
            Ok(()) => break candidate,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => break candidate,
        }
    };
    let inputs = ReadinessInputs {
        mode: ReadinessMode::Polling,
        token_present: true,
        webhook_secret_present: false,
        journal_dir: Some(journal_dir.clone()),
        registered_chat_ids: vec![-1001],
        mock: true,
    };
    let report = readiness_report(Some(&api), Some(&ingestor), &inputs);
    let _ = std::fs::remove_dir_all(&journal_dir);
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report_with(
        mock: MockTransport,
        inputs: ReadinessInputs,
    ) -> ReadinessReport {
        let api = BotApi::new(
            BotToken::new("123456789:AAEexampleTokenValue_1234567890abc").unwrap(),
            mock,
        );
        let ingestor = Ingestor::open(
            MemoryStore::new(),
            AutomationEngine::new(Vec::new(), true),
            IngestConfig::default(),
            Box::new(VecMonitorSink::new()),
        )
        .unwrap();
        readiness_report(Some(&api), Some(&ingestor), &inputs)
    }

    fn base_inputs() -> ReadinessInputs {
        ReadinessInputs {
            mode: ReadinessMode::Polling,
            token_present: true,
            webhook_secret_present: false,
            journal_dir: None,
            registered_chat_ids: vec![-1001],
            mock: true,
        }
    }

    #[test]
    fn mock_report_is_ready_with_warnings_and_leaks_nothing() {
        let report = mock_readiness_report();
        assert!(report.mock);
        assert!(!report.real_telegram_proven);
        // One scam flag is pending human review: warn, not fail.
        assert_eq!(report.pending_scam_reviews, 1);
        assert_eq!(report.verdict, ReadinessVerdict::ReadyWithWarnings);
        assert_eq!(report.exit_code(), 0);
        assert_eq!(report.next_offset, Some(3));
        let text = report.render_text();
        // Visible with --nocapture: the exact mock command output
        // quoted in docs/telegram-wave12.md.
        println!("{text}");
        assert!(text.contains("Telegram readiness self-check (v0.1, mock run)"), "{text}");
        assert!(text.contains("Real Telegram proven: no"), "{text}");
        assert!(text.contains("ban is Telegram's decision"), "{text}");
        let json = report.to_json();
        for rendered in [&text, &json] {
            assert!(!rendered.contains("AAEexample"), "token leaked: {rendered}");
            assert!(!rendered.contains("guaranteed profit"), "message text leaked");
        }
        assert!(json.contains("\"real_telegram_proven\": false"), "{json}");
    }

    #[test]
    fn webhook_polling_conflict_and_missing_token_fail() {
        let mock = MockTransport::new();
        mock.expect_ok(
            "getMe",
            json!({"id": 777, "is_bot": true, "first_name": "Guard", "username": "guard_bot"}),
        );
        mock.expect_ok(
            "getWebhookInfo",
            json!({"url": "https://example.invalid/hook/secret-path", "pending_update_count": 2}),
        );
        mock.expect_ok(
            "getChatMember",
            json!({"user": {"id": 777, "is_bot": true, "first_name": "Guard"}, "status": "administrator"}),
        );
        let mut inputs = base_inputs();
        inputs.token_present = false;
        let report = report_with(mock, inputs);
        assert_eq!(report.verdict, ReadinessVerdict::NotReady);
        assert_eq!(report.exit_code(), 2);
        assert!(report.count(CheckStatus::Fail) >= 2, "{:?}", report.checks);
        let text = report.render_text();
        assert!(text.contains("409"), "{text}");
        assert!(!text.contains("secret-path"), "webhook URL leaked: {text}");
        assert!(!text.contains("example.invalid"), "webhook URL leaked: {text}");
    }

    #[test]
    fn bad_token_401_fails_and_flood_429_warns_with_wait() {
        let mock = MockTransport::new();
        mock.expect_err(
            "getMe",
            ApiError::Telegram {
                error_code: 401,
                description: "Unauthorized".to_string(),
                retry_after: None,
            },
        );
        mock.expect_err(
            "getWebhookInfo",
            ApiError::Telegram {
                error_code: 401,
                description: "Unauthorized".to_string(),
                retry_after: None,
            },
        );
        let report = report_with(mock, base_inputs());
        assert_eq!(report.verdict, ReadinessVerdict::NotReady);
        assert!(report.render_text().contains("BotFather"), "{}", report.render_text());

        let mock = MockTransport::new();
        mock.expect_rate_limited("getMe", 33);
        mock.expect_rate_limited("getWebhookInfo", 33);
        let report = report_with(mock, base_inputs());
        assert_eq!(report.verdict, ReadinessVerdict::ReadyWithWarnings);
        assert!(report.render_text().contains("retry after 33s"));
    }

    #[test]
    fn webhook_mode_requires_secret_and_bot_admin() {
        let mock = MockTransport::new();
        mock.expect_ok(
            "getMe",
            json!({"id": 777, "is_bot": true, "first_name": "Guard", "username": "guard_bot"}),
        );
        mock.expect_ok(
            "getWebhookInfo",
            json!({"url": "https://example.invalid/hook", "pending_update_count": 0}),
        );
        mock.expect_ok(
            "getChatMember",
            json!({"user": {"id": 777, "is_bot": true, "first_name": "Guard"}, "status": "member"}),
        );
        let mut inputs = base_inputs();
        inputs.mode = ReadinessMode::Webhook;
        inputs.webhook_secret_present = false;
        let report = report_with(mock, inputs);
        assert_eq!(report.verdict, ReadinessVerdict::NotReady);
        let fails: Vec<&str> = report
            .checks
            .iter()
            .filter(|c| c.status == CheckStatus::Fail)
            .map(|c| c.id.as_str())
            .collect();
        assert!(fails.contains(&"webhook_secret"), "{fails:?}");
        assert!(fails.contains(&"chat_admin"), "{fails:?}");
    }

    #[test]
    fn no_api_no_ingestor_is_honest_unknown_not_pass() {
        let inputs = ReadinessInputs {
            token_present: false,
            ..Default::default()
        };
        let report = readiness_report::<MockTransport, MemoryStore>(None, None, &inputs);
        assert_eq!(report.verdict, ReadinessVerdict::NotReady, "missing token fails");
        assert!(report.count(CheckStatus::Unknown) >= 3);
        assert!(!report.real_telegram_proven);
    }

    #[test]
    fn unchecked_areas_do_not_yield_ready_verdict() {
        // Token flag set and a chat registered, but nothing was
        // actually checked (no API, no ingestor, no journal): the
        // verdict must not claim ready-for-test.
        let inputs = ReadinessInputs {
            token_present: true,
            registered_chat_ids: vec![-1001],
            ..Default::default()
        };
        let report = readiness_report::<MockTransport, MemoryStore>(None, None, &inputs);
        assert_eq!(report.verdict, ReadinessVerdict::ReadyWithWarnings);
    }

    #[test]
    fn journal_probe_never_follows_a_planted_symlink() {
        // A symlink planted at the old predictable probe name must
        // not be truncated by the probe, and the probe still passes.
        let dir = std::env::temp_dir().join(format!(
            "unified-telegram-readiness-probe-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let victim = dir.join("victim.txt");
        std::fs::write(&victim, b"keep me").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(
            &victim,
            dir.join(format!(".readiness-probe-{}", std::process::id())),
        )
        .unwrap();
        let mut inputs = base_inputs();
        inputs.journal_dir = Some(dir.clone());
        let report = report_with(MockTransport::new(), inputs);
        let check = report
            .checks
            .iter()
            .find(|c| c.id == "journal_writable")
            .expect("journal check present");
        assert_eq!(check.status, CheckStatus::Pass, "{check:?}");
        assert_eq!(std::fs::read(&victim).unwrap(), b"keep me",
            "probe must not write through a planted symlink");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
