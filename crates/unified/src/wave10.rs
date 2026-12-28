//! Wave 10 integration wiring (lane A): web chat serving, Telegram
//! section surfaces (CLI / MCP / console admin payload), and the CLI
//! parity P0 gaps (chat flags + stdin, models/providers commands).
//!
//! Boundaries kept here:
//! - The Telegram bot token is read only from the
//!   `UNIFIED_TELEGRAM_BOT_TOKEN` environment variable and is never
//!   printed, returned, stored, or recorded in the monitor. There is
//!   deliberately no token-connect CLI flag and no such MCP tool.
//! - Telegram state (registered chats, Reporting Center cases, scam
//!   review items) persists in `<data_dir>/telegram.json`, written
//!   atomically and owner-only on Unix. Message text is stored only
//!   inside evidence bundles a human explicitly created; review items
//!   carry ids/rules/score only, and monitor events carry counts only.
//! - Web chat assets are embedded from `webchat/` and served
//!   same-origin at `/chat/`; the loopback Host/Origin gate in
//!   `main.rs` covers them exactly like `/console`, and the shell
//!   carries no data (the gateway API it calls keeps its own rules).
//! - Shipped strings are English only; message/evidence text is data.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::{Read, Write};
use unified_core::bug_monitor::{EventKind, Outcome, Section};
use unified_core::{BugMonitor, Config};
use unified_gateway::tools::NormMessage;
use unified_gateway::{ChatRequestFull, Gateway};
use unified_telegram::automation::{AutomationEngine, Rule, RuleAction, Trigger};
use unified_telegram::evidence::{
    EvidenceBundle, MessageRef, ReportCategory as EvidenceCategory, TargetType,
};
use unified_telegram::model::{Chat, ChatType, Message, User};
use unified_telegram::reporting::{
    find_duplicates, flag_message, flag_score, CaseStatus, ReportCase, ReviewItem,
    OFFICIAL_ROUTE_GUIDANCE,
};
use unified_telegram::ingest_cli::{run_ingest_cli, IngestCliContext, WEBHOOK_PRESENTED_ENV};
use unified_telegram::ingestion::{
    GlobalMonitorSink, IngestConfig, Ingestor, WebhookSecret, MAX_WEBHOOK_BODY_BYTES,
};
use unified_telegram::{
    monitor_event, register_chat, Analytics, BotApi, BotToken, HttpTransport, ManagedChat,
    ScoreContext, TOKEN_ENV,
};

pub(crate) type HttpReply = (u16, String, Vec<(String, String)>, String);

fn now_unix() -> i64 {
    (unified_core::now_ms() / 1000) as i64
}

fn telegram_section() -> Section {
    Section::Telegram
}

// ---------------------------------------------------------------------------
// Small option parser shared by the new CLI surfaces.
// `--flag=value`, `--flag value`, boolean `--flag`, `--` separator.
// Unknown flags are a usage error (exit 2 at the call site), never
// silently treated as prompt text.
// ---------------------------------------------------------------------------

#[derive(Debug, Default)]
struct Opts {
    values: std::collections::BTreeMap<String, String>,
    bools: std::collections::BTreeSet<String>,
    pos: Vec<String>,
}

impl Opts {
    fn get(&self, name: &str) -> Option<&str> {
        self.values.get(name).map(|s| s.as_str())
    }
    fn has(&self, name: &str) -> bool {
        self.bools.contains(name)
    }
}

fn parse_opts(args: &[String], value_flags: &[&str], bool_flags: &[&str]) -> Result<Opts, String> {
    let mut opts = Opts::default();
    let mut i = 0;
    let mut positional_only = false;
    while i < args.len() {
        let a = &args[i];
        if positional_only {
            opts.pos.push(a.clone());
        } else if a == "--" {
            positional_only = true;
        } else if let Some(flag) = a.strip_prefix("--") {
            let (name, inline) = match flag.split_once('=') {
                Some((n, v)) => (n, Some(v.to_string())),
                None => (flag, None),
            };
            if bool_flags.contains(&name) {
                if inline.is_some() {
                    return Err(format!("--{name} does not take a value"));
                }
                // Duplicate bool flags are rejected like duplicate
                // value flags, never silently merged.
                if !opts.bools.insert(name.to_string()) {
                    return Err(format!("--{name} given more than once"));
                }
            } else if value_flags.contains(&name) {
                // Bug hunt 2026-12-26: a repeated value flag silently
                // overwrote the first, and `--model --json` swallowed
                // the known --json flag as the model name.
                if opts.values.contains_key(name) {
                    return Err(format!("--{name} given more than once"));
                }
                let value = match inline {
                    Some(v) => v,
                    None => {
                        i += 1;
                        let next = args.get(i)
                            .ok_or_else(|| format!("--{name} needs a value"))?;
                        let next_name = next.strip_prefix("--")
                            .map(|f| f.split_once('=').map_or(f, |(n, _)| n));
                        if next_name.is_some_and(|n| {
                            value_flags.contains(&n) || bool_flags.contains(&n)
                        }) {
                            return Err(format!(
                                "--{name} needs a value (use --{name}=VALUE                                  for a value that looks like a flag)"));
                        }
                        next.clone()
                    }
                };
                opts.values.insert(name.to_string(), value);
            } else {
                return Err(format!("unknown flag --{name}"));
            }
        } else {
            opts.pos.push(a.clone());
        }
        i += 1;
    }
    Ok(opts)
}

/// Hard cap for CLI text read from stdin (bug hunt 2026-12-26: the
/// read was unbounded, so a hostile pipe could force any allocation).
const MAX_STDIN_TEXT_BYTES: u64 = 4 * 1024 * 1024;

/// Hard caps for CLI text read from input files, matching the stdin
/// cap for studio call arguments (same JSON, same limit either way)
/// and the 8 MiB feed-XML cap the admin news surface enforces.
/// Oversize is detected while reading (cap + 1), never after loading
/// an unbounded file into memory; refusal is fail-closed.
const MAX_STUDIO_ARGS_FILE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_NEWS_INPUT_FILE_BYTES: u64 = 8 * 1024 * 1024;

fn read_input_file(path: &str, limit: u64, what: &str) -> Result<String, String> {
    use std::io::Read as _;
    let file = std::fs::File::open(path)
        .map_err(|e| format!("cannot read {path}: {e}"))?;
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes)
        .map_err(|e| format!("cannot read {path}: {e}"))?;
    if bytes.len() as u64 > limit {
        return Err(format!(
            "{what} {path} exceeds {limit} bytes; refusing to load it"));
    }
    String::from_utf8(bytes)
        .map_err(|_| format!("{what} {path} is not valid UTF-8"))
}

fn read_stdin_text() -> Result<String, String> {
    use std::io::Read as _;
    let mut bytes = Vec::new();
    std::io::stdin()
        .take(MAX_STDIN_TEXT_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("cannot read stdin: {e}"))?;
    if bytes.len() as u64 > MAX_STDIN_TEXT_BYTES {
        return Err(format!(
            "stdin input exceeds {MAX_STDIN_TEXT_BYTES} bytes"));
    }
    let buf = String::from_utf8(bytes)
        .map_err(|_| "stdin input is not valid UTF-8".to_string())?;
    Ok(buf.trim_end_matches(['\n', '\r']).to_string())
}

// ---------------------------------------------------------------------------
// Web chat (embedded `webchat/` assets, served at /chat/)
// ---------------------------------------------------------------------------

const WEBCHAT_INDEX: &str = include_str!("../../../webchat/index.html");
const WEBCHAT_STYLE: &str = include_str!("../../../webchat/style.css");
const WEBCHAT_LOGIC: &str = include_str!("../../../webchat/logic.js");
const WEBCHAT_APP: &str = include_str!("../../../webchat/app.js");

pub(crate) fn is_webchat_path(path: &str) -> bool {
    path == "/chat" || path.starts_with("/chat/")
}

fn webchat_headers() -> Vec<(String, String)> {
    vec![
        ("Cache-Control".into(), "no-cache".into()),
        ("X-Content-Type-Options".into(), "nosniff".into()),
        ("Referrer-Policy".into(), "no-referrer".into()),
        (
            "Content-Security-Policy".into(),
            // connect/media must match index.html's meta CSP and the
            // Settings "Gateway base URL" field, which accepts any
            // http/https origin (gateway on another machine, or the
            // local TLS port): a header CSP can only tighten the
            // meta one, so loopback-http-only here silently broke
            // every non-loopback base URL and cross-origin video.
            "default-src 'self'; img-src 'self' data:; style-src 'self'; \
             script-src 'self'; connect-src 'self' http: https:; \
             media-src 'self' blob: http: https:; \
             frame-ancestors 'none'; base-uri 'none'"
                .into(),
        ),
    ]
}

/// Serve one web-chat request. `None` when the path is not web chat.
/// The caller (admin_route) applies the same loopback Host/Origin
/// gate as `/console`; like the console shell, the assets carry no
/// data and need no admin token — the same-origin gateway calls the
/// page makes keep their existing auth rules.
pub(crate) fn webchat_reply(method: &str, path: &str) -> Option<HttpReply> {
    webchat_reply_etag(method, path, None)
}

/// Weak validator for an embedded asset: length + FNV-1a hash.
/// Assets are compile-time constants, so this is stable per build.
fn webchat_etag(body: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in body.bytes() {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("W/\"{}-{hash:016x}\"", body.len())
}

pub(crate) fn webchat_reply_etag(
    method: &str,
    path: &str,
    if_none_match: Option<&str>,
) -> Option<HttpReply> {
    if !is_webchat_path(path) {
        return None;
    }
    if method != "GET" {
        return Some((
            405,
            "application/json".into(),
            webchat_headers(),
            json!({"error": {"code": "METHOD_NOT_ALLOWED",
                             "en": "web chat assets are read-only; use GET"}})
            .to_string(),
        ));
    }
    if path == "/chat" {
        let mut headers = webchat_headers();
        headers.push(("Location".into(), "/chat/".into()));
        return Some((302, "text/plain; charset=utf-8".into(), headers, String::new()));
    }
    let (content_type, body) = match path {
        "/chat/" | "/chat/index.html" => ("text/html; charset=utf-8", WEBCHAT_INDEX),
        "/chat/style.css" => ("text/css; charset=utf-8", WEBCHAT_STYLE),
        "/chat/logic.js" | "/chat/app.js" => {
            ("text/javascript; charset=utf-8", if path.ends_with("logic.js") { WEBCHAT_LOGIC } else { WEBCHAT_APP })
        }
        _ => {
            return Some((
                404,
                "application/json".into(),
                webchat_headers(),
                json!({"error": {"code": "NO_WEBCHAT_ASSET",
                                 "en": "no such web chat asset; open /chat/"}})
                .to_string(),
            ))
        }
    };
    let etag = webchat_etag(body);
    let mut headers = webchat_headers();
    headers.push(("ETag".into(), etag.clone()));
    // Conditional revalidation (Cache-Control: no-cache): a matching
    // validator means the client's copy is current, so answer 304
    // with no body instead of resending the whole asset.
    if let Some(candidate) = if_none_match {
        let matches = candidate
            .split(',')
            .map(|v| v.trim())
            .any(|v| v == "*" || v == etag || v.trim_start_matches("W/") == etag.trim_start_matches("W/"));
        if matches {
            return Some((304, content_type.into(), headers, String::new()));
        }
    }
    Some((200, content_type.into(), headers, body.to_string()))
}

// ---------------------------------------------------------------------------
// Telegram persisted state (<data_dir>/telegram.json)
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Serialize, Deserialize)]
struct TelegramStore {
    #[serde(default = "store_schema_version")]
    schema_version: u32,
    #[serde(default)]
    chats: Vec<ManagedChat>,
    #[serde(default)]
    cases: Vec<ReportCase>,
    /// Scam-flag review items: ids, rule names and score only.
    #[serde(default)]
    review_items: Vec<ReviewItem>,
}

fn store_schema_version() -> u32 {
    1
}

fn store_path(data_dir: &str) -> std::path::PathBuf {
    std::path::Path::new(data_dir).join("telegram.json")
}

/// Bounded state-file read: `Ok(None)` only when the file is truly
/// absent. Oversize is detected while reading (never load an
/// unbounded file into memory first), and unreadable / non-UTF-8
/// files are errors, not silent absence.
fn read_state_file(path: &std::path::Path, limit: u64, what: &str)
    -> Result<Option<String>, String> {
    let file = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("cannot read {what} {}: {e}", path.display())),
    };
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes)
        .map_err(|e| format!("cannot read {what} {}: {e}", path.display()))?;
    if bytes.len() as u64 > limit {
        return Err(format!(
            "{what} {} is too large; refusing to load it", path.display()));
    }
    String::from_utf8(bytes).map(Some)
        .map_err(|_| format!("{what} {} is not valid UTF-8", path.display()))
}

fn load_store(data_dir: &str) -> Result<TelegramStore, String> {
    let path = store_path(data_dir);
    match read_state_file(&path, 16 * 1024 * 1024, "telegram store")? {
        Some(text) => serde_json::from_str(&text)
            .map_err(|e| format!("telegram store {} is not valid: {e}", path.display())),
        None => Ok(TelegramStore {
            schema_version: 1,
            ..Default::default()
        }),
    }
}

fn save_store(data_dir: &str, store: &TelegramStore) -> Result<(), String> {
    let dir = std::path::Path::new(data_dir);
    std::fs::create_dir_all(dir)
        .map_err(|e| format!("cannot create data dir {}: {e}", dir.display()))?;
    let text = serde_json::to_string_pretty(store)
        .map_err(|e| format!("cannot serialize telegram store: {e}"))?;
    // Atomic replace via a unique sibling temp file, owner-only.
    let tmp = dir.join(format!(
        ".telegram.json.tmp-{}-{}",
        std::process::id(),
        crate::next_tmp_seq()
    ));
    {
        let mut f = std::fs::File::create(&tmp)
            .map_err(|e| format!("cannot write telegram store: {e}"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = f.set_permissions(std::fs::Permissions::from_mode(0o600));
        }
        f.write_all(text.as_bytes())
            .map_err(|e| format!("cannot write telegram store: {e}"))?;
    }
    crate::rename_replace(&tmp, &store_path(data_dir)).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("cannot replace telegram store: {e}")
    })
}

/// Token state without ever exposing the value: configured at all,
/// and whether it has the Bot API token shape.
fn token_state() -> (bool, bool) {
    match std::env::var(TOKEN_ENV) {
        Ok(v) if !v.trim().is_empty() => (true, BotToken::new(v.trim()).is_ok()),
        _ => (false, false),
    }
}

fn bot_api() -> Result<BotApi<HttpTransport>, String> {
    let token = BotToken::from_env().map_err(|_| {
        format!(
            "{TOKEN_ENV} is not set; export the bot token in that environment \
             variable (never pass it as a command-line argument)"
        )
    })?;
    Ok(BotApi::new(token, HttpTransport::default()))
}

fn case_summary(case: &ReportCase) -> Value {
    json!({
        "case_id": case.bundle.case_id,
        "status": serde_json::to_value(case.status).unwrap_or(Value::Null),
        "category": serde_json::to_value(case.bundle.category).unwrap_or(Value::Null),
        "target_type": serde_json::to_value(case.bundle.target_type).unwrap_or(Value::Null),
        "target": case.bundle.target_value,
        "title": case.bundle.title,
        "evidence_items": case.bundle.items.len(),
        "bundle_hash": case.bundle.bundle_hash,
        "bundle_verified": case.bundle.verify(),
        "created_unix": case.bundle.created_unix,
        "history_entries": case.history.len(),
        "submission_route": case.submission_route,
    })
}

pub(crate) fn telegram_status_json(data_dir: &str) -> Value {
    let (configured, format_valid) = token_state();
    let store = load_store(data_dir);
    let (chats, cases, open_cases, pending_flags, store_error) = match &store {
        Ok(s) => (
            s.chats.len(),
            s.cases.len(),
            s.cases
                .iter()
                .filter(|c| !matches!(c.status, CaseStatus::ActionTaken | CaseStatus::Rejected))
                .count(),
            s.review_items
                .iter()
                .filter(|i| i.state == unified_telegram::reporting::ReviewState::Pending)
                .count(),
            Value::Null,
        ),
        Err(e) => (0, 0, 0, 0, json!(e)),
    };
    json!({
        "section": "telegram",
        "role": "telegram management and automation (Bot API only)",
        "version": "v0.1",
        "token_env": TOKEN_ENV,
        "token_configured": configured,
        "token_format_valid": format_valid,
        "store_path": store_path(data_dir).display().to_string(),
        "store_error": store_error,
        "registered_chats": chats,
        "report_cases": cases,
        "open_report_cases": open_cases,
        "pending_scam_flags": pending_flags,
        "boundaries": "lawful Bot-API-only management of own administered chats; \
                       no spam, no forced member adding, no mass/fake reporting, \
                       no artificial engagement, no private-data scraping; \
                       a ban is Telegram's decision and is never guaranteed",
        "real_telegram_proven": false,
        "real_telegram_note": "live Bot API proof needs the owner's bot and test \
                               group with the token in the environment",
    })
}

/// Payload for `GET /admin/telegram` (admin-token gated by the caller)
/// and the console Telegram tab. No token value, no message text.
pub(crate) fn telegram_admin_json(data_dir: &str) -> Value {
    let mut v = telegram_status_json(data_dir);
    match load_store(data_dir) {
        Ok(store) => {
            v["chats"] = json!(store.chats.iter().map(|c| json!({
                "chat_id": c.chat_id,
                "chat_type": serde_json::to_value(c.chat_type).unwrap_or(Value::Null),
                "title": c.title,
                "username": c.username,
                "member_count": c.member_count,
                "automation_enabled": c.automation_enabled,
                "dry_run": c.dry_run,
                "capability_notes": c.capability_notes(),
            })).collect::<Vec<_>>());
            v["cases"] = json!(store.cases.iter().map(case_summary).collect::<Vec<_>>());
            v["review_items"] = json!(store.review_items.iter().map(|i| json!({
                "chat_id": i.chat_id,
                "message_id": i.message_id,
                "sender_id": i.sender_id,
                "score": i.score,
                "rules": i.flags.iter().map(|f| f.rule.clone()).collect::<Vec<_>>(),
                "state": serde_json::to_value(i.state).unwrap_or(Value::Null),
            })).collect::<Vec<_>>());
        }
        Err(e) => {
            v["chats"] = json!([]);
            v["cases"] = json!([]);
            v["review_items"] = json!([]);
            v["store_error"] = json!(e);
        }
    }
    match telegram_health_json(data_dir) {
        Ok(h) => { v["ingest_health"] = h["health"].clone(); v["ingest_pending"] = h["pending"].clone(); }
        Err(e) => { v["ingest_health_error"] = json!(e); }
    }
    if let Ok(t) = telegram_trend_json(data_dir, None) {
        v["analytics_rollup"] = t["rollup"].clone();
    }
    v["dashboard"] = telegram_dashboard_json(data_dir);
    v["official_route_guidance"] = json!(OFFICIAL_ROUTE_GUIDANCE);
    v["webchat"] = json!("/chat/");
    v
}


/// Wave 20 dashboard inputs from live local state: registered chats,
/// observed-event analytics + ingestion health (journal), schedule
/// state file when present, and Reporting Center cases. Webhook info
/// is fetched live only when the token is configured AND
/// UNIFIED_TELEGRAM_DASHBOARD_LIVE=1, so the admin page never makes a
/// surprise network call; otherwise the section is honestly absent.
/// Readiness stays absent here (it performs live Bot API checks; the
/// telegram CLI readiness command owns that). No token/message text.
fn telegram_dashboard_inputs<'a>(
    store: &'a TelegramStore,
    store_ok: bool,
    analytics: Option<&'a Analytics>,
    ingestion: Option<&'a unified_telegram::ingestion::IngestHealth>,
    schedule: Option<&'a unified_telegram::Schedule>,
    webhook: Option<&'a unified_telegram::WebhookInfo>,
) -> unified_telegram::DashboardInputs<'a> {
    unified_telegram::DashboardInputs {
        chats: &store.chats,
        analytics,
        review: None,
        ingestion,
        readiness: None,
        webhook,
        schedule,
        // A corrupt store must not fabricate "0 cases": reporting
        // is honestly absent and the caller surfaces storeError.
        report_cases: store_ok.then_some(&store.cases),
        mock: false,
        now_unix: now_unix(),
    }
}

/// `Ok(None)` = no schedule file yet (honestly absent). A present
/// but corrupt / oversize / tampered file is an error the dashboard
/// must surface, never silently drop the owner's rules.
fn load_telegram_schedule(data_dir: &str)
    -> Result<Option<unified_telegram::Schedule>, String> {
    let path = std::path::Path::new(data_dir).join("telegram-schedule.json");
    let Some(text) = read_state_file(&path, 4 * 1024 * 1024, "telegram schedule")?
    else {
        return Ok(None);
    };
    let state: unified_telegram::ScheduleState = serde_json::from_str(&text)
        .map_err(|e| format!("telegram schedule {} is not valid: {e}", path.display()))?;
    unified_telegram::Schedule::import_state(state).map(Some)
        .map_err(|e| format!(
            "telegram schedule {} was refused: {}",
            path.display(),
            unified_telegram::model::redact_token_like(&e)))
}

pub(crate) fn telegram_dashboard_json(data_dir: &str) -> Value {
    let (store, store_error) = match load_store(data_dir) {
        Ok(s) => (s, None),
        Err(e) => (TelegramStore::default(), Some(e)),
    };
    let (ingestor, ingestion_error) = match telegram_ingestor(data_dir) {
        Ok(i) => (Some(i), None),
        Err(e) => (None, Some(e)),
    };
    let health = ingestor.as_ref().map(|ing| ing.health(now_unix()));
    let (schedule, schedule_error) = match load_telegram_schedule(data_dir) {
        Ok(s) => (s, None),
        Err(e) => (None, Some(e)),
    };
    let live = std::env::var("UNIFIED_TELEGRAM_DASHBOARD_LIVE")
        .map(|v| v == "1").unwrap_or(false);
    let (configured, _) = token_state();
    let webhook = if live && configured {
        bot_api().ok().and_then(|api| api.get_webhook_info().ok())
    } else {
        None
    };
    let inputs = telegram_dashboard_inputs(
        &store, store_error.is_none(),
        ingestor.as_ref().map(|ing| ing.analytics()),
        health.as_ref(), schedule.as_ref(), webhook.as_ref());
    let mut snap = unified_telegram::dashboard_snapshot(&inputs);
    if let Some(e) = store_error { snap["storeError"] = json!(e); }
    if let Some(e) = ingestion_error { snap["ingestionError"] = json!(e); }
    if let Some(e) = schedule_error { snap["scheduleError"] = json!(e); }
    snap["webhookLiveChecked"] = json!(live && configured);
    snap["webhookNote"] = json!(if webhook.is_some() {
        "sanitized live webhook info (URL/secret never shown)"
    } else if live && configured {
        "live webhook check failed or unavailable; section absent, not faked"
    } else {
        "webhook section absent: set UNIFIED_TELEGRAM_DASHBOARD_LIVE=1 with the token configured for a live sanitized check"
    });
    snap
}

pub(crate) fn telegram_dashboard_html(data_dir: &str) -> String {
    let (store, store_error) = match load_store(data_dir) {
        Ok(s) => (s, None),
        Err(e) => (TelegramStore::default(), Some(e)),
    };
    let (ingestor, ingestion_error) = match telegram_ingestor(data_dir) {
        Ok(i) => (Some(i), None),
        Err(e) => (None, Some(e)),
    };
    let health = ingestor.as_ref().map(|ing| ing.health(now_unix()));
    let (schedule, schedule_error) = match load_telegram_schedule(data_dir) {
        Ok(s) => (s, None),
        Err(e) => (None, Some(e)),
    };
    let inputs = telegram_dashboard_inputs(
        &store, store_error.is_none(),
        ingestor.as_ref().map(|ing| ing.analytics()),
        health.as_ref(), schedule.as_ref(), None);
    let mut html = unified_telegram::render_dashboard_html(&inputs);
    let errors: Vec<&String> = [&store_error, &ingestion_error, &schedule_error]
        .into_iter().flatten().collect();
    if !errors.is_empty() {
        let mut warn = String::from(
            "<section class=\"card warn\"><h2>State needs attention</h2><ul>");
        for e in errors {
            warn.push_str(&format!(
                "<li>{}</li>", unified_telegram::dashboard::escape_html(e)));
        }
        warn.push_str("</ul><p>Sections above that depend on the broken \
                       state are absent, not empty.</p></section>");
        match html.rfind("</body>") {
            Some(i) => html.insert_str(i, &warn),
            None => html.push_str(&warn),
        }
    }
    html
}

// ---------------------------------------------------------------------------
// Telegram operations shared by CLI, MCP and the console admin payload.
// Every operation records monitor events in section `telegram` with
// ids/counts/statuses only — never the token, never message text.
// ---------------------------------------------------------------------------

fn parse_enum<T: serde::de::DeserializeOwned>(raw: &str, what: &str) -> Result<T, String> {
    serde_json::from_value(json!(raw.trim().to_ascii_lowercase()))
        .map_err(|_| format!("invalid {what}: {raw:?}"))
}

fn telegram_chats_json(data_dir: &str) -> Result<Value, String> {
    let store = load_store(data_dir)?;
    Ok(json!({
        "chats": store.chats.iter().map(|c| json!({
            "chat_id": c.chat_id,
            "chat_type": serde_json::to_value(c.chat_type).unwrap_or(Value::Null),
            "title": c.title,
            "username": c.username,
            "member_count": c.member_count,
            "permissions": serde_json::to_value(c.permissions).unwrap_or(Value::Null),
            "automation_enabled": c.automation_enabled,
            "dry_run": c.dry_run,
            "registered_at": c.registered_at,
            "capability_notes": c.capability_notes(),
        })).collect::<Vec<_>>(),
        "count": store.chats.len(),
        "note": "only chats where the bot is administrator can be registered; \
                 automation stays off and dry-run on until explicitly enabled",
    }))
}

fn telegram_register_chat(data_dir: &str, chat_id: i64, bugs: &BugMonitor) -> Result<Value, String> {
    let api = bot_api()?;
    let me = api.get_me().map_err(|e| unified_telegram::model::redact_token_like(&e.to_string()))?;
    let chat = register_chat(&api, me.id, chat_id, now_unix())
        .map_err(|e| unified_telegram::model::redact_token_like(&e))?;
    let mut store = load_store(data_dir)?;
    store.chats.retain(|c| c.chat_id != chat_id);
    store.chats.push(chat.clone());
    save_store(data_dir, &store)?;
    bugs.record_event_lossy(monitor_event(
        "telegram_chat_registered",
        Outcome::Ok,
        None,
        Some(chat_id),
        &[("member_count", chat.member_count)],
    ));
    Ok(json!({
        "registered": true,
        "chat_id": chat.chat_id,
        "title": chat.title,
        "member_count": chat.member_count,
        "automation_enabled": chat.automation_enabled,
        "dry_run": chat.dry_run,
        "capability_notes": chat.capability_notes(),
    }))
}

fn telegram_analytics_json(data_dir: &str, chat_id: Option<i64>) -> Result<Value, String> {
    let store = load_store(data_dir)?;
    let (configured, _) = token_state();
    // Live snapshot when a chat is named and the token is available:
    // member count + administrator count straight from the Bot API.
    if let (Some(id), true) = (chat_id, configured) {
        let api = bot_api()?;
        let chat = api.get_chat(id)
            .map_err(|e| unified_telegram::model::redact_token_like(&e.to_string()))?;
        let member_count = api.get_chat_member_count(id)
            .map_err(|e| unified_telegram::model::redact_token_like(&e.to_string()))?;
        let admins = api.get_chat_administrators(id)
            .map_err(|e| unified_telegram::model::redact_token_like(&e.to_string()))?;
        let mut analytics = Analytics::new();
        analytics.set_member_count(id, member_count);
        let snap = analytics.snapshot(id);
        return Ok(json!({
            "source": "live Bot API",
            "chat_id": id,
            "title": chat.title,
            "username": chat.username,
            "member_count": member_count,
            "administrators": admins.len(),
            "analytics": serde_json::to_value(&snap).unwrap_or(Value::Null),
            "summary": snap.summary_en(),
            "limits": "the Bot API provides no member list, phone numbers or \
                       online status; none are shown or faked",
        }));
    }
    // Offline: member-count snapshots from registration. Observed-event
    // analytics come from update ingestion (`telegram ingest analytics`);
    // this snapshot view never invents activity numbers.
    let mut analytics = Analytics::new();
    for c in &store.chats {
        analytics.set_member_count(c.chat_id, c.member_count);
    }
    let ids: Vec<i64> = match chat_id {
        Some(id) => vec![id],
        None => analytics.chat_ids(),
    };
    let rows: Vec<Value> = ids.iter().map(|id| {
        let snap = analytics.snapshot(*id);
        json!({
            "chat_id": id,
            "registered": store.chats.iter().any(|c| c.chat_id == *id),
            "analytics": serde_json::to_value(&snap).unwrap_or(Value::Null),
            "summary": snap.summary_en(),
        })
    }).collect();
    Ok(json!({
        "source": "registered snapshots (offline)",
        "chats": rows,
        "note": if configured {
            "name a chat with --chat-id for a live Bot API snapshot; observed-event \
             analytics: unified telegram ingest analytics"
        } else {
            "set UNIFIED_TELEGRAM_BOT_TOKEN and name a chat with --chat-id for a live \
             Bot API snapshot; observed-event analytics: unified telegram ingest analytics"
        },
        "limits": "the Bot API provides no member list, phone numbers or online \
                   status; none are shown or faked",
    }))
}


/// Wave 16: open the ingestion journal read-only in effect (empty
/// rule set, dry-run) to surface trend/rollup/health. Opening replays
/// the journal exactly like `ingest status`; nothing is ingested,
/// approved or sent, and no secret is read.
fn telegram_ingestor(data_dir: &str) -> Result<Ingestor<unified_telegram::ingestion::FileStore>, String> {
    Ingestor::open_file(
        std::path::Path::new(data_dir).join("telegram-ingest"),
        AutomationEngine::new(Vec::new(), true),
        IngestConfig::default(),
    ).map_err(|e| unified_telegram::model::redact_token_like(&e.to_string()))
}

/// Wave 16 trend/rollup over observed ingested events (offline).
/// `chat_id` set -> that chat's 7-day trend; otherwise every observed
/// chat's trend plus the all-chat rollup with attention reasons.
pub(crate) fn telegram_trend_json(data_dir: &str, chat_id: Option<i64>) -> Result<Value, String> {
    let ing = telegram_ingestor(data_dir)?;
    let now = now_unix();
    let analytics = ing.analytics();
    let ids: Vec<i64> = match chat_id {
        Some(id) => vec![id],
        None => analytics.chat_ids(),
    };
    let trends: Vec<Value> = ids.iter()
        .map(|id| serde_json::to_value(analytics.trend(*id, now)).unwrap_or(Value::Null))
        .collect();
    Ok(json!({
        "source": "observed ingested updates (offline journal)",
        "trends": trends,
        "rollup": serde_json::to_value(analytics.rollup(now)).unwrap_or(Value::Null),
        "note": "deterministic heuristics over observed counts with their figures; \
                 prompts for a human look, not verdicts. No observed events yet \
                 means no-data trends, never invented activity",
        "real_telegram_proven": false,
    }))
}

/// Wave 16 ingestion health + pending-review aging (offline).
pub(crate) fn telegram_health_json(data_dir: &str) -> Result<Value, String> {
    let ing = telegram_ingestor(data_dir)?;
    let now = now_unix();
    Ok(json!({
        "section": "telegram",
        "health": serde_json::to_value(ing.health(now)).unwrap_or(Value::Null),
        "pending": serde_json::to_value(ing.pending_summary(now)).unwrap_or(Value::Null),
        "note": "read-only journal view; keep exactly one of polling or webhook active",
        "real_telegram_proven": false,
    }))
}

/// Evaluate one message against the default safe rule set in dry-run:
/// nothing is warned, deleted, queued as approved, or sent anywhere.
#[allow(clippy::too_many_arguments)]
fn automation_dry_run(
    text: &str,
    chat_id: i64,
    user_id: i64,
    message_id: i64,
    keyword: Option<&str>,
    spam_threshold: u32,
    link_limit: u32,
    flood_limit: u32,
    sender_is_new_member: bool,
    sender_messages_last_minute: u32,
    bugs: &BugMonitor,
) -> Value {
    let mut rules = vec![
        Rule {
            id: "spam-score-review".into(),
            chat_id,
            trigger: Trigger::SpamScoreAtLeast(spam_threshold),
            action: RuleAction::QueueReview,
            enabled: true,
        },
        Rule {
            id: "link-limit-warn".into(),
            chat_id,
            trigger: Trigger::LinkCount(link_limit),
            action: RuleAction::Warn,
            enabled: true,
        },
        Rule {
            id: "flood-review".into(),
            chat_id,
            trigger: Trigger::Flood(flood_limit),
            action: RuleAction::QueueReview,
            enabled: true,
        },
    ];
    if let Some(word) = keyword.filter(|w| !w.trim().is_empty()) {
        rules.insert(0, Rule {
            id: "keyword-review".into(),
            chat_id,
            trigger: Trigger::Keyword(vec![word.to_string()]),
            action: RuleAction::QueueReview,
            enabled: true,
        });
    }
    let message = Message {
        message_id,
        date: now_unix(),
        chat: Chat {
            id: chat_id,
            chat_type: ChatType::Supergroup,
            title: None,
            username: None,
            description: None,
            member_count: None,
        },
        from: Some(User {
            id: user_id,
            is_bot: false,
            first_name: "Member".into(),
            last_name: None,
            username: None,
            language_code: None,
        }),
        text: Some(text.to_string()),
        caption: None,
        entities: Vec::new(),
        new_chat_members: Vec::new(),
        left_chat_member: None,
        forward_origin: None,
        reply_to_message: None,
        ..Default::default()
    };
    let ctx = ScoreContext {
        sender_is_new_member,
        sender_messages_last_minute,
        duplicate_text_count: 0,
    };
    let mut engine = AutomationEngine::new(rules, true);
    // Wave 16: fail-safe validation + pure explanation preview.
    // Invalid rules are skipped by evaluate/explain, never matching all.
    let rule_problems = engine.validate_rules();
    let explanation = engine.explain(&message, &ctx);
    let (decision, score) = engine.evaluate(&message, &ctx, now_unix());
    let flags = flag_message(text);
    let scam_score = flag_score(&flags);
    bugs.record_event_lossy(monitor_event(
        "telegram_automation_dry_run",
        Outcome::Observed,
        None,
        Some(chat_id),
        &[("spam_score", score.value as i64), ("scam_score", scam_score as i64)],
    ));
    json!({
        "dry_run": true,
        "applied": false,
        "decision": serde_json::to_value(&decision).unwrap_or(Value::Null),
        "spam_score": score.value,
        "spam_signals": score.signals.iter().map(|s| json!({
            "code": s.code, "points": s.points, "note": s.note,
        })).collect::<Vec<_>>(),
        "scam_flags": flags.iter().map(|f| json!({
            "rule": f.rule, "score": f.score,
        })).collect::<Vec<_>>(),
        "scam_score": scam_score,
        "review_queue_pending": engine.queue.pending().len(),
        "rule_validation_problems": rule_problems,
        "explanation": serde_json::to_value(&explanation).unwrap_or(Value::Null),
        "note": "dry-run only: nothing was warned, deleted, reported or sent; \
                 destructive actions are only ever proposed for human review",
    })
}

fn reporting_list_json(data_dir: &str, status: Option<&str>) -> Result<Value, String> {
    let store = load_store(data_dir)?;
    let wanted: Option<CaseStatus> = match status {
        Some(s) => Some(parse_enum(s, "report status")?),
        None => None,
    };
    let cases: Vec<Value> = store.cases.iter()
        .filter(|c| wanted.map(|w| c.status == w).unwrap_or(true))
        .map(case_summary)
        .collect();
    Ok(json!({
        "cases": cases,
        "count": cases.len(),
        "guidance": OFFICIAL_ROUTE_GUIDANCE,
    }))
}

fn reporting_create(data_dir: &str, spec: &Value, bugs: &BugMonitor) -> Result<Value, String> {
    let target = spec["target"].as_str().unwrap_or("").trim();
    let title = spec["title"].as_str().unwrap_or("").trim();
    if target.is_empty() || title.is_empty() {
        return Err("report create needs a non-empty target and title".into());
    }
    let target_type: TargetType = parse_enum(
        spec["target_type"].as_str().unwrap_or("username"), "target type")?;
    let category: EvidenceCategory = parse_enum(
        spec["category"].as_str().unwrap_or("scam_fraud"), "report category")?;
    let mut store = load_store(data_dir)?;
    let case_id = spec["case_id"].as_str().map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("case-{}-{}", now_unix(), store.cases.len() + 1));
    if store.cases.iter().any(|c| c.bundle.case_id == case_id) {
        return Err(format!("report case {case_id} already exists"));
    }
    let mut items = Vec::new();
    if let Some(quote) = spec["quote"].as_str().filter(|q| !q.trim().is_empty()) {
        items.push(MessageRef::new(
            spec["chat_id"].as_i64().unwrap_or(0),
            spec["message_id"].as_i64().unwrap_or(0),
            spec["sender_id"].as_i64(),
            None,
            spec["timestamp_unix"].as_i64().unwrap_or_else(now_unix),
            quote,
            spec["permalink"].as_str().map(|s| s.to_string()),
        ).map_err(|e| e.to_string())?);
    }
    let bundle = EvidenceBundle::new(
        &case_id,
        category,
        now_unix(),
        spec["reporter_note"].as_str().unwrap_or(""),
        target_type,
        target,
        title,
        spec["description"].as_str().unwrap_or(""),
        spec["exact_category"].as_str().map(|s| s.to_string()),
        items,
    ).map_err(|e| e.to_string())?;
    let duplicates: Vec<String> = find_duplicates(&store.cases, &bundle)
        .iter().map(|s| s.to_string()).collect();
    let case = ReportCase::new(bundle);
    let summary = case_summary(&case);
    store.cases.push(case);
    save_store(data_dir, &store)?;
    bugs.event(telegram_section(), None, EventKind::Storage,
               "telegram_report_created", Outcome::Ok, None);
    if !duplicates.is_empty() {
        bugs.event(telegram_section(), None, EventKind::Storage,
                   "telegram_case_duplicate_warned", Outcome::Observed, None);
    }
    Ok(json!({
        "created": true,
        "case": summary,
        "duplicate_warnings": duplicates,
        "note": "draft only; nothing was submitted anywhere. Review the evidence, \
                 then submit once through Telegram's official route",
        "guidance": OFFICIAL_ROUTE_GUIDANCE,
    }))
}

fn reporting_set_status(
    data_dir: &str,
    case_id: &str,
    status_raw: &str,
    route: Option<&str>,
    note: &str,
    bugs: &BugMonitor,
) -> Result<Value, String> {
    let to: CaseStatus = parse_enum(status_raw, "report status")?;
    let mut store = load_store(data_dir)?;
    let case = store.cases.iter_mut()
        .find(|c| c.bundle.case_id == case_id)
        .ok_or_else(|| format!("report case {case_id} not found"))?;
    case.transition(to, now_unix(), "owner", note, route)
        .map_err(|e| format!("status change rejected: {e}"))?;
    let summary = case_summary(case);
    save_store(data_dir, &store)?;
    bugs.event(telegram_section(), None, EventKind::Storage,
               "telegram_case_transition", Outcome::Ok, None);
    Ok(json!({ "case": summary, "guidance": OFFICIAL_ROUTE_GUIDANCE }))
}

fn reporting_export(
    data_dir: &str,
    case_id: &str,
    format: &str,
    bugs: &BugMonitor,
) -> Result<String, String> {
    let store = load_store(data_dir)?;
    let case = store.cases.iter()
        .find(|c| c.bundle.case_id == case_id)
        .ok_or_else(|| format!("report case {case_id} not found"))?;
    let out = match format {
        "json" => serde_json::to_string_pretty(&json!({
            "case": case_summary(case),
            "bundle": serde_json::to_value(&case.bundle).unwrap_or(Value::Null),
            "history": serde_json::to_value(&case.history).unwrap_or(Value::Null),
            "guidance": OFFICIAL_ROUTE_GUIDANCE,
        })).map_err(|e| format!("export failed: {e}"))?,
        "markdown" | "md" => {
            let mut md = case.bundle.export_markdown();
            md.push_str(&format!(
                "\n## Case status\n\n- Status: {:?}\n- History entries: {}\n",
                case.status, case.history.len()));
            if let Some(route) = &case.submission_route {
                md.push_str(&format!("- Submitted via: {route}\n"));
            }
            md
        }
        other => return Err(format!("unknown export format {other:?} (expected json|markdown)")),
    };
    bugs.event(telegram_section(), None, EventKind::Storage,
               "telegram_bundle_exported", Outcome::Ok, None);
    Ok(out)
}

fn scam_review_list_json(data_dir: &str) -> Result<Value, String> {
    let store = load_store(data_dir)?;
    Ok(json!({
        "items": store.review_items.iter().map(|i| json!({
            "chat_id": i.chat_id,
            "message_id": i.message_id,
            "sender_id": i.sender_id,
            "timestamp_unix": i.timestamp_unix,
            "score": i.score,
            "rules": i.flags.iter().map(|f| f.rule.clone()).collect::<Vec<_>>(),
            "state": serde_json::to_value(i.state).unwrap_or(Value::Null),
        })).collect::<Vec<_>>(),
        "note": "ids, rules and score only; message text is never stored here. \
                 A human confirms or dismisses each flag; nothing auto-reports",
    }))
}

// ---------------------------------------------------------------------------
// Telegram CLI: `unified telegram <status|chats|analytics|automation|
// reporting|scam-review> ...` — token only from the environment.
// ---------------------------------------------------------------------------

pub(crate) const TELEGRAM_HELP: &str = "\
unified telegram — Telegram section (lawful Bot-API-only, own administered chats)
  unified telegram status [--live] [--json]
  unified telegram doctor [--json]   (offline readiness: token env, store, guidance)
      token state (value never shown), registered chats, report cases.
      --live also calls getMe. Token: UNIFIED_TELEGRAM_BOT_TOKEN env only.
  unified telegram chats [list] [--json]
  unified telegram chats register <chat_id> [--json]
      register a chat where the bot is administrator (automation off, dry-run on)
  unified telegram analytics [--chat-id=N] [--json]
  unified telegram analytics trend|rollup [--chat-id=N] [--json]
      7-day trend + all-chat rollup over observed ingested events (offline)
  unified telegram health [--json]
      ingestion health, pending-review aging and warnings (offline)
  unified telegram automation dry-run|explain|validate [--text=TEXT] [--chat-id=N] [--user-id=N]
      explain = pure preview (mutates nothing); validate = rule problems only
      [--keyword=WORD] [--spam-threshold=N] [--link-limit=N] [--flood-limit=N]
      [--new-member] [--messages-last-minute=N] [--json] [text...]
      text from --text, arguments, or stdin; nothing is applied or sent
  unified telegram reporting list [--status=draft|ready|submitted|under_review|action_taken|rejected] [--json]
  unified telegram reporting create --target=@name --title=TEXT
      [--target-type=username|link|chat|user|bot|channel]
      [--category=scam_fraud|impersonation|spam|harassment|violence|pornography|copyright|other]
      [--description=TEXT] [--note=TEXT] [--quote=TEXT --chat-id=N --message-id=N] [--json]
  unified telegram reporting status <case_id> <status> [--route=OFFICIAL_ROUTE] [--note=TEXT] [--json]
  unified telegram reporting export <case_id> [--format=json|markdown] [--out=FILE]
  unified telegram reporting guidance
  unified telegram scam-review list [--json]
      manually flagged items in the local store (ingestion queue: review list)
  unified telegram ingest status|poll|analytics|compact ... [--json]
      update ingestion journal: bounded polling, exactly-once dedup
  unified telegram webhook ingest|info|set|delete ... [--json]
      webhook delivery ingest (env secrets only) and registration
  unified telegram review list|approve-automation|reject-automation|
      confirm-scam|dismiss-scam|join-approve|join-decline|join-resolve ...
      human review queue for ingested proposals/flags/join requests
      (full ingestion help: unified telegram ingest help)";

fn print_json(v: &Value) {
    println!("{}", serde_json::to_string_pretty(v).unwrap_or_else(|_| "{}".into()));
}

fn print_telegram_value(v: &Value, as_json: bool) {
    if as_json {
        print_json(v);
        return;
    }
    // Compact human rendering: top-level scalars, then counts.
    if let Some(obj) = v.as_object() {
        for (k, val) in obj {
            match val {
                Value::String(s) => println!("{k}: {s}"),
                Value::Bool(b) => println!("{k}: {b}"),
                Value::Number(n) => println!("{k}: {n}"),
                Value::Array(a) => println!("{k}: {} item(s)", a.len()),
                Value::Object(_) => println!("{k}: {{...}}"),
                Value::Null => {}
            }
        }
        // Full detail stays one flag away.
        println!("(use --json for full detail)");
    } else {
        print_json(v);
    }
}

/// Wave-15 ingestion commands (`telegram ingest|webhook|review ...`):
/// thin wiring over `unified_telegram::ingest_cli` — journal under
/// `<data_dir>/telegram-ingest`, automation rules over registered
/// chats, token/webhook secrets from the environment only, monitor
/// events into the one global bugs file via the ingestor.
/// First argument of `telegram webhook ingest` that is not a
/// supported flag, if any. Wave 21 verify: a positional file
/// (`webhook ingest <file>`) was ignored here and the command
/// hung reading the delivery body from stdin instead of
/// returning a usage error.
fn webhook_ingest_bad_arg(rest: &[String]) -> Option<String> {
    if rest.first().map(|s| s.as_str()) != Some("webhook")
        || rest.get(1).map(|s| s.as_str()) != Some("ingest")
    {
        return None;
    }
    let mut i = 2;
    while i < rest.len() {
        let arg = &rest[i];
        if arg == "--json" || arg.starts_with("--file=") {
            i += 1;
        } else if arg == "--file" {
            i += 2; // value is the next argument
        } else {
            return Some(arg.clone());
        }
    }
    None
}

fn telegram_ingest_cli(rest: &[String], data_dir: &str) -> i32 {
    // Usage errors before any stdin read: a positional/unknown
    // argument must never fall through to the stdin body read.
    if let Some(bad) = webhook_ingest_bad_arg(rest) {
        eprintln!(
            "telegram: unexpected argument {bad:?}; usage: \
             unified telegram webhook ingest [--file=PATH] [--json] \
             (the delivery body comes from --file or stdin; a \
             positional file path is not accepted)");
        eprintln!("{}", unified_telegram::INGEST_HELP);
        return 2;
    }
    let as_json = rest.iter().any(|a| a == "--json");
    let (registered_chats, store_error) = match load_store(data_dir) {
        Ok(store) => (store.chats.iter().map(|c| c.chat_id).collect::<Vec<_>>(), None),
        Err(e) => (Vec::new(), Some(e)),
    };
    let mut ctx = IngestCliContext::new(
        std::path::Path::new(data_dir).join("telegram-ingest"),
        now_unix(),
        Box::new(GlobalMonitorSink),
    );
    ctx.registered_chats = registered_chats;
    ctx.token_configured = token_state().0;
    ctx.webhook_secret = WebhookSecret::from_env().ok();
    ctx.presented_secret = std::env::var(WEBHOOK_PRESENTED_ENV).ok()
        .filter(|v| !v.is_empty());
    // Build the Bot API client only when a token is present; commands
    // that need it report the env guidance otherwise. No network here.
    let api = match bot_api() {
        Ok(api) => Some(api),
        Err(reason) => {
            ctx.api_unavailable_reason = Some(reason);
            None
        }
    };
    // Webhook delivery body: --file inside the command layer, else a
    // bounded stdin read here (cap + 1 so oversize is reported).
    let stdin_body: Option<Vec<u8>> =
        if rest.first().map(|s| s.as_str()) == Some("webhook")
            && rest.get(1).map(|s| s.as_str()) == Some("ingest")
            && !rest.iter().any(|a| a == "--file" || a.starts_with("--file="))
        {
            let mut buf = Vec::new();
            let _ = std::io::stdin()
                .take((MAX_WEBHOOK_BODY_BYTES + 1) as u64)
                .read_to_end(&mut buf);
            Some(buf)
        } else {
            None
        };
    match run_ingest_cli(rest, &mut ctx, api.as_ref(), stdin_body.as_deref()) {
        Ok(mut v) => {
            if v.get("__help").is_some() {
                println!("{}", unified_telegram::INGEST_HELP);
                return 0;
            }
            if let Some(e) = store_error {
                v["registered_chats_store_error"] = json!(e);
            }
            print_telegram_value(&v, as_json);
            0
        }
        Err((code, message)) => {
            eprintln!("telegram: {}", unified_telegram::model::redact_token_like(&message));
            if code == 2 {
                eprintln!("{}", unified_telegram::INGEST_HELP);
            }
            code
        }
    }
}

pub(crate) fn telegram_cli(args: &[String], data_dir: &str, bugs: &BugMonitor) -> i32 {
    // args: [unified, telegram, <sub>, ...] (global --config= may appear)
    let rest: Vec<String> = args.iter().skip(2)
        .filter(|a| !a.starts_with("--config=")).cloned().collect();
    let sub = rest.first().map(|s| s.as_str()).unwrap_or("status");
    if matches!(sub, "help" | "--help" | "-h") {
        println!("{TELEGRAM_HELP}");
        return 0;
    }
    if matches!(sub, "ingest" | "webhook" | "review") {
        return telegram_ingest_cli(&rest, data_dir);
    }
    let tail: Vec<String> = rest.iter().skip(1).cloned().collect();
    let value_flags = [
        "chat-id", "user-id", "message-id", "text", "keyword", "spam-threshold",
        "link-limit", "flood-limit", "messages-last-minute", "status", "target",
        "target-type", "category", "title", "description", "note", "quote",
        "case-id", "route", "format", "out", "sender-id", "timestamp-unix",
        "permalink", "exact-category",
    ];
    let bool_flags = ["json", "live", "new-member", "help"];
    let opts = match parse_opts(&tail, &value_flags, &bool_flags) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("telegram: {e}\n{TELEGRAM_HELP}");
            return 2;
        }
    };
    if opts.has("help") {
        println!("{TELEGRAM_HELP}");
        return 0;
    }
    let as_json = opts.has("json");
    let num = |name: &str| -> Result<Option<i64>, String> {
        match opts.get(name) {
            Some(v) => v.parse::<i64>()
                .map(Some)
                .map_err(|_| format!("--{name} must be an integer, got {v:?}")),
            None => Ok(None),
        }
    };
    let result: Result<Value, (i32, String)> = (|| {
        match sub {
            "status" => {
                let mut v = telegram_status_json(data_dir);
                if opts.has("live") {
                    let api = bot_api().map_err(|e| (1, e))?;
                    match api.get_me() {
                        Ok(me) => {
                            v["bot"] = json!({
                                "id": me.id,
                                "username": me.username,
                                "first_name": me.first_name,
                                "is_bot": me.is_bot,
                            });
                            v["live_check"] = json!("ok (getMe)");
                        }
                        Err(e) => {
                            return Err((1, unified_telegram::model::redact_token_like(
                                &format!("live check failed: {e}"))));
                        }
                    }
                }
                Ok(v)
            }
            "chats" => {
                let action = opts.pos.first().map(|s| s.as_str()).unwrap_or("list");
                match action {
                    "list" => telegram_chats_json(data_dir).map_err(|e| (1, e)),
                    "register" => {
                        let id_raw = opts.pos.get(1).cloned()
                            .or_else(|| opts.get("chat-id").map(|s| s.to_string()))
                            .ok_or((2, "usage: unified telegram chats register <chat_id>".into()))?;
                        let chat_id: i64 = id_raw.parse().map_err(|_| (
                            2, format!("chat_id must be a numeric Telegram chat id, got {id_raw:?}")))?;
                        telegram_register_chat(data_dir, chat_id, bugs).map_err(|e| (1, e))
                    }
                    other => Err((2, format!("unknown telegram chats action: {other}"))),
                }
            }
            "doctor" => {
                // Offline readiness only: no network, no token value.
                let mut v = telegram_status_json(data_dir);
                if let Ok(h) = telegram_health_json(data_dir) {
                    v["ingest_health"] = h["health"].clone();
                    v["ingest_pending"] = h["pending"].clone();
                }
                v["doctor"] = json!({
                    "token_env": TOKEN_ENV,
                    "token_configured": token_state().0,
                    "live_check": "not run (use: unified telegram status --live)",
                    "reporting_guidance": OFFICIAL_ROUTE_GUIDANCE,
                    "next_steps": if token_state().0 {
                        vec!["unified telegram chats list",
                             "unified telegram status --live"]
                    } else {
                        vec!["set UNIFIED_TELEGRAM_BOT_TOKEN in the environment (never as a flag)",
                             "unified telegram status --live"]
                    },
                });
                Ok(v)
            }
            "analytics" => {
                let chat_id = num("chat-id").map_err(|e| (2, e))?;
                match opts.pos.first().map(|s| s.as_str()) {
                    None => telegram_analytics_json(data_dir, chat_id).map_err(|e| (1, e)),
                    Some("trend") | Some("rollup") =>
                        telegram_trend_json(data_dir, chat_id).map_err(|e| (1, e)),
                    Some(other) => Err((2, format!(
                        "unknown telegram analytics action: {other} (expected trend|rollup)"))),
                }
            }
            "health" => telegram_health_json(data_dir).map_err(|e| (1, e)),
            "automation" => {
                let action = opts.pos.first().map(|s| s.as_str()).unwrap_or("");
                if !matches!(action, "dry-run" | "explain" | "validate") {
                    return Err((2, "usage: unified telegram automation dry-run|explain|validate [--text=TEXT] [text...]".into()));
                }
                let mut text = opts.get("text").map(|s| s.to_string())
                    .unwrap_or_else(|| opts.pos.iter().skip(1).cloned().collect::<Vec<_>>().join(" "));
                if text.trim().is_empty() && action != "validate" {
                    text = read_stdin_text().map_err(|e| (2, e))?;
                }
                if text.trim().is_empty() && action != "validate" {
                    return Err((2, "automation dry-run needs message text (--text, arguments, or stdin)".into()));
                }
                if text.trim().is_empty() { text = "validation preview".into(); }
                let parse_u32 = |name: &str, default: u32| -> Result<u32, (i32, String)> {
                    match opts.get(name) {
                        Some(v) => v.parse::<u32>()
                            .map_err(|_| (2, format!("--{name} must be a non-negative integer"))),
                        None => Ok(default),
                    }
                };
                let full = automation_dry_run(
                    &text,
                    num("chat-id").map_err(|e| (2, e))?.unwrap_or(-1001),
                    num("user-id").map_err(|e| (2, e))?.unwrap_or(1),
                    num("message-id").map_err(|e| (2, e))?.unwrap_or(1),
                    opts.get("keyword"),
                    parse_u32("spam-threshold", 40)?,
                    parse_u32("link-limit", 3)?,
                    parse_u32("flood-limit", 10)?,
                    opts.has("new-member"),
                    parse_u32("messages-last-minute", 0)?,
                    bugs,
                );
                if action == "validate" {
                    let problems = full["rule_validation_problems"].clone();
                    Ok(json!({
                        "valid": problems.as_array().map(|a| a.is_empty()).unwrap_or(false),
                        "rule_validation_problems": problems,
                        "note": "invalid rules are skipped by evaluate/explain; \
                                 a broken rule can never match every member",
                    }))
                } else {
                    Ok(full)
                }
            }
            "reporting" => {
                let action = opts.pos.first().map(|s| s.as_str()).unwrap_or("list");
                match action {
                    "list" => reporting_list_json(data_dir, opts.get("status"))
                        .map_err(|e| (1, e)),
                    "guidance" => Ok(json!({ "guidance": OFFICIAL_ROUTE_GUIDANCE })),
                    "create" => {
                        let spec = json!({
                            "case_id": opts.get("case-id"),
                            "target": opts.get("target").unwrap_or(""),
                            "target_type": opts.get("target-type").unwrap_or("username"),
                            "category": opts.get("category").unwrap_or("scam_fraud"),
                            "exact_category": opts.get("exact-category"),
                            "title": opts.get("title").unwrap_or(""),
                            "description": opts.get("description").unwrap_or(""),
                            "reporter_note": opts.get("note").unwrap_or(""),
                            "quote": opts.get("quote"),
                            "chat_id": num("chat-id").map_err(|e| (2, e))?,
                            "message_id": num("message-id").map_err(|e| (2, e))?,
                            "sender_id": num("sender-id").map_err(|e| (2, e))?,
                            "timestamp_unix": num("timestamp-unix").map_err(|e| (2, e))?,
                            "permalink": opts.get("permalink"),
                        });
                        reporting_create(data_dir, &spec, bugs).map_err(|e| (1, e))
                    }
                    "status" => {
                        let case_id = opts.pos.get(1).cloned()
                            .ok_or((2, "usage: unified telegram reporting status <case_id> <status> [--route=...]".into()))?;
                        let status = opts.pos.get(2).cloned()
                            .ok_or((2, "usage: unified telegram reporting status <case_id> <status> [--route=...]".into()))?;
                        reporting_set_status(data_dir, &case_id, &status,
                                             opts.get("route"),
                                             opts.get("note").unwrap_or(""), bugs)
                            .map_err(|e| (1, e))
                    }
                    "export" => {
                        let case_id = opts.pos.get(1).cloned()
                            .ok_or((2, "usage: unified telegram reporting export <case_id> [--format=json|markdown] [--out=FILE]".into()))?;
                        let format = opts.get("format").unwrap_or("json");
                        let text = reporting_export(data_dir, &case_id, format, bugs)
                            .map_err(|e| (1, e))?;
                        match opts.get("out") {
                            Some(path) => {
                                std::fs::write(path, &text)
                                    .map_err(|e| (1, format!("cannot write {path}: {e}")))?;
                                Ok(json!({
                                    "exported": true, "case_id": case_id,
                                    "format": format, "out": path,
                                    "bytes": text.len(),
                                }))
                            }
                            None => {
                                println!("{text}");
                                Ok(json!({ "__printed": true }))
                            }
                        }
                    }
                    other => Err((2, format!("unknown telegram reporting action: {other}"))),
                }
            }
            "scam-review" => {
                let action = opts.pos.first().map(|s| s.as_str()).unwrap_or("list");
                if action != "list" {
                    return Err((2, "usage: unified telegram scam-review list [--json]".into()));
                }
                scam_review_list_json(data_dir).map_err(|e| (1, e))
            }
            other => Err((2, format!("unknown telegram command: {other}"))),
        }
    })();
    match result {
        Ok(v) => {
            if v.get("__printed").is_none() {
                print_telegram_value(&v, as_json);
            }
            0
        }
        Err((code, message)) => {
            eprintln!("telegram: {}", unified_telegram::model::redact_token_like(&message));
            if code == 2 {
                eprintln!("{TELEGRAM_HELP}");
            }
            code
        }
    }
}

// ---------------------------------------------------------------------------
// CLI parity P0: chat --model/--stream/--json + stdin, models/providers
// ---------------------------------------------------------------------------

pub(crate) const CHAT_HELP: &str = "\
unified chat [--model=MODEL] [--site=SITE] [--system=TEXT]
             [--temperature=T] [--max-tokens=N] [--stream] [--json]
             [--debug-port=N] [prompt...]
  prompt from arguments, or stdin when omitted or '-'.
  default model: first model of the first enabled provider (echo-1 built in).
  --site=SITE chats with a website model in the one existing browser
  (CDP debug port, default 9222; never launches a second browser).
  Login-gated/unmapped sites fail closed with their labelled reason.
  --stream prints reply tokens as they arrive; --json prints one JSON object
  (with --stream, one JSON chunk per line).";

fn default_model(cfg: &Config) -> String {
    cfg.providers.iter()
        .filter(|p| p.enabled)
        .find_map(|p| p.models.first().cloned())
        .unwrap_or_else(|| "echo-1".into())
}

pub(crate) fn chat_cli(cfg: Config, args: &[String]) -> i32 {
    // args: [unified, chat, ...]
    let tail: Vec<String> = args.iter().skip(2)
        .filter(|a| !a.starts_with("--config=")).cloned().collect();
    let opts = match parse_opts(&tail,
                                &["model", "site", "system", "temperature",
                                  "max-tokens", "debug-port"],
                                &["stream", "json", "help"]) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("chat: {e}\n{CHAT_HELP}");
            return 2;
        }
    };
    if opts.has("help") {
        println!("{CHAT_HELP}");
        return 0;
    }
    // Bug hunt 2026-12-26: flags that do nothing on the chosen route
    // were silently ignored (gateway knobs with --site, --debug-port
    // without a site, --model shadowed by --site), and an empty
    // --model fell through to a gateway error instead of usage.
    if opts.get("model").is_some_and(|m| m.trim().is_empty()) {
        eprintln!("chat: --model must not be empty\n{CHAT_HELP}");
        return 2;
    }
    if opts.get("site").is_some_and(|m| m.trim().is_empty()) {
        eprintln!("chat: --site must not be empty\n{CHAT_HELP}");
        return 2;
    }
    if opts.get("site").is_some() {
        for dead in ["model", "temperature", "max-tokens"] {
            if opts.get(dead).is_some() {
                eprintln!("chat: --{dead} does not apply with --site                            (the website model takes the prompt only)\n{CHAT_HELP}");
                return 2;
            }
        }
    } else if opts.get("debug-port").is_some()
        && !opts.get("model").is_some_and(|m| {
            m.to_ascii_lowercase().starts_with("website:")
        })
    {
        eprintln!("chat: --debug-port only applies with --site or                    --model=website:<site>\n{CHAT_HELP}");
        return 2;
    }
    let mut prompt = opts.pos.join(" ");
    if prompt.trim().is_empty() || prompt.trim() == "-" {
        match read_stdin_text() {
            Ok(t) => prompt = t,
            Err(e) => {
                eprintln!("chat: {e}\n{CHAT_HELP}");
                return 2;
            }
        }
    }
    if prompt.trim().is_empty() {
        eprintln!("chat: no prompt given (arguments or stdin)\n{CHAT_HELP}");
        return 2;
    }
    let model = opts.get("model").map(|s| s.to_string())
        .unwrap_or_else(|| default_model(&cfg));
    // Wave 21 guest routing: --model=website:<site> resolves through
    // the website crate's guest-route decision (same one `models`
    // advertises); known fail-closed sites refuse with their exact
    // code/reason instead of a gateway model_not_found.
    let site_from_model: Option<String> = if opts.get("site").is_none()
        && model.to_ascii_lowercase().starts_with("website:")
    {
        match unified_website::ops::resolve_guest_model_route(&model) {
            Ok(route) => Some(route.site.to_string()),
            Err(refusal) => {
                eprintln!("chat: {refusal}");
                return 1;
            }
        }
    } else {
        None
    };
    if let Some(site) = opts.get("site").map(|s| s.to_string())
        .or(site_from_model)
    {
        let site = site.as_str();
        if opts.has("stream") {
            eprintln!("chat: --stream is not available for --site (the site reply arrives whole)");
            return 2;
        }
        let debug_port = match opts.get("debug-port") {
            Some(v) => match v.parse::<u16>() {
                Ok(n) if n != 0 => n,
                _ => {
                    eprintln!("chat: --debug-port must be 1..=65535, got {v:?}");
                    return 2;
                }
            },
            None => 9222,
        };
        // Fail-closed gate first: no browser contact for sites that
        // are login-gated or unmapped.
        let catalog = unified_website::website_gateway_catalog();
        let row = catalog["data"].as_array()
            .and_then(|rows| rows.iter().find(|r| r["site"].as_str() == Some(site)));
        match row {
            None => {
                eprintln!("chat: unknown site {site:?} (try: unified sites)");
                return 2;
            }
            Some(r) if r["dispatchable"].as_bool() != Some(true) => {
                eprintln!("chat: site {site} is fail-closed ({}: {})",
                    r["fail_closed"]["code"].as_str().unwrap_or("FAIL_CLOSED"),
                    r["fail_closed"]["reason"].as_str().unwrap_or(""));
                return 1;
            }
            _ => {}
        }
        let full_prompt = match opts.get("system") {
            Some(sys) => format!("{sys}\n\n{prompt}"),
            None => prompt.clone(),
        };
        return match unified_website::website_chat(site, &full_prompt, None, debug_port) {
            Ok(text) => {
                if opts.has("json") {
                    print_json(&json!({
                        "model": format!("website:{site}"),
                        "provider": format!("website-{site}"),
                        "text": text,
                    }));
                } else {
                    println!("[website:{site}] {text}");
                }
                0
            }
            Err(e) => {
                eprintln!("chat failed: {e}");
                1
            }
        };
    }
    let temperature = match opts.get("temperature") {
        Some(v) => match v.parse::<f64>() {
            Ok(t) if (0.0..=2.0).contains(&t) => Some(t),
            _ => {
                eprintln!("chat: --temperature must be a number in 0..=2, got {v:?}");
                return 2;
            }
        },
        None => None,
    };
    let max_tokens = match opts.get("max-tokens") {
        Some(v) => match v.parse::<u64>() {
            Ok(n) if n > 0 => Some(n),
            _ => {
                eprintln!("chat: --max-tokens must be a positive integer, got {v:?}");
                return 2;
            }
        },
        None => None,
    };
    let gw = Gateway::new(cfg);
    if opts.has("stream") {
        return chat_stream(&gw, &model, &prompt, opts.get("system"),
                           temperature, max_tokens, opts.has("json"));
    }
    let req = ChatRequestFull {
        model: model.clone(),
        messages: vec![NormMessage::text("user", prompt)],
        system: opts.get("system").map(|s| s.to_string()),
        temperature,
        max_tokens,
        ..Default::default()
    };
    match gw.chat_full(&req) {
        Ok(out) => {
            if opts.has("json") {
                print_json(&json!({
                    "model": model,
                    "provider": out.provider,
                    "text": out.text,
                    "finish_reason": out.finish_reason,
                    "usage": {
                        "prompt_tokens": out.usage.prompt_tokens,
                        "completion_tokens": out.usage.completion_tokens,
                        "total_tokens": out.usage.prompt_tokens + out.usage.completion_tokens,
                    },
                }));
            } else {
                println!("[{}] {}", out.provider, out.text);
            }
            0
        }
        Err(e) => {
            eprintln!("chat failed: {}", e.message);
            1
        }
    }
}

fn chat_stream(
    gw: &Gateway,
    model: &str,
    prompt: &str,
    system: Option<&str>,
    temperature: Option<f64>,
    max_tokens: Option<u64>,
    as_json: bool,
) -> i32 {
    let mut messages = Vec::new();
    if let Some(sys) = system {
        messages.push(json!({"role": "system", "content": sys}));
    }
    messages.push(json!({"role": "user", "content": prompt}));
    let mut body = json!({
        "model": model,
        "messages": messages,
        "stream": true,
        "stream_options": {"include_usage": true},
    });
    if let Some(t) = temperature {
        body["temperature"] = json!(t);
    }
    if let Some(n) = max_tokens {
        body["max_tokens"] = json!(n);
    }
    let stdout = std::io::stdout();
    let mut printed_any = false;
    let mut head_sink = |_code: u16, _ct: &str, _h: &[(String, String)]| -> std::io::Result<()> {
        Ok(())
    };
    let mut frame_sink = |frame: &str| -> std::io::Result<()> {
        let mut out = stdout.lock();
        for line in frame.lines() {
            let Some(data) = line.strip_prefix("data:") else { continue };
            let data = data.trim();
            if data.is_empty() || data == "[DONE]" {
                continue;
            }
            if as_json {
                writeln!(out, "{data}")?;
                printed_any = true;
            } else if let Ok(v) = serde_json::from_str::<Value>(data) {
                if let Some(delta) = v["choices"][0]["delta"]["content"].as_str() {
                    if !delta.is_empty() {
                        write!(out, "{delta}")?;
                        printed_any = true;
                    }
                }
            }
        }
        out.flush()
    };
    let resp = gw.handle_streaming("openai", &body, None, &mut head_sink, &mut frame_sink);
    if resp.status >= 400 {
        let detail = resp.body.as_deref()
            .and_then(|b| serde_json::from_str::<Value>(b).ok())
            .and_then(|v| v["error"]["message"].as_str().map(|s| s.to_string()))
            .unwrap_or_else(|| format!("gateway returned HTTP {}", resp.status));
        eprintln!("chat failed: {detail}");
        return 1;
    }
    if !as_json && printed_any {
        println!();
    }
    0
}

pub(crate) fn models_cli(cfg: Config, args: &[String], providers_only: bool) -> i32 {
    let tail: Vec<String> = args.iter().skip(2)
        .filter(|a| !a.starts_with("--config=")).cloned().collect();
    let opts = match parse_opts(&tail, &[], &["json", "help"]) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("{}: {e}", if providers_only { "providers" } else { "models" });
            return 2;
        }
    };
    if opts.has("help") {
        println!("unified {} [--json]", if providers_only { "providers" } else { "models" });
        return 0;
    }
    if !opts.pos.is_empty() {
        eprintln!("{}: unexpected argument {:?}", if providers_only { "providers" } else { "models" }, opts.pos[0]);
        return 2;
    }
    let gw = Gateway::new(cfg.clone());
    let providers: Vec<Value> = cfg.providers.iter().map(|p| json!({
        "id": p.id,
        "kind": p.kind,
        "enabled": p.enabled,
        "priority": p.priority,
        "models": p.models,
        "api_key_env": p.api_key_env,
        "api_key_env_set": p.api_key_env.as_ref()
            .map(|e| std::env::var(e).map(|x| !x.trim().is_empty()).unwrap_or(false)),
    })).collect();
    if opts.has("json") {
        if providers_only {
            print_json(&json!({ "providers": providers }));
        } else {
            let mut v = gw.models();
            // Wave 21: dispatchable website guest models are real
            // model rows (website:duckai / website:gemma), labelled
            // guest + live_verified=false, never gateway models.
            let guest = unified_website::ops::guest_model_routes();
            if let Some(rows) = v["data"].as_array_mut() {
                for route in &guest {
                    rows.push(json!({
                        "id": route.model_id,
                        "object": "model",
                        "owned_by": format!("website-{}", route.site),
                        "kind": "website_guest",
                        "site": route.site,
                        "access": route.access,
                        "dispatchable": route.dispatchable,
                        "live_verified": route.live_verified,
                        "chat_command": route.chat_command,
                    }));
                }
            }
            v["website_guest_models"] =
                serde_json::to_value(&guest).unwrap_or(json!([]));
            v["providers"] = json!(providers);
            v["default_model"] = json!(default_model(&cfg));
            print_json(&v);
        }
        return 0;
    }
    if providers_only {
        for p in &cfg.providers {
            println!("{} ({}) {} priority={} models={}",
                     p.id, p.kind,
                     if p.enabled { "enabled" } else { "disabled" },
                     p.priority, p.models.join(","));
        }
        return 0;
    }
    let models = gw.models();
    if let Some(rows) = models["data"].as_array() {
        for row in rows {
            println!("{}  ({})", row["id"].as_str().unwrap_or("?"),
                     row["owned_by"].as_str().unwrap_or("?"));
        }
        if rows.is_empty() {
            println!("no models configured");
        }
    }
    for route in unified_website::ops::guest_model_routes() {
        println!("{}  (website guest, {}, live_verified={})",
                 route.model_id, route.display_name, route.live_verified);
    }
    println!("default model: {}", default_model(&cfg));
    0
}

// ---------------------------------------------------------------------------
// Telegram MCP tools. No token-connect tool exists by design: the
// token enters only through the environment, never through MCP.
// ---------------------------------------------------------------------------

pub(crate) const TELEGRAM_TOOL_NAMES: [&str; 11] = [
    "telegram_status",
    "telegram_chats",
    "telegram_analytics",
    "telegram_automation_dry_run",
    "telegram_scam_review_list",
    "telegram_reporting_list",
    "telegram_reporting_create",
    "telegram_reporting_set_status",
    "telegram_reporting_export",
    "telegram_health",
    "telegram_analytics_trend",
];

pub(crate) fn is_telegram_tool(name: &str) -> bool {
    TELEGRAM_TOOL_NAMES.contains(&name)
}

fn telegram_tool_def(name: &str, title: &str, description: &str,
                     properties: Value, required: &[&str], read_only: bool) -> Value {
    json!({
        "name": name,
        "title": title,
        "description": description,
        "inputSchema": {
            "type": "object",
            "properties": properties,
            "required": required,
            "additionalProperties": false,
        },
        "annotations": {
            "readOnlyHint": read_only,
            "destructiveHint": false,
            "idempotentHint": read_only,
            "openWorldHint": true,
        },
    })
}

pub(crate) fn telegram_mcp_tools() -> Vec<Value> {
    vec![
        telegram_tool_def(
            "telegram_status", "Telegram section status",
            "Telegram section state: token configured or not (the value is never returned), registered chats, report cases, pending scam flags. The bot token comes only from the UNIFIED_TELEGRAM_BOT_TOKEN environment variable; there is no token-connect tool.",
            json!({}), &[], true),
        telegram_tool_def(
            "telegram_chats", "Registered Telegram chats",
            "Chats registered for management (bot is administrator there), with member counts and capability notes.",
            json!({}), &[], true),
        telegram_tool_def(
            "telegram_analytics", "Telegram chat analytics",
            "Member-count analytics within Bot API limits (no member lists, phone numbers or online status exist). With chat_id and a configured token, a live Bot API snapshot; otherwise registered snapshots.",
            json!({ "chat_id": { "type": "integer", "description": "Numeric Telegram chat id." } }),
            &[], true),
        telegram_tool_def(
            "telegram_automation_dry_run", "Telegram automation dry-run",
            "Evaluate one message against the default safe automation rules in dry-run: decision, spam score/signals and scam flags. Nothing is warned, deleted, reported or sent; destructive actions are only ever proposed for human review.",
            json!({
                "text": { "type": "string", "description": "Message text to evaluate (processed in memory, never stored)." },
                "chat_id": { "type": "integer" },
                "user_id": { "type": "integer" },
                "keyword": { "type": "string" },
                "spam_threshold": { "type": "integer", "minimum": 0, "maximum": 100 },
                "link_limit": { "type": "integer", "minimum": 1 },
                "sender_is_new_member": { "type": "boolean" },
                "sender_messages_last_minute": { "type": "integer", "minimum": 0 },
            }),
            &["text"], true),
        telegram_tool_def(
            "telegram_health", "Telegram ingestion health",
            "Offline ingestion health: offset/dedup state, pending-review aging, over-24h counts and figure-backed warnings. Read-only; approving any proposal stays an explicit human CLI step, never MCP-automatable.",
            json!({}), &[], true),
        telegram_tool_def(
            "telegram_analytics_trend", "Telegram analytics trend and rollup",
            "7-day trend per observed chat plus all-chat rollup with attention reasons, over ingested events in the offline journal. Heuristics with figures, not verdicts; no member lists or private data.",
            json!({ "chat_id": { "type": "integer", "description": "Numeric Telegram chat id; omit for all observed chats." } }),
            &[], true),
        telegram_tool_def(
            "telegram_scam_review_list", "Telegram scam-flag review queue",
            "Pending anti-scam flags in own chats: chat/message ids, rule names and score only (message text is never stored). Human review only; nothing auto-reports.",
            json!({}), &[], true),
        telegram_tool_def(
            "telegram_reporting_list", "Reporting Center cases",
            "Evidence-based report cases with status. Telegram decides outcomes; no ban is ever guaranteed and mass/fake reporting is excluded by design.",
            json!({ "status": { "type": "string",
                "enum": ["draft", "ready", "submitted", "under_review", "action_taken", "rejected"] } }),
            &[], true),
        telegram_tool_def(
            "telegram_reporting_create", "Create a report draft",
            "Create a draft evidence bundle about a scammer/abusive account for Telegram's official report flow. Creates a local draft only; nothing is submitted anywhere.",
            json!({
                "target": { "type": "string" },
                "title": { "type": "string" },
                "target_type": { "type": "string",
                    "enum": ["username", "link", "chat", "user", "bot", "channel"] },
                "category": { "type": "string",
                    "enum": ["scam_fraud", "impersonation", "spam", "harassment",
                             "violence", "pornography", "copyright", "other"] },
                "description": { "type": "string" },
                "reporter_note": { "type": "string" },
                "quote": { "type": "string", "description": "Evidence quote the reporter saw." },
                "chat_id": { "type": "integer" },
                "message_id": { "type": "integer" },
                "sender_id": { "type": "integer" },
                "permalink": { "type": "string" },
            }),
            &["target", "title"], false),
        telegram_tool_def(
            "telegram_reporting_set_status", "Advance a report case",
            "Move a report case through its audited status machine (draft, ready, submitted, under_review, action_taken, rejected). Submitted requires naming the official route used.",
            json!({
                "case_id": { "type": "string" },
                "status": { "type": "string",
                    "enum": ["draft", "ready", "submitted", "under_review", "action_taken", "rejected"] },
                "official_route": { "type": "string" },
                "note": { "type": "string" },
            }),
            &["case_id", "status"], false),
        telegram_tool_def(
            "telegram_reporting_export", "Export an evidence bundle",
            "Export one case's hash-verified evidence bundle as JSON or Markdown, ready to attach to Telegram's official in-app Report flow or official abuse channels.",
            json!({
                "case_id": { "type": "string" },
                "format": { "type": "string", "enum": ["json", "markdown"] },
            }),
            &["case_id"], true),
    ]
}

pub(crate) fn telegram_mcp_dispatch(
    name: &str,
    a: &Value,
    data_dir: &str,
    bugs: &BugMonitor,
) -> Result<Value, String> {
    // Reject secret-shaped arguments outright: no tool accepts a token.
    // Strict per-tool argument validation (wave 21): unknown keys,
    // wrong types and oversized text are errors matching the
    // declared schemas, never silent defaults.
    let allowed: &[&str] = match name {
        "telegram_status" | "telegram_chats" | "telegram_health"
        | "telegram_scam_review_list" => &[],
        "telegram_analytics" | "telegram_analytics_trend" => &["chat_id"],
        "telegram_automation_dry_run" => &["text", "chat_id", "user_id",
            "keyword", "spam_threshold", "link_limit",
            "sender_is_new_member", "sender_messages_last_minute"],
        "telegram_reporting_list" => &["status"],
        "telegram_reporting_create" => &["target", "title", "target_type",
            "category", "description", "reporter_note", "quote",
            "chat_id", "message_id", "sender_id", "permalink"],
        "telegram_reporting_set_status" => &["case_id", "status",
            "official_route", "note"],
        "telegram_reporting_export" => &["case_id", "format"],
        other => return Err(format!("unknown tool: {}",
            crate::mcp_hygiene::bounded_echo(other))),
    };
    let obj = match a {
        Value::Null => return telegram_mcp_dispatch(
            name, &json!({}), data_dir, bugs),
        Value::Object(o) => o,
        _ => return Err(format!(
            "invalid arguments for {name}: arguments must be an object")),
    };
    for key in obj.keys() {
        let k = key.to_ascii_lowercase();
        if k.contains("token") || k.contains("secret") || k.contains("password") {
            return Err(format!(
                "argument '{}' is not accepted: the bot token comes only \
                 from the {TOKEN_ENV} environment variable",
                crate::mcp_hygiene::bounded_echo(key)));
        }
        if !allowed.contains(&key.as_str()) {
            return Err(format!(
                "invalid arguments for {name}: unknown argument '{}'",
                crate::mcp_hygiene::bounded_echo(key)));
        }
    }
    for (key, max) in [("text", 8000usize), ("keyword", 200),
                       ("target", 500), ("title", 500),
                       ("description", 8000), ("reporter_note", 4000),
                       ("quote", 8000), ("permalink", 2048),
                       ("official_route", 500), ("note", 4000),
                       ("case_id", 200)] {
        if let Some(v) = obj.get(key) {
            match v.as_str() {
                Some(t) if t.chars().count() <= max => {}
                _ => return Err(format!(
                    "invalid arguments for {name}: '{key}' must be a string of at most {max} characters")),
            }
        }
    }
    for key in ["chat_id", "user_id", "message_id", "sender_id"] {
        if let Some(v) = obj.get(key) {
            if !v.is_null() && v.as_i64().is_none() {
                return Err(format!(
                    "invalid arguments for {name}: '{key}' must be an integer"));
            }
        }
    }
    for (key, lo, hi) in [("spam_threshold", 0u64, 100u64),
                          ("link_limit", 1, 1000),
                          ("sender_messages_last_minute", 0, 100_000)] {
        if let Some(v) = obj.get(key) {
            if v.as_u64().filter(|n| (lo..=hi).contains(n)).is_none() {
                return Err(format!(
                    "invalid arguments for {name}: '{key}' must be an integer {lo}..={hi}"));
            }
        }
    }
    if let Some(v) = obj.get("sender_is_new_member") {
        if !v.is_boolean() {
            return Err(format!(
                "invalid arguments for {name}: 'sender_is_new_member' must be a boolean"));
        }
    }
    match name {
        "telegram_status" => Ok(telegram_status_json(data_dir)),
        "telegram_chats" => telegram_chats_json(data_dir),
        "telegram_analytics" => telegram_analytics_json(data_dir, a["chat_id"].as_i64()),
        "telegram_automation_dry_run" => {
            let text = a["text"].as_str().filter(|t| !t.trim().is_empty())
                .ok_or("telegram_automation_dry_run needs a non-empty 'text'")?;
            Ok(automation_dry_run(
                text,
                a["chat_id"].as_i64().unwrap_or(-1001),
                a["user_id"].as_i64().unwrap_or(1),
                1,
                a["keyword"].as_str(),
                a["spam_threshold"].as_u64().unwrap_or(40).min(100) as u32,
                a["link_limit"].as_u64().unwrap_or(3).max(1) as u32,
                10,
                a["sender_is_new_member"].as_bool().unwrap_or(false),
                a["sender_messages_last_minute"].as_u64().unwrap_or(0) as u32,
                bugs,
            ))
        }
        "telegram_health" => telegram_health_json(data_dir),
        "telegram_analytics_trend" => telegram_trend_json(data_dir, a["chat_id"].as_i64()),
        "telegram_scam_review_list" => scam_review_list_json(data_dir),
        "telegram_reporting_list" => reporting_list_json(data_dir, a["status"].as_str()),
        "telegram_reporting_create" => reporting_create(data_dir, a, bugs),
        "telegram_reporting_set_status" => {
            let case_id = a["case_id"].as_str().filter(|s| !s.is_empty())
                .ok_or("telegram_reporting_set_status needs 'case_id'")?;
            let status = a["status"].as_str().filter(|s| !s.is_empty())
                .ok_or("telegram_reporting_set_status needs 'status'")?;
            reporting_set_status(data_dir, case_id, status,
                                 a["official_route"].as_str(),
                                 a["note"].as_str().unwrap_or(""), bugs)
        }
        "telegram_reporting_export" => {
            let case_id = a["case_id"].as_str().filter(|s| !s.is_empty())
                .ok_or("telegram_reporting_export needs 'case_id'")?;
            let format = a["format"].as_str().unwrap_or("json");
            let text = reporting_export(data_dir, case_id, format, bugs)?;
            Ok(json!({
                "case_id": case_id,
                "format": format,
                "bundle": text,
                "guidance": OFFICIAL_ROUTE_GUIDANCE,
            }))
        }
        other => Err(format!("unknown tool: {}",
            crate::mcp_hygiene::bounded_echo(other))),
    }
}


// ---------------------------------------------------------------------------
// Wave 11 lane 11: CLI agent parity.
//
// Everything below is a thin, English-only terminal surface over APIs
// that already exist in the section crates (gateway chat/streaming,
// website dispatch gate + chat, media catalogue/dispatch, news
// parse/OPML/classify, scanner scan/audit/catalog, orchestration
// memory/verify/templates). No second engine is introduced.
//
// Conventions (same as wave 10): `--json` machine output on every
// command, exit 0 ok / 1 runtime failure / 2 usage error, unknown
// flags are usage errors (never prompt text), secrets never in argv
// or output. `main.rs` wiring for these entry points is documented
// in docs/cli-parity-wave11.md (lane 4 owns main.rs).
// ---------------------------------------------------------------------------

/// Top-level command registry: (name, one-line summary, subcommands).
/// Single source for shell completions and the capability count, so
/// help/completion/docs cannot drift apart silently.
pub(crate) const CLI_COMMANDS: &[(&str, &str, &[&str])] = &[
    ("help", "print help", &[]),
    ("version", "print version (v0.1)", &[]),
    ("config", "config init/show/validate/path", &["init", "show", "validate", "path"]),
    ("doctor", "check every section", &[]),
    ("serve", "gateway HTTP server", &[]),
    ("console", "local server with web console and web chat", &[]),
    ("admin-token", "per-install admin token", &["show", "rotate", "path"]),
    ("tls-self-signed", "local CA + leaf certificate files", &[]),
    ("mcp", "MCP server on stdio", &[]),
    ("status", "section status JSON", &[]),
    ("sites", "website-model sites (fail-closed where unmapped)", &[]),
    ("media-tools", "Ali Studio tool catalogue (names)", &[]),
    ("media-call", "dispatch one Ali Studio media tool", &[]),
    ("scan", "network scan (scanner section)", &[]),
    ("news-fetch", "fetch and parse one news feed", &[]),
    ("chat", "one-shot gateway or website chat", &[]),
    ("models", "gateway models + providers", &[]),
    ("providers", "configured providers (key env names only)", &[]),
    ("telegram", "Telegram management and automation (Bot API only)",
     &["status", "doctor", "chats", "analytics", "health", "automation", "reporting", "scam-review", "ingest", "webhook", "review", "help"]),
    ("dag-demo", "orchestration DAG demo", &[]),
    // Wave 11 additions.
    ("repl", "interactive terminal chat (history, streaming, tools)", &[]),
    ("studio", "Ali Studio media tools: list/search/describe/doctor/call",
     &["tools", "search", "describe", "doctor", "call", "help"]),
    ("news", "news feeds: parse/fetch/feeds/bundled/classify/opml/search",
     &["parse", "fetch", "ingest", "feeds", "bundled", "classify", "opml-import", "opml-export", "search", "help"]),
    ("scanner", "scanner: scan/audit/catalog/checks/resolve/suite/registry/options",
     &["scan", "audit", "catalog", "checks", "resolve", "suite",
       "registry", "options", "apk", "help"]),
    ("completion", "shell completion script (bash|zsh|fish|powershell)", &[]),
    ("about", "version, config/data paths, capability count", &[]),
    ("embed", "embeddings via the gateway", &[]),
    ("memory", "provenance memory remember/recall/list",
     &["remember", "recall", "list", "help"]),
    ("verify", "verify text against criteria", &[]),
    ("templates", "agent role templates list/show", &["list", "show", "help"]),
    // Wave 11 coordinator commands (wave11_cli), registered wave 15:
    // they dispatched from main.rs but were missing here, so shell
    // completions and the about capability count silently omitted
    // them while help listed them.
    ("skills", "native skill registry count/search", &["count", "search"]),
    ("brain", "native parameter-trained agent brain", &["predict", "eval"]),
    ("agent", "agent training pack summary/prompt", &["summary", "prompt"]),
    ("engines", "Blender/FFmpeg detection (native vs engine-driven labels)",
     &["probe", "ffmpeg-native", "help"]),
    // Wave 17: orchestration planner + control-plane catalog,
    // wired from main.rs to the crate command adapters.
    ("plan", "turn a multi-step request into a task DAG (no model call)", &[]),
    ("control", "orchestration control-plane capability catalog", &[]),
    // Wave 18/19: agent-core goals 0-to-100 + behavior controls.
    // Registered natively in wave 19 integration (was augmented from
    // wave11_cli::WAVE19_CLI_COMMANDS; augmentation stays idempotent).
    ("goal", "agent goals 0-to-100: plan/run/status/resume/cancel/schedule",
     &["plan", "run", "status", "resume", "cancel", "schedule",
       "takeover", "stop", "connectors", "research", "schedule-list",
       "help"]),
    ("behavior", "agent behavior controls: voice/text, guide/do, overlay, speeds, budget",
     &["inventory", "status", "settings", "set", "timeline", "usage",
       "continue", "stop", "help"]),
    // Wave 17/19: browser-use / computer-use probe, plan, actions.
    ("browser-use", "browser-use probe/plan/actions in the one already-open tab",
     &["probe", "status", "plan", "actions", "help"]),
    ("computer-use", "computer-use probe/plan/actions (live desktop fails closed)",
     &["probe", "status", "capabilities", "plan", "actions", "help"]),
];

pub(crate) fn cli_capabilities_json() -> Value {
    let commands: Vec<Value> = CLI_COMMANDS.iter().map(|(name, summary, subs)| json!({
        "name": name, "summary": summary, "subcommands": subs,
    })).collect();
    let sub_total: usize = CLI_COMMANDS.iter().map(|(_, _, s)| s.len()).sum();
    json!({
        "version": "v0.1",
        "top_level_commands": CLI_COMMANDS.len(),
        "subcommands": sub_total,
        "commands": commands,
    })
}

fn usage_err(cmd: &str, msg: &str, help: &str) -> i32 {
    eprintln!("{cmd}: {msg}\n{help}");
    2
}

/// Render one value human-or-JSON. Human form: pretty JSON for
/// structured data is still honest, but list-shaped results get a
/// compact line rendering via the caller's `human` closure.
fn emit(v: &Value, as_json: bool, human: impl FnOnce(&Value) -> String) -> i32 {
    if as_json {
        print_json(v);
    } else {
        println!("{}", human(v));
    }
    0
}

fn tail_args(args: &[String]) -> Vec<String> {
    args.iter().skip(2)
        .filter(|a| !a.starts_with("--config=")).cloned().collect()
}

// --- shell completions ------------------------------------------------------

pub(crate) fn completion_script(shell: &str) -> Result<String, String> {
    let names: Vec<&str> = CLI_COMMANDS.iter().map(|(n, _, _)| *n).collect();
    let joined = names.join(" ");
    let mut subs = String::new();
    for (name, _, sub) in CLI_COMMANDS {
        if !sub.is_empty() {
            subs.push_str(&format!("{name}:{} ", sub.join(" ")));
        }
    }
    match shell {
        "bash" => Ok(format!(
            "# unified v0.1 bash completion\n\
             _unified() {{\n  local cur=\"${{COMP_WORDS[COMP_CWORD]}}\"\n  \
             if [ \"$COMP_CWORD\" -eq 1 ]; then\n    \
             COMPREPLY=( $(compgen -W \"{joined} --help --version\" -- \"$cur\") )\n  \
             elif [ \"$COMP_CWORD\" -eq 2 ]; then\n    \
             case \"${{COMP_WORDS[1]}}\" in\n{sub_cases}      *) COMPREPLY=( $(compgen -W \"--json --help\" -- \"$cur\") ) ;;\n    esac\n  \
             else\n    COMPREPLY=( $(compgen -W \"--json --help --model= --stream\" -- \"$cur\") )\n  fi\n}}\n\
             complete -F _unified unified\n",
            sub_cases = CLI_COMMANDS.iter().filter(|(_, _, s)| !s.is_empty())
                .map(|(n, _, s)| format!("      {n}) COMPREPLY=( $(compgen -W \"{}\" -- \"$cur\") ) ;;\n", s.join(" ")))
                .collect::<String>())),
        "zsh" => Ok(format!(
            "#compdef unified\n# unified v0.1 zsh completion\n\
             _unified() {{\n  local -a commands\n  commands=({})\n  \
             _arguments '1:command:(${{commands}})' '*::arg:_normal'\n}}\n_unified \"$@\"\n",
            names.iter().map(|n| format!("'{n}'")).collect::<Vec<_>>().join(" "))),
        "fish" => Ok(format!(
            "# unified v0.1 fish completion\n{}\n",
            CLI_COMMANDS.iter().map(|(n, summary, _)| format!(
                "complete -c unified -n __fish_use_subcommand -a {n} -d \"{summary}\""))
                .collect::<Vec<_>>().join("\n"))),
        "powershell" => Ok(format!(
            "# unified v0.1 PowerShell completion\n\
             Register-ArgumentCompleter -CommandName unified -ScriptBlock {{\n  \
             param($wordToComplete, $commandAst, $cursorPosition)\n  \
             @({}) | Where-Object {{ $_ -like \"$wordToComplete*\" }} | ForEach-Object {{\n    \
             [System.Management.Automation.CompletionResult]::new($_, $_, 'ParameterValue', $_)\n  }}\n}}\n",
            names.iter().map(|n| format!("'{n}'")).collect::<Vec<_>>().join(", "))),
        other => Err(format!(
            "unknown shell {other:?} (expected bash|zsh|fish|powershell)")),
    }
}

pub(crate) const COMPLETION_HELP: &str = "\
unified completion <bash|zsh|fish|powershell> [--json]
  print a shell completion script generated from the command registry.
  --json prints {\"shell\": ..., \"script\": ...} instead of the raw script.";

pub(crate) fn completion_cli(args: &[String]) -> i32 {
    let tail = tail_args(args);
    let opts = match parse_opts(&tail, &[], &["json", "help"]) {
        Ok(o) => o,
        Err(e) => return usage_err("completion", &e, COMPLETION_HELP),
    };
    if opts.has("help") || opts.pos.is_empty() {
        println!("{COMPLETION_HELP}");
        return if opts.has("help") { 0 } else { 2 };
    }
    if opts.pos.len() > 1 {
        return usage_err("completion", "expected exactly one shell name", COMPLETION_HELP);
    }
    match completion_script(&opts.pos[0]) {
        Ok(script) => {
            if opts.has("json") {
                print_json(&json!({"shell": opts.pos[0], "script": script}));
            } else {
                print!("{script}");
            }
            0
        }
        Err(e) => usage_err("completion", &e, COMPLETION_HELP),
    }
}

// --- about ------------------------------------------------------------------

pub(crate) const ABOUT_HELP: &str = "\
unified about [--json]
  version, provider/model counts, data dir, capability count.
  No secrets: key environment variable names only, never values.";

pub(crate) fn about_cli(cfg: Config, args: &[String], data_dir: &str) -> i32 {
    let tail = tail_args(args);
    let opts = match parse_opts(&tail, &[], &["json", "help"]) {
        Ok(o) => o,
        Err(e) => return usage_err("about", &e, ABOUT_HELP),
    };
    if opts.has("help") {
        println!("{ABOUT_HELP}");
        return 0;
    }
    if !opts.pos.is_empty() {
        return usage_err("about", "unexpected argument", ABOUT_HELP);
    }
    let caps = cli_capabilities_json();
    let v = json!({
        "tool": "unified",
        "version": "v0.1",
        "data_dir": data_dir,
        "port": cfg.port,
        "providers": cfg.providers.iter().map(|p| json!({
            "id": p.id, "kind": p.kind, "enabled": p.enabled,
            "models": p.models, "api_key_env": p.api_key_env,
        })).collect::<Vec<_>>(),
        "default_model": default_model(&cfg),
        "news_feeds_configured": cfg.news_feeds.len(),
        "telegram_token_env": TOKEN_ENV,
        "telegram_token_configured": token_state().0,
        "capabilities": {
            "top_level_commands": caps["top_level_commands"],
            "subcommands": caps["subcommands"],
        },
    });
    emit(&v, opts.has("json"), |v| format!(
        "unified v0.1\n  data dir: {}\n  default model: {}\n  providers: {}\n  commands: {} top-level, {} subcommands\n  telegram token: {} (env {} only)",
        v["data_dir"].as_str().unwrap_or("?"),
        v["default_model"].as_str().unwrap_or("?"),
        v["providers"].as_array().map(|a| a.len()).unwrap_or(0),
        v["capabilities"]["top_level_commands"],
        v["capabilities"]["subcommands"],
        if v["telegram_token_configured"].as_bool().unwrap_or(false) { "configured" } else { "not configured" },
        TOKEN_ENV))
}

// --- local read-only tools (REPL tool activity + /tool) ---------------------

fn studio_catalogue() -> Vec<Value> {
    unified_media::media_tools_catalogue()["tools"]
        .as_array().cloned().unwrap_or_default()
}

fn studio_search_json(query: &str) -> Value {
    let q = query.to_ascii_lowercase();
    let hits: Vec<Value> = studio_catalogue().into_iter().filter(|t| {
        q.is_empty()
            || t["name"].as_str().unwrap_or("").to_ascii_lowercase().contains(&q)
            || t["description"].as_str().unwrap_or("").to_ascii_lowercase().contains(&q)
    }).map(|t| json!({
        "name": t["name"],
        "description": t["description"],
    })).collect();
    json!({"query": query, "count": hits.len(), "tools": hits})
}

fn studio_describe_json(tool: &str) -> Option<Value> {
    let bare = tool.strip_prefix("ali-studio/").unwrap_or(tool);
    studio_catalogue().into_iter()
        .find(|t| t["name"].as_str().map(|n| n.strip_prefix("ali-studio/").unwrap_or(n)) == Some(bare))
}

fn scanner_catalog_json(category: Option<&str>, query: Option<&str>) -> Value {
    let q = query.unwrap_or("").to_ascii_lowercase();
    let rows: Vec<Value> = unified_scanner::catalog::CATALOG.iter()
        .filter(|c| category.map(|cat| c.category.label_en() == cat).unwrap_or(true))
        .filter(|c| q.is_empty() || c.id.contains(&q)
            || c.title_en.to_ascii_lowercase().contains(&q))
        .map(|c| json!({
            "id": c.id,
            "category": c.category.label_en(),
            "severity": c.default_severity.label_en(),
            "base_confidence": c.base_confidence,
            "title": c.title_en,
            "remediation": c.remediation_en,
            "mr_scanner_plugin": c.mr_scanner_plugin,
        })).collect();
    json!({"count": rows.len(), "checks": rows})
}

/// The only tools the terminal chat may execute on a model's behalf:
/// read-only, local, no network, no file writes. Anything else a
/// model asks for is displayed as activity and refused, never run.
pub(crate) const REPL_TOOL_NAMES: &[&str] = &[
    "unified_models", "unified_sites", "studio_search",
    "studio_describe", "news_classify", "scanner_catalog",
    // Wave 21 ext tools (web/data/ops) + code read-only slice.
    "web_extract", "web_markdown", "web_robots_check",
    "web_crawl_plan", "web_sitemap_parse", "data_extract",
    "data_report", "ops_secret_scan", "ops_inventory",
    "ops_eval_score", "code_repo_map", "code_search",
    "code_review_diff",
];

fn repl_tool_defs() -> Vec<unified_gateway::tools::ToolDef> {
    let def = |name: &str, desc: &str, props: Value, required: &[&str]| {
        unified_gateway::tools::ToolDef {
            name: name.into(),
            description: Some(desc.into()),
            parameters: json!({
                "type": "object", "properties": props,
                "required": required, "additionalProperties": false,
            }),
            strict: None,
            cache_control: None,
        }
    };
    vec![
        def("unified_models", "List gateway model ids and the default model.",
            json!({}), &[]),
        def("unified_sites", "List website-model sites with dispatchability (fail-closed labelled).",
            json!({}), &[]),
        def("studio_search", "Search Ali Studio media tools by name or description.",
            json!({"query": {"type": "string"}}), &["query"]),
        def("studio_describe", "Describe one Ali Studio media tool and its input schema.",
            json!({"tool": {"type": "string"}}), &["tool"]),
        def("news_classify", "Classify a news headline into a category.",
            json!({"title": {"type": "string"}, "summary": {"type": "string"}}),
            &["title"]),
        def("scanner_catalog", "List scanner checks, optionally by category.",
            json!({"category": {"type": "string",
                "enum": ["headers", "tls", "dns", "ports", "cookies", "watch"]}}),
            &[]),
    ]
    .into_iter()
    .chain(crate::ext_tools::ext_tool_defs().into_iter().map(|d| {
        unified_gateway::tools::ToolDef {
            name: d["name"].as_str().unwrap_or("").into(),
            description: d["description"].as_str().map(|s| s.into()),
            parameters: d["inputSchema"].clone(),
            strict: None,
            cache_control: None,
        }
    }))
    .chain(crate::code_tool_defs().into_iter().map(|d| {
        unified_gateway::tools::ToolDef {
            name: d["name"].as_str().unwrap_or("").into(),
            description: d["description"].as_str().map(|s| s.into()),
            parameters: d["inputSchema"].clone(),
            strict: None,
            cache_control: None,
        }
    }))
    .collect()
}

fn run_local_tool(name: &str, args: &Value, cfg: &Config) -> Result<Value, String> {
    match name {
        "unified_models" => {
            let gw = Gateway::new(cfg.clone());
            let models = gw.models();
            let ids: Vec<Value> = models["data"].as_array().cloned().unwrap_or_default()
                .iter().map(|m| m["id"].clone()).collect();
            Ok(json!({"models": ids, "default_model": default_model(cfg)}))
        }
        "unified_sites" => Ok(unified_website::website_gateway_catalog()),
        "studio_search" => Ok(studio_search_json(
            args["query"].as_str().ok_or("studio_search needs a string \"query\"")?)),
        "studio_describe" => {
            let tool = args["tool"].as_str()
                .ok_or("studio_describe needs a string \"tool\"")?;
            studio_describe_json(tool)
                .ok_or_else(|| format!("no such studio tool: {tool}"))
        }
        "news_classify" => {
            let title = args["title"].as_str()
                .ok_or("news_classify needs a string \"title\"")?;
            Ok(json!({
                "title": title,
                "category": unified_news::classify(
                    title, args["summary"].as_str().unwrap_or("")),
            }))
        }
        "scanner_catalog" => Ok(scanner_catalog_json(
            args["category"].as_str(), args["query"].as_str())),
        other if crate::ext_tools::is_ext_tool(other) =>
            crate::ext_tools::ext_tool_dispatch(other, args),
        other if crate::is_code_tool(other) =>
            crate::code_tool_dispatch(other, args),
        other => Err(format!(
            "tool {other:?} is not in the terminal read-only allowlist ({}); refused, not run",
            REPL_TOOL_NAMES.join(", "))),
    }
}

// --- interactive terminal chat (repl) ----------------------------------------

pub(crate) const REPL_HELP: &str = "\
unified repl [--model=MODEL] [--system=TEXT] [--stream] [--json]
             [--tools] [--temperature=T] [--max-tokens=N]
             [--history-file=FILE] [--max-history=N] [--debug-port=N]
  Interactive terminal chat with history. Model ids come from the
  gateway; website:<site> selects a website model (only dispatchable
  guest sites; login-gated/unmapped sites refuse with their reason).
  --stream prints reply tokens as they arrive (gateway SSE path).
  --json prints one NDJSON event per line (ready/assistant/tool/error).
  --tools lets the model call read-only local tools; every call is
  shown as activity. Slash commands inside the session:
    /help  /models  /model [ID|NUMBER]  /system [TEXT|clear]
    /history  /new  /save FILE  /load FILE
    /stream on|off  /tools on|off  /tool NAME {json}  /usage  /exit";

#[derive(Debug, Clone, Default)]
struct ReplState {
    model: String,
    system: Option<String>,
    /// (role, text) pairs, oldest first; system is kept separately.
    history: Vec<(String, String)>,
    stream: bool,
    tools: bool,
    prompt_tokens: u64,
    completion_tokens: u64,
    turns: u64,
}

/// Selectable models: gateway models first, then every website site
/// with its dispatchability, so fail-closed sites are visible but
/// labelled instead of silently missing.
fn repl_models(cfg: &Config) -> Vec<Value> {
    let gw = Gateway::new(cfg.clone());
    let mut rows: Vec<Value> = gw.models()["data"].as_array().cloned()
        .unwrap_or_default().iter().map(|m| json!({
            "id": m["id"], "kind": "gateway",
            "owned_by": m["owned_by"], "selectable": true,
        })).collect();
    if let Some(sites) = unified_website::website_gateway_catalog()["data"].as_array() {
        for s in sites {
            rows.push(json!({
                "id": s["id"], "kind": "website", "site": s["site"],
                "selectable": s["dispatchable"],
                "fail_closed": s["fail_closed"],
                "note": s["note"],
            }));
        }
    }
    rows
}

/// Resolve a `/model` argument (id or 1-based number) to a selectable
/// model id, or an honest refusal naming why not.
fn repl_select_model(cfg: &Config, arg: &str) -> Result<String, String> {
    let rows = repl_models(cfg);
    let row = if let Ok(n) = arg.parse::<usize>() {
        if n == 0 || n > rows.len() {
            return Err(format!("model number {n} is out of range (1..={})", rows.len()));
        }
        rows[n - 1].clone()
    } else {
        match rows.iter().find(|r| r["id"].as_str() == Some(arg)) {
            Some(r) => r.clone(),
            // A gateway model not in the catalogue may still be served
            // by a provider wildcard; let the gateway judge it. A
            // website: id that is not a known site is a usage error.
            None if arg.starts_with("website:") => {
                return Err(format!("unknown website site in {arg:?}; try /models"));
            }
            None => return Ok(arg.to_string()),
        }
    };
    if row["selectable"].as_bool() == Some(true) {
        Ok(row["id"].as_str().unwrap_or_default().to_string())
    } else {
        let fc = &row["fail_closed"];
        Err(format!(
            "{} is fail-closed ({}: {}); model not changed",
            row["id"].as_str().unwrap_or("?"),
            fc["code"].as_str().unwrap_or("FAIL_CLOSED"),
            fc["reason"].as_str().unwrap_or(row["note"].as_str().unwrap_or(""))))
    }
}

fn repl_history_json(state: &ReplState) -> Value {
    json!({
        "model": state.model,
        "system": state.system,
        "messages": state.history.iter()
            .map(|(r, t)| json!({"role": r, "text": t})).collect::<Vec<_>>(),
    })
}

fn repl_save_history(state: &ReplState, path: &str) -> Result<(), String> {
    let text = serde_json::to_string_pretty(&repl_history_json(state))
        .map_err(|e| e.to_string())?;
    // Atomic replace via a sibling temp file, owner-only on Unix:
    // a chat history is the user's words, treat it like the store.
    let tmp = format!(
        "{path}.tmp-{}-{}",
        std::process::id(),
        crate::next_tmp_seq()
    );
    std::fs::write(&tmp, text).map_err(|e| format!("cannot write {path}: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp,
            std::fs::Permissions::from_mode(0o600));
    }
    crate::rename_replace(
        std::path::Path::new(&tmp),
        std::path::Path::new(path),
    )
    .map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("cannot write {path}: {e}")
    })
}

fn repl_load_history(state: &mut ReplState, path: &str) -> Result<usize, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read {path}: {e}"))?;
    if text.len() > 16 * 1024 * 1024 {
        return Err(format!("{path} is too large; refusing to load it"));
    }
    let v: Value = serde_json::from_str(&text)
        .map_err(|e| format!("{path} is not a repl history file: {e}"))?;
    let messages = v["messages"].as_array()
        .ok_or_else(|| format!("{path} has no \"messages\" array"))?;
    let mut history = Vec::new();
    for m in messages {
        let role = m["role"].as_str().unwrap_or("");
        let text = m["text"].as_str().unwrap_or("");
        if !matches!(role, "user" | "assistant") || text.is_empty() {
            return Err(format!("{path} contains an invalid message (role {role:?})"));
        }
        history.push((role.to_string(), text.to_string()));
    }
    if let Some(model) = v["model"].as_str().filter(|s| !s.is_empty()) {
        state.model = model.to_string();
    }
    state.system = v["system"].as_str().map(|s| s.to_string());
    let count = history.len();
    state.history = history;
    Ok(count)
}

fn repl_trim(state: &mut ReplState, max_history: usize) {
    while state.history.len() > max_history && state.history.len() >= 2 {
        state.history.drain(0..2);
    }
}

/// One gateway turn with full history. Streaming prints deltas as
/// they arrive; tool calls (either path) are activity on `err`.
/// Returns the assistant text to append to history.
#[allow(clippy::too_many_arguments)]
fn repl_gateway_turn(
    gw: &Gateway,
    cfg: &Config,
    state: &mut ReplState,
    temperature: Option<f64>,
    max_tokens: Option<u64>,
    as_json: bool,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> Result<String, String> {
    if state.stream {
        // Streaming path: history in the SSE request body. Tools are
        // not offered on this path (the gateway SSE shape carries
        // tool-call deltas, which we display but do not execute
        // mid-stream); /tools with /stream off runs the tool loop.
        let mut messages: Vec<Value> = Vec::new();
        if let Some(sys) = &state.system {
            messages.push(json!({"role": "system", "content": sys}));
        }
        for (role, text) in &state.history {
            messages.push(json!({"role": role, "content": text}));
        }
        let mut body = json!({
            "model": state.model, "messages": messages, "stream": true,
            "stream_options": {"include_usage": true},
        });
        if let Some(t) = temperature { body["temperature"] = json!(t); }
        if let Some(n) = max_tokens { body["max_tokens"] = json!(n); }
        let mut reply = String::new();
        let mut tool_names: Vec<String> = Vec::new();
        let mut head_sink = |_c: u16, _ct: &str, _h: &[(String, String)]|
            -> std::io::Result<()> { Ok(()) };
        let resp = {
            let mut frame_sink = |frame: &str| -> std::io::Result<()> {
                for line in frame.lines() {
                    let Some(data) = line.strip_prefix("data:") else { continue };
                    let data = data.trim();
                    if data.is_empty() || data == "[DONE]" { continue; }
                    if let Ok(v) = serde_json::from_str::<Value>(data) {
                        if let Some(delta) =
                            v["choices"][0]["delta"]["content"].as_str() {
                            if !delta.is_empty() {
                                reply.push_str(delta);
                                if as_json {
                                    writeln!(out, "{}", json!({
                                        "event": "delta", "text": delta}))?;
                                } else {
                                    write!(out, "{delta}")?;
                                }
                                out.flush()?;
                            }
                        }
                        if let Some(calls) =
                            v["choices"][0]["delta"]["tool_calls"].as_array() {
                            for c in calls {
                                if let Some(name) = c["function"]["name"].as_str() {
                                    if !tool_names.iter().any(|n| n == name) {
                                        tool_names.push(name.to_string());
                                        let _ = writeln!(err,
                                            "[tool] {name} (streamed; not executed on the streaming path)");
                                    }
                                }
                            }
                        }
                    }
                }
                Ok(())
            };
            gw.handle_streaming("openai", &body, None,
                                &mut head_sink, &mut frame_sink)
        };
        if resp.status >= 400 {
            let detail = resp.body.as_deref()
                .and_then(|b| serde_json::from_str::<Value>(b).ok())
                .and_then(|v| v["error"]["message"].as_str().map(|s| s.to_string()))
                .unwrap_or_else(|| format!("gateway returned HTTP {}", resp.status));
            return Err(detail);
        }
        if let Some(usage) = &resp.usage {
            state.prompt_tokens += usage.prompt_tokens as u64;
            state.completion_tokens += usage.completion_tokens as u64;
        }
        if !as_json { let _ = writeln!(out); }
        return Ok(reply);
    }
    // Buffered path with the read-only tool loop (bounded).
    let mut messages: Vec<NormMessage> = state.history.iter()
        .map(|(r, t)| NormMessage::text(r, t.clone())).collect();
    for _round in 0..4 {
        let req = ChatRequestFull {
            model: state.model.clone(),
            messages: messages.clone(),
            system: state.system.clone(),
            tools: if state.tools { repl_tool_defs() } else { Vec::new() },
            temperature,
            max_tokens,
            ..Default::default()
        };
        let outcome = gw.chat_full(&req).map_err(|e| e.message)?;
        state.prompt_tokens += outcome.usage.prompt_tokens as u64;
        state.completion_tokens += outcome.usage.completion_tokens as u64;
        if outcome.tool_calls.is_empty() || !state.tools {
            for call in &outcome.tool_calls {
                let _ = writeln!(err,
                    "[tool] {} (displayed only; enable /tools on to run read-only local tools)",
                    call.name);
            }
            return Ok(outcome.text);
        }
        let mut assistant = NormMessage::text("assistant", outcome.text.clone());
        assistant.tool_calls = outcome.tool_calls.clone();
        messages.push(assistant);
        for call in &outcome.tool_calls {
            let (result, is_error) = match run_local_tool(&call.name, &call.arguments, cfg) {
                Ok(v) => (v, false),
                Err(e) => (json!({"error": e}), true),
            };
            let text = result.to_string();
            let _ = writeln!(err, "[tool] {} -> {} ({} bytes)",
                call.name, if is_error { "refused/error" } else { "ok" }, text.len());
            if as_json {
                let _ = writeln!(out, "{}", json!({
                    "event": "tool", "name": call.name,
                    "ok": !is_error, "bytes": text.len()}));
            }
            let mut tool_msg = NormMessage::text("tool", text);
            tool_msg.tool_call_id = Some(call.id.clone());
            tool_msg.name = Some(call.name.clone());
            tool_msg.is_error = is_error;
            messages.push(tool_msg);
        }
    }
    Err("tool loop exceeded 4 rounds; stopping this turn".into())
}

/// Website turn: only the latest user message goes to the site's one
/// tab (the site keeps its own conversation); history stays local.
/// Fail-closed sites were already refused at selection time, and
/// `website_chat` re-checks the gate before any transport contact.
fn repl_website_turn(state: &ReplState, debug_port: u16) -> Result<String, String> {
    let site = state.model.strip_prefix("website:")
        .ok_or("not a website model")?;
    let prompt = state.history.iter().rev()
        .find(|(r, _)| r == "user").map(|(_, t)| t.clone())
        .ok_or("no user message to send")?;
    let prompt = match &state.system {
        Some(sys) if state.turns == 0 => format!("{sys}\n\n{prompt}"),
        _ => prompt,
    };
    unified_website::website_chat(site, &prompt, None, debug_port)
}

/// The REPL loop over any line source, so tests drive it with a
/// scripted stdin and assert on captured output. Exit 0 on /exit or
/// EOF; a failed turn is reported and the session continues.
#[allow(clippy::too_many_arguments)]
fn repl_run(
    cfg: Config,
    mut state: ReplState,
    temperature: Option<f64>,
    max_tokens: Option<u64>,
    max_history: usize,
    debug_port: u16,
    as_json: bool,
    history_file: Option<String>,
    input: &mut dyn std::io::BufRead,
    out: &mut dyn Write,
    err: &mut dyn Write,
    interactive: bool,
) -> i32 {
    let gw = Gateway::new(cfg.clone());
    if as_json {
        let _ = writeln!(out, "{}", json!({
            "event": "ready", "model": state.model,
            "stream": state.stream, "tools": state.tools,
            "history_messages": state.history.len(),
        }));
    } else {
        let _ = writeln!(err,
            "unified repl v0.1 — model {} (stream {}, tools {}). /help for commands, /exit to leave.",
            state.model,
            if state.stream { "on" } else { "off" },
            if state.tools { "on" } else { "off" });
    }
    loop {
        if interactive && !as_json {
            let _ = write!(err, "you> ");
            let _ = err.flush();
        }
        let mut line = String::new();
        match input.read_line(&mut line) {
            Ok(0) => break, // EOF
            Ok(_) => {}
            Err(e) => {
                let _ = writeln!(err, "repl: cannot read input: {e}");
                return 1;
            }
        }
        let line = line.trim().to_string();
        if line.is_empty() {
            continue;
        }
        if let Some(slash) = line.strip_prefix('/') {
            let (cmd, rest) = match slash.split_once(char::is_whitespace) {
                Some((c, r)) => (c, r.trim()),
                None => (slash, ""),
            };
            match cmd {
                "exit" | "quit" => break,
                "help" => { let _ = writeln!(out, "{REPL_HELP}"); }
                "models" => {
                    let rows = repl_models(&cfg);
                    if as_json {
                        let _ = writeln!(out, "{}", json!({
                            "event": "models", "current": state.model,
                            "models": rows}));
                    } else {
                        for (i, r) in rows.iter().enumerate() {
                            let mark = if r["id"].as_str() == Some(&state.model) {
                                "*" } else { " " };
                            let label = if r["selectable"].as_bool() == Some(true) {
                                String::new()
                            } else {
                                format!("  [fail-closed: {}]",
                                    r["fail_closed"]["code"].as_str().unwrap_or("?"))
                            };
                            let _ = writeln!(out, "{mark} {:>2}. {}{label}",
                                i + 1, r["id"].as_str().unwrap_or("?"));
                        }
                    }
                }
                "model" => {
                    if rest.is_empty() {
                        let _ = writeln!(out, "model: {}", state.model);
                    } else {
                        match repl_select_model(&cfg, rest) {
                            Ok(id) => {
                                state.model = id;
                                let _ = writeln!(out, "model: {}", state.model);
                            }
                            Err(e) => { let _ = writeln!(err, "repl: {e}"); }
                        }
                    }
                }
                "system" => {
                    if rest.is_empty() {
                        let _ = writeln!(out, "system: {}",
                            state.system.as_deref().unwrap_or("(none)"));
                    } else if rest == "clear" {
                        state.system = None;
                        let _ = writeln!(out, "system: (none)");
                    } else {
                        state.system = Some(rest.to_string());
                        let _ = writeln!(out, "system set ({} chars)", rest.len());
                    }
                }
                "history" => {
                    if as_json {
                        let _ = writeln!(out, "{}", json!({
                            "event": "history",
                            "history": repl_history_json(&state)}));
                    } else if state.history.is_empty() {
                        let _ = writeln!(out, "(no history yet)");
                    } else {
                        for (role, text) in &state.history {
                            let _ = writeln!(out, "{role}: {text}");
                        }
                    }
                }
                "new" => {
                    state.history.clear();
                    state.turns = 0;
                    let _ = writeln!(out, "new conversation (history cleared)");
                }
                "save" => {
                    if rest.is_empty() {
                        let _ = writeln!(err, "repl: usage: /save FILE");
                    } else {
                        match repl_save_history(&state, rest) {
                            Ok(()) => { let _ = writeln!(out,
                                "saved {} message(s) to {rest}", state.history.len()); }
                            Err(e) => { let _ = writeln!(err, "repl: {e}"); }
                        }
                    }
                }
                "load" => {
                    if rest.is_empty() {
                        let _ = writeln!(err, "repl: usage: /load FILE");
                    } else {
                        match repl_load_history(&mut state, rest) {
                            Ok(n) => { let _ = writeln!(out,
                                "loaded {n} message(s); model {}", state.model); }
                            Err(e) => { let _ = writeln!(err, "repl: {e}"); }
                        }
                    }
                }
                "stream" | "tools" => {
                    let target = if cmd == "stream" {
                        &mut state.stream } else { &mut state.tools };
                    match rest {
                        "on" => *target = true,
                        "off" => *target = false,
                        "" => {}
                        other => {
                            let _ = writeln!(err,
                                "repl: /{cmd} expects on|off, got {other:?}");
                            continue;
                        }
                    }
                    let _ = writeln!(out, "{cmd}: {}",
                        if *target { "on" } else { "off" });
                }
                "tool" => {
                    let (name, arg_text) = match rest.split_once(char::is_whitespace) {
                        Some((n, a)) => (n, a.trim()),
                        None => (rest, "{}"),
                    };
                    if name.is_empty() {
                        let _ = writeln!(err,
                            "repl: usage: /tool NAME {{json}} (allowlist: {})",
                            REPL_TOOL_NAMES.join(", "));
                        continue;
                    }
                    let tool_args: Value = match serde_json::from_str(arg_text) {
                        Ok(v) => v,
                        Err(e) => {
                            let _ = writeln!(err,
                                "repl: /tool arguments are not valid JSON: {e}");
                            continue;
                        }
                    };
                    let _ = writeln!(err, "[tool] {name} (manual)");
                    match run_local_tool(name, &tool_args, &cfg) {
                        Ok(v) => {
                            let _ = writeln!(err, "[tool] {name} -> ok");
                            let _ = writeln!(out, "{}",
                                serde_json::to_string_pretty(&v).unwrap_or_default());
                        }
                        Err(e) => {
                            let _ = writeln!(err, "[tool] {name} -> refused/error");
                            let _ = writeln!(err, "repl: {e}");
                        }
                    }
                }
                "usage" => {
                    let v = json!({
                        "turns": state.turns,
                        "prompt_tokens": state.prompt_tokens,
                        "completion_tokens": state.completion_tokens,
                        "history_messages": state.history.len(),
                        "model": state.model,
                    });
                    if as_json {
                        let _ = writeln!(out, "{}", json!({
                            "event": "usage", "usage": v}));
                    } else {
                        let _ = writeln!(out,
                            "turns {} · prompt tokens {} · completion tokens {} · history {} message(s)",
                            state.turns, state.prompt_tokens,
                            state.completion_tokens, state.history.len());
                    }
                }
                other => {
                    let _ = writeln!(err,
                        "repl: unknown slash command /{other} (try /help)");
                }
            }
            continue;
        }
        // Normal turn.
        state.history.push(("user".into(), line));
        repl_trim(&mut state, max_history);
        let result = if state.model.starts_with("website:") {
            repl_website_turn(&state, debug_port)
        } else {
            repl_gateway_turn(&gw, &cfg, &mut state, temperature,
                              max_tokens, as_json, out, err)
        };
        match result {
            Ok(reply) => {
                state.turns += 1;
                if as_json {
                    let _ = writeln!(out, "{}", json!({
                        "event": "assistant", "model": state.model,
                        "text": reply,
                        "usage": {
                            "prompt_tokens": state.prompt_tokens,
                            "completion_tokens": state.completion_tokens,
                        }}));
                } else if !state.stream || state.model.starts_with("website:") {
                    let _ = writeln!(out, "[{}] {reply}", state.model);
                }
                state.history.push(("assistant".into(), reply));
                repl_trim(&mut state, max_history);
                if let Some(path) = &history_file {
                    if let Err(e) = repl_save_history(&state, path) {
                        let _ = writeln!(err, "repl: {e}");
                    }
                }
            }
            Err(e) => {
                // The failed user turn stays in history (the user can
                // retry with /model or re-send); say so honestly.
                if as_json {
                    let _ = writeln!(out, "{}", json!({
                        "event": "error", "model": state.model,
                        "error": e}));
                } else {
                    let _ = writeln!(err, "repl: turn failed: {e}");
                }
            }
        }
        let _ = out.flush();
    }
    if let Some(path) = &history_file {
        if let Err(e) = repl_save_history(&state, path) {
            let _ = writeln!(err, "repl: {e}");
            return 1;
        }
    }
    0
}

pub(crate) fn repl_cli(cfg: Config, args: &[String]) -> i32 {
    let tail = tail_args(args);
    let opts = match parse_opts(&tail,
        &["model", "system", "temperature", "max-tokens",
          "history-file", "max-history", "debug-port"],
        &["stream", "json", "tools", "help"]) {
        Ok(o) => o,
        Err(e) => return usage_err("repl", &e, REPL_HELP),
    };
    if opts.has("help") {
        println!("{REPL_HELP}");
        return 0;
    }
    if !opts.pos.is_empty() {
        return usage_err("repl",
            "unexpected argument (type messages inside the session)", REPL_HELP);
    }
    let temperature = match opts.get("temperature") {
        Some(v) => match v.parse::<f64>() {
            Ok(t) if (0.0..=2.0).contains(&t) => Some(t),
            _ => return usage_err("repl",
                &format!("--temperature must be a number in 0..=2, got {v:?}"),
                REPL_HELP),
        },
        None => None,
    };
    let parse_pos = |name: &str| -> Result<Option<u64>, i32> {
        match opts.get(name) {
            Some(v) => v.parse::<u64>().ok().filter(|n| *n > 0)
                .map(Some)
                .ok_or_else(|| usage_err("repl",
                    &format!("--{name} must be a positive integer, got {v:?}"),
                    REPL_HELP)),
            None => Ok(None),
        }
    };
    let max_tokens = match parse_pos("max-tokens") { Ok(v) => v, Err(c) => return c };
    let max_history = match parse_pos("max-history") {
        Ok(v) => v.unwrap_or(50) as usize, Err(c) => return c };
    // Same 1..=65535 rule as `chat --debug-port`: `as u16` silently
    // truncated e.g. 70000 to 4464 and connected to the wrong port.
    let debug_port = match opts.get("debug-port") {
        Some(v) => match v.parse::<u16>() {
            Ok(n) if n != 0 => n,
            _ => return usage_err("repl",
                &format!("--debug-port must be 1..=65535, got {v:?}"),
                REPL_HELP),
        },
        None => 9222,
    };
    let mut state = ReplState {
        model: default_model(&cfg),
        system: opts.get("system").map(|s| s.to_string()),
        stream: opts.has("stream"),
        tools: opts.has("tools"),
        ..Default::default()
    };
    if let Some(path) = opts.get("history-file") {
        if std::path::Path::new(path).exists() {
            if let Err(e) = repl_load_history(&mut state, path) {
                eprintln!("repl: {e}");
                return 1;
            }
        }
    }
    if let Some(model) = opts.get("model") {
        match repl_select_model(&cfg, model) {
            Ok(id) => state.model = id,
            Err(e) => {
                eprintln!("repl: {e}");
                return 1;
            }
        }
    }
    use std::io::IsTerminal;
    let interactive = std::io::stdin().is_terminal();
    let stdin = std::io::stdin();
    let mut input = std::io::BufReader::new(stdin.lock());
    let stdout = std::io::stdout();
    let stderr = std::io::stderr();
    let mut out = stdout.lock();
    let mut err = stderr.lock();
    repl_run(cfg, state, temperature, max_tokens, max_history, debug_port,
             opts.has("json"), opts.get("history-file").map(|s| s.to_string()),
             &mut input, &mut out, &mut err, interactive)
}

// --- studio (Ali Studio media) -----------------------------------------------

pub(crate) const STUDIO_HELP: &str = "\
unified studio tools [--json] [--limit=N]
unified studio search <query...> [--json]
unified studio describe <tool> [--json]
unified studio doctor [--json]
unified studio call <tool> [json-args] [--args-file=FILE] [--args-stdin] [--json]
  Ali Studio native media catalogue and dispatch, in-process.
  call arguments: inline JSON, --args-file, or --args-stdin (exactly
  one source; --args-stdin avoids shell quoting problems).";

pub(crate) fn studio_cli(args: &[String]) -> i32 {
    let tail = tail_args(args);
    let sub = tail.first().map(|s| s.as_str()).unwrap_or("tools");
    if matches!(sub, "help" | "--help" | "-h") {
        println!("{STUDIO_HELP}");
        return 0;
    }
    let rest: Vec<String> = tail.iter().skip(1).cloned().collect();
    let opts = match parse_opts(&rest, &["limit", "args-file"],
                                &["json", "args-stdin", "help"]) {
        Ok(o) => o,
        Err(e) => return usage_err("studio", &e, STUDIO_HELP),
    };
    if opts.has("help") {
        println!("{STUDIO_HELP}");
        return 0;
    }
    let as_json = opts.has("json");
    match sub {
        "tools" => {
            let limit = match opts.get("limit") {
                Some(v) => match v.parse::<usize>() {
                    Ok(n) if n > 0 => Some(n),
                    _ => return usage_err("studio",
                        &format!("--limit must be a positive integer, got {v:?}"),
                        STUDIO_HELP),
                },
                None => None,
            };
            let names = unified_media::media_tool_names();
            let shown: Vec<&String> = names.iter()
                .take(limit.unwrap_or(usize::MAX)).collect();
            let v = json!({
                "count": names.len(),
                "dispatchable": unified_media::media_dispatchable_count(),
                "shown": shown.len(),
                "tools": shown,
            });
            emit(&v, as_json, |v| {
                let mut s = format!("{} media tools ({} dispatchable in-process)",
                    v["count"], v["dispatchable"]);
                if let Some(rows) = v["tools"].as_array() {
                    for r in rows {
                        s.push_str(&format!("\n{}", r.as_str().unwrap_or("?")));
                    }
                }
                s
            })
        }
        "search" => {
            if opts.pos.is_empty() {
                return usage_err("studio", "search needs a query", STUDIO_HELP);
            }
            let v = studio_search_json(&opts.pos.join(" "));
            emit(&v, as_json, |v| {
                let mut s = format!("{} tool(s) match {:?}", v["count"], v["query"]);
                if let Some(rows) = v["tools"].as_array() {
                    for r in rows {
                        s.push_str(&format!("\n{} — {}",
                            r["name"].as_str().unwrap_or("?"),
                            r["description"].as_str().unwrap_or("")));
                    }
                }
                s
            })
        }
        "describe" => {
            let Some(tool) = opts.pos.first() else {
                return usage_err("studio", "describe needs a tool name", STUDIO_HELP);
            };
            match studio_describe_json(tool) {
                Some(v) => emit(&v, as_json, |v| format!(
                    "{}\n{}\ninput schema:\n{}",
                    v["name"].as_str().unwrap_or("?"),
                    v["description"].as_str().unwrap_or(""),
                    serde_json::to_string_pretty(&v["inputSchema"])
                        .unwrap_or_else(|_| "{}".into()))),
                None => {
                    eprintln!("studio: no such tool: {tool} (try: unified studio search {tool})");
                    1
                }
            }
        }
        "doctor" => {
            let v = unified_media::media_doctor();
            emit(&v, as_json, |v| {
                let mut s = format!("media: {} tools, {} dispatchable, ffmpeg {}, yt-dlp {}",
                    v["tool_count"], v["dispatchable_count"],
                    if v["ffmpeg_present"].as_bool().unwrap_or(false) { "present" } else { "absent" },
                    if v["yt_dlp_present"].as_bool().unwrap_or(false) { "present" } else { "absent" });
                if let Some(lines) = v["doctor"].as_array() {
                    for l in lines {
                        if let Some(t) = l.as_str() {
                            s.push_str(&format!("\n{t}"));
                        }
                    }
                }
                s
            })
        }
        "call" => {
            let Some(tool) = opts.pos.first().cloned() else {
                return usage_err("studio", "call needs a tool name", STUDIO_HELP);
            };
            let sources = usize::from(opts.pos.len() > 1)
                + usize::from(opts.get("args-file").is_some())
                + usize::from(opts.has("args-stdin"));
            if sources > 1 {
                return usage_err("studio",
                    "give call arguments once: inline JSON, --args-file, or --args-stdin",
                    STUDIO_HELP);
            }
            let arg_text = if let Some(path) = opts.get("args-file") {
                match read_input_file(path, MAX_STUDIO_ARGS_FILE_BYTES,
                                      "studio args file") {
                    Ok(t) => t,
                    Err(e) => {
                        eprintln!("studio: {e}");
                        return 1;
                    }
                }
            } else if opts.has("args-stdin") {
                match read_stdin_text() {
                    Ok(t) => t,
                    Err(e) => return usage_err("studio", &e, STUDIO_HELP),
                }
            } else {
                opts.pos.get(1).cloned().unwrap_or_else(|| "{}".into())
            };
            let tool_args: Value = match serde_json::from_str(&arg_text) {
                Ok(v) => v,
                Err(e) => return usage_err("studio",
                    &format!("call arguments are not valid JSON: {e}"), STUDIO_HELP),
            };
            match unified_media::dispatch_media_tool(&tool, &tool_args) {
                Ok(v) => emit(&v, as_json,
                    |v| serde_json::to_string_pretty(v).unwrap_or_default()),
                Err(v) => {
                    // Structured refusal is data, printed either way;
                    // exit 1 marks the failure for scripts.
                    if as_json {
                        print_json(&v);
                    } else {
                        eprintln!("studio call failed: {}",
                            v["error"]["message"].as_str()
                                .unwrap_or("tool refused"));
                        println!("{}", serde_json::to_string_pretty(&v)
                            .unwrap_or_default());
                    }
                    1
                }
            }
        }
        other => usage_err("studio",
            &format!("unknown studio command: {other}"), STUDIO_HELP),
    }
}

// --- news --------------------------------------------------------------------

pub(crate) const NEWS_HELP: &str = "\
unified news parse <file|-> [--source=NAME] [--limit=N] [--ingest] [--json]
unified news search <query...> [--file=<feed.xml>] [--limit=N] [--json]
unified news fetch <url> [--limit=N] [--no-ingest] [--json]
unified news ingest <url|file> [--source=NAME] [--json]
unified news feeds [--opml=FILE] [--json]
unified news bundled [--json] [--out=FILE.opml]
unified news classify <title...> [--summary=TEXT] [--json]
unified news opml-import <file> [--json]
unified news opml-export <file.opml> [--out=FILE]
  Feed fetch is SSRF-guarded by the news crate; parse/search/opml
  work fully offline on local files or stdin.";

fn news_items_json(items: &[unified_news::NewsItem], limit: Option<usize>) -> Value {
    let shown: Vec<Value> = items.iter()
        .take(limit.unwrap_or(usize::MAX))
        .map(|i| serde_json::to_value(i).unwrap_or(Value::Null)).collect();
    json!({"count": items.len(), "shown": shown.len(), "items": shown})
}

fn news_human(v: &Value) -> String {
    let mut s = format!("{} item(s)", v["count"]);
    if let Some(rows) = v["items"].as_array() {
        for r in rows {
            s.push_str(&format!("\n[{}] {}\n  {}",
                r["category"].as_str().unwrap_or("?"),
                r["title"].as_str().unwrap_or("?"),
                r["link"].as_str().unwrap_or("")));
        }
    }
    s
}

fn news_ingest_xml(data_dir: &str, xml: &str, source: &str, as_json: bool)
    -> i32
{
    let store_path = std::path::Path::new(data_dir).join("news.jsonl");
    let meta = unified_news::store::FeedMeta {
        source_name: source.to_string(),
        feed_url: source.to_string(),
        ..Default::default()
    };
    match unified_news::pipeline::ingest_xml_to_store_path(
        &store_path, xml, &meta)
    {
        Ok(detailed) => {
            let v = json!({
                "ok": true, "ingested": true, "source": source,
                "format": detailed.format,
                "items": detailed.item_count,
                "report": serde_json::to_value(&detailed.report)
                    .unwrap_or(json!({})),
                "store": store_path.display().to_string(),
            });
            emit(&v, as_json, |v| format!(
                "ingested {} item(s) from {}: {} inserted",
                v["items"], v["source"].as_str().unwrap_or("?"),
                v["report"]["inserted"]))
        }
        Err(e) => { eprintln!("news: ingest failed: {e}"); 1 }
    }
}

pub(crate) fn news_cli(cfg: Config, args: &[String], data_dir: &str) -> i32 {
    let tail = tail_args(args);
    let sub = tail.first().map(|s| s.as_str()).unwrap_or("feeds");
    if matches!(sub, "help" | "--help" | "-h") {
        println!("{NEWS_HELP}");
        return 0;
    }
    let rest: Vec<String> = tail.iter().skip(1).cloned().collect();
    let opts = match parse_opts(&rest,
        &["source", "limit", "file", "summary", "opml", "out"],
        &["json", "help", "ingest", "no-ingest"]) {
        Ok(o) => o,
        Err(e) => return usage_err("news", &e, NEWS_HELP),
    };
    if opts.has("help") {
        println!("{NEWS_HELP}");
        return 0;
    }
    let as_json = opts.has("json");
    let limit = match opts.get("limit") {
        Some(v) => match v.parse::<usize>() {
            Ok(n) if n > 0 => Some(n),
            _ => return usage_err("news",
                &format!("--limit must be a positive integer, got {v:?}"), NEWS_HELP),
        },
        None => None,
    };
    let read_input = |path: &str| -> Result<String, String> {
        if path == "-" {
            read_stdin_text()
        } else {
            read_input_file(path, MAX_NEWS_INPUT_FILE_BYTES, "news input file")
        }
    };
    match sub {
        "parse" => {
            let Some(path) = opts.pos.first() else {
                return usage_err("news", "parse needs a file (or - for stdin)", NEWS_HELP);
            };
            match read_input(path) {
                Ok(xml) => {
                    let source = opts.get("source").unwrap_or(path);
                    if opts.has("ingest") {
                        return news_ingest_xml(data_dir, &xml, source, as_json);
                    }
                    let items = unified_news::parse_feed(&xml, source);
                    emit(&news_items_json(&items, limit), as_json, news_human)
                }
                Err(e) => { eprintln!("news: {e}"); 1 }
            }
        }
        "search" => {
            if opts.pos.is_empty() {
                return usage_err("news", "search needs a query", NEWS_HELP);
            }
            let Some(path) = opts.get("file") else {
                // No --file: search the ingested local store (the
                // same news.jsonl the reader/API surfaces read).
                let query = opts.pos.join(" ");
                if query.chars().count() > 200 {
                    return usage_err("news",
                        "search query must be at most 200 characters",
                        NEWS_HELP);
                }
                let store_path = std::path::Path::new(data_dir)
                    .join("news.jsonl");
                let db = match unified_news::store::NewsDb::open(&store_path) {
                    Ok(db) => db,
                    Err(e) => { eprintln!("news: store unavailable: {e}"); return 1; }
                };
                let tokens: Vec<String> = query.split_whitespace()
                    .map(|t| t.to_ascii_lowercase()).collect();
                let mut hits: Vec<Value> = db.articles.iter()
                    .filter(|a| a.is_public())
                    .filter(|a| tokens.iter().all(|t| {
                        a.title.to_ascii_lowercase().contains(t)
                            || a.summary.to_ascii_lowercase().contains(t)
                            || a.source_name.to_ascii_lowercase().contains(t)
                    }))
                    .map(|a| unified_news::api::article_json(&db, a))
                    .collect();
                let total = hits.len();
                hits.truncate(limit.unwrap_or(50).min(200));
                let v = json!({"query": query, "count": total,
                               "shown": hits.len(), "items": hits,
                               "store": "news.jsonl"});
                return emit(&v, as_json, news_human);
            };
            match read_input(path) {
                Ok(xml) => {
                    let mut store = unified_news::NewsStore::default();
                    store.ingest(unified_news::parse_feed(&xml, path));
                    let query = opts.pos.join(" ");
                    let hits: Vec<unified_news::NewsItem> = store.search(&query)
                        .into_iter().cloned().collect();
                    let mut v = news_items_json(&hits, limit);
                    v["query"] = json!(query);
                    emit(&v, as_json, news_human)
                }
                Err(e) => { eprintln!("news: {e}"); 1 }
            }
        }
        "fetch" | "ingest" => {
            let Some(target) = opts.pos.first() else {
                return usage_err("news", "fetch/ingest needs a feed URL (or a local file for ingest)", NEWS_HELP);
            };
            // Local file ingest: parse + store, no network.
            if sub == "ingest"
                && !target.starts_with("http://")
                && !target.starts_with("https://")
            {
                return match read_input(target) {
                    Ok(xml) => news_ingest_xml(
                        data_dir, &xml,
                        opts.get("source").unwrap_or(target), as_json),
                    Err(e) => { eprintln!("news: {e}"); 1 }
                };
            }
            if opts.has("no-ingest") && sub == "fetch" {
                return match unified_news::fetch_feed(target) {
                    Ok(items) => emit(&news_items_json(&items, limit),
                                       as_json, news_human),
                    Err(e) => { eprintln!("news: fetch failed: {e}"); 1 }
                };
            }
            // Default: fetch AND ingest into the local store, so
            // reader/API surfaces see it (wave 21: fetch used to
            // succeed without populating anything).
            let store_path = std::path::Path::new(data_dir).join("news.jsonl");
            let meta = unified_news::store::FeedMeta {
                source_name: opts.get("source").unwrap_or(target).to_string(),
                feed_url: target.clone(),
                ..Default::default()
            };
            match unified_news::pipeline::ingest_url_to_store_path(
                &store_path, target, &meta,
                &unified_news::fetch::FetchOptions::default())
            {
                Ok(result) => {
                    let v = json!({
                        "ok": true, "ingested": true,
                        "feed_url": result.feed_url,
                        "status": result.status,
                        "not_modified": result.not_modified,
                        "warning": result.warning,
                        "report": serde_json::to_value(&result.report)
                            .unwrap_or(json!({})),
                        "store": store_path.display().to_string(),
                    });
                    emit(&v, as_json, |v| format!(
                        "ingested {}: {} inserted, {} duplicate(s), {} rejected",
                        v["feed_url"].as_str().unwrap_or("?"),
                        v["report"]["inserted"], v["report"]["duplicates_url"],
                        v["report"]["rejected"]))
                }
                Err(e) => { eprintln!("news: ingest failed: {e}"); 1 }
            }
        }
        "feeds" => {
            let mut pack_feeds: Vec<Value> = Vec::new();
            let mut pack_title = Value::Null;
            if let Some(path) = opts.get("opml") {
                match read_input(path) {
                    Ok(xml) => {
                        let pack = unified_news::opml::parse_opml(&xml);
                        pack_title = json!(pack.title);
                        pack_feeds = pack.feeds.iter()
                            .map(|f| serde_json::to_value(f).unwrap_or(Value::Null))
                            .collect();
                    }
                    Err(e) => { eprintln!("news: {e}"); return 1; }
                }
            }
            let bundled = unified_news::bundled::bundled_pack();
            let v = json!({
                "configured_feeds": cfg.news_feeds,
                "configured_count": cfg.news_feeds.len(),
                "opml_title": pack_title,
                "opml_feeds": pack_feeds,
                "opml_count": pack_feeds.len(),
                "bundled_title": bundled.title,
                "bundled_count": bundled.feeds.len(),
                "bundled_feeds": bundled.feeds,
            });
            emit(&v, as_json, |v| {
                let mut s = format!("{} configured feed(s)",
                    v["configured_count"]);
                if let Some(rows) = v["configured_feeds"].as_array() {
                    for r in rows {
                        s.push_str(&format!("\n{}", r.as_str().unwrap_or("?")));
                    }
                }
                if v["opml_count"].as_u64().unwrap_or(0) > 0 {
                    s.push_str(&format!("\n{} feed(s) in OPML pack {:?}",
                        v["opml_count"], v["opml_title"]));
                }
                s.push_str(&format!("\n{} bundled feed(s) (unified news bundled)",
                    v["bundled_count"]));
                s
            })
        }
        "bundled" => {
            // Wave-15 bundled starter pack (7 live-verified sources):
            // list it, or export it as OPML with --out for editing.
            let pack = unified_news::bundled::bundled_pack();
            if let Some(out) = opts.get("out") {
                let text = pack.to_opml();
                return match std::fs::write(out, &text) {
                    Ok(()) => emit(&json!({
                        "exported": true, "out": out,
                        "feeds": pack.feeds.len(), "bytes": text.len(),
                    }), as_json, |v| format!(
                        "exported {} bundled feed(s) to {} ({} bytes)",
                        v["feeds"], v["out"].as_str().unwrap_or("?"),
                        v["bytes"])),
                    Err(e) => {
                        eprintln!("news: cannot write {out}: {e}");
                        1
                    }
                };
            }
            let v = json!({
                "title": pack.title,
                "count": pack.feeds.len(),
                "feeds": pack.feeds,
            });
            emit(&v, as_json, |v| {
                let mut s = format!("Bundled pack {:?}: {} feed(s)",
                    v["title"], v["count"]);
                if let Some(rows) = v["feeds"].as_array() {
                    for r in rows {
                        s.push_str(&format!("\n{} [{}] — {}",
                            r["title"].as_str().unwrap_or("?"),
                            r["language"].as_str().unwrap_or("?"),
                            r["xml_url"].as_str().unwrap_or("")));
                    }
                }
                s
            })
        }
        "classify" => {
            if opts.pos.is_empty() {
                return usage_err("news", "classify needs a title", NEWS_HELP);
            }
            let title = opts.pos.join(" ");
            let v = json!({
                "title": title,
                "category": unified_news::classify(
                    &title, opts.get("summary").unwrap_or("")),
            });
            emit(&v, as_json, |v| format!("{} -> {}",
                v["title"].as_str().unwrap_or("?"),
                v["category"].as_str().unwrap_or("?")))
        }
        "opml-import" => {
            let Some(path) = opts.pos.first() else {
                return usage_err("news", "opml-import needs a file", NEWS_HELP);
            };
            match read_input(path) {
                Ok(xml) => {
                    let pack = unified_news::opml::parse_opml(&xml);
                    let v = json!({
                        "title": pack.title,
                        "count": pack.feeds.len(),
                        "feeds": pack.feeds,
                    });
                    emit(&v, as_json, |v| {
                        let mut s = format!("OPML pack {:?}: {} feed(s)",
                            v["title"], v["count"]);
                        if let Some(rows) = v["feeds"].as_array() {
                            for r in rows {
                                s.push_str(&format!("\n{} — {}",
                                    r["title"].as_str().unwrap_or("?"),
                                    r["xml_url"].as_str().unwrap_or("")));
                            }
                        }
                        s
                    })
                }
                Err(e) => { eprintln!("news: {e}"); 1 }
            }
        }
        "opml-export" => {
            let Some(path) = opts.pos.first() else {
                return usage_err("news", "opml-export needs an OPML file", NEWS_HELP);
            };
            match read_input(path) {
                Ok(xml) => {
                    let pack = unified_news::opml::parse_opml(&xml);
                    let text = pack.to_opml();
                    match opts.get("out") {
                        Some(out) => match std::fs::write(out, &text) {
                            Ok(()) => {
                                let v = json!({
                                    "exported": true, "out": out,
                                    "feeds": pack.feeds.len(),
                                    "bytes": text.len(),
                                });
                                emit(&v, as_json, |v| format!(
                                    "exported {} feed(s) to {} ({} bytes)",
                                    v["feeds"], v["out"].as_str().unwrap_or("?"),
                                    v["bytes"]))
                            }
                            Err(e) => {
                                eprintln!("news: cannot write {out}: {e}");
                                1
                            }
                        },
                        None => {
                            if as_json {
                                print_json(&json!({
                                    "feeds": pack.feeds.len(), "opml": text}));
                            } else {
                                print!("{text}");
                            }
                            0
                        }
                    }
                }
                Err(e) => { eprintln!("news: {e}"); 1 }
            }
        }
        other => usage_err("news",
            &format!("unknown news command: {other}"), NEWS_HELP),
    }
}

// --- scanner -----------------------------------------------------------------

pub(crate) const SCANNER_HELP: &str = "\
unified scanner scan <host> [--ports=80,443] [--json]
unified scanner audit <host> [--ports=80,443] [--no-dns] [--no-tls]
                [--no-http] [--timeout-ms=N] [--json]
unified scanner catalog [--category=headers|tls|dns|ports|cookies|watch]
                [--search=TEXT] [--json]
unified scanner checks [<check-id>] [--json]
unified scanner resolve <host> [--json]
unified scanner suite <host> [--ports=80,443] [--udp-ports=53,123]
                [--timing=0..5] [--url=https://host/] [--resolver=1.1.1.1]
                [--policy=loopback-only|private-network|named-host]
                [--no-discovery] [--no-http] [--no-dns] [--jarm]
                [--templates] [--subdomains=www,api]
                [--passive-subdomains] [--authorized]
unified scanner apk <file.apk>      APK static analysis (JSON only, offline;
                never executes or extracts; signatures not verified)
unified scanner registry [--json]   IANA protocol/service coverage (offline)
unified scanner options [--json]    options inventory + agent scenarios (offline)
  Suite output is one JSON schema. Only the explicitly named host is
  contacted; templates/subdomains require --authorized. Invalid
  ports are a usage error (exit 2), never silently dropped.";

fn parse_ports(raw: Option<&str>) -> Result<Vec<u16>, String> {
    let Some(raw) = raw else {
        return Ok(vec![80, 443, 8080, 8787]);
    };
    let mut ports = Vec::new();
    for part in raw.split(',') {
        match part.trim().parse::<u16>() {
            Ok(p) if p != 0 => ports.push(p),
            _ => return Err(format!(
                "invalid port {part:?} (expected 1..=65535)")),
        }
    }
    if ports.is_empty() || ports.len() > 1024 {
        return Err("expected 1..=1024 ports".into());
    }
    Ok(ports)
}

pub(crate) fn scanner_cli(args: &[String], bugs: &BugMonitor) -> i32 {
    let tail = tail_args(args);
    let sub = tail.first().map(|s| s.as_str()).unwrap_or("catalog");
    if matches!(sub, "help" | "--help" | "-h") {
        println!("{SCANNER_HELP}");
        return 0;
    }
    let rest: Vec<String> = tail.iter().skip(1).cloned().collect();
    let opts = match parse_opts(&rest,
        &["ports", "timeout-ms", "category", "search", "udp-ports",
          "timing", "url", "resolver", "policy", "subdomains"],
        &["json", "no-dns", "no-tls", "no-http", "help", "no-discovery",
          "jarm", "templates", "passive-subdomains", "authorized"]) {
        Ok(o) => o,
        Err(e) => return usage_err("scanner", &e, SCANNER_HELP),
    };
    if opts.has("help") {
        println!("{SCANNER_HELP}");
        return 0;
    }
    let as_json = opts.has("json");
    match sub {
        "scan" => {
            let Some(host) = opts.pos.first() else {
                return usage_err("scanner", "scan needs a host", SCANNER_HELP);
            };
            // Positional ports stay accepted for parity with `scan`.
            let ports_raw = opts.get("ports")
                .map(|s| s.to_string())
                .or_else(|| opts.pos.get(1).cloned());
            let ports = match parse_ports(ports_raw.as_deref()) {
                Ok(p) => p,
                Err(e) => return usage_err("scanner", &e, SCANNER_HELP),
            };
            match unified_scanner::scan_with_monitor(host, &ports, bugs) {
                Ok(report) => {
                    let v = serde_json::to_value(&report).unwrap_or(Value::Null);
                    emit(&v, as_json, |v| {
                        let mut s = format!("{} resolved {:?} confidence {:.2}",
                            v["host"].as_str().unwrap_or("?"),
                            v["resolved"], v["confidence"].as_f64().unwrap_or(0.0));
                        if let Some(rows) = v["ports"].as_array() {
                            for r in rows {
                                s.push_str(&format!("\n{} {} {}",
                                    r["port"],
                                    if r["open"].as_bool().unwrap_or(false) {
                                        "open" } else { "closed" },
                                    r["banner"].as_str().unwrap_or("")));
                            }
                        }
                        s
                    })
                }
                Err(e) => { eprintln!("scanner: scan failed: {e}"); 1 }
            }
        }
        "audit" => {
            let Some(host) = opts.pos.first() else {
                return usage_err("scanner", "audit needs a host", SCANNER_HELP);
            };
            let ports = match parse_ports(opts.get("ports")) {
                Ok(p) => p,
                Err(e) => return usage_err("scanner", &e, SCANNER_HELP),
            };
            let timeout_ms = match opts.get("timeout-ms") {
                Some(v) => match v.parse::<u64>() {
                    Ok(n) if (100..=30_000).contains(&n) => n,
                    _ => return usage_err("scanner",
                        &format!("--timeout-ms must be 100..=30000, got {v:?}"),
                        SCANNER_HELP),
                },
                None => 3000,
            };
            let options = unified_scanner::audit::AuditOptions {
                ports,
                timeout: std::time::Duration::from_millis(timeout_ms),
                do_dns: !opts.has("no-dns"),
                do_tls: !opts.has("no-tls"),
                do_http: !opts.has("no-http"),
                ..Default::default()
            };
            let audit = unified_scanner::audit::audit_host_with_monitor(
                host, &options, bugs);
            let findings = unified_scanner::catalog::findings_from_audit(&audit);
            let mut v = serde_json::to_value(&audit).unwrap_or(Value::Null);
            v["findings"] = serde_json::to_value(&findings).unwrap_or(Value::Null);
            v["risk_score"] = json!(unified_scanner::catalog::risk_score(&findings));
            emit(&v, as_json, |v| {
                let mut s = format!("audit {} — risk score {}, {} finding(s)",
                    v["host"].as_str().unwrap_or("?"), v["risk_score"],
                    v["findings"].as_array().map(|a| a.len()).unwrap_or(0));
                if let Some(rows) = v["summaries"].as_array() {
                    for r in rows {
                        if let Some(t) = r.as_str() {
                            s.push_str(&format!("\n{t}"));
                        }
                    }
                }
                s
            })
        }
        "catalog" => {
            if let Some(cat) = opts.get("category") {
                if !["headers", "tls", "dns", "ports", "cookies", "watch"]
                    .contains(&cat) {
                    return usage_err("scanner",
                        &format!("unknown category {cat:?}"), SCANNER_HELP);
                }
            }
            let v = scanner_catalog_json(opts.get("category"), opts.get("search"));
            emit(&v, as_json, |v| {
                let mut s = format!("{} scanner check(s)", v["count"]);
                if let Some(rows) = v["checks"].as_array() {
                    for r in rows {
                        s.push_str(&format!("\n[{}] {} — {}",
                            r["severity"].as_str().unwrap_or("?"),
                            r["id"].as_str().unwrap_or("?"),
                            r["title"].as_str().unwrap_or("")));
                    }
                }
                s
            })
        }
        "checks" => {
            match opts.pos.first() {
                None => {
                    // Category summary when no id is named.
                    let mut counts = serde_json::Map::new();
                    for cat in unified_scanner::catalog::Category::ALL {
                        counts.insert(cat.label_en().into(), json!(
                            unified_scanner::catalog::by_category(cat).len()));
                    }
                    let v = json!({
                        "total": unified_scanner::catalog::CATALOG.len(),
                        "by_category": counts,
                        "catalog_valid":
                            unified_scanner::catalog::validate_catalog().is_ok(),
                    });
                    emit(&v, as_json, |v| format!(
                        "{} scanner checks by category: {} (catalog valid: {})",
                        v["total"], v["by_category"], v["catalog_valid"]))
                }
                Some(id) => match unified_scanner::catalog::lookup(id) {
                    Some(c) => {
                        let v = json!({
                            "id": c.id, "category": c.category.label_en(),
                            "severity": c.default_severity.label_en(),
                            "base_confidence": c.base_confidence,
                            "title": c.title_en,
                            "remediation": c.remediation_en,
                            "mr_scanner_plugin": c.mr_scanner_plugin,
                        });
                        emit(&v, as_json, |v| format!(
                            "{} [{} / {}]\n{}\nfix: {}",
                            v["id"].as_str().unwrap_or("?"),
                            v["category"].as_str().unwrap_or("?"),
                            v["severity"].as_str().unwrap_or("?"),
                            v["title"].as_str().unwrap_or(""),
                            v["remediation"].as_str().unwrap_or("")))
                    }
                    None => {
                        eprintln!("scanner: no such check: {id} \
                                   (try: unified scanner catalog)");
                        1
                    }
                },
            }
        }
        "suite" => {
            let Some(host) = opts.pos.first() else {
                return usage_err("scanner", "suite needs a host", SCANNER_HELP);
            };
            let ports = match opts.get("ports") {
                Some(raw) => match parse_ports(Some(raw)) {
                    Ok(p) => p,
                    Err(e) => return usage_err("scanner", &e, SCANNER_HELP),
                },
                None => unified_scanner::suite::SuiteOptions::default().ports,
            };
            let udp_ports = match opts.get("udp-ports") {
                Some(raw) => match parse_ports(Some(raw)) {
                    Ok(p) => p,
                    Err(e) => return usage_err("scanner", &e, SCANNER_HELP),
                },
                None => unified_scanner::suite::SuiteOptions::default().udp_ports,
            };
            let timing_level = match opts.get("timing") {
                Some(v) => match v.parse::<u8>() {
                    Ok(n) if n <= 5 => n,
                    _ => return usage_err("scanner",
                        &format!("--timing must be 0..=5, got {v:?}"), SCANNER_HELP),
                },
                None => 3,
            };
            let policy = match opts.get("policy").unwrap_or("named-host") {
                "loopback-only" => unified_scanner::depth::TargetPolicy::LoopbackOnly,
                "private-network" => unified_scanner::depth::TargetPolicy::PrivateNetwork,
                "named-host" => unified_scanner::depth::TargetPolicy::NamedHost,
                other => return usage_err("scanner",
                    &format!("unknown --policy {other:?}"), SCANNER_HELP),
            };
            let options = unified_scanner::suite::SuiteOptions {
                policy,
                timing_level,
                ports,
                udp_ports,
                do_discovery: !opts.has("no-discovery"),
                do_http: !opts.has("no-http"),
                http_url: opts.get("url").map(|s| s.to_string()),
                do_jarm: opts.has("jarm"),
                do_dns: !opts.has("no-dns"),
                resolver: opts.get("resolver").unwrap_or("1.1.1.1").to_string(),
                subdomain_words: opts.get("subdomains")
                    .map(|raw| raw.split(',').map(|w| w.trim().to_string()).collect())
                    .unwrap_or_default(),
                passive_subdomains: opts.has("passive-subdomains"),
                do_templates: opts.has("templates"),
                authorized: opts.has("authorized"),
            };
            match unified_scanner::suite::run_suite(host, &options) {
                Ok(report) => {
                    // JSON is the single suite output schema.
                    match report.to_json() {
                        Ok(json) => { println!("{json}"); 0 }
                        Err(e) => { eprintln!("scanner: suite JSON failed: {e}"); 1 }
                    }
                }
                Err(e) => { eprintln!("scanner: suite failed: {e}"); 1 }
            }
        }
        "apk" => {
            let Some(path) = opts.pos.first() else {
                return usage_err("scanner", "apk needs a file path", SCANNER_HELP);
            };
            if opts.pos.len() > 1 {
                return usage_err("scanner", "apk takes exactly one file path", SCANNER_HELP);
            }
            // JSON is the single APK output schema (wave 20).
            match unified_scanner::apk::analyze_apk_path(std::path::Path::new(path)) {
                Ok(report) => match serde_json::to_string_pretty(&report) {
                    Ok(json) => { println!("{json}"); 0 }
                    Err(e) => { eprintln!("scanner: apk JSON failed: {e}"); 1 }
                },
                Err(e) => { eprintln!("scanner: apk analysis failed: {e}"); 1 }
            }
        }
        "registry" => {
            let v = json!({
                "coverage": unified_scanner::registry::registry_coverage(),
                "ip_protocols": unified_scanner::registry::all_ip_protocols(),
                "services_embedded": unified_scanner::registry::SERVICES.len(),
            });
            emit(&v, true, |v| v.to_string())
        }
        "options" => {
            let v = json!({
                "options": unified_scanner::suite::options_inventory(),
                "agent_scenarios": unified_scanner::suite::agent_tool_scenarios(),
                "templates": unified_scanner::suite::builtin_templates(),
                "passive_sources": unified_scanner::suite::passive_sources(),
            });
            emit(&v, true, |v| v.to_string())
        }
        "resolve" => {
            let Some(host) = opts.pos.first() else {
                return usage_err("scanner", "resolve needs a host", SCANNER_HELP);
            };
            match unified_scanner::resolve_with_monitor(host, bugs) {
                Ok(addrs) => {
                    let v = json!({"host": host, "addresses": addrs});
                    emit(&v, as_json, |v| format!("{} -> {}",
                        v["host"].as_str().unwrap_or("?"),
                        v["addresses"].as_array()
                            .map(|a| a.iter()
                                .filter_map(|x| x.as_str())
                                .collect::<Vec<_>>().join(", "))
                            .unwrap_or_default()))
                }
                Err(e) => { eprintln!("scanner: resolve failed: {e}"); 1 }
            }
        }
        other => usage_err("scanner",
            &format!("unknown scanner command: {other}"), SCANNER_HELP),
    }
}

// --- embed / memory / verify / templates --------------------------------------

pub(crate) const EMBED_HELP: &str = "\
unified embed [--model=MODEL] [--json] <text...>
  Embeddings through the gateway (text from arguments or stdin).
  Fails honestly (exit 1) when no embedding model is configured.";

pub(crate) fn embed_cli(cfg: Config, args: &[String]) -> i32 {
    let tail = tail_args(args);
    let opts = match parse_opts(&tail, &["model"], &["json", "help"]) {
        Ok(o) => o,
        Err(e) => return usage_err("embed", &e, EMBED_HELP),
    };
    if opts.has("help") {
        println!("{EMBED_HELP}");
        return 0;
    }
    let mut text = opts.pos.join(" ");
    if text.trim().is_empty() || text.trim() == "-" {
        match read_stdin_text() {
            Ok(t) => text = t,
            Err(e) => return usage_err("embed", &e, EMBED_HELP),
        }
    }
    if text.trim().is_empty() {
        return usage_err("embed", "no text given (arguments or stdin)", EMBED_HELP);
    }
    if opts.get("model").is_some_and(|m| m.trim().is_empty()) {
        return usage_err("embed", "--model must not be empty", EMBED_HELP);
    }
    let model = opts.get("model").map(|s| s.to_string())
        .unwrap_or_else(|| default_model(&cfg));
    let gw = Gateway::new(cfg);
    let resp = gw.embeddings(&json!({"model": model, "input": text}), None);
    let body: Value = serde_json::from_str(&resp.body)
        .unwrap_or_else(|_| json!({"raw": resp.body}));
    if resp.status >= 400 {
        if opts.has("json") {
            print_json(&body);
        } else {
            eprintln!("embed failed: {}",
                body["error"]["message"].as_str()
                    .unwrap_or("gateway refused the embedding request"));
        }
        return 1;
    }
    emit(&body, opts.has("json"), |v| {
        let dims = v["data"][0]["embedding"].as_array()
            .map(|a| a.len()).unwrap_or(0);
        format!("model {} — {} vector(s), {} dimensions",
            v["model"].as_str().unwrap_or("?"),
            v["data"].as_array().map(|a| a.len()).unwrap_or(0), dims)
    })
}

pub(crate) const MEMORY_HELP: &str = "\
unified memory remember [--category=NAME] [--source=NAME] [--json] <text...>
unified memory recall [--json] <query...>
unified memory list [--limit=N] [--json]
  Provenance memory in the data dir (append-only JSONL).";

pub(crate) fn memory_cli(args: &[String], data_dir: &str) -> i32 {
    let tail = tail_args(args);
    let sub = tail.first().map(|s| s.as_str()).unwrap_or("list");
    if matches!(sub, "help" | "--help" | "-h") {
        println!("{MEMORY_HELP}");
        return 0;
    }
    let rest: Vec<String> = tail.iter().skip(1).cloned().collect();
    let opts = match parse_opts(&rest, &["category", "source", "limit"],
                                &["json", "help"]) {
        Ok(o) => o,
        Err(e) => return usage_err("memory", &e, MEMORY_HELP),
    };
    if opts.has("help") {
        println!("{MEMORY_HELP}");
        return 0;
    }
    let as_json = opts.has("json");
    // Bug hunt 2026-12-26: flags/positionals that do nothing on the
    // chosen subcommand were silently ignored (remember --limit,
    // recall --category, list <query> listing everything anyway).
    let dead: &[&str] = match sub {
        "remember" => &["limit"],
        "recall" | "list" => &["category", "source"],
        _ => &[],
    };
    for name in dead {
        if opts.get(name).is_some() {
            return usage_err("memory",
                &format!("--{name} does not apply to memory {sub}"),
                MEMORY_HELP);
        }
    }
    if sub == "list" && !opts.pos.is_empty() {
        return usage_err("memory",
            "list takes no query (use recall <query>)", MEMORY_HELP);
    }
    let memory = unified_orchestration::Memory::with_data_dir(data_dir);
    match sub {
        "remember" => {
            let mut text = opts.pos.join(" ");
            if text.trim().is_empty() || text.trim() == "-" {
                match read_stdin_text() {
                    Ok(t) => text = t,
                    Err(e) => return usage_err("memory", &e, MEMORY_HELP),
                }
            }
            if text.trim().is_empty() {
                return usage_err("memory", "remember needs text", MEMORY_HELP);
            }
            let category = opts.get("category").unwrap_or("note");
            let source = opts.get("source").unwrap_or("cli");
            // Surface write failures instead of reporting success:
            // the lossy remember() swallowed them, so on Windows a
            // memory.jsonl briefly locked by antivirus/another
            // process (or an unwritable data dir) still printed
            // "remembered" and exited 0 while storing nothing.
            if let Err(e) = memory.remember_checked(category, &text, source) {
                eprintln!("memory: {e}");
                return 1;
            }
            // chars means characters, not UTF-8 bytes.
            let chars = text.chars().count();
            let v = json!({
                "remembered": true, "category": category,
                "source": source, "chars": chars,
            });
            emit(&v, as_json, |_| format!(
                "remembered ({chars} chars, category {category})"))
        }
        "recall" | "list" => {
            let query = if sub == "list" { String::new() }
                        else { opts.pos.join(" ") };
            if sub == "recall" && query.trim().is_empty() {
                return usage_err("memory", "recall needs a query", MEMORY_HELP);
            }
            let limit = match opts.get("limit") {
                Some(v) => match v.parse::<usize>() {
                    Ok(n) if n > 0 => Some(n),
                    _ => return usage_err("memory",
                        &format!("--limit must be a positive integer, got {v:?}"),
                        MEMORY_HELP),
                },
                None => None,
            };
            let mut rows = memory.recall(&query);
            let total = rows.len();
            if let Some(n) = limit {
                // Most recent last in the file; keep the newest n.
                if rows.len() > n {
                    rows.drain(0..rows.len() - n);
                }
            }
            let v = json!({
                "query": query, "count": total,
                "shown": rows.len(), "records": rows,
            });
            emit(&v, as_json, |v| {
                let mut s = format!("{} memory record(s)", v["count"]);
                if let Some(records) = v["records"].as_array() {
                    for r in records {
                        s.push_str(&format!("\n[{}] {}",
                            r["category"].as_str().unwrap_or("?"),
                            r["text"].as_str().unwrap_or("")));
                    }
                }
                s
            })
        }
        other => usage_err("memory",
            &format!("unknown memory command: {other}"), MEMORY_HELP),
    }
}

pub(crate) const VERIFY_HELP: &str = "\
unified verify --criteria=\"contains:TEXT;min_len:N\" [--json] <text...|->
  Verify text against orchestration criteria (semicolon-separated).
  Exit 0 when every criterion passes, 1 when any fails, 2 on usage.";

pub(crate) fn verify_cli(args: &[String]) -> i32 {
    let tail = tail_args(args);
    let opts = match parse_opts(&tail, &["criteria"], &["json", "help"]) {
        Ok(o) => o,
        Err(e) => return usage_err("verify", &e, VERIFY_HELP),
    };
    if opts.has("help") {
        println!("{VERIFY_HELP}");
        return 0;
    }
    let Some(criteria_raw) = opts.get("criteria") else {
        return usage_err("verify", "--criteria is required", VERIFY_HELP);
    };
    let criteria: Vec<String> = criteria_raw.split(';')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty()).collect();
    if criteria.is_empty() {
        return usage_err("verify", "--criteria named no criteria", VERIFY_HELP);
    }
    let mut text = opts.pos.join(" ");
    if text.trim().is_empty() || text.trim() == "-" {
        match read_stdin_text() {
            Ok(t) => text = t,
            Err(e) => return usage_err("verify", &e, VERIFY_HELP),
        }
    }
    if text.is_empty() {
        return usage_err("verify", "no text given (arguments or stdin)", VERIFY_HELP);
    }
    let (passed, failures) = unified_orchestration::verify(&text, &criteria);
    let v = json!({
        "passed": passed, "criteria": criteria, "failures": failures,
    });
    let code = emit(&v, opts.has("json"), |v| {
        if v["passed"].as_bool().unwrap_or(false) {
            "verify: passed".to_string()
        } else {
            let mut s = "verify: FAILED".to_string();
            if let Some(rows) = v["failures"].as_array() {
                for r in rows {
                    s.push_str(&format!("\n  {}",
                        r.as_str().unwrap_or("?")));
                }
            }
            s
        }
    });
    if code == 0 && !passed { 1 } else { code }
}

pub(crate) const TEMPLATES_HELP: &str = "\
unified templates list [--json]
unified templates show <id> [--json]
  Built-in agent role templates (orchestration section).";

pub(crate) fn templates_cli(args: &[String]) -> i32 {
    let tail = tail_args(args);
    let sub = tail.first().map(|s| s.as_str()).unwrap_or("list");
    if matches!(sub, "help" | "--help" | "-h") {
        println!("{TEMPLATES_HELP}");
        return 0;
    }
    let rest: Vec<String> = tail.iter().skip(1).cloned().collect();
    let opts = match parse_opts(&rest, &[], &["json", "help"]) {
        Ok(o) => o,
        Err(e) => return usage_err("templates", &e, TEMPLATES_HELP),
    };
    if opts.has("help") {
        println!("{TEMPLATES_HELP}");
        return 0;
    }
    let as_json = opts.has("json");
    if sub == "list" && !opts.pos.is_empty() {
        return usage_err("templates", "list takes no argument", TEMPLATES_HELP);
    }
    if sub == "show" && opts.pos.len() > 1 {
        return usage_err("templates", "show takes exactly one template id",
                         TEMPLATES_HELP);
    }
    match sub {
        "list" => {
            let rows: Vec<Value> =
                unified_orchestration::templates::builtin_templates()
                    .iter().map(|t| json!({
                        "id": t.id, "title": t.title,
                        "description": t.description,
                    })).collect();
            let v = json!({"count": rows.len(), "templates": rows});
            emit(&v, as_json, |v| {
                let mut s = format!("{} role template(s)", v["count"]);
                if let Some(rows) = v["templates"].as_array() {
                    for r in rows {
                        s.push_str(&format!("\n{} — {}",
                            r["id"].as_str().unwrap_or("?"),
                            r["title"].as_str().unwrap_or("")));
                    }
                }
                s
            })
        }
        "show" => {
            let Some(id) = opts.pos.first() else {
                return usage_err("templates", "show needs a template id",
                                 TEMPLATES_HELP);
            };
            match unified_orchestration::templates::builtin_template(id) {
                Some(t) => {
                    let v = serde_json::to_value(&t).unwrap_or(Value::Null);
                    emit(&v, as_json, |v| format!(
                        "{}\n{}\n{}",
                        v["id"].as_str().unwrap_or("?"),
                        v["title"].as_str().unwrap_or(""),
                        v["description"].as_str().unwrap_or("")))
                }
                None => {
                    eprintln!("templates: no such template: {id} \
                               (try: unified templates list)");
                    1
                }
            }
        }
        other => usage_err("templates",
            &format!("unknown templates command: {other}"), TEMPLATES_HELP),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_dir(tag: &str) -> String {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/wave10-test")
            .join(format!("{}-{}-{}", std::process::id(), tag, unified_core::now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        dir.display().to_string()
    }

    fn test_bugs(dir: &str) -> BugMonitor {
        BugMonitor::with_path(format!("{dir}/bugs.jsonl"))
    }

    #[test]
    fn webchat_assets_embedded_and_gated_paths() {
        assert!(is_webchat_path("/chat"));
        assert!(is_webchat_path("/chat/"));
        assert!(is_webchat_path("/chat/app.js"));
        assert!(!is_webchat_path("/chatroom"));
        assert!(!is_webchat_path("/v1/chat/completions"));
        let (code, _, headers, _) = webchat_reply("GET", "/chat").unwrap();
        assert_eq!(code, 302);
        assert!(headers.iter().any(|(n, v)| n == "Location" && v == "/chat/"));
        let (code, ctype, headers, body) = webchat_reply("GET", "/chat/").unwrap();
        assert_eq!(code, 200);
        assert!(ctype.starts_with("text/html"));
        assert!(body.contains("style.css") && body.contains("app.js"),
                "index references its same-origin assets");
        assert!(headers.iter().any(|(n, v)| n == "Content-Security-Policy"
            && v.contains("default-src 'self'")));
        // Regression: header CSP must not tighten the meta CSP /
        // Settings base-URL contract (any http/https gateway origin).
        assert!(headers.iter().any(|(n, v)| n == "Content-Security-Policy"
            && v.contains("connect-src 'self' http: https:")
            && v.contains("media-src 'self' blob: http: https:")));
        for (path, needle) in [("/chat/style.css", "{"), ("/chat/logic.js", "function"),
                               ("/chat/app.js", "ENDPOINTS")] {
            let (code, _, _, body) = webchat_reply("GET", path).unwrap();
            assert_eq!(code, 200, "{path}");
            assert!(body.contains(needle), "{path}");
        }
        assert_eq!(webchat_reply("GET", "/chat/nope.txt").unwrap().0, 404);
        assert_eq!(webchat_reply("POST", "/chat/").unwrap().0, 405);
        assert!(webchat_reply("GET", "/console").is_none());
        // ETag revalidation: matching validator -> 304, empty body.
        let (_, _, headers, _) = webchat_reply("GET", "/chat/app.js").unwrap();
        let etag = headers.iter().find(|(n, _)| n == "ETag").unwrap().1.clone();
        let (code, _, _, body) = webchat_reply_etag("GET", "/chat/app.js", Some(&etag)).unwrap();
        assert_eq!(code, 304);
        assert!(body.is_empty());
        let (code, _, _, body) =
            webchat_reply_etag("GET", "/chat/app.js", Some("W/\"stale\"")).unwrap();
        assert_eq!(code, 200);
        assert!(!body.is_empty());
    }


    #[test]
    fn wave21_webhook_ingest_positional_is_usage_not_stdin_hang() {
        let dir = test_dir("webhook-positional");
        let bugs = test_bugs(&dir);
        let args = |parts: &[&str]| parts.iter()
            .map(|s| s.to_string()).collect::<Vec<_>>();
        // Positional file: usage error (2) immediately; this call
        // returning at all proves stdin was never read.
        assert_eq!(telegram_cli(
            &args(&["unified", "telegram", "webhook", "ingest",
                    "delivery.json"]),
            &dir, &bugs), 2);
        assert_eq!(telegram_cli(
            &args(&["unified", "telegram", "webhook", "ingest",
                    "--bogus"]),
            &dir, &bugs), 2);
        // Supported shapes are not flagged.
        for rest in [&["webhook", "ingest"][..],
                     &["webhook", "ingest", "--json"][..],
                     &["webhook", "ingest", "--file=x.json"][..],
                     &["webhook", "ingest", "--file", "x.json",
                       "--json"][..],
                     &["webhook", "info"][..],
                     &["ingest", "status"][..]] {
            let rest: Vec<String> =
                rest.iter().map(|s| s.to_string()).collect();
            assert_eq!(webhook_ingest_bad_arg(&rest), None, "{rest:?}");
        }
    }

    #[test]
    fn telegram_wave16_health_trend_explain_wiring() {
        let dir = test_dir("wave16");
        let bugs = test_bugs(&dir);
        // Empty journal: honest no-data, never invented activity.
        let health = telegram_health_json(&dir).unwrap();
        assert_eq!(health["real_telegram_proven"], json!(false));
        assert!(health["health"].is_object(), "{health}");
        let trend = telegram_trend_json(&dir, Some(-1001)).unwrap();
        assert_eq!(trend["trends"].as_array().unwrap().len(), 1);
        assert!(trend["rollup"].is_object(), "{trend}");
        // Admin/console payload carries health + rollup.
        let admin = telegram_admin_json(&dir);
        assert!(admin["ingest_health"].is_object(), "{admin}");
        assert!(admin["analytics_rollup"].is_object(), "{admin}");
        // Wave 20 dashboard inputs wired: reporting + ingestion
        // sections present, webhook honestly absent offline.
        assert!(admin["dashboard"]["reporting"].is_object(), "{admin}");
        assert_eq!(admin["dashboard"]["completeness"]["reporting"], json!(true));
        assert!(admin["dashboard"]["webhook"].is_null(), "{admin}");
        assert!(telegram_dashboard_html(&dir).contains("Telegram"));
        // Dry-run carries validation + pure explanation; a zero link
        // limit is reported invalid instead of matching everyone.
        let dry = automation_dry_run("see https://example.com now", -1001, 1, 1,
            None, 40, 0, 10, false, 0, &bugs);
        assert!(!dry["rule_validation_problems"].as_array().unwrap().is_empty(), "{dry}");
        assert!(dry["explanation"].is_object(), "{dry}");
        assert_eq!(dry["applied"], json!(false));
        // MCP read-only surfaces dispatch; approval stays human-only.
        let h = telegram_mcp_dispatch("telegram_health", &json!({}), &dir, &bugs).unwrap();
        assert!(h["health"].is_object());
        let t = telegram_mcp_dispatch("telegram_analytics_trend",
            &json!({"chat_id": -1001}), &dir, &bugs).unwrap();
        assert_eq!(t["trends"].as_array().unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn telegram_dashboard_surfaces_corrupt_state_instead_of_hiding_it() {
        // Missing files are honestly absent: no error, no section.
        let dir = test_dir("dash-missing");
        let snap = telegram_dashboard_json(&dir);
        assert!(snap["schedule"].is_null(), "{snap}");
        assert!(snap.get("scheduleError").is_none(), "{snap}");
        assert!(snap.get("storeError").is_none(), "{snap}");
        // A valid (empty) schedule still loads as a real section.
        std::fs::write(format!("{dir}/telegram-schedule.json"),
                       r#"{"rules":[],"occurrences":[]}"#).unwrap();
        let snap = telegram_dashboard_json(&dir);
        assert_eq!(snap["schedule"]["rules"], json!(0), "{snap}");
        assert!(snap.get("scheduleError").is_none(), "{snap}");
        let _ = std::fs::remove_dir_all(&dir);

        // Corrupt schedule + corrupt store must not read as "no
        // schedule / zero chats / zero cases": the errors surface,
        // reporting is absent (not a fabricated zero), HTML warns.
        let dir = test_dir("dash-corrupt");
        std::fs::write(format!("{dir}/telegram-schedule.json"),
                       "{not json").unwrap();
        std::fs::write(format!("{dir}/telegram.json"),
                       "{also not json").unwrap();
        let snap = telegram_dashboard_json(&dir);
        assert!(snap["schedule"].is_null(), "{snap}");
        assert!(snap["scheduleError"].as_str()
                    .is_some_and(|e| e.contains("telegram-schedule.json")),
                "{snap}");
        assert!(snap["storeError"].as_str()
                    .is_some_and(|e| e.contains("telegram.json")),
                "{snap}");
        assert!(snap["reporting"].is_null(),
                "corrupt store must not fabricate zero cases: {snap}");
        assert_eq!(snap["completeness"]["reporting"], json!(false));
        let html = telegram_dashboard_html(&dir);
        assert!(html.contains("telegram-schedule.json"), "{html}");
        assert!(html.contains("telegram.json"), "{html}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn telegram_store_roundtrip_and_reporting_flow() {
        let dir = test_dir("store");
        let bugs = test_bugs(&dir);
        let created = reporting_create(&dir, &json!({
            "case_id": "case-test-1",
            "target": "@Suspect",
            "target_type": "username",
            "category": "scam_fraud",
            "title": "Guaranteed profit scam",
            "quote": "guaranteed profit, double your money",
            "chat_id": -1001, "message_id": 7, "sender_id": 42,
            "timestamp_unix": 1_760_000_000,
        }), &bugs).unwrap();
        assert_eq!(created["case"]["status"], json!("draft"));
        assert_eq!(created["case"]["target"], json!("suspect"));
        assert!(created["duplicate_warnings"].as_array().unwrap().is_empty());
        // Duplicate target warns, never auto-merges.
        let dup = reporting_create(&dir, &json!({
            "case_id": "case-test-2", "target": "https://t.me/SUSPECT",
            "title": "Same scammer again",
        }), &bugs).unwrap();
        assert_eq!(dup["duplicate_warnings"], json!(["case-test-1"]));
        // Status machine through the wiring, incl. official-route gate.
        assert!(reporting_set_status(&dir, "case-test-1", "submitted",
                                     Some("in-app"), "", &bugs).is_err(),
                "draft -> submitted is illegal");
        reporting_set_status(&dir, "case-test-1", "ready", None, "", &bugs).unwrap();
        assert!(reporting_set_status(&dir, "case-test-1", "submitted",
                                     None, "", &bugs).is_err(),
                "submitted needs the official route named");
        reporting_set_status(&dir, "case-test-1", "submitted",
                             Some("official in-app Report"), "", &bugs).unwrap();
        let list = reporting_list_json(&dir, Some("submitted")).unwrap();
        assert_eq!(list["count"], json!(1));
        let md = reporting_export(&dir, "case-test-1", "markdown", &bugs).unwrap();
        assert!(md.contains("no ban is guaranteed"), "{md}");
        let js = reporting_export(&dir, "case-test-1", "json", &bugs).unwrap();
        let v: Value = serde_json::from_str(&js).unwrap();
        assert_eq!(v["case"]["bundle_verified"], json!(true));
        // Monitor events landed in section telegram, token/text free.
        let monitor = std::fs::read_to_string(format!("{dir}/bugs.jsonl")).unwrap();
        assert!(monitor.contains("\"section\":\"telegram\""), "{monitor}");
        assert!(!monitor.contains("guaranteed profit"), "{monitor}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn telegram_status_never_shows_token_and_mcp_rejects_token_args() {
        let dir = test_dir("status");
        let bugs = test_bugs(&dir);
        let v = telegram_status_json(&dir);
        assert_eq!(v["token_env"], json!(TOKEN_ENV));
        assert!(v.get("token").is_none());
        let err = telegram_mcp_dispatch(
            "telegram_status", &json!({"bot_token": "123:secret"}), &dir, &bugs)
            .unwrap_err();
        assert!(err.contains(TOKEN_ENV), "{err}");
        assert!(!err.contains("123:secret"));
        // Tool list: no connect/token tool, all names dispatchable shape.
        let tools = telegram_mcp_tools();
        assert_eq!(tools.len(), TELEGRAM_TOOL_NAMES.len());
        for t in &tools {
            let name = t["name"].as_str().unwrap();
            assert!(is_telegram_tool(name));
            assert!(!name.contains("connect") && !name.contains("token"), "{name}");
        }
        let dry = telegram_mcp_dispatch("telegram_automation_dry_run",
            &json!({"text": "guaranteed profit! double your money, send to wallet"}),
            &dir, &bugs).unwrap();
        assert_eq!(dry["dry_run"], json!(true));
        assert_eq!(dry["applied"], json!(false));
        assert!(dry["scam_score"].as_u64().unwrap() >= 40, "{dry}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn opts_parser_rejects_unknown_flags_and_reads_values() {
        let args: Vec<String> = ["--model=echo-1", "--stream", "hello", "world"]
            .iter().map(|s| s.to_string()).collect();
        let o = parse_opts(&args, &["model"], &["stream"]).unwrap();
        assert_eq!(o.get("model"), Some("echo-1"));
        assert!(o.has("stream"));
        assert_eq!(o.pos, vec!["hello", "world"]);
        let bad: Vec<String> = vec!["--bogus".into()];
        assert!(parse_opts(&bad, &["model"], &["stream"]).is_err());
        let sep: Vec<String> = ["--", "--stream"].iter().map(|s| s.to_string()).collect();
        let o = parse_opts(&sep, &[], &["stream"]).unwrap();
        assert_eq!(o.pos, vec!["--stream"]);
    }

    #[test]
    fn chat_and_models_cli_echo_paths() {
        let cfg = Config::default();
        let args: Vec<String> = ["unified", "chat", "--model=echo-1", "hello"]
            .iter().map(|s| s.to_string()).collect();
        assert_eq!(chat_cli(cfg.clone(), &args), 0);
        let args: Vec<String> = ["unified", "chat", "--json", "hello"]
            .iter().map(|s| s.to_string()).collect();
        assert_eq!(chat_cli(cfg.clone(), &args), 0);
        let args: Vec<String> = ["unified", "chat", "--stream", "hello"]
            .iter().map(|s| s.to_string()).collect();
        assert_eq!(chat_cli(cfg.clone(), &args), 0);
        let args: Vec<String> = ["unified", "chat", "--bogus", "hello"]
            .iter().map(|s| s.to_string()).collect();
        assert_eq!(chat_cli(cfg.clone(), &args), 2, "unknown flag is usage, not prompt");
        let args: Vec<String> = ["unified", "models", "--json"]
            .iter().map(|s| s.to_string()).collect();
        assert_eq!(models_cli(cfg, &args, false), 0);
    }

    // --- wave 11 CLI parity -------------------------------------------

    fn argv(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn wave11_registry_and_completions_cover_new_commands() {
        let caps = cli_capabilities_json();
        assert_eq!(caps["top_level_commands"], json!(40)); // wave 19: + behavior
        for name in ["repl", "studio", "news", "scanner", "completion",
                     "about", "embed", "memory", "verify", "templates",
                     "skills", "brain", "agent", "engines", "plan", "control"] {
            assert!(CLI_COMMANDS.iter().any(|(n, _, _)| *n == name), "{name}");
        }
        for shell in ["bash", "zsh", "fish", "powershell"] {
            let script = completion_script(shell).unwrap();
            for name in ["repl", "studio", "news", "scanner", "telegram"] {
                assert!(script.contains(name), "{shell} missing {name}");
            }
            assert!(!script.contains("v0.1.0"), "two-number version only");
        }
        assert!(completion_script("tcsh").is_err());
        assert_eq!(completion_cli(&argv(&["unified", "completion", "bash"])), 0);
        assert_eq!(completion_cli(&argv(&["unified", "completion", "tcsh"])), 2);
        assert_eq!(completion_cli(&argv(&["unified", "completion"])), 2);
        assert_eq!(completion_cli(&argv(&["unified", "completion", "--help"])), 0);
    }

    #[test]
    fn wave11_repl_history_model_select_and_slash_commands() {
        let dir = test_dir("repl");
        let hist = format!("{dir}/history.json");
        let script = format!(
            "/models\n/model website:arena\n/model echo-1\nhello repl\n\
             /history\n/usage\n/save {hist}\n/new\n/history\n/load {hist}\n/exit\n");
        let mut input = std::io::Cursor::new(script.into_bytes());
        let mut out: Vec<u8> = Vec::new();
        let mut err: Vec<u8> = Vec::new();
        let state = ReplState {
            model: "echo-1".into(), ..Default::default()
        };
        let code = repl_run(Config::default(), state, None, None, 50, 9222,
                            false, None, &mut input, &mut out, &mut err, false);
        assert_eq!(code, 0);
        let out = String::from_utf8(out).unwrap();
        let err = String::from_utf8(err).unwrap();
        assert!(out.contains("echo-1"), "{out}");
        assert!(out.contains("[fail-closed:"), "unmapped sites labelled: {out}");
        assert!(err.contains("fail-closed"), "arena refused: {err}");
        assert!(out.contains("hello repl"), "echo reply in history/output: {out}");
        assert!(out.contains("user: hello repl"), "{out}");
        assert!(out.contains("turns 1"), "{out}");
        assert!(out.contains("(no history yet)"), "/new cleared: {out}");
        assert!(out.contains("loaded 2 message(s)"), "{out}");
        // Saved history is valid and owner-only on Unix.
        let saved: Value = serde_json::from_str(
            &std::fs::read_to_string(&hist).unwrap()).unwrap();
        assert_eq!(saved["messages"].as_array().unwrap().len(), 2);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&hist).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn wave11_repl_streaming_json_and_tool_activity() {
        // Streaming + NDJSON events.
        let mut input = std::io::Cursor::new(b"stream please\n/exit\n".to_vec());
        let mut out: Vec<u8> = Vec::new();
        let mut err: Vec<u8> = Vec::new();
        let state = ReplState {
            model: "echo-1".into(), stream: true, ..Default::default()
        };
        assert_eq!(repl_run(Config::default(), state, None, None, 50, 9222,
                             true, None, &mut input, &mut out, &mut err, false), 0);
        let out = String::from_utf8(out).unwrap();
        assert!(out.contains("\"event\":\"ready\""), "{out}");
        assert!(out.contains("\"event\":\"delta\""), "{out}");
        assert!(out.contains("\"event\":\"assistant\""), "{out}");
        assert!(out.contains("stream please"), "{out}");
        // Manual read-only tool + refusal of a non-allowlisted tool.
        let script = "/tool studio_search {\"query\":\"probe\"}\n\
                      /tool shell_exec {\"cmd\":\"id\"}\n/exit\n";
        let mut input = std::io::Cursor::new(script.as_bytes().to_vec());
        let mut out: Vec<u8> = Vec::new();
        let mut err: Vec<u8> = Vec::new();
        let state = ReplState {
            model: "echo-1".into(), tools: true, ..Default::default()
        };
        assert_eq!(repl_run(Config::default(), state, None, None, 50, 9222,
                             false, None, &mut input, &mut out, &mut err, false), 0);
        let out = String::from_utf8(out).unwrap();
        let err = String::from_utf8(err).unwrap();
        assert!(err.contains("[tool] studio_search -> ok"), "{err}");
        assert!(err.contains("[tool] shell_exec -> refused/error"), "{err}");
        assert!(out.contains("probe"), "{out}");
        // Model selection: number, fail-closed, unknown website site.
        let cfg = Config::default();
        assert_eq!(repl_select_model(&cfg, "1").unwrap(), "echo-1");
        assert!(repl_select_model(&cfg, "website:arena").is_err());
        assert!(repl_select_model(&cfg, "website:nope").is_err());
        assert!(repl_select_model(&cfg, "999").is_err());
    }

    #[test]
    fn wave11_studio_news_scanner_surfaces() {
        assert_eq!(studio_cli(&argv(&["unified", "studio", "tools", "--json", "--limit=3"])), 0);
        assert_eq!(studio_cli(&argv(&["unified", "studio", "search", "probe", "--json"])), 0);
        assert_eq!(studio_cli(&argv(&["unified", "studio", "describe", "probe"])), 0);
        assert_eq!(studio_cli(&argv(&["unified", "studio", "describe", "no-such-tool-xyz"])), 1);
        assert_eq!(studio_cli(&argv(&["unified", "studio", "doctor", "--json"])), 0);
        assert_eq!(studio_cli(&argv(&["unified", "studio", "call", "probe", "{bad json"])), 2);
        assert_eq!(studio_cli(&argv(&["unified", "studio", "bogus"])), 2);
        assert_eq!(studio_cli(&argv(&["unified", "studio", "help"])), 0);
        let search = studio_search_json("probe");
        assert!(search["count"].as_u64().unwrap() >= 1, "{search}");

        let dir = test_dir("news");
        let feed = format!("{dir}/feed.xml");
        std::fs::write(&feed, "<?xml version=\"1.0\"?><rss version=\"2.0\"><channel>\
            <title>Fixture</title><item><title>Kabul market opens</title>\
            <link>https://example.invalid/a1</link>\
            <description>trade summary</description></item>\
            <item><title>Football final</title>\
            <link>https://example.invalid/a2</link>\
            <description>sport summary</description></item></channel></rss>").unwrap();
        let cfg = Config::default();
        assert_eq!(news_cli(cfg.clone(), &argv(&["unified", "news", "parse", &feed, "--json"]), &dir), 0);
        assert_eq!(news_cli(cfg.clone(), &argv(
            &["unified", "news", "search", "Kabul", &format!("--file={feed}"), "--json"]), &dir), 0);
        // Ingest the fixture into the store, then store search finds it.
        assert_eq!(news_cli(cfg.clone(), &argv(
            &["unified", "news", "ingest", &feed, "--json"]), &dir), 0);
        assert!(std::path::Path::new(&dir).join("news.jsonl").exists());
        assert_eq!(news_cli(cfg.clone(), &argv(
            &["unified", "news", "search", "Kabul", "--json"]), &dir), 0,
            "search without --file reads the ingested store");
        assert_eq!(news_cli(cfg.clone(), &argv(&["unified", "news", "feeds", "--json"]), &dir), 0);
        assert_eq!(news_cli(cfg.clone(), &argv(&["unified", "news", "bundled", "--json"]), &dir), 0);
        let bundled_out = format!("{dir}/bundled.opml");
        assert_eq!(news_cli(cfg.clone(), &argv(
            &["unified", "news", "bundled", &format!("--out={bundled_out}"), "--json"]), &dir), 0);
        let bundled_opml = std::fs::read_to_string(&bundled_out).unwrap();
        assert_eq!(unified_news::opml::parse_opml(&bundled_opml).feeds.len(), 7);
        assert_eq!(news_cli(cfg.clone(), &argv(
            &["unified", "news", "classify", "Football", "team", "wins", "final", "--json"]), &dir), 0);
        let opml = format!("{dir}/pack.opml");
        std::fs::write(&opml, "<?xml version=\"1.0\"?><opml version=\"2.0\"><head>\
            <title>Pack</title></head><body><outline text=\"World\">\
            <outline text=\"Feed A\" type=\"rss\" xmlUrl=\"https://example.invalid/feed.xml\"/>\
            </outline></body></opml>").unwrap();
        assert_eq!(news_cli(cfg.clone(), &argv(
            &["unified", "news", "opml-import", &opml, "--json"]), &dir), 0);
        let exported = format!("{dir}/out.opml");
        assert_eq!(news_cli(cfg, &argv(
            &["unified", "news", "opml-export", &opml,
              &format!("--out={exported}"), "--json"]), &dir), 0);
        assert!(std::fs::read_to_string(&exported).unwrap()
            .contains("example.invalid/feed.xml"));
        assert_eq!(news_cli(Config::default(),
            &argv(&["unified", "news", "bogus"]), &dir), 2);
        let _ = std::fs::remove_dir_all(&dir);

        let dir = test_dir("scanner");
        let bugs = test_bugs(&dir);
        assert_eq!(scanner_cli(&argv(
            &["unified", "scanner", "catalog", "--category=headers", "--json"]), &bugs), 0);
        assert_eq!(scanner_cli(&argv(
            &["unified", "scanner", "catalog", "--category=bogus"]), &bugs), 2);
        assert_eq!(scanner_cli(&argv(&["unified", "scanner", "checks", "--json"]), &bugs), 0);
        assert_eq!(scanner_cli(&argv(
            &["unified", "scanner", "checks", "headers.hsts", "--json"]), &bugs), 0);
        assert_eq!(scanner_cli(&argv(
            &["unified", "scanner", "checks", "no.such.check"]), &bugs), 1);
        assert_eq!(scanner_cli(&argv(
            &["unified", "scanner", "resolve", "127.0.0.1", "--json"]), &bugs), 0);
        assert_eq!(scanner_cli(&argv(
            &["unified", "scanner", "scan", "127.0.0.1", "--ports=abc,99999"]), &bugs), 2,
            "invalid ports are usage errors, never silently dropped");
        assert_eq!(scanner_cli(&argv(&["unified", "scanner", "bogus"]), &bugs), 2);
        // Wave 20 APK wiring: usage without a path, honest failure
        // for a missing file (JSON report on success is scanner-crate
        // proven; CLI never fabricates one).
        assert_eq!(scanner_cli(&argv(&["unified", "scanner", "apk"]), &bugs), 2);
        assert_eq!(scanner_cli(&argv(
            &["unified", "scanner", "apk", "/nonexistent/nope.apk"]), &bugs), 1);
        assert!(SCANNER_HELP.contains("scanner apk"));
        assert!(parse_ports(Some("80,443")).is_ok());
        assert!(parse_ports(Some("0")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn wave11_about_embed_memory_verify_templates_telegram_doctor() {
        let dir = test_dir("misc");
        let bugs = test_bugs(&dir);
        assert_eq!(about_cli(Config::default(),
            &argv(&["unified", "about", "--json"]), &dir), 0);
        assert_eq!(about_cli(Config::default(),
            &argv(&["unified", "about", "--bogus"]), &dir), 2);
        // No embedding model configured: honest failure, not a fake vector.
        assert_eq!(embed_cli(Config::default(),
            &argv(&["unified", "embed", "--json", "hello"])), 1);
        assert_eq!(memory_cli(&argv(
            &["unified", "memory", "remember", "--category=test",
              "wave11 memory probe", "--json"]), &dir), 0);
        assert_eq!(memory_cli(&argv(
            &["unified", "memory", "recall", "wave11", "--json"]), &dir), 0);
        assert_eq!(memory_cli(&argv(
            &["unified", "memory", "list", "--json"]), &dir), 0);
        assert_eq!(memory_cli(&argv(&["unified", "memory", "bogus"]), &dir), 2);
        assert_eq!(verify_cli(&argv(
            &["unified", "verify", "--criteria=contains:hello;min_len:3",
              "--json", "hello world"])), 0);
        assert_eq!(verify_cli(&argv(
            &["unified", "verify", "--criteria=contains:absent", "hello"])), 1);
        assert_eq!(verify_cli(&argv(&["unified", "verify", "hello"])), 2);
        assert_eq!(templates_cli(&argv(
            &["unified", "templates", "list", "--json"])), 0);
        assert_eq!(templates_cli(&argv(
            &["unified", "templates", "show", "no-such-template"])), 1);
        assert_eq!(telegram_cli(&argv(
            &["unified", "telegram", "doctor", "--json"]), &dir, &bugs), 0);
        // chat --site: fail-closed and unknown sites never touch a browser.
        assert_eq!(chat_cli(Config::default(), &argv(
            &["unified", "chat", "--site=arena", "hello"])), 1);
        assert_eq!(chat_cli(Config::default(), &argv(
            &["unified", "chat", "--site=nope", "hello"])), 2);
        assert_eq!(chat_cli(Config::default(), &argv(
            &["unified", "chat", "--site=duckai", "--stream", "hello"])), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn memory_remember_write_failure_is_not_reported_as_success() {
        // Data dir path is an existing file, so memory.jsonl can
        // never be created under it on any platform. The lossy
        // remember() used to swallow that and exit 0 claiming the
        // record was stored.
        let dir = test_dir("memory-fail");
        let blocker = format!("{dir}/blocker");
        std::fs::write(&blocker, "not a directory").unwrap();
        assert_eq!(memory_cli(&argv(
            &["unified", "memory", "remember", "--json", "hello world"]),
            &blocker), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn lane_d_duplicate_bool_flags_rejected() {
        let dup: Vec<String> = ["--json", "--json"]
            .iter().map(|s| s.to_string()).collect();
        let err = parse_opts(&dup, &[], &["json"]).unwrap_err();
        assert!(err.contains("--json given more than once"), "{err}");
        // One bool flag plus a value flag still parses; a bool flag
        // after `--` is positional, not a duplicate.
        let ok: Vec<String> = ["--json", "--limit=3", "--", "--json"]
            .iter().map(|s| s.to_string()).collect();
        let o = parse_opts(&ok, &["limit"], &["json"]).unwrap();
        assert!(o.has("json"));
        assert_eq!(o.pos, vec!["--json"]);
        // CLI surface: duplicate --json is a usage error (exit 2).
        assert_eq!(studio_cli(&argv(
            &["unified", "studio", "tools", "--json", "--json"])), 2);
    }

    #[test]
    fn lane_d_studio_news_input_files_capped() {
        let dir = test_dir("input-caps");
        // Helper: exact-limit reads, over-limit and non-UTF-8 refuse.
        let small = format!("{dir}/small.txt");
        std::fs::write(&small, "12345").unwrap();
        assert_eq!(read_input_file(&small, 5, "test file").unwrap(), "12345");
        assert!(read_input_file(&small, 4, "test file").is_err());
        let bad = format!("{dir}/bad.txt");
        std::fs::write(&bad, [0xff, 0xfe]).unwrap();
        assert!(read_input_file(&bad, 100, "test file").is_err());
        assert!(read_input_file(&format!("{dir}/missing"), 100, "test file")
            .is_err());
        // Studio --args-file over the 4 MiB cap: refused (exit 1),
        // never loaded. Sparse file: the cap is hit while reading.
        let big_args = format!("{dir}/args.json");
        std::fs::File::create(&big_args).unwrap()
            .set_len(MAX_STUDIO_ARGS_FILE_BYTES + 1).unwrap();
        assert_eq!(studio_cli(&argv(&["unified", "studio", "call", "probe",
            &format!("--args-file={big_args}")])), 1);
        // News input file over the 8 MiB cap: refused (exit 1) on
        // parse and on opml-import alike.
        let big_feed = format!("{dir}/feed.xml");
        std::fs::File::create(&big_feed).unwrap()
            .set_len(MAX_NEWS_INPUT_FILE_BYTES + 1).unwrap();
        assert_eq!(news_cli(Config::default(), &argv(
            &["unified", "news", "parse", &big_feed, "--json"]), &dir), 1);
        assert_eq!(news_cli(Config::default(), &argv(
            &["unified", "news", "opml-import", &big_feed, "--json"]), &dir), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
