//! Wave-15 Telegram CLI ingestion surface: polling, webhook and the
//! human review queue as operator commands over the wave-11..14
//! ingestion core ([`crate::ingestion`]).
//!
//! The unified binary wires this to the real Bot API transport
//! (`unified telegram ingest|webhook|review ...`); the wave-15 mock
//! harness ([`crate::mock_cli`]) wires the exact same entry point to
//! [`crate::bot_api::MockTransport`], so the command surface itself —
//! not just the library under it — is mock-proven end to end.
//!
//! Boundaries, by construction:
//! - Lawful Bot API only, in chats where the owner's bot is admin.
//!   No spam, forced member adding, mass/fake reporting, artificial
//!   engagement, private scraping or limit bypass exists here.
//! - Ingestion only *queues* proposals/flags for a human. A
//!   destructive proposal is approved and executed in one explicit
//!   command (`review approve-automation <id> --execute`); approving
//!   without `--execute` records nothing, so a decision can never be
//!   consumed without its effect. Confirming a scam flag only marks
//!   it — preparing/submitting a report stays a separate human step
//!   through Telegram's official flow, and any ban is Telegram's
//!   decision.
//! - The bot token and webhook secret come only from the environment
//!   (resolved by the caller into [`IngestCliContext`]); `--token` /
//!   `--secret` style flags are refused without echoing their values,
//!   and no output, error or journal entry carries a secret or
//!   message text (ids, counts and codes only).
//! - Every command reopens the file journal, so exactly-once dedup
//!   and queue state survive across CLI invocations (restarts).
//! - Shipped strings are English; message content is data and is
//!   never stored by ingestion.
//!
//! Real Telegram remains unproven until the owner's bot/test group
//! proof; `real_telegram_proven` is reported false.

use crate::automation::{AutomationEngine, Rule, RuleAction, Trigger};
use crate::bot_api::{BotApi, SetWebhookOptions, Transport};
use crate::ingestion::{
    AutomationApproval, FileStore, IngestConfig, IngestError, Ingestor, MonitorSink,
    WebhookReceiver, WebhookSecret, MAX_WEBHOOK_BODY_BYTES, WEBHOOK_SECRET_ENV,
};
use crate::model::{redact_token_like, TOKEN_ENV};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use unified_core::bug_monitor::BugEvent;

/// Shared monitor handle: each command opens a fresh ingestor over
/// the journal (restart semantics), so the sink is shared by `Arc`
/// and every command's events land in the one unified monitor.
#[derive(Clone)]
pub struct SharedMonitorSink(pub Arc<Mutex<Box<dyn MonitorSink>>>);

impl MonitorSink for SharedMonitorSink {
    fn record(&mut self, event: BugEvent) {
        if let Ok(mut inner) = self.0.lock() {
            inner.record(event);
        }
    }
}

/// Environment variable carrying the *presented* webhook secret for a
/// local `webhook ingest` replay (the value Telegram would send in
/// the `X-Telegram-Bot-Api-Secret-Token` header). The expected secret
/// is [`WEBHOOK_SECRET_ENV`]. Neither is ever a command-line flag.
pub const WEBHOOK_PRESENTED_ENV: &str = "UNIFIED_TELEGRAM_WEBHOOK_PRESENTED_SECRET";

/// Hard cap on `--rounds` so one CLI invocation stays bounded; run it
/// again (or from a scheduler) for continuous polling.
pub const MAX_POLL_ROUNDS: usize = 100;

pub const INGEST_HELP: &str = "\
unified telegram ingest|webhook|review — update ingestion + human review (Bot API only)
  unified telegram ingest status [--json]
      offset, counters, dedup horizon, pending review counts (offline)
  unified telegram ingest poll [--rounds=1..100] [--timeout-secs=0..50]
      [--chats=-1001,-1002] [--spam-threshold=N] [--flood-limit=N]
      [--propose-restrict] [--json]
      long-poll getUpdates into the journal; exactly-once across runs.
      Automation rules cover registered chats (or --chats) and only
      queue proposals for human review; nothing is auto-applied.
      Token: UNIFIED_TELEGRAM_BOT_TOKEN env only.
  unified telegram ingest analytics [--chat-id=N] [--json]
      observed-event analytics from ingested updates (offline)
  unified telegram ingest compact [--json]
      snapshot + truncate the ingestion journal (state preserved)
  unified telegram webhook ingest [--file=PATH] [--json]
      ingest one webhook delivery body (file, else stdin). Expected
      secret: UNIFIED_TELEGRAM_WEBHOOK_SECRET env; presented secret:
      UNIFIED_TELEGRAM_WEBHOOK_PRESENTED_SECRET env. Never flags.
  unified telegram webhook info [--json]
      is a webhook registered (polling would get 409), backlog, last error
  unified telegram webhook set --url=https://HOST/PATH [--max-connections=N] [--drop-pending] [--json]
      register webhook with the env secret (URL path is never echoed;
      HTTPS on port 443/80/88/8443; pending updates kept unless
      --drop-pending is given explicitly)
  unified telegram webhook delete [--drop-pending] [--json]
      unregister webhook so polling can resume (pending updates
      kept unless --drop-pending is given explicitly)
  unified telegram review list [--all] [--json]
      pending automation proposals, scam flags and join requests
      (ids/scores/codes only; --all also shows decided items)
  unified telegram review approve-automation <id> [--by=NAME] [--execute] [--json]
      approve a proposal. A destructive proposal needs --execute in
      the same command (approve + execute exactly once); without it
      nothing is recorded and the proposal stays pending.
  unified telegram review reject-automation <id> [--by=NAME] [--json]
  unified telegram review confirm-scam <chat_id> <message_id> [--by=NAME] [--json]
      mark a scam flag confirmed (no report is sent; that stays a
      separate human step through Telegram's official flow)
  unified telegram review dismiss-scam <chat_id> <message_id> [--by=NAME] [--json]
  unified telegram review join-approve <chat_id> <user_id> [--json]
  unified telegram review join-decline <chat_id> <user_id> [--json]
      Bot API approve/decline first, then mark resolved (exactly once)
  unified telegram review join-resolve <chat_id> <user_id> [--json]
      mark resolved only (already handled elsewhere)";

/// Everything a command needs that must not come from argv: journal
/// location, registered chats, secrets (environment-resolved by the
/// caller), the monitor sink and the clock/sleep injections.
pub struct IngestCliContext {
    /// Ingestion journal directory (binary: `<data_dir>/telegram-ingest`).
    pub state_dir: PathBuf,
    /// Chats registered for management; automation rules cover these
    /// unless `--chats` overrides for one poll.
    pub registered_chats: Vec<i64>,
    pub now_unix: i64,
    /// Boolean only — the token value never enters this layer.
    pub token_configured: bool,
    /// Expected webhook secret, environment-resolved; never logged.
    pub webhook_secret: Option<WebhookSecret>,
    /// Presented webhook secret for a local delivery replay; never logged.
    pub presented_secret: Option<String>,
    /// Why no Bot API client is available (token env guidance), when
    /// the caller could not build one. Redacted before display.
    pub api_unavailable_reason: Option<String>,
    /// Honest transport label for output: `bot_api_https` in the
    /// binary, `mock` in the mock harness.
    pub transport_label: &'static str,
    pub monitor: Arc<Mutex<Box<dyn MonitorSink>>>,
    /// Backoff sleep for multi-round polling (tests inject a no-op).
    pub sleep: Box<dyn FnMut(Duration)>,
}

impl IngestCliContext {
    pub fn new(state_dir: PathBuf, now_unix: i64, monitor: Box<dyn MonitorSink>) -> Self {
        IngestCliContext {
            state_dir,
            registered_chats: Vec::new(),
            now_unix,
            token_configured: false,
            webhook_secret: None,
            presented_secret: None,
            api_unavailable_reason: None,
            transport_label: "bot_api_https",
            monitor: Arc::new(Mutex::new(monitor)),
            sleep: Box::new(|d| std::thread::sleep(d)),
        }
    }
}

type CliResult = Result<Value, (i32, String)>;

fn usage(msg: impl Into<String>) -> (i32, String) {
    // Usage errors echo caller-supplied flag/command names; redact
    // token-shaped text and flatten control characters so a crafted
    // argument cannot leak a secret or forge extra log lines.
    let msg = redact_token_like(&msg.into());
    (2, msg.chars().map(|c| if c.is_control() { ' ' } else { c }).collect())
}
fn fail(msg: impl Into<String>) -> (i32, String) {
    (1, redact_token_like(&msg.into()))
}

// ---------------------------------------------------------------------------
// Option parsing: --flag=value / --flag value / boolean --flag / `--`.
// Unknown flags are a usage error. Secret-bearing flag names are
// refused by name only — their values are never echoed.
// ---------------------------------------------------------------------------

#[derive(Debug, Default)]
struct Opts {
    values: BTreeMap<String, String>,
    bools: BTreeSet<String>,
    pos: Vec<String>,
}

impl Opts {
    fn get(&self, name: &str) -> Option<&str> {
        self.values.get(name).map(|s| s.as_str())
    }
    fn has(&self, name: &str) -> bool {
        self.bools.contains(name)
    }
    fn i64(&self, name: &str) -> Result<Option<i64>, (i32, String)> {
        match self.get(name) {
            Some(v) => v
                .parse::<i64>()
                .map(Some)
                .map_err(|_| usage(format!("--{name} must be an integer"))),
            None => Ok(None),
        }
    }
    fn u32(&self, name: &str, default: u32) -> Result<u32, (i32, String)> {
        match self.get(name) {
            Some(v) => v
                .parse::<u32>()
                .map_err(|_| usage(format!("--{name} must be a non-negative integer"))),
            None => Ok(default),
        }
    }
}

fn parse_opts(args: &[String], value_flags: &[&str], bool_flags: &[&str]) -> Result<Opts, (i32, String)> {
    let mut opts = Opts::default();
    let mut i = 0;
    let mut positional_only = false;
    while i < args.len() {
        let a = &args[i];
        i += 1;
        if positional_only {
            opts.pos.push(a.clone());
            continue;
        }
        if a == "--" {
            positional_only = true;
            continue;
        }
        if let Some(flag) = a.strip_prefix("--") {
            let (name, inline) = match flag.split_once('=') {
                Some((n, v)) => (n, Some(v.to_string())),
                None => (flag, None),
            };
            let lowered = name.to_ascii_lowercase();
            if lowered.contains("token") || lowered.contains("secret")
                || lowered.contains("password") || lowered.contains("api-key")
                || lowered.contains("api_key") || lowered.contains("apikey") {
                return Err(usage(format!(
                    "--{name} is refused: secrets come only from the environment \
                     ({TOKEN_ENV}, {WEBHOOK_SECRET_ENV}, {WEBHOOK_PRESENTED_ENV}), \
                     never from the command line"
                )));
            }
            if bool_flags.contains(&name) {
                if inline.is_some() {
                    return Err(usage(format!("--{name} takes no value")));
                }
                opts.bools.insert(name.to_string());
            } else if value_flags.contains(&name) {
                let value = match inline {
                    Some(v) => v,
                    None => {
                        let v = args
                            .get(i)
                            .cloned()
                            .ok_or_else(|| usage(format!("--{name} needs a value")))?;
                        i += 1;
                        v
                    }
                };
                opts.values.insert(name.to_string(), value);
            } else {
                return Err(usage(format!("unknown flag --{name}")));
            }
        } else {
            opts.pos.push(a.clone());
        }
    }
    Ok(opts)
}

fn pos_i64(opts: &Opts, idx: usize, what: &str) -> Result<i64, (i32, String)> {
    let raw = opts
        .pos
        .get(idx)
        .ok_or_else(|| usage(format!("missing {what}")))?;
    raw.parse::<i64>()
        .map_err(|_| usage(format!("{what} must be an integer")))
}

// ---------------------------------------------------------------------------
// Ingestor construction
// ---------------------------------------------------------------------------

fn build_engine(chats: &[i64], spam_threshold: u32, flood_limit: u32, propose_restrict: bool) -> AutomationEngine {
    let mut rules = Vec::new();
    for chat_id in chats {
        rules.push(Rule {
            id: "spam-score-review".into(),
            chat_id: *chat_id,
            trigger: Trigger::SpamScoreAtLeast(spam_threshold),
            action: if propose_restrict {
                RuleAction::ProposeRestrict
            } else {
                RuleAction::QueueReview
            },
            enabled: true,
        });
        rules.push(Rule {
            id: "flood-review".into(),
            chat_id: *chat_id,
            trigger: Trigger::Flood(flood_limit),
            action: RuleAction::QueueReview,
            enabled: true,
        });
    }
    // Dry-run always at the CLI layer: ingestion queues proposals,
    // execution needs the explicit review --execute command.
    AutomationEngine::new(rules, true)
}

fn open_ingestor(
    ctx: &mut IngestCliContext,
    chats: &[i64],
    spam_threshold: u32,
    flood_limit: u32,
    propose_restrict: bool,
    poll_timeout_secs: i64,
) -> Result<Ingestor<FileStore>, (i32, String)> {
    let store = FileStore::open(&ctx.state_dir).map_err(|e| fail(e.to_string()))?;
    let monitor = Box::new(SharedMonitorSink(ctx.monitor.clone()));
    Ingestor::open(
        store,
        build_engine(chats, spam_threshold, flood_limit, propose_restrict),
        IngestConfig {
            poll_timeout_secs,
            ..IngestConfig::default()
        },
        monitor,
    )
    .map_err(|e| fail(e.to_string()))
}

fn pending_counts(ing: &Ingestor<FileStore>) -> Value {
    json!({
        "automation_pending": ing.engine().queue.pending().len(),
        "scam_pending": ing.scam_queue().pending().len(),
        "join_requests_pending": ing.pending_join_requests().len(),
    })
}

fn base(ctx: &IngestCliContext, command: &str) -> Value {
    json!({
        "command": command,
        "transport": ctx.transport_label,
        "state_dir": ctx.state_dir.display().to_string(),
        "token_env": TOKEN_ENV,
        "token_configured": ctx.token_configured,
        "webhook_secret_env": WEBHOOK_SECRET_ENV,
        "webhook_secret_configured": ctx.webhook_secret.is_some(),
        "real_telegram_proven": false,
    })
}

fn require_api<'a, T: Transport>(
    ctx: &IngestCliContext,
    api: Option<&'a BotApi<T>>,
    what: &str,
) -> Result<&'a BotApi<T>, (i32, String)> {
    api.ok_or_else(|| {
        fail(format!(
            "{what} needs the Bot API: {}",
            ctx.api_unavailable_reason.clone().unwrap_or_else(|| {
                format!("set {TOKEN_ENV} in the environment (never as a flag)")
            })
        ))
    })
}

// ---------------------------------------------------------------------------
// Commands
// ---------------------------------------------------------------------------

fn ingest_status(ctx: &mut IngestCliContext, opts: &Opts) -> CliResult {
    if !opts.pos.is_empty() {
        return Err(usage("usage: unified telegram ingest status [--json]"));
    }
    let chats = ctx.registered_chats.clone();
    let ing = open_ingestor(ctx, &chats, 40, 10, false, 0)?;
    let mut v = base(ctx, "ingest status");
    v["next_offset"] = json!(ing.next_offset());
    v["stats"] = serde_json::to_value(ing.stats()).unwrap_or(Value::Null);
    v["dedup_retained"] = json!(ing.dedup_retained());
    v["dedup_horizon"] = json!(ing.dedup_horizon());
    v["registered_chats"] = json!(chats);
    v["pending"] = pending_counts(&ing);
    v["note"] = json!(
        "exactly-once journal state; poll with: unified telegram ingest poll. \
         Pending items wait for: unified telegram review list"
    );
    Ok(v)
}

fn ingest_poll<T: Transport>(
    ctx: &mut IngestCliContext,
    opts: &Opts,
    api: Option<&BotApi<T>>,
) -> CliResult {
    if !opts.pos.is_empty() {
        return Err(usage("usage: unified telegram ingest poll [--rounds=N] [--json]"));
    }
    let rounds = match opts.get("rounds") {
        Some(v) => v
            .parse::<usize>()
            .map_err(|_| usage("--rounds must be a positive integer"))?,
        None => 1,
    };
    if rounds == 0 || rounds > MAX_POLL_ROUNDS {
        return Err(usage(format!(
            "--rounds must be 1..={MAX_POLL_ROUNDS} (bounded per invocation; run again to continue)"
        )));
    }
    let timeout = opts.i64("timeout-secs")?.unwrap_or(0);
    if !(0..=50).contains(&timeout) {
        return Err(usage("--timeout-secs must be 0..=50"));
    }
    let chats: Vec<i64> = match opts.get("chats") {
        Some(raw) => raw
            .split(',')
            .map(|p| {
                p.trim()
                    .parse::<i64>()
                    .map_err(|_| usage("--chats must be comma-separated numeric chat ids"))
            })
            .collect::<Result<_, _>>()?,
        None => ctx.registered_chats.clone(),
    };
    let api = require_api(ctx, api, "ingest poll")?;
    let mut ing = open_ingestor(
        ctx,
        &chats,
        opts.u32("spam-threshold", 40)?,
        opts.u32("flood-limit", 10)?,
        opts.has("propose-restrict"),
        timeout,
    )?;
    let mut v = base(ctx, "ingest poll");
    v["automation_chats"] = json!(chats);
    v["automation_rules"] = json!(chats.len() * 2);
    if rounds == 1 {
        let round = ing
            .poll_once(api, ctx.now_unix)
            .map_err(|e| fail(format!("poll failed: {e}")))?;
        v["rounds"] = json!(1);
        v["received"] = json!(round.received);
        v["processed"] = json!(round.processed);
        v["duplicates"] = json!(round.duplicates);
        v["invalid_skipped"] = json!(round.invalid_skipped);
        v["batch_disorder"] = json!(round.batch_disorder);
        v["next_offset"] = json!(round.next_offset);
        v["outcomes"] = serde_json::to_value(&round.outcomes).unwrap_or(Value::Null);
    } else {
        let now = ctx.now_unix;
        let mut sleep = std::mem::replace(&mut ctx.sleep, Box::new(|_| {}));
        let total = ing.poll_loop(api, rounds, &|| now, &|| false, &mut *sleep);
        ctx.sleep = sleep;
        let total = total.map_err(|e| fail(format!("poll failed: {e}")))?;
        v["rounds"] = json!(total.rounds);
        v["received"] = json!(total.received);
        v["processed"] = json!(total.processed);
        v["duplicates"] = json!(total.duplicates);
        v["failures"] = json!(total.failures);
        v["rate_limited"] = json!(total.rate_limited);
        v["invalid_skipped"] = json!(total.invalid_skipped);
        v["backoff_secs_total"] = json!(total.backoff_secs_total);
        v["next_offset"] = json!(total.next_offset);
    }
    v["pending"] = pending_counts(&ing);
    v["note"] = json!(
        "updates are journaled exactly once; flags/proposals wait for human \
         review (unified telegram review list) — nothing was auto-applied, \
         auto-reported or sent"
    );
    Ok(v)
}

fn ingest_analytics(ctx: &mut IngestCliContext, opts: &Opts) -> CliResult {
    if !opts.pos.is_empty() {
        return Err(usage("usage: unified telegram ingest analytics [--chat-id=N] [--json]"));
    }
    let chats = ctx.registered_chats.clone();
    let ing = open_ingestor(ctx, &chats, 40, 10, false, 0)?;
    let ids: Vec<i64> = match opts.i64("chat-id")? {
        Some(id) => vec![id],
        None => ing.analytics().chat_ids(),
    };
    let rows: Vec<Value> = ids
        .iter()
        .map(|id| {
            let snap = ing.analytics().snapshot(*id);
            json!({
                "chat_id": id,
                "analytics": serde_json::to_value(&snap).unwrap_or(Value::Null),
                "summary": snap.summary_en(),
            })
        })
        .collect();
    let mut v = base(ctx, "ingest analytics");
    v["source"] = json!("ingested updates (exactly-once journal)");
    v["chats"] = json!(rows);
    v["note"] = json!(
        "observed events only; the Bot API provides no member list, phone \
         numbers or online status, and none are shown or faked"
    );
    Ok(v)
}

fn ingest_compact(ctx: &mut IngestCliContext, opts: &Opts) -> CliResult {
    if !opts.pos.is_empty() {
        return Err(usage("usage: unified telegram ingest compact [--json]"));
    }
    let chats = ctx.registered_chats.clone();
    let mut ing = open_ingestor(ctx, &chats, 40, 10, false, 0)?;
    let generation = ing
        .compact(ctx.now_unix)
        .map_err(|e| fail(e.to_string()))?;
    let mut v = base(ctx, "ingest compact");
    v["snapshot_generation"] = json!(generation);
    v["next_offset"] = json!(ing.next_offset());
    v["dedup_retained"] = json!(ing.dedup_retained());
    v["pending"] = pending_counts(&ing);
    v["note"] = json!("journal snapshotted and truncated; exactly-once state and queues preserved");
    Ok(v)
}

fn webhook_ingest(
    ctx: &mut IngestCliContext,
    opts: &Opts,
    stdin_body: Option<&[u8]>,
) -> CliResult {
    if !opts.pos.is_empty() {
        return Err(usage("usage: unified telegram webhook ingest [--file=PATH] [--json]"));
    }
    let secret = ctx.webhook_secret.clone().ok_or_else(|| {
        fail(format!(
            "webhook ingest needs the expected secret in {WEBHOOK_SECRET_ENV} \
             (environment only, never a flag)"
        ))
    })?;
    let body: Vec<u8> = match opts.get("file") {
        Some(path) => {
            let bytes = std::fs::read(path)
                .map_err(|e| fail(format!("cannot read webhook body file: {e}")))?;
            if bytes.len() > MAX_WEBHOOK_BODY_BYTES {
                return Err(fail(format!(
                    "webhook body exceeds {MAX_WEBHOOK_BODY_BYTES} bytes (HTTP 400)"
                )));
            }
            bytes
        }
        None => stdin_body
            .map(|b| b.to_vec())
            .ok_or_else(|| usage("webhook ingest needs --file=PATH or the delivery body on stdin"))?,
    };
    let chats = ctx.registered_chats.clone();
    let mut ing = open_ingestor(
        ctx,
        &chats,
        opts.u32("spam-threshold", 40)?,
        opts.u32("flood-limit", 10)?,
        opts.has("propose-restrict"),
        0,
    )?;
    let receiver = WebhookReceiver::new(secret);
    match ing.handle_webhook(&receiver, ctx.presented_secret.as_deref(), &body, ctx.now_unix) {
        Ok(outcome) => {
            let mut v = base(ctx, "webhook ingest");
            v["accepted"] = json!(true);
            v["http_status"] = json!(200);
            v["outcome"] = serde_json::to_value(&outcome).unwrap_or(Value::Null);
            v["pending"] = pending_counts(&ing);
            v["note"] = json!(if outcome.duplicate {
                "duplicate delivery: already journaled exactly once, routed nowhere again"
            } else {
                "journaled exactly once; flags/proposals wait for human review"
            });
            Ok(v)
        }
        Err(e) => Err(fail(format!(
            "webhook delivery not accepted (HTTP {}): {e}",
            e.webhook_http_status()
        ))),
    }
}

fn webhook_info<T: Transport>(
    ctx: &mut IngestCliContext,
    opts: &Opts,
    api: Option<&BotApi<T>>,
) -> CliResult {
    if !opts.pos.is_empty() {
        return Err(usage("usage: unified telegram webhook info [--json]"));
    }
    let api = require_api(ctx, api, "webhook info")?;
    let info = api
        .get_webhook_info()
        .map_err(|e| fail(format!("getWebhookInfo failed: {e}")))?;
    let mut v = base(ctx, "webhook info");
    v["webhook_active"] = json!(info.webhook_active);
    v["pending_update_count"] = json!(info.pending_update_count);
    v["last_error_date"] = json!(info.last_error_date);
    v["last_error_message"] = json!(info.last_error_message);
    v["max_connections"] = json!(info.max_connections);
    v["allowed_updates"] = json!(info.allowed_updates);
    v["has_custom_certificate"] = json!(info.has_custom_certificate);
    let health = info.health(ctx.now_unix);
    v["backlog_level"] = json!(health.backlog_level);
    v["last_error_age_secs"] = json!(health.last_error_age_secs);
    v["health_summary"] = json!(health.summary_en);
    v["note"] = json!(if info.webhook_active {
        "a webhook is registered: getUpdates polling will be refused with 409 \
         until it is deleted (unified telegram webhook delete)"
    } else {
        "no webhook registered: polling (unified telegram ingest poll) can run"
    });
    Ok(v)
}

fn webhook_set<T: Transport>(
    ctx: &mut IngestCliContext,
    opts: &Opts,
    api: Option<&BotApi<T>>,
) -> CliResult {
    if !opts.pos.is_empty() {
        return Err(usage("usage: unified telegram webhook set --url=https://HOST/PATH [--json]"));
    }
    let url = opts
        .get("url")
        .ok_or_else(|| usage("webhook set needs --url=https://HOST/PATH"))?;
    // Telegram requires HTTPS. Validate scheme/host without echoing
    // the path, which may itself carry a secret segment.
    let host = url
        .strip_prefix("https://")
        .and_then(|rest| rest.split('/').next())
        .filter(|h| !h.is_empty() && !h.contains('@'));
    let Some(host) = host else {
        return Err(usage(
            "webhook --url must be an https:// URL with a host (Telegram requirement)",
        ));
    };
    if redact_token_like(url) != url {
        return Err(usage("webhook --url must not contain a bot token"));
    }
    let secret = ctx.webhook_secret.clone().ok_or_else(|| {
        fail(format!(
            "webhook set needs the secret in {WEBHOOK_SECRET_ENV} (environment only, never a flag)"
        ))
    })?;
    let options = SetWebhookOptions {
        max_connections: opts.i64("max-connections")?,
        drop_pending_updates: opts.has("drop-pending"),
        allowed_updates: None,
    };
    let api = require_api(ctx, api, "webhook set")?;
    api.set_webhook_with_options(url, secret.expose_for_set_webhook(), &options)
        .map_err(|e| fail(format!("setWebhook failed: {e}")))?;
    let mut v = base(ctx, "webhook set");
    v["webhook_active"] = json!(true);
    v["url_host"] = json!(host);
    v["secret_configured"] = json!(true);
    v["max_connections"] = json!(options.max_connections);
    v["pending_updates_dropped"] = json!(options.drop_pending_updates);
    v["note"] = json!(
        "webhook registered with the env secret; Telegram will echo it in the \
         X-Telegram-Bot-Api-Secret-Token header. Polling now gets 409 until \
         the webhook is deleted"
    );
    Ok(v)
}

fn webhook_delete<T: Transport>(
    ctx: &mut IngestCliContext,
    opts: &Opts,
    api: Option<&BotApi<T>>,
) -> CliResult {
    if !opts.pos.is_empty() {
        return Err(usage(
            "usage: unified telegram webhook delete [--drop-pending] [--json]",
        ));
    }
    let drop_pending = opts.has("drop-pending");
    let api = require_api(ctx, api, "webhook delete")?;
    api.delete_webhook_with(drop_pending)
        .map_err(|e| fail(format!("deleteWebhook failed: {e}")))?;
    let mut v = base(ctx, "webhook delete");
    v["webhook_active"] = json!(false);
    v["pending_updates_dropped"] = json!(drop_pending);
    v["note"] = json!(if drop_pending {
        "webhook unregistered and pending updates dropped (explicit --drop-pending); polling can resume"
    } else {
        "webhook unregistered, pending updates kept; polling can resume"
    });
    Ok(v)
}

fn review_list(ctx: &mut IngestCliContext, opts: &Opts) -> CliResult {
    if !opts.pos.is_empty() {
        return Err(usage("usage: unified telegram review list [--all] [--json]"));
    }
    let chats = ctx.registered_chats.clone();
    let ing = open_ingestor(ctx, &chats, 40, 10, false, 0)?;
    let all = opts.has("all");
    let automation: Vec<Value> = ing
        .engine()
        .queue
        .items()
        .iter()
        .filter(|i| all || i.status == crate::automation::ReviewStatus::Pending)
        .map(|i| {
            json!({
                "id": i.id, "chat_id": i.chat_id, "message_id": i.message_id,
                "user_id": i.user_id, "rule_id": i.rule_id,
                "proposed": serde_json::to_value(i.proposed).unwrap_or(Value::Null),
                "spam_score": i.spam_score, "signal_codes": i.signal_codes,
                "created_at": i.created_at,
                "status": serde_json::to_value(i.status).unwrap_or(Value::Null),
            })
        })
        .collect();
    let scam: Vec<Value> = ing
        .scam_queue()
        .items
        .iter()
        .filter(|i| all || i.state == crate::reporting::ReviewState::Pending)
        .map(|i| {
            json!({
                "chat_id": i.chat_id, "message_id": i.message_id,
                "sender_id": i.sender_id, "timestamp_unix": i.timestamp_unix,
                "score": i.score,
                "rules": i.flags.iter().map(|f| f.rule.clone()).collect::<Vec<_>>(),
                "state": serde_json::to_value(i.state).unwrap_or(Value::Null),
                "reviewed_by": i.reviewed_by,
            })
        })
        .collect();
    let joins: Vec<Value> = ing
        .pending_join_requests()
        .iter()
        .map(|j| {
            json!({
                "chat_id": j.chat_id, "user_id": j.user_id,
                "update_id": j.update_id, "at_unix": j.at_unix,
            })
        })
        .collect();
    let mut v = base(ctx, "review list");
    v["automation"] = json!(automation);
    v["scam_flags"] = json!(scam);
    v["join_requests"] = json!(joins);
    v["pending"] = pending_counts(&ing);
    v["note"] = json!(
        "ids, scores and codes only — message text is never stored. Decide with \
         review approve-automation/reject-automation, confirm-scam/dismiss-scam, \
         join-approve/join-decline; nothing acts without that human command"
    );
    Ok(v)
}

fn reviewer(opts: &Opts) -> String {
    opts.get("by").unwrap_or("owner").to_string()
}

fn review_approve<T: Transport>(
    ctx: &mut IngestCliContext,
    opts: &Opts,
    api: Option<&BotApi<T>>,
) -> CliResult {
    let raw = opts
        .pos
        .first()
        .ok_or_else(|| usage("usage: unified telegram review approve-automation <id> [--by=NAME] [--execute]"))?;
    if opts.pos.len() > 1 {
        return Err(usage("approve-automation takes exactly one review id"));
    }
    let review_id: u64 = raw
        .parse()
        .map_err(|_| usage("review id must be a positive integer"))?;
    let chats = ctx.registered_chats.clone();
    let mut ing = open_ingestor(ctx, &chats, 40, 10, false, 0)?;
    let item = ing
        .engine()
        .queue
        .get(review_id)
        .filter(|i| i.status == crate::automation::ReviewStatus::Pending)
        .cloned();
    let Some(item) = item else {
        return Err(fail(format!(
            "automation review {review_id} is not pending (unknown or already decided); nothing changed"
        )));
    };
    // A destructive proposal is approved only together with its
    // execution, so the exactly-once decision is never consumed
    // without the effect the human intended.
    if item.proposed.is_some() && !opts.has("execute") {
        let mut v = base(ctx, "review approve-automation");
        v["review_id"] = json!(review_id);
        v["approved"] = json!(false);
        v["executed"] = json!(false);
        v["proposed"] = serde_json::to_value(item.proposed).unwrap_or(Value::Null);
        v["pending"] = pending_counts(&ing);
        v["note"] = json!(
            "destructive proposal: nothing recorded, still pending. Re-run with \
             --execute to approve and execute it exactly once, or reject-automation"
        );
        return Ok(v);
    }
    let api = if item.proposed.is_some() {
        Some(require_api(ctx, api, "review approve-automation --execute")?)
    } else {
        None
    };
    let by = reviewer(opts);
    match ing
        .approve_automation_review(review_id, &by, ctx.now_unix)
        .map_err(|e: IngestError| fail(e.to_string()))?
    {
        AutomationApproval::NotPending => Err(fail(format!(
            "automation review {review_id} is not pending; nothing changed"
        ))),
        AutomationApproval::ApprovedNoAction => {
            let mut v = base(ctx, "review approve-automation");
            v["review_id"] = json!(review_id);
            v["approved"] = json!(true);
            v["executed"] = json!(false);
            v["proposed"] = Value::Null;
            v["pending"] = pending_counts(&ing);
            v["note"] = json!("approved; the proposal carried no destructive action");
            Ok(v)
        }
        AutomationApproval::ApprovedAction { action, confirmation } => {
            let api = api.expect("api checked above for destructive proposals");
            match api.moderate(action, &confirmation) {
                Ok(_) => {
                    let mut v = base(ctx, "review approve-automation");
                    v["review_id"] = json!(review_id);
                    v["approved"] = json!(true);
                    v["executed"] = json!(true);
                    v["action"] = json!(action.name());
                    v["chat_id"] = json!(action.chat_id());
                    v["user_id"] = json!(action.user_id());
                    v["pending"] = pending_counts(&ing);
                    v["note"] = json!(
                        "approved and executed exactly once via the Bot API; \
                         re-running approve now reports not-pending"
                    );
                    Ok(v)
                }
                Err(e) => Err(fail(format!(
                    "approval for review {review_id} was recorded, but executing \
                     {} failed: {e}. The item is decided; act manually if still needed",
                    action.name()
                ))),
            }
        }
    }
}

fn review_reject(ctx: &mut IngestCliContext, opts: &Opts) -> CliResult {
    let raw = opts
        .pos
        .first()
        .ok_or_else(|| usage("usage: unified telegram review reject-automation <id> [--by=NAME]"))?;
    if opts.pos.len() > 1 {
        return Err(usage("reject-automation takes exactly one review id"));
    }
    let review_id: u64 = raw
        .parse()
        .map_err(|_| usage("review id must be a positive integer"))?;
    let chats = ctx.registered_chats.clone();
    let mut ing = open_ingestor(ctx, &chats, 40, 10, false, 0)?;
    let decided = ing
        .reject_automation_review(review_id, &reviewer(opts))
        .map_err(|e| fail(e.to_string()))?;
    if !decided {
        return Err(fail(format!(
            "automation review {review_id} is not pending (unknown or already decided); nothing changed"
        )));
    }
    let mut v = base(ctx, "review reject-automation");
    v["review_id"] = json!(review_id);
    v["rejected"] = json!(true);
    v["pending"] = pending_counts(&ing);
    Ok(v)
}

fn review_scam(ctx: &mut IngestCliContext, opts: &Opts, confirm: bool) -> CliResult {
    let name = if confirm { "confirm-scam" } else { "dismiss-scam" };
    if opts.pos.len() != 2 {
        return Err(usage(format!(
            "usage: unified telegram review {name} <chat_id> <message_id> [--by=NAME]"
        )));
    }
    let chat_id = pos_i64(opts, 0, "chat_id")?;
    let message_id = pos_i64(opts, 1, "message_id")?;
    let chats = ctx.registered_chats.clone();
    let mut ing = open_ingestor(ctx, &chats, 40, 10, false, 0)?;
    let decided = ing
        .decide_scam_review(chat_id, message_id, confirm, &reviewer(opts))
        .map_err(|e| fail(e.to_string()))?;
    if !decided {
        return Err(fail(format!(
            "no pending scam flag for chat {chat_id} message {message_id} \
             (unknown or already decided); nothing changed"
        )));
    }
    let mut v = base(ctx, &format!("review {name}"));
    v["chat_id"] = json!(chat_id);
    v["message_id"] = json!(message_id);
    v["state"] = json!(if confirm { "confirmed" } else { "dismissed" });
    v["report_sent"] = json!(false);
    v["pending"] = pending_counts(&ing);
    v["note"] = json!(if confirm {
        "flag confirmed by a human; no report was sent. Preparing evidence and \
         submitting through Telegram's official flow stays a separate human step, \
         and any shutdown is Telegram's decision"
    } else {
        "flag dismissed by a human; nothing was reported or sent"
    });
    Ok(v)
}

fn review_join<T: Transport>(
    ctx: &mut IngestCliContext,
    opts: &Opts,
    api: Option<&BotApi<T>>,
    action: &str, // "approve" | "decline" | "resolve"
) -> CliResult {
    if opts.pos.len() != 2 {
        return Err(usage(format!(
            "usage: unified telegram review join-{action} <chat_id> <user_id>"
        )));
    }
    let chat_id = pos_i64(opts, 0, "chat_id")?;
    let user_id = pos_i64(opts, 1, "user_id")?;
    let chats = ctx.registered_chats.clone();
    let mut ing = open_ingestor(ctx, &chats, 40, 10, false, 0)?;
    let pending = ing
        .pending_join_requests()
        .iter()
        .any(|p| p.chat_id == chat_id && p.user_id == user_id);
    if !pending {
        return Err(fail(format!(
            "no pending join request for user {user_id} in chat {chat_id} \
             (unknown or already resolved); nothing changed and no Bot API call was made"
        )));
    }
    if action != "resolve" {
        // Bot API first, then mark resolved: a crash in between
        // leaves the request pending here and safe to retry.
        let api = require_api(ctx, api, &format!("review join-{action}"))?;
        let result = if action == "approve" {
            api.approve_join_request(chat_id, user_id)
        } else {
            api.decline_join_request(chat_id, user_id)
        };
        result.map_err(|e| {
            fail(format!(
                "join {action} failed via the Bot API: {e}; request left pending"
            ))
        })?;
    }
    let resolved = ing
        .resolve_join_request(chat_id, user_id)
        .map_err(|e| fail(e.to_string()))?;
    let mut v = base(ctx, &format!("review join-{action}"));
    v["chat_id"] = json!(chat_id);
    v["user_id"] = json!(user_id);
    v["resolved"] = json!(resolved);
    v["bot_api_action"] = json!(if action == "resolve" { Value::Null } else { json!(action) });
    v["pending"] = pending_counts(&ing);
    Ok(v)
}

/// Entry point shared by the binary and the mock harness.
/// `args` starts at the subcommand: `["ingest", "poll", ...]`,
/// `["webhook", "info", ...]` or `["review", "list", ...]`.
/// Returns the JSON payload, or `(exit_code, message)` with the
/// message already redacted (2 = usage, 1 = operational failure).
pub fn run_ingest_cli<T: Transport>(
    args: &[String],
    ctx: &mut IngestCliContext,
    api: Option<&BotApi<T>>,
    stdin_body: Option<&[u8]>,
) -> CliResult {
    let sub = args.first().map(|s| s.as_str()).unwrap_or("");
    let action = args.get(1).map(|s| s.as_str()).unwrap_or("");
    let tail: Vec<String> = args.iter().skip(2).cloned().collect();
    if matches!(sub, "help" | "--help" | "-h")
        || matches!(action, "help" | "--help" | "-h")
        || tail.iter().any(|a| a == "--help" || a == "-h")
    {
        let mut v = base(ctx, "ingest help");
        v["help"] = json!(INGEST_HELP);
        v["__help"] = json!(true);
        return Ok(v);
    }
    match (sub, action) {
        ("ingest", "status") => {
            let opts = parse_opts(&tail, &[], &["json"])?;
            ingest_status(ctx, &opts)
        }
        ("ingest", "poll") => {
            let opts = parse_opts(
                &tail,
                &["rounds", "timeout-secs", "chats", "spam-threshold", "flood-limit"],
                &["json", "propose-restrict"],
            )?;
            ingest_poll(ctx, &opts, api)
        }
        ("ingest", "analytics") => {
            let opts = parse_opts(&tail, &["chat-id"], &["json"])?;
            ingest_analytics(ctx, &opts)
        }
        ("ingest", "compact") => {
            let opts = parse_opts(&tail, &[], &["json"])?;
            ingest_compact(ctx, &opts)
        }
        ("webhook", "ingest") => {
            let opts = parse_opts(
                &tail,
                &["file", "spam-threshold", "flood-limit"],
                &["json", "propose-restrict"],
            )?;
            webhook_ingest(ctx, &opts, stdin_body)
        }
        ("webhook", "info") => {
            let opts = parse_opts(&tail, &[], &["json"])?;
            webhook_info(ctx, &opts, api)
        }
        ("webhook", "set") => {
            let opts = parse_opts(&tail, &["url", "max-connections"], &["json", "drop-pending"])?;
            webhook_set(ctx, &opts, api)
        }
        ("webhook", "delete") => {
            let opts = parse_opts(&tail, &[], &["json", "drop-pending"])?;
            webhook_delete(ctx, &opts, api)
        }
        ("review", "list") => {
            let opts = parse_opts(&tail, &[], &["json", "all"])?;
            review_list(ctx, &opts)
        }
        ("review", "approve-automation") => {
            let opts = parse_opts(&tail, &["by"], &["json", "execute"])?;
            review_approve(ctx, &opts, api)
        }
        ("review", "reject-automation") => {
            let opts = parse_opts(&tail, &["by"], &["json"])?;
            review_reject(ctx, &opts)
        }
        ("review", "confirm-scam") => {
            let opts = parse_opts(&tail, &["by"], &["json"])?;
            review_scam(ctx, &opts, true)
        }
        ("review", "dismiss-scam") => {
            let opts = parse_opts(&tail, &["by"], &["json"])?;
            review_scam(ctx, &opts, false)
        }
        ("review", "join-approve") => {
            let opts = parse_opts(&tail, &[], &["json"])?;
            review_join(ctx, &opts, api, "approve")
        }
        ("review", "join-decline") => {
            let opts = parse_opts(&tail, &[], &["json"])?;
            review_join(ctx, &opts, api, "decline")
        }
        ("review", "join-resolve") => {
            let opts = parse_opts(&tail, &[], &["json"])?;
            review_join(ctx, &opts, api, "resolve")
        }
        ("ingest", "") => Err(usage(
            "usage: unified telegram ingest status|poll|analytics|compact ...",
        )),
        ("webhook", "") => Err(usage(
            "usage: unified telegram webhook ingest|info|set|delete ...",
        )),
        ("review", "") => Err(usage(
            "usage: unified telegram review list|approve-automation|reject-automation|confirm-scam|dismiss-scam|join-approve|join-decline|join-resolve ...",
        )),
        ("ingest" | "webhook" | "review", other) => {
            Err(usage(format!("unknown telegram {sub} command: {other}")))
        }
        _ => Err(usage(format!("unknown telegram ingestion command: {sub}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bot_api::MockTransport;
    use crate::ingestion::VecMonitorSink;
    use crate::model::BotToken;

    fn ctx(dir: &std::path::Path) -> IngestCliContext {
        let mut c = IngestCliContext::new(
            dir.join("telegram-ingest"),
            1_760_000_000,
            Box::new(VecMonitorSink::new()),
        );
        c.registered_chats = vec![-1001];
        c.transport_label = "mock";
        c
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "unified-telegram-ingest-cli-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn args(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn secret_flags_refused_without_echoing_value() {
        let dir = temp_dir("secret-flag");
        let mut c = ctx(&dir);
        let api: Option<&BotApi<MockTransport>> = None;
        for flag in ["--token=999000111:AAFakeSentinelWave15TokenValueXYZ", "--secret=hunter2value"] {
            let err = run_ingest_cli(&args(&["ingest", "poll", flag]), &mut c, api, None)
                .unwrap_err();
            assert_eq!(err.0, 2);
            assert!(!err.1.contains("AAFakeSentinel"), "{}", err.1);
            assert!(!err.1.contains("hunter2value"), "{}", err.1);
            assert!(err.1.contains(TOKEN_ENV), "{}", err.1);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn usage_bounds_and_unknown_commands() {
        let dir = temp_dir("usage");
        let mut c = ctx(&dir);
        let api: Option<&BotApi<MockTransport>> = None;
        for (argv, code) in [
            (vec!["ingest", "poll", "--rounds=0"], 2),
            (vec!["ingest", "poll", "--rounds=101"], 2),
            (vec!["ingest", "poll", "--timeout-secs=99"], 2),
            (vec!["ingest", "poll", "--nope"], 2),
            (vec!["ingest", "bogus"], 2),
            (vec!["review", "approve-automation"], 2),
            (vec!["review", "confirm-scam", "-1001"], 2),
            (vec!["webhook", "set", "--url=http://example.com/hook"], 2),
            // No API client: operational failure naming the env var.
            (vec!["ingest", "poll"], 1),
            (vec!["webhook", "info"], 1),
        ] {
            let err = run_ingest_cli(&args(&argv), &mut c, api, None).unwrap_err();
            assert_eq!(err.0, code, "{argv:?}: {}", err.1);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn status_and_review_list_offline_empty() {
        let dir = temp_dir("empty");
        let mut c = ctx(&dir);
        let api: Option<&BotApi<MockTransport>> = None;
        let v = run_ingest_cli(&args(&["ingest", "status", "--json"]), &mut c, api, None).unwrap();
        assert_eq!(v["next_offset"], json!(0));
        assert_eq!(v["pending"]["automation_pending"], json!(0));
        assert_eq!(v["real_telegram_proven"], json!(false));
        let v = run_ingest_cli(&args(&["review", "list"]), &mut c, api, None).unwrap();
        assert_eq!(v["automation"].as_array().unwrap().len(), 0);
        // Deciding unknown items changes nothing and fails cleanly.
        let err = run_ingest_cli(
            &args(&["review", "approve-automation", "7", "--execute"]),
            &mut c,
            api,
            None,
        )
        .unwrap_err();
        assert_eq!(err.0, 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn webhook_ingest_requires_env_secret() {
        let dir = temp_dir("webhook-secret");
        let mut c = ctx(&dir);
        let api: Option<&BotApi<MockTransport>> = None;
        let body = br#"{"update_id":1}"#;
        let err = run_ingest_cli(&args(&["webhook", "ingest"]), &mut c, api, Some(body))
            .unwrap_err();
        assert_eq!(err.0, 1);
        assert!(err.1.contains(WEBHOOK_SECRET_ENV), "{}", err.1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn poll_conflict_409_surfaces_without_token() {
        let dir = temp_dir("conflict");
        let mut c = ctx(&dir);
        c.token_configured = true;
        let mock = MockTransport::new();
        mock.expect_err(
            "getUpdates",
            crate::bot_api::ApiError::Telegram {
                error_code: 409,
                description: "Conflict: can't use getUpdates method while webhook is active".into(),
                retry_after: None,
            },
        );
        let api = BotApi::new(
            BotToken::new("999000111:AAFakeSentinelWave15TokenValueXYZ").unwrap(),
            mock,
        );
        let err = run_ingest_cli(&args(&["ingest", "poll"]), &mut c, Some(&api), None)
            .unwrap_err();
        assert_eq!(err.0, 1);
        assert!(err.1.contains("409"), "{}", err.1);
        assert!(!err.1.contains("AAFakeSentinel"), "{}", err.1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
