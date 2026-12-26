//! Read-side issue grouping + Prometheus metrics over `bugs.jsonl`
//! (research lane R6, ranked items 1 and 3 in
//! `docs/research/observability-runtime-patterns.md` §3.1/§3.3).
//!
//! The monitor file stays append-only truth and its format is unchanged:
//! everything here only *reads* the JSONL text. Repeated error events that
//! share a fingerprint collapse into one issue (count, first/last seen,
//! affected sites/kinds/operations/models, retryable share), triage state
//! (resolved / ignored / snoozed) lives in a disposable `issues.json`
//! sidecar next to `bugs.jsonl`, and an issue seen again after it was
//! resolved is flagged as a regression. The same single scan also feeds a
//! hand-rendered Prometheus text exposition (`/metrics`): no new
//! dependency, label values only from bounded vocabularies or capped,
//! sanitized identifiers, overflow bucketed to `other`.
//!
//! Privacy: fingerprints are hashes; signatures are built only from
//! structured fields (cause code, section, kind, operation, site) after
//! volatile-token normalization. Cause detail / next-step / message text
//! are never read, so no secret or prompt/reply text can leak into an
//! issue, the sidecar, or a metric label. Sidecar notes are redacted and
//! capped before writing.
//!
//! Honest caps: at most [`MAX_LINES_SCANNED`] lines and [`MAX_ISSUES`]
//! distinct issues are aggregated; anything beyond is counted in the
//! report (`truncated`, `overflow_error_events`), never silently dropped
//! or presented as complete. Metric families emit at most
//! [`MAX_SERIES_PER_FAMILY`] series, excess summed into `other`.
//!
//! # Integration note (console / admin — not wired here, core-only lane)
//!
//! - `GET /admin/monitor/issues`: load the sidecar with
//!   [`IssueStore::load`] from [`issues_path_for`]`(bug_monitor_path)`,
//!   read the monitor file, answer [`analyze_monitor`]'s report as JSON.
//!   Console panel: one row per issue (status/regressed badge, cause code,
//!   section, signature, count, first/last, sites), sorted as returned.
//! - `POST /admin/monitor/issues/status` `{fingerprint, status, note?,
//!   resolved_in_version?}`: [`IssueStore::set_status`] + [`IssueStore::save`]
//!   (sidecar only; `bugs.jsonl` is never rewritten). Same loopback +
//!   admin-token + Host/Origin gate as every other `/admin/*` route.
//! - `GET /metrics` (or `/admin/metrics`): build a [`MetricsSnapshot`]
//!   from the binary's live state — requests from the per-route counters
//!   (route *templates*, never raw paths), breaker state from the
//!   gateway routing snapshot (`closed|degraded|open|half-open|retired`),
//!   usage tokens from the live usage totals — then
//!   [`render_prometheus`] with [`METRICS_CONTENT_TYPE`]. Take usage from
//!   live state *or* from [`MonitorMetrics::usage_from_details`], never
//!   both, or tokens double-count. Do not record the scrape itself as a
//!   monitored operation, or every scrape inflates the next one.

use crate::bug_monitor::{classify_cause_code, classify_http_status, redact_text, sanitize_identifier, sha256_hex, ClassificationConfidence, StreamFault};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};

/// Fingerprint algorithm version. Embedded in every fingerprint
/// (`"3-<32 hex>"`) so a future algorithm change re-groups cleanly and
/// old sidecar entries become visibly orphaned instead of corrupting
/// history. Wave 11 bumped 1 -> 2: route-slash operations no longer
/// false-merge, HTTP/stream cause codes canonicalise, and derived
/// low-confidence causes group by category. Wave 13 bumped 2 -> 3:
/// semantic HTTP synonyms (`TOO_MANY_REQUESTS`, `BAD_GATEWAY`,
/// `SERVICE_UNAVAILABLE`) canonicalise to their status. Old
/// `issues.json` entries show as orphaned and are dropped on first
/// triage write.
pub const GROUPING_VERSION: u32 = 3;
/// Hard cap on JSONL lines scanned in one analysis (the live file rotates
/// at 16 MiB, so this is far above one file; it bounds a hand-fed input).
pub const MAX_LINES_SCANNED: usize = 200_000;
/// Hard cap on distinct issues aggregated; further distinct fingerprints
/// are counted in `overflow_error_events`.
pub const MAX_ISSUES: usize = 1_024;
/// Hard cap on series emitted per Prometheus family.
pub const MAX_SERIES_PER_FAMILY: usize = 256;
/// Cap on distinct values kept per affected-set (sites/kinds/…).
const MAX_AFFECTED: usize = 16;
/// Content-Type for the hand-rendered exposition.
pub const METRICS_CONTENT_TYPE: &str = "text/plain; version=0.0.4; charset=utf-8";

// ---------------------------------------------------------------------------
// Normalization + fingerprint
// ---------------------------------------------------------------------------

/// Normalize a structured signature ingredient (operation / kind / site /
/// explicit fingerprint): lowercase, volatile tokens (URLs, paths, UUIDs,
/// long hex ids, digit runs of 3+) replaced by placeholders, separators
/// collapsed to `-`, capped. Short digit runs survive (`t3-chat` is a
/// site identity, not volatility). Free text must never be passed here.
pub fn normalize_signature(raw: &str) -> String {
    // Unicode lowercase/alphanumeric: Persian/Arabic-script operation
    // names are data identities — collapsing them to "-" merged every
    // distinct non-ASCII operation into one issue.
    let lower = raw.trim().to_lowercase();
    // Absolute filesystem paths leak username/home layout and are
    // never an operation identity: one placeholder for the whole.
    let is_abs_path = lower.starts_with('/') || lower.starts_with('\\')
        || (lower.len() > 2 && lower.as_bytes()[1] == b':'
            && matches!(lower.as_bytes()[2], b'/' | b'\\'));
    if is_abs_path { return "<path>".to_string(); }
    // URLs: keep only the scheme; host/path/query may carry tokens.
    // Query strings on a route likewise never reach the signature.
    let mut cleaned = String::with_capacity(lower.len());
    let mut rest = lower.as_str();
    loop {
        // Any scheme (`ftp://`, `postgres://`, …), not only http(s):
        // host/path/query may carry tokens whatever the scheme is.
        let url_at = rest.find("://").and_then(|at| {
            let scheme = &rest[..at];
            // `rfind` returns the byte index where the separator char
            // starts; a multibyte separator (Persian/emoji directly
            // before the scheme, e.g. `خطاhttps://…`) is wider than
            // one byte, so `i + 1` sliced inside it and panicked.
            let mut start = scheme.rfind(|c: char| !(c.is_ascii_alphanumeric()
                || matches!(c, '+' | '-' | '.')))
                .map(|i| i + scheme[i..].chars().next()
                    .map(char::len_utf8).unwrap_or(1))
                .unwrap_or(0);
            // A scheme must start with a letter (RFC 3986): leading
            // digits/`+`/`-`/`.` glued to it (`12https://…`) belong to
            // the prefix, not the scheme. Rejecting the whole match
            // instead leaked the host/path into the signature.
            while start < scheme.len()
                && !scheme.as_bytes()[start].is_ascii_alphabetic() {
                start += 1;
            }
            let name = &scheme[start..];
            if name.is_empty()
                || !name.chars().next().map(|c| c.is_ascii_alphabetic())
                    .unwrap_or(false) {
                None
            } else {
                Some((start, name.to_string(), at + 3))
            }
        });
        match url_at {
            Some((at, scheme, tail_at)) => {
                cleaned.push_str(&rest[..at]);
                // Prefix glued to the scheme (`خطاhttps://…`): without
                // a separator the two alphanumeric tokens merge into
                // one (`خطاhttps`), false-splitting the same issue
                // from its spaced form (`خطا https://…`).
                if cleaned.chars().last().map(|c| c.is_alphanumeric())
                    .unwrap_or(false) {
                    cleaned.push(' ');
                }
                cleaned.push_str(&scheme);
                cleaned.push_str(" <path> ");
                let tail = &rest[tail_at..];
                let end = tail.find(char::is_whitespace).unwrap_or(tail.len());
                rest = &tail[end..];
            }
            None => { cleaned.push_str(rest); break; }
        }
    }
    let cleaned = match cleaned.find('?') {
        Some(q) => {
            let tail = &cleaned[q..];
            let end = tail.find(char::is_whitespace).unwrap_or(tail.len());
            format!("{} <query>{}", &cleaned[..q], &tail[end..])
        }
        None => cleaned,
    };
    let cleaned = replace_uuids(&cleaned);
    let mut out = String::with_capacity(cleaned.len().min(160));
    let mut chars = cleaned.chars().peekable();
    while let Some(c) = chars.next() {
        if c.is_alphanumeric() {
            // Consume one alphanumeric token and classify it whole.
            let mut token = String::new();
            token.push(c);
            while let Some(&n) = chars.peek() {
                if n.is_alphanumeric() {
                    token.push(n);
                    chars.next();
                } else {
                    break;
                }
            }
            out.push_str(&normalize_token(&token));
        } else if c == '<' {
            // Placeholder written above (`<path>`/`<query>`/`<id>`):
            // copy it through verbatim.
            out.push(c);
            for n in chars.by_ref() {
                out.push(n);
                if n == '>' { break; }
            }
        } else {
            // `/` is a route separator, not a path tail to swallow:
            // `chat/completions` and `chat/embeddings` are different
            // operations and must not false-merge into `chat<path>`.
            out.push('-');
        }
        if out.len() > 160 {
            break;
        }
    }
    let collapsed: String = out
        .split('-')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    if collapsed.is_empty() { return "unknown".to_string(); }
    if collapsed.chars().count() > 128 {
        // Truncation alone false-merges distinct long signatures that
        // share a prefix; a hash of the whole keeps them distinct.
        let head: String = collapsed.chars().take(111).collect();
        return format!("{head}-{}", &sha256_hex(collapsed.as_bytes())[..16]);
    }
    collapsed
}

/// Replace UUID-shaped substrings with `<id>`: every segment is
/// volatile, not only the long first/last ones `normalize_token` sees.
fn replace_uuids(text: &str) -> String {
    let bytes = text.as_bytes();
    let is_hex = |b: u8| b.is_ascii_hexdigit();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < text.len() {
        // 8-4-4-4-12 hex with dashes = 36 chars.
        if i + 36 <= text.len()
            && [8usize, 13, 18, 23].iter().all(|&at| bytes[i + at] == b'-')
            && (0..36).all(|at| matches!(at, 8 | 13 | 18 | 23) || is_hex(bytes[i + at]))
        {
            out.push_str("<id>");
            i += 36;
        } else {
            let ch_len = text[i..].chars().next().map(char::len_utf8).unwrap_or(1);
            out.push_str(&text[i..i + ch_len]);
            i += ch_len;
        }
    }
    out
}

/// Signature ingredient from a stored field: stored identifiers never
/// contain whitespace or `@`, so a value that does is hand-edited or
/// message text and enters the signature only as a hash placeholder.
fn signature_ingredient(raw: Option<&str>, fallback: &str) -> String {
    match raw {
        // Anything the write-side sanitizer would refuse whole
        // (secret assignment, secret shape, address, sentence, abs
        // path) enters the signature only as a hash (wave 15:
        // `token=canary` previously normalized to `token-canary`).
        Some(value) if value.chars().any(char::is_whitespace)
            || value.contains('@')
            || sanitize_identifier(value) == "redacted" => {
            format!("redacted-{}", &sha256_hex(value.as_bytes())[..8])
        }
        Some(value) => normalize_signature(value),
        None => fallback.to_string(),
    }
}

fn normalize_token(token: &str) -> String {
    let digits = token.chars().filter(|c| c.is_ascii_digit()).count();
    let hexish = token.len() >= 8
        && token.chars().all(|c| c.is_ascii_hexdigit())
        && token.chars().any(|c| c.is_ascii_digit())
        && token.chars().any(|c| ('a'..='f').contains(&c));
    if hexish {
        return "<id>".to_string();
    }
    if digits == token.len() && token.len() >= 3 {
        return "#".to_string();
    }
    // Mixed token with a long digit run (req123456, v2build98765): keep
    // the alphabetic head, placeholder the volatile tail.
    if digits >= 4 {
        let head: String = token.chars().take_while(|c| !c.is_ascii_digit()).collect();
        if !head.is_empty() {
            return format!("{head}#");
        }
        return "#".to_string();
    }
    token.to_string()
}

/// Normalize a cause code: uppercase, separators to `_`, very long digit
/// runs (ids) placeholdered, but HTTP-status-sized digits kept
/// (`SITE_REFUSED_HTTP_418` stays distinct from `..._429`).
pub fn normalize_cause_code(raw: &str) -> String {
    let upper = raw.trim().to_ascii_uppercase();
    let mut out = String::with_capacity(upper.len().min(160));
    let mut chars = upper.chars().peekable();
    while let Some(c) = chars.next() {
        if c.is_ascii_digit() {
            let mut run = String::new();
            run.push(c);
            while let Some(&n) = chars.peek() {
                if n.is_ascii_digit() {
                    run.push(n);
                    chars.next();
                } else {
                    break;
                }
            }
            if run.len() >= 5 {
                out.push('#');
            } else {
                out.push_str(&run);
            }
        } else if c.is_ascii_alphanumeric() {
            out.push(c);
        } else {
            out.push('_');
        }
        if out.len() > 160 {
            break;
        }
    }
    let collapsed: String = out
        .split('_')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("_");
    if collapsed.is_empty() { return "UNKNOWN".to_string(); }
    if collapsed.chars().count() > 128 {
        let head: String = collapsed.chars().take(111).collect();
        return format!("{head}_{}", &sha256_hex(collapsed.as_bytes())[..16].to_ascii_uppercase());
    }
    collapsed
}

fn hash_fingerprint(parts: &[&str]) -> String {
    let mut material = format!("grouping-v{GROUPING_VERSION}");
    for part in parts {
        material.push('\u{1f}');
        material.push_str(part);
    }
    format!("{GROUPING_VERSION}-{}", &sha256_hex(material.as_bytes())[..32])
}

/// True for a well-formed fingerprint of the current grouping version.
pub fn is_valid_fingerprint(value: &str) -> bool {
    let Some((version, hex)) = value.split_once('-') else { return false };
    version.parse::<u32>().ok() == Some(GROUPING_VERSION)
        && hex.len() == 32
        && hex.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

fn str_field<'a>(event: &'a serde_json::Value, key: &str) -> Option<&'a str> {
    event.get(key).and_then(serde_json::Value::as_str).map(str::trim).filter(|s| !s.is_empty())
}

fn cause_field<'a>(event: &'a serde_json::Value, key: &str) -> Option<&'a str> {
    event.get("cause").and_then(|c| c.get(key)).and_then(serde_json::Value::as_str)
        .map(str::trim).filter(|s| !s.is_empty())
}

/// The cause code of an event: `cause.code`, else the legacy top-level
/// `code` (only meaningful on error events; on finish it echoes the
/// operation, which is why grouping only runs on error events).
fn event_cause_code(event: &serde_json::Value) -> Option<String> {
    cause_field(event, "code").or_else(|| str_field(event, "code"))
        .map(|code| {
            // Anything the write-side sanitizer would refuse whole
            // (secret assignment/shape, address, sentence, abs path)
            // enters only as a hash: `token=<redacted>` previously
            // normalized to `TOKEN_<value>` in the issue row and the
            // Prometheus cause label (wave 16).
            if code.chars().any(char::is_whitespace) || code.contains('@')
                || sanitize_identifier(code) == "redacted" {
                format!("REDACTED_{}", &sha256_hex(code.as_bytes())[..8].to_ascii_uppercase())
            } else {
                normalize_cause_code(code)
            }
        })
}

/// Is this event an error worth grouping? Canonical: `phase=error`.
/// Also: a terminal event carrying a cause with a failure outcome
/// (some callers close refused/timeout as finish), and a `stream-stall`
/// progress observation carrying its fault cause. Start/finish-ok/
/// heartbeat/progress-chunk events never group.
pub fn is_error_event(event: &serde_json::Value) -> bool {
    let phase = str_field(event, "phase").unwrap_or("");
    if phase == "error" {
        return true;
    }
    let has_cause = event.get("cause").map(|c| c.is_object()).unwrap_or(false);
    if !has_cause {
        return false;
    }
    if str_field(event, "kind") == Some("stream-stall") && phase == "progress" {
        return true;
    }
    matches!(phase, "finish" | "progress")
        && matches!(str_field(event, "outcome"), Some("failed" | "refused" | "timeout" | "abandoned"))
}

/// Fingerprint + human-readable normalized signature for one error event.
/// `None` for non-error events. Precedence (research §3.1):
/// 1. explicit `details.fingerprint` (hashed, never displayed raw);
/// 2. cause code + section + normalized kind/operation/site signature —
///    except low-confidence causes, which group by category + HTTP
///    status class instead of an untrusted code;
/// 3. normalized operation alone when no code exists at all.
pub fn fingerprint_event(event: &serde_json::Value) -> Option<(String, String)> {
    if !is_error_event(event) {
        return None;
    }
    if let Some(explicit) = event.get("details").and_then(|d| d.get("fingerprint"))
        .and_then(serde_json::Value::as_str).map(str::trim).filter(|s| !s.is_empty())
    {
        // An explicit fingerprint is an identity the caller chose:
        // hash it exactly. Normalizing it merged distinct explicit
        // groups (`user-12345` vs `user-99999`, long shared prefixes).
        return Some((hash_fingerprint(&["explicit", explicit]), "explicit-fingerprint".to_string()));
    }
    let section = signature_ingredient(str_field(event, "section"), "unknown");
    let code = event_cause_code(event);
    // A stream fault is reported twice by design (stall progress, then
    // the stream-end terminal): one incident, one issue — the lifecycle
    // kind must not split it.
    let kind = if code.as_deref().map(|c| StreamFault::from_code(c).is_some()).unwrap_or(false) {
        "stream".to_string()
    } else {
        signature_ingredient(str_field(event, "kind"), "unknown")
    };
    let operation = signature_ingredient(str_field(event, "operation"), "unknown");
    let site = signature_ingredient(str_field(event, "site"), "-");
    let signature = format!("{kind}/{operation}@{site}");
    match code {
        Some(code) => {
            // Confidence may be absent on legacy/hand-written events:
            // derive it from the code instead of treating an unknown
            // code as trustworthy and splitting every spelling.
            let classified = classify_cause_code(&code);
            let low_confidence = match cause_field(event, "confidence") {
                Some("low") => true,
                Some("high" | "medium") => false,
                _ => classified.confidence == ClassificationConfidence::Low,
            };
            let http_status = event.get("cause").and_then(|c| c.get("http_status"))
                .and_then(serde_json::Value::as_u64)
                .filter(|s| (100..=599).contains(s))
                .map(|s| s as u16)
                .or(classified.http_status);
            let code_part = if low_confidence {
                let category = cause_field(event, "category")
                    .and_then(crate::bug_monitor::CauseCategory::parse)
                    .map(|c| c.as_str().to_string())
                    .unwrap_or_else(|| classified.category.as_str().to_string());
                let status_class = http_status
                    .map(|s| format!("{}xx", s / 100))
                    .unwrap_or_else(|| "no-status".to_string());
                format!("low-confidence:{category}:{status_class}")
            } else if let Some(fault) = StreamFault::from_code(&code) {
                // Alias spellings of one stream fault are one issue.
                fault.code().to_string()
            } else if let Some(status) = http_status
                // Semantic HTTP synonyms carry their status in the
                // name: TOO_MANY_REQUESTS is 429, BAD_GATEWAY is 502,
                // SERVICE_UNAVAILABLE is 503. Without this they split
                // from the numeric spelling of the same root cause.
                // (QUOTA_EXCEEDED deliberately has no alias: quota
                // reset and rate limiting are different fixes.)
                .or(match code.as_str() {
                    "TOO_MANY_REQUESTS" => Some(429),
                    "BAD_GATEWAY" => Some(502),
                    "SERVICE_UNAVAILABLE" => Some(503),
                    _ => None,
                })
                .filter(|status| {
                // Only canonicalise when the status *is* the root
                // cause: `CAPTCHA_HTTP_403` (verification) must not
                // merge with `LOGIN_HTTP_403` (auth).
                classified.category == classify_http_status(*status).category
            }) {
                // Prefix spellings (`SITE_REFUSED_HTTP_418`,
                // `HTTP_418`, `PROVIDER_HTTP_418`) are one root cause
                // within a signature; generic 4xx/5xx classes merge
                // across exact statuses, specific statuses stay exact.
                match classify_http_status(status).matched_rule {
                    "http-5xx" => "HTTP_5XX".to_string(),
                    "http-4xx" => "HTTP_4XX".to_string(),
                    _ => format!("HTTP_{status}"),
                }
            } else {
                code
            };
            Some((hash_fingerprint(&[&code_part, &section, &signature]), signature))
        }
        None => Some((hash_fingerprint(&["no-code", &section, &signature]), signature)),
    }
}

// ---------------------------------------------------------------------------
// Sidecar triage state (issues.json)
// ---------------------------------------------------------------------------

/// Triage lifecycle of one issue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum IssueStatus {
    #[default]
    Open,
    Resolved,
    Ignored,
    Snoozed,
}
impl IssueStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            IssueStatus::Open => "open",
            IssueStatus::Resolved => "resolved",
            IssueStatus::Ignored => "ignored",
            IssueStatus::Snoozed => "snoozed",
        }
    }
    pub fn parse(name: &str) -> Option<IssueStatus> {
        Some(match name.trim().to_ascii_lowercase().as_str() {
            "open" => IssueStatus::Open,
            "resolved" => IssueStatus::Resolved,
            "ignored" => IssueStatus::Ignored,
            "snoozed" => IssueStatus::Snoozed,
            _ => return None,
        })
    }
}

/// One sidecar entry. All timestamps are ms since epoch, supplied by the
/// caller (core stays clock-free here so tests are deterministic).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct IssueRecord {
    pub status: IssueStatus,
    /// Operator note, redacted + capped on save. Never a secret store.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_at_ms: Option<u64>,
    /// Two-number version the fix shipped in, when known (e.g. `v0.2`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_in_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snoozed_until_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at_ms: Option<u64>,
}

/// The `issues.json` sidecar: fingerprint → triage record. Disposable by
/// design — deleting it loses triage state, never monitor truth.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssueStore {
    #[serde(default = "default_grouping_version")]
    pub grouping_version: u32,
    #[serde(default)]
    pub issues: BTreeMap<String, IssueRecord>,
}
fn default_grouping_version() -> u32 { GROUPING_VERSION }
impl Default for IssueStore {
    fn default() -> Self {
        IssueStore { grouping_version: GROUPING_VERSION, issues: BTreeMap::new() }
    }
}

/// Sidecar path for a monitor file: `issues.json` beside `bugs.jsonl`.
pub fn issues_path_for(bugs_path: &Path) -> PathBuf {
    match bugs_path.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir.join("issues.json"),
        _ => PathBuf::from("issues.json"),
    }
}

impl IssueStore {
    /// Load the sidecar. A missing file is an empty store (no triage
    /// yet); a malformed file is an error so the caller can say so
    /// instead of silently forgetting resolved/ignored state.
    pub fn load(path: &Path) -> std::io::Result<IssueStore> {
        match std::fs::read_to_string(path) {
            Ok(text) => serde_json::from_str(&text).map_err(|e| {
                std::io::Error::new(std::io::ErrorKind::InvalidData, format!("issues sidecar: {e}"))
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(IssueStore::default()),
            Err(e) => Err(e),
        }
    }

    /// Save atomically-ish: write a temp sibling, then rename over the
    /// sidecar, so a crash mid-write cannot truncate triage state.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir)?;
        }
        // Notes loaded from a hand-edited sidecar are re-redacted on
        // save, not trusted because they were already on disk.
        let mut clean = self.clone();
        // Hand-edited keys/versions are not trusted either: a sidecar
        // key that is not a current fingerprint (or a version field
        // carrying free text) must not be written back as a secret
        // store. Valid orphaned entries are kept.
        clean.issues.retain(|fingerprint, _| is_valid_fingerprint(fingerprint));
        for record in clean.issues.values_mut() {
            if let Some(note) = &record.note {
                record.note = Some(redact_text(note));
            }
            if let Some(version) = &record.resolved_in_version {
                let clean_version = sanitize_identifier(version);
                record.resolved_in_version =
                    if clean_version == "redacted" { None } else { Some(clean_version) };
            }
        }
        let text = serde_json::to_string_pretty(&clean)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string()))?;
        // Unique temp sibling per writer: a fixed tmp name lets two
        // concurrent saves interleave and rename each other's file.
        static TMP_COUNTER: std::sync::atomic::AtomicU64 =
            std::sync::atomic::AtomicU64::new(0);
        let n = TMP_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let tmp = path.with_extension(format!("json.tmp.{}-{n}", std::process::id()));
        // Sync the temp file before the rename and the directory
        // after it: rename alone does not make the new sidecar
        // crash-durable (it can reappear empty/truncated).
        let result = (|| -> std::io::Result<()> {
            use std::io::Write;
            // create_new + 0600: a pre-planted symlink at the temp
            // path must not redirect the write, and triage notes
            // are not world-readable.
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let mut file = options.open(&tmp)?;
            file.write_all(text.as_bytes())?;
            file.sync_all()?;
            drop(file);
            std::fs::rename(&tmp, path)?;
            #[cfg(unix)]
            if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
                if let Ok(dir) = std::fs::File::open(dir) {
                    let _ = dir.sync_all();
                }
            }
            Ok(())
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        result
    }

    /// Set triage status for one fingerprint. Rejects fingerprints not
    /// produced by the current grouping version. Notes are redacted and
    /// capped; `resolved` stamps `resolved_at_ms = now_ms` (the
    /// regression baseline), reopening clears it.
    pub fn set_status(
        &mut self,
        fingerprint: &str,
        status: IssueStatus,
        now_ms: u64,
        note: Option<&str>,
        resolved_in_version: Option<&str>,
        snoozed_until_ms: Option<u64>,
    ) -> Result<(), String> {
        if !is_valid_fingerprint(fingerprint) {
            return Err(format!("invalid fingerprint for grouping v{GROUPING_VERSION}"));
        }
        if self.grouping_version != GROUPING_VERSION {
            // Stale-version triage cannot match current fingerprints;
            // drop it on first write instead of carrying it forever
            // under a version field that never updates.
            self.issues.clear();
            self.grouping_version = GROUPING_VERSION;
        }
        let record = self.issues.entry(fingerprint.to_string()).or_default();
        record.status = status;
        record.updated_at_ms = Some(now_ms);
        if let Some(note) = note {
            let redacted = redact_text(note);
            record.note = if redacted.trim().is_empty() { None } else { Some(redacted) };
        }
        match status {
            IssueStatus::Resolved => {
                // Re-resolving (e.g. editing the note) must not move
                // the regression baseline forward and hide events
                // that arrived after the original resolution.
                if record.resolved_at_ms.is_none() {
                    record.resolved_at_ms = Some(now_ms);
                }
                record.resolved_in_version = resolved_in_version
                    .map(|v| sanitize_identifier(v))
                    .filter(|v| v != "redacted");
                record.snoozed_until_ms = None;
            }
            IssueStatus::Snoozed => {
                record.snoozed_until_ms = snoozed_until_ms;
            }
            IssueStatus::Open => {
                record.resolved_at_ms = None;
                record.resolved_in_version = None;
                record.snoozed_until_ms = None;
            }
            IssueStatus::Ignored => {
                record.snoozed_until_ms = None;
            }
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Issue aggregation
// ---------------------------------------------------------------------------

/// One grouped issue: many error events, one triage row.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MonitorIssue {
    pub fingerprint: String,
    pub grouping_version: u32,
    /// Representative (first-seen) normalized cause code, or `UNKNOWN`.
    pub cause_code: String,
    /// Representative cause category (bounded vocabulary).
    pub category: String,
    pub section: String,
    /// Normalized `kind/operation@site` signature (no free text).
    pub signature: String,
    pub count: u64,
    pub first_seq: Option<u64>,
    pub last_seq: Option<u64>,
    pub first_ts_ms: Option<u64>,
    pub last_ts_ms: Option<u64>,
    /// Seq of the most recent event — the representative to open first.
    pub representative_seq: Option<u64>,
    pub sites: Vec<String>,
    pub kinds: Vec<String>,
    pub operations: Vec<String>,
    pub models: Vec<String>,
    /// Distinct affected values beyond the per-set cap, summed.
    pub affected_overflow: u64,
    pub retryable_count: u64,
    pub http_statuses: Vec<u16>,
    /// Effective status: a regressed resolved issue reads `open` again,
    /// an expired snooze reads `open`; `stored_status` keeps the record.
    pub status: IssueStatus,
    pub stored_status: IssueStatus,
    /// Seen again after `resolved_at_ms` (only provable with timestamps).
    pub regressed: bool,
    /// Events strictly after the resolution timestamp.
    pub events_after_resolution: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_in_version: Option<String>,
}

/// Result of grouping one monitor file's error events.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct IssueReport {
    pub grouping_version: u32,
    /// Parsed JSON-object events scanned (all phases).
    pub total_events: u64,
    pub error_events: u64,
    pub malformed_lines: u64,
    pub blank_lines: u64,
    /// True when [`MAX_LINES_SCANNED`] stopped the scan early — counts
    /// then cover only the scanned prefix and must be labelled as such.
    pub truncated: bool,
    /// Error events whose fingerprint arrived after [`MAX_ISSUES`]
    /// distinct issues were already tracked.
    pub overflow_error_events: u64,
    /// Sidecar entries matching no current issue (fixed for good, rotated
    /// out, or from an older grouping version).
    pub orphaned_store_entries: u64,
    pub open_count: u64,
    pub resolved_count: u64,
    pub ignored_count: u64,
    pub snoozed_count: u64,
    pub regressed_count: u64,
    /// Most frequent first; ties by most recent, then fingerprint.
    pub issues: Vec<MonitorIssue>,
}

#[derive(Default)]
struct IssueAgg {
    cause_code: String,
    category: String,
    section: String,
    signature: String,
    count: u64,
    first_seq: Option<u64>,
    last_seq: Option<u64>,
    representative_seq: Option<u64>,
    first_ts_ms: Option<u64>,
    last_ts_ms: Option<u64>,
    sites: BTreeSet<String>,
    kinds: BTreeSet<String>,
    operations: BTreeSet<String>,
    models: BTreeSet<String>,
    affected_overflow: u64,
    affected_overflow_seen: BTreeSet<String>,
    retryable_count: u64,
    http_statuses: BTreeSet<u16>,
    events_after_resolution: u64,
}

fn push_affected(set: &mut BTreeSet<String>, overflow_seen: &mut BTreeSet<String>,
                 overflow_key: &str, value: Option<&str>, overflow: &mut u64) {
    let Some(value) = value else { return };
    if value.chars().any(char::is_whitespace) || value.contains('@')
        || value.contains("://") {
        return; // stored identifiers never look like this: message text/URL
    }
    let clean = sanitize_identifier(value);
    if clean == "redacted" || set.contains(&clean) {
        return;
    }
    if set.len() >= MAX_AFFECTED {
        // Count distinct overflow values once, not once per event.
        if overflow_seen.insert(format!("{overflow_key}:{clean}")) {
            *overflow += 1;
        }
    } else {
        set.insert(clean);
    }
}

// ---------------------------------------------------------------------------
// Metrics aggregates from the same scan
// ---------------------------------------------------------------------------

/// One usage-token total. `direction` is `input` or `output`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageCount {
    pub provider: String,
    pub direction: String,
    pub tokens: u64,
}

/// Recorded error events for one section + cause category.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SectionCategoryCount {
    pub section: String,
    pub cause_category: String,
    pub count: u64,
}

/// Recorded error events for one section + exact cause code.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SectionCauseCount {
    pub section: String,
    pub cause: String,
    pub count: u64,
}

/// Aggregates derived from the monitor file itself (not live state).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct MonitorMetrics {
    pub events_total: u64,
    pub malformed_lines: u64,
    pub error_events: u64,
    pub errors_by_section_category: Vec<SectionCategoryCount>,
    pub errors_by_section_cause: Vec<SectionCauseCount>,
    /// Canonical stream-fault name → faults, deduplicated per
    /// correlation id so a stall progress + its terminal error for the
    /// same fault count once. Events without a correlation id count
    /// individually (nothing to dedupe against — stated, not hidden).
    pub stream_faults: BTreeMap<String, u64>,
    /// Token usage summed from finish-event details
    /// (`prompt_tokens`/`input_tokens`, `completion_tokens`/
    /// `output_tokens`). Empty when callers do not record usage in the
    /// monitor; the renderer takes live-state usage instead — not both.
    pub usage_from_details: Vec<UsageCount>,
}

/// One scan of the monitor text: issue report + metric aggregates.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MonitorAnalysis {
    pub report: IssueReport,
    pub metrics: MonitorMetrics,
}

/// Bounded section label: known sections pass, anything else is `other`
/// (a hand-edited file must not mint unbounded label values).
fn bounded_section(raw: Option<&str>) -> String {
    // Derived from Section::ALL so a new first-class section (telegram
    // in wave 12) can never lag behind in metric labels again.
    match raw.map(|s| s.trim().to_ascii_lowercase()) {
        Some(name) if crate::bug_monitor::Section::ALL.iter()
            .any(|section| section.as_str() == name) => name,
        _ => "other".to_string(),
    }
}

fn bounded_category(event: &serde_json::Value, code: &str) -> String {
    if let Some(category) = cause_field(event, "category") {
        if let Some(parsed) = crate::bug_monitor::CauseCategory::parse(category) {
            return parsed.as_str().to_string();
        }
    }
    classify_cause_code(code).category.as_str().to_string()
}

fn detail_u64(event: &serde_json::Value, keys: &[&str]) -> Option<u64> {
    let details = event.get("details")?;
    keys.iter().find_map(|k| details.get(k).and_then(serde_json::Value::as_u64))
}

/// Scan monitor JSONL text once: group error events into issues against
/// the triage `store`, and aggregate metric counters. `now_ms` decides
/// snooze expiry. Malformed lines are counted, never fatal.
pub fn analyze_monitor(text: &str, store: &IssueStore, now_ms: u64) -> MonitorAnalysis {
    let mut report = IssueReport { grouping_version: GROUPING_VERSION, ..Default::default() };
    let mut metrics = MonitorMetrics::default();
    let mut aggs: BTreeMap<String, IssueAgg> = BTreeMap::new();
    let mut seen_stream_faults: HashSet<(String, String)> = HashSet::new();
    let mut usage: BTreeMap<(String, String), u64> = BTreeMap::new();
    let mut errors_by_category: BTreeMap<(String, String), u64> = BTreeMap::new();
    let mut errors_by_cause: BTreeMap<(String, String), u64> = BTreeMap::new();

    for (index, line) in text.lines().enumerate() {
        if index >= MAX_LINES_SCANNED {
            report.truncated = true;
            break;
        }
        if line.trim().is_empty() {
            report.blank_lines += 1;
            continue;
        }
        let event: serde_json::Value = match serde_json::from_str::<serde_json::Value>(line) {
            Ok(v) if v.is_object() => v,
            _ => {
                report.malformed_lines += 1;
                metrics.malformed_lines += 1;
                continue;
            }
        };
        report.total_events += 1;
        metrics.events_total += 1;
        let seq = event.get("seq").and_then(serde_json::Value::as_u64);
        let ts_ms = event.get("ts_ms").and_then(serde_json::Value::as_u64);
        let section_label = bounded_section(str_field(&event, "section"));

        // Usage from finish-event details only (progress partials would
        // double-count against their terminal event).
        if str_field(&event, "phase") == Some("finish") {
            let provider = event.get("details")
                .and_then(|d| d.get("provider").or_else(|| d.get("provider_id")))
                .and_then(serde_json::Value::as_str)
                .or_else(|| str_field(&event, "site"))
                .filter(|p| !p.chars().any(char::is_whitespace) && !p.contains('@'))
                .map(sanitize_identifier)
                .filter(|p| p != "redacted")
                .unwrap_or_else(|| "unknown".to_string());
            if let Some(input) = detail_u64(&event, &["prompt_tokens", "input_tokens"]) {
                let slot = usage.entry((provider.clone(), "input".into())).or_insert(0);
                *slot = slot.saturating_add(input);
            }
            if let Some(output) = detail_u64(&event, &["completion_tokens", "output_tokens"]) {
                let slot = usage.entry((provider, "output".into())).or_insert(0);
                *slot = slot.saturating_add(output);
            }
        }

        // A fresh stream-open starts a new generation for a reused
        // correlation id: its fault is not a duplicate of the last.
        if str_field(&event, "kind") == Some("stream-open")
            && str_field(&event, "phase") == Some("start") {
            if let Some(corr) = str_field(&event, "correlation_id") {
                seen_stream_faults.retain(|(c, _)| c != corr);
            }
        }
        if !is_error_event(&event) {
            continue;
        }
        report.error_events += 1;
        metrics.error_events += 1;
        let code = event_cause_code(&event).unwrap_or_else(|| "UNKNOWN".to_string());
        let category = bounded_category(&event, &code);
        *errors_by_category.entry((section_label.clone(), category.clone())).or_insert(0) += 1;
        *errors_by_cause.entry((section_label.clone(), code.clone())).or_insert(0) += 1;

        if let Some(fault) = StreamFault::from_code(&code) {
            let fault_name = fault.matched_rule().trim_start_matches("stream:").to_string();
            let dedupe = str_field(&event, "correlation_id")
                .map(|corr| (corr.to_string(), fault_name.clone()));
            let fresh = match &dedupe {
                Some(key) => seen_stream_faults.insert(key.clone()),
                None => true,
            };
            if fresh {
                *metrics.stream_faults.entry(fault_name).or_insert(0) += 1;
            }
        }

        let Some((fingerprint, signature)) = fingerprint_event(&event) else { continue };
        if !aggs.contains_key(&fingerprint) && aggs.len() >= MAX_ISSUES {
            report.overflow_error_events += 1;
            continue;
        }
        let record = store.issues.get(&fingerprint);
        let agg = aggs.entry(fingerprint.clone()).or_insert_with(|| IssueAgg {
            cause_code: code.clone(),
            category: category.clone(),
            section: section_label.clone(),
            signature: signature.clone(),
            ..Default::default()
        });
        agg.count += 1;
        if let Some(seq) = seq {
            agg.first_seq = Some(agg.first_seq.map_or(seq, |f| f.min(seq)));
            agg.last_seq = Some(agg.last_seq.map_or(seq, |l| l.max(seq)));
            // Most recent in file order, not the maximum seq: an
            // out-of-order tail event is the representative to open.
            agg.representative_seq = Some(seq);
        }
        if let Some(ts) = ts_ms {
            agg.first_ts_ms = Some(agg.first_ts_ms.map_or(ts, |f| f.min(ts)));
            agg.last_ts_ms = Some(agg.last_ts_ms.map_or(ts, |l| l.max(ts)));
            if let Some(resolved_at) = record.and_then(|r| r.resolved_at_ms.or(r.updated_at_ms)) {
                if record.map(|r| r.status) == Some(IssueStatus::Resolved) && ts > resolved_at {
                    agg.events_after_resolution += 1;
                }
            }
        }
        let mut overflow = 0u64;
        // Distinct-overflow tracking is per affected-set: the same
        // string overflowing sites and models is two distinct values.
        let mut seen = std::mem::take(&mut agg.affected_overflow_seen);
        for (set, prefix, value) in [
            (&mut agg.sites, "site", str_field(&event, "site")),
            (&mut agg.kinds, "kind", str_field(&event, "kind")),
            (&mut agg.operations, "operation", str_field(&event, "operation")),
            (&mut agg.models, "model", str_field(&event, "model")),
        ] {
            push_affected(set, &mut seen, prefix, value, &mut overflow);
        }
        agg.affected_overflow_seen = seen;
        agg.affected_overflow += overflow;
        // Legacy events may lack the retryable field: derive it
        // from the code instead of counting them non-retryable.
        let retryable = event.get("cause").and_then(|c| c.get("retryable"))
            .and_then(serde_json::Value::as_bool)
            .unwrap_or_else(|| classify_cause_code(&code).retryable);
        if retryable {
            agg.retryable_count += 1;
        }
        if let Some(status) = event.get("cause").and_then(|c| c.get("http_status"))
            .and_then(serde_json::Value::as_u64)
        {
            if (100..=599).contains(&status) && agg.http_statuses.len() < MAX_AFFECTED {
                agg.http_statuses.insert(status as u16);
            }
        }
    }

    metrics.errors_by_section_category = errors_by_category.into_iter()
        .map(|((section, cause_category), count)| SectionCategoryCount { section, cause_category, count })
        .collect();
    metrics.errors_by_section_cause = errors_by_cause.into_iter()
        .map(|((section, cause), count)| SectionCauseCount { section, cause, count })
        .collect();
    metrics.usage_from_details = usage.into_iter()
        .map(|((provider, direction), tokens)| UsageCount { provider, direction, tokens })
        .collect();

    let mut matched_store = 0u64;
    for (fingerprint, agg) in aggs {
        let record = store.issues.get(&fingerprint);
        if record.is_some() {
            matched_store += 1;
        }
        let stored_status = record.map(|r| r.status).unwrap_or_default();
        let regressed = stored_status == IssueStatus::Resolved && agg.events_after_resolution > 0;
        let status = match stored_status {
            IssueStatus::Resolved if regressed => IssueStatus::Open,
            IssueStatus::Snoozed => match record.and_then(|r| r.snoozed_until_ms) {
                Some(until) if now_ms < until => IssueStatus::Snoozed,
                _ => IssueStatus::Open,
            },
            other => other,
        };
        match status {
            IssueStatus::Open => report.open_count += 1,
            IssueStatus::Resolved => report.resolved_count += 1,
            IssueStatus::Ignored => report.ignored_count += 1,
            IssueStatus::Snoozed => report.snoozed_count += 1,
        }
        if regressed {
            report.regressed_count += 1;
        }
        report.issues.push(MonitorIssue {
            fingerprint,
            grouping_version: GROUPING_VERSION,
            cause_code: agg.cause_code,
            category: agg.category,
            section: agg.section,
            signature: agg.signature,
            count: agg.count,
            first_seq: agg.first_seq,
            last_seq: agg.last_seq,
            first_ts_ms: agg.first_ts_ms,
            last_ts_ms: agg.last_ts_ms,
            representative_seq: agg.representative_seq.or(agg.last_seq),
            sites: agg.sites.into_iter().collect(),
            kinds: agg.kinds.into_iter().collect(),
            operations: agg.operations.into_iter().collect(),
            models: agg.models.into_iter().collect(),
            affected_overflow: agg.affected_overflow,
            retryable_count: agg.retryable_count,
            http_statuses: agg.http_statuses.into_iter().collect(),
            status,
            stored_status,
            regressed,
            events_after_resolution: agg.events_after_resolution,
            note: record.and_then(|r| r.note.as_deref()).map(redact_text),
            // A hand-edited sidecar version is free text until
            // sanitized, exactly like the note beside it.
            resolved_in_version: record
                .and_then(|r| r.resolved_in_version.as_deref())
                .map(sanitize_identifier)
                .filter(|v| v != "redacted"),
        });
    }
    report.orphaned_store_entries = (store.issues.len() as u64).saturating_sub(matched_store);
    report.issues.sort_by(|a, b| {
        b.count.cmp(&a.count)
            .then_with(|| b.last_ts_ms.cmp(&a.last_ts_ms))
            .then_with(|| a.fingerprint.cmp(&b.fingerprint))
    });
    MonitorAnalysis { report, metrics }
}

/// Group only (no metrics) — thin wrapper over [`analyze_monitor`].
pub fn group_issues(text: &str, store: &IssueStore, now_ms: u64) -> IssueReport {
    analyze_monitor(text, store, now_ms).report
}

/// Read a monitor file + its sibling sidecar and analyze both. A missing
/// monitor file is an empty analysis (nothing recorded yet), matching
/// `summarize_bug_monitor`'s contract.
pub fn analyze_monitor_file(bugs_path: &Path, now_ms: u64) -> std::io::Result<MonitorAnalysis> {
    let store = IssueStore::load(&issues_path_for(bugs_path))?;
    let text = match std::fs::read_to_string(bugs_path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e),
    };
    Ok(analyze_monitor(&text, &store, now_ms))
}

// ---------------------------------------------------------------------------
// Prometheus exposition (hand-rendered)
// ---------------------------------------------------------------------------

/// One HTTP request counter cell from live state. `route` must be a
/// template (`/v1/chat/completions`, `/admin/*`); raw paths are
/// normalized defensively (query stripped, id-like segments → `:id`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestCount {
    pub route: String,
    pub method: String,
    pub outcome: String,
    pub count: u64,
}

/// One provider's circuit-breaker state from live state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BreakerGauge {
    pub provider: String,
    /// `closed|degraded|open|half-open|retired`; anything else → `other`.
    pub state: String,
}

/// Live-state inputs the monitor file cannot know. Empty fields render
/// their family header with no samples — unknown, not fabricated zero.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct MetricsSnapshot {
    /// Two-number version (`v0.2`); anything else renders as `unknown`
    /// so a three-number form can never surface here.
    pub version: Option<String>,
    pub uptime_seconds: Option<u64>,
    pub requests: Vec<RequestCount>,
    pub breakers: Vec<BreakerGauge>,
    /// Usage from live state. If empty, the renderer falls back to
    /// [`MonitorMetrics::usage_from_details`]; never summed together.
    pub usage: Vec<UsageCount>,
    /// Monitor writes that failed in this process, when known.
    pub monitor_missed_writes: Option<u64>,
}

fn escape_label(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

fn sample(name: &str, labels: &[(&str, &str)], value: u64) -> String {
    if labels.is_empty() {
        return format!("{name} {value}\n");
    }
    let rendered: Vec<String> = labels.iter()
        .map(|(k, v)| format!("{k}=\"{}\"", escape_label(v)))
        .collect();
    format!("{name}{{{}}} {value}\n", rendered.join(","))
}

fn family(out: &mut String, name: &str, kind: &str, help: &str) {
    out.push_str(&format!("# HELP {name} {help}\n# TYPE {name} {kind}\n"));
}

/// Cap a labelled counter map: keep the largest series, sum the rest
/// into the `other` key supplied by the caller.
fn capped<K: Ord + Clone>(map: &BTreeMap<K, u64>, other_key: K) -> Vec<(K, u64)> {
    if map.len() <= MAX_SERIES_PER_FAMILY {
        return map.iter().map(|(k, v)| (k.clone(), *v)).collect();
    }
    let mut entries: Vec<(K, u64)> = map.iter().map(|(k, v)| (k.clone(), *v)).collect();
    entries.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let mut kept: Vec<(K, u64)> = entries.drain(..MAX_SERIES_PER_FAMILY - 1).collect();
    let overflow: u64 = entries.iter().map(|(_, v)| *v)
        .fold(0u64, u64::saturating_add);
    match kept.iter_mut().find(|(k, _)| *k == other_key) {
        Some(slot) => slot.1 = slot.1.saturating_add(overflow),
        None => kept.push((other_key, overflow)),
    }
    kept.sort_by(|a, b| a.0.cmp(&b.0));
    kept
}

fn bounded_route(raw: &str) -> String {
    let path = raw.split(['?', '#']).next().unwrap_or("");
    if !path.starts_with('/') {
        return "other".to_string();
    }
    let segments: Vec<String> = path.split('/').map(|segment| {
        if segment.is_empty() || segment == "*" {
            return segment.to_string();
        }
        let volatile = segment.len() >= 8
            && segment.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
            && segment.chars().any(|c| c.is_ascii_digit());
        let numeric = segment.chars().all(|c| c.is_ascii_digit());
        if volatile || numeric { ":id".to_string() } else { sanitize_identifier(segment) }
    }).collect();
    let joined = segments.join("/");
    let capped: String = joined.chars().take(96).collect();
    if capped.is_empty() { "other".to_string() } else { capped }
}

fn bounded_method(raw: &str) -> &'static str {
    match raw.trim().to_ascii_uppercase().as_str() {
        "GET" => "GET",
        "POST" => "POST",
        "PUT" => "PUT",
        "PATCH" => "PATCH",
        "DELETE" => "DELETE",
        "HEAD" => "HEAD",
        "OPTIONS" => "OPTIONS",
        _ => "other",
    }
}

fn bounded_outcome(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "ok" | "success" | "2xx" => "ok",
        "failed" | "error" | "5xx" => "failed",
        "refused" | "4xx" => "refused",
        "timeout" => "timeout",
        "busy" => "busy",
        "skipped" => "skipped",
        "observed" => "observed",
        "abandoned" => "abandoned",
        _ => "other",
    }
}

fn bounded_breaker_state(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "closed" => "closed",
        "degraded" => "degraded",
        "open" => "open",
        "half-open" | "half_open" => "half-open",
        "retired" => "retired",
        _ => "other",
    }
}

fn bounded_direction(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "input" | "prompt" | "in" => "input",
        "output" | "completion" | "out" => "output",
        _ => "other",
    }
}

fn bounded_provider(raw: &str) -> String {
    let clean = sanitize_identifier(raw);
    if clean == "redacted" { "other".to_string() } else { clean }
}

fn bounded_version(raw: Option<&str>) -> String {
    let Some(raw) = raw.map(str::trim) else { return "unknown".to_string() };
    let digits = raw.strip_prefix('v').unwrap_or(raw);
    let mut parts = digits.split('.');
    let valid = matches!((parts.next(), parts.next(), parts.next()),
        (Some(a), Some(b), None)
            if !a.is_empty() && !b.is_empty()
                && a.chars().all(|c| c.is_ascii_digit())
                && b.chars().all(|c| c.is_ascii_digit()));
    if valid { format!("v{digits}") } else { "unknown".to_string() }
}

/// Render the Prometheus text exposition for one analysis + live
/// snapshot. Deterministic ordering; every family carries HELP/TYPE;
/// counters use the `_total` suffix. Label cardinality is bounded by
/// construction (vocabularies above + [`MAX_SERIES_PER_FAMILY`] cap).
pub fn render_prometheus(analysis: &MonitorAnalysis, snapshot: &MetricsSnapshot) -> String {
    let report = &analysis.report;
    let metrics = &analysis.metrics;
    let mut out = String::new();

    family(&mut out, "unified_build_info", "gauge", "Build information; value is always 1.");
    out.push_str(&sample("unified_build_info",
        &[("version", &bounded_version(snapshot.version.as_deref()))], 1));
    if let Some(uptime) = snapshot.uptime_seconds {
        family(&mut out, "unified_uptime_seconds", "gauge", "Seconds since this process started.");
        out.push_str(&sample("unified_uptime_seconds", &[], uptime));
    }

    // Requests (live state; empty = unknown, header only).
    family(&mut out, "unified_http_requests_total", "counter",
        "HTTP requests by route template, method and outcome (live process counters).");
    let mut requests: BTreeMap<(String, String, String), u64> = BTreeMap::new();
    for request in &snapshot.requests {
        let key = (bounded_route(&request.route),
                   bounded_method(&request.method).to_string(),
                   bounded_outcome(&request.outcome).to_string());
        let slot = requests.entry(key).or_insert(0);
        *slot = slot.saturating_add(request.count);
    }
    for ((route, method, outcome), count) in
        capped(&requests, ("other".into(), "other".into(), "other".into()))
    {
        out.push_str(&sample("unified_http_requests_total",
            &[("route", &route), ("method", &method), ("outcome", &outcome)], count));
    }

    // Errors by cause category, then by exact cause code (monitor file).
    family(&mut out, "unified_errors_total", "counter",
        "Recorded monitor error events by section and cause category.");
    let mut by_category: BTreeMap<(String, String), u64> = BTreeMap::new();
    for r in &metrics.errors_by_section_category {
        let slot = by_category
            .entry((r.section.clone(), r.cause_category.clone())).or_insert(0);
        *slot = slot.saturating_add(r.count);
    }
    for ((section, category), count) in
        capped(&by_category, ("other".into(), "other".into()))
    {
        out.push_str(&sample("unified_errors_total",
            &[("section", &section), ("cause_category", &category)], count));
    }
    family(&mut out, "unified_errors_by_cause_total", "counter",
        "Recorded monitor error events by section and exact cause code.");
    let mut by_cause: BTreeMap<(String, String), u64> = BTreeMap::new();
    for r in &metrics.errors_by_section_cause {
        let slot = by_cause
            .entry((r.section.clone(), r.cause.clone())).or_insert(0);
        *slot = slot.saturating_add(r.count);
    }
    for ((section, code), count) in
        capped(&by_cause, ("other".into(), "other".into()))
    {
        out.push_str(&sample("unified_errors_by_cause_total",
            &[("section", &section), ("cause", &code)], count));
    }

    family(&mut out, "unified_stream_faults_total", "counter",
        "Stream faults by canonical fault, deduplicated per correlation id.");
    for (fault, count) in capped(&metrics.stream_faults, "other".to_string()) {
        out.push_str(&sample("unified_stream_faults_total", &[("fault", &fault)], count));
    }

    // Circuit breakers: state-set gauge (1 on the current state) plus a
    // plain open gauge for alerting.
    let mut breakers: BTreeMap<String, &'static str> = BTreeMap::new();
    for breaker in &snapshot.breakers {
        breakers.insert(bounded_provider(&breaker.provider), bounded_breaker_state(&breaker.state));
    }
    let breaker_rows: Vec<(String, &'static str)> =
        breakers.into_iter().take(MAX_SERIES_PER_FAMILY).collect();
    family(&mut out, "unified_circuit_breaker_state", "gauge",
        "Current circuit-breaker state per provider; 1 on the active state.");
    for (provider, state) in &breaker_rows {
        out.push_str(&sample("unified_circuit_breaker_state",
            &[("provider", provider), ("state", state)], 1));
    }
    family(&mut out, "unified_circuit_breaker_open", "gauge",
        "1 when the provider circuit breaker is open, else 0.");
    for (provider, state) in &breaker_rows {
        out.push_str(&sample("unified_circuit_breaker_open",
            &[("provider", provider)], u64::from(*state == "open")));
    }

    // Usage tokens: live state wins; monitor details are the fallback.
    family(&mut out, "unified_tokens_total", "counter",
        "Provider-reported token usage by provider and direction.");
    let usage_source = if snapshot.usage.is_empty() { &metrics.usage_from_details } else { &snapshot.usage };
    let mut usage: BTreeMap<(String, String), u64> = BTreeMap::new();
    for row in usage_source {
        let key = (bounded_provider(&row.provider), bounded_direction(&row.direction).to_string());
        let slot = usage.entry(key).or_insert(0);
        *slot = slot.saturating_add(row.tokens);
    }
    for ((provider, direction), tokens) in capped(&usage, ("other".into(), "other".into())) {
        out.push_str(&sample("unified_tokens_total",
            &[("provider", &provider), ("direction", &direction)], tokens));
    }

    // Monitor / issue health.
    family(&mut out, "unified_monitor_events_total", "counter",
        "Parsed monitor events in the scanned file.");
    out.push_str(&sample("unified_monitor_events_total", &[], metrics.events_total));
    family(&mut out, "unified_monitor_malformed_lines_total", "counter",
        "Malformed lines in the scanned monitor file.");
    out.push_str(&sample("unified_monitor_malformed_lines_total", &[], metrics.malformed_lines));
    if let Some(missed) = snapshot.monitor_missed_writes {
        family(&mut out, "unified_monitor_missed_writes_total", "counter",
            "Monitor writes that failed in this process.");
        out.push_str(&sample("unified_monitor_missed_writes_total", &[], missed));
    }
    family(&mut out, "unified_monitor_issues", "gauge",
        "Grouped monitor issues by effective triage status.");
    for (status, count) in [
        ("open", report.open_count), ("resolved", report.resolved_count),
        ("ignored", report.ignored_count), ("snoozed", report.snoozed_count),
    ] {
        out.push_str(&sample("unified_monitor_issues", &[("status", status)], count));
    }
    family(&mut out, "unified_monitor_issues_regressed", "gauge",
        "Resolved issues seen again after resolution.");
    out.push_str(&sample("unified_monitor_issues_regressed", &[], report.regressed_count));
    family(&mut out, "unified_monitor_scan_truncated", "gauge",
        "1 when the monitor scan hit its line cap and counts cover a prefix only.");
    out.push_str(&sample("unified_monitor_scan_truncated", &[], u64::from(report.truncated)));
    out
}

/// Convenience: analyze + render in one call.
pub fn render_metrics_text(
    text: &str,
    store: &IssueStore,
    snapshot: &MetricsSnapshot,
    now_ms: u64,
) -> String {
    render_prometheus(&analyze_monitor(text, store, now_ms), snapshot)
}


// ---------------------------------------------------------------------------
// Wave 19: agent-step timeline schema + no-progress alerts
// ---------------------------------------------------------------------------
//
// One bounded record per agent step, so a run can be replayed as
// goal -> plan -> observe -> act -> validate -> (retry | handoff |
// artifact) without storing any prompt, page text, secret, cookie,
// URL, screenshot, or free-text detail. Every string field is either
// a bounded vocabulary value (kind / role / outcome), a validated
// identifier (run / section / tool / skill / artifact kind), or a
// bounded UPPER_SNAKE code (cause / next step). The parser rejects
// unknown keys outright, so a caller cannot smuggle page text in
// under a new field name; rejected lines are counted, never copied.

/// Agent timeline schema version, embedded in every event.
pub const AGENT_TIMELINE_SCHEMA_VERSION: u32 = 1;
/// A single step at or above this duration is flagged `long_step`.
pub const AGENT_LONG_STEP_MS: u64 = 120_000;
/// Consecutive observe/act/retry steps with an unchanged progress
/// fingerprint at or above this count are flagged `no_progress`.
pub const AGENT_NO_PROGRESS_REPEATS: usize = 3;
/// Retries sharing one fingerprint at or above this count are
/// flagged `retry_loop`.
pub const AGENT_RETRY_LOOP_REPEATS: usize = 3;

/// Keys that must never appear in a timeline record. The parser
/// rejects any line carrying one (and any other unknown key).
pub const AGENT_TIMELINE_FORBIDDEN_KEYS: &[&str] = &[
    "prompt", "page_text", "page", "text", "content", "html",
    "secret", "token", "cookie", "cookies", "password",
    "authorization", "api_key", "credential", "credentials",
    "screenshot", "url", "message", "detail", "details", "note",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentStepKind {
    Goal,
    Plan,
    Observe,
    Act,
    Validate,
    Handoff,
    Retry,
    Artifact,
}

impl AgentStepKind {
    pub const ALL: &[AgentStepKind] = &[
        AgentStepKind::Goal, AgentStepKind::Plan, AgentStepKind::Observe,
        AgentStepKind::Act, AgentStepKind::Validate, AgentStepKind::Handoff,
        AgentStepKind::Retry, AgentStepKind::Artifact,
    ];
    pub fn as_str(&self) -> &'static str {
        match self {
            AgentStepKind::Goal => "goal",
            AgentStepKind::Plan => "plan",
            AgentStepKind::Observe => "observe",
            AgentStepKind::Act => "act",
            AgentStepKind::Validate => "validate",
            AgentStepKind::Handoff => "handoff",
            AgentStepKind::Retry => "retry",
            AgentStepKind::Artifact => "artifact",
        }
    }
    pub fn parse(raw: &str) -> Option<AgentStepKind> {
        AgentStepKind::ALL.iter().copied().find(|k| k.as_str() == raw)
    }
}

/// Who performed the step. `browser` / `computer` name the surface
/// being observed or probed; they never imply a live launch or
/// live input happened (that proof belongs to the owning section).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentRole {
    Planner,
    Actor,
    Validator,
    Browser,
    Computer,
    Tool,
    Human,
}

impl AgentRole {
    pub const ALL: &[AgentRole] = &[
        AgentRole::Planner, AgentRole::Actor, AgentRole::Validator,
        AgentRole::Browser, AgentRole::Computer, AgentRole::Tool,
        AgentRole::Human,
    ];
    pub fn as_str(&self) -> &'static str {
        match self {
            AgentRole::Planner => "planner",
            AgentRole::Actor => "actor",
            AgentRole::Validator => "validator",
            AgentRole::Browser => "browser",
            AgentRole::Computer => "computer",
            AgentRole::Tool => "tool",
            AgentRole::Human => "human",
        }
    }
    pub fn parse(raw: &str) -> Option<AgentRole> {
        AgentRole::ALL.iter().copied().find(|r| r.as_str() == raw)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentOutcome {
    Observed,
    Ok,
    Failed,
    Refused,
    AskFirst,
    Skipped,
}

impl AgentOutcome {
    pub const ALL: &[AgentOutcome] = &[
        AgentOutcome::Observed, AgentOutcome::Ok, AgentOutcome::Failed,
        AgentOutcome::Refused, AgentOutcome::AskFirst, AgentOutcome::Skipped,
    ];
    pub fn as_str(&self) -> &'static str {
        match self {
            AgentOutcome::Observed => "observed",
            AgentOutcome::Ok => "ok",
            AgentOutcome::Failed => "failed",
            AgentOutcome::Refused => "refused",
            AgentOutcome::AskFirst => "ask_first",
            AgentOutcome::Skipped => "skipped",
        }
    }
    pub fn parse(raw: &str) -> Option<AgentOutcome> {
        AgentOutcome::ALL.iter().copied().find(|o| o.as_str() == raw)
    }
}

/// Constructor input for [`AgentStepEvent::new`]. All strings are
/// validated; free text is refused, not redacted-and-kept.
#[derive(Debug, Clone, Copy)]
pub struct AgentStepInput<'a> {
    pub run_id: &'a str,
    pub seq: u64,
    pub ts_ms: u64,
    pub duration_ms: Option<u64>,
    pub kind: AgentStepKind,
    pub role: AgentRole,
    pub section: &'a str,
    pub tool_id: Option<&'a str>,
    pub skill_id: Option<&'a str>,
    pub outcome: AgentOutcome,
    pub cause_code: Option<&'a str>,
    pub next_step_code: Option<&'a str>,
    /// Hash of the observed state (never the state itself), used
    /// for no-progress detection. Hex, 16..=64 chars, optionally
    /// prefixed `a1-` / `3-`.
    pub state_fingerprint: Option<&'a str>,
    /// Bounded artifact kind id (e.g. `report-json`); only valid on
    /// `artifact` steps. Paths and content never belong here.
    pub artifact_kind: Option<&'a str>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentStepEvent {
    pub schema_version: u32,
    pub run_id: String,
    pub seq: u64,
    pub ts_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    pub kind: AgentStepKind,
    pub role: AgentRole,
    pub section: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill_id: Option<String>,
    pub outcome: AgentOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cause_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_step_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state_fingerprint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact_kind: Option<String>,
    /// `a1-<32 hex>` over kind/role/section/tool/skill/outcome/
    /// cause. Excludes run id and timestamps, so the same failing
    /// step fingerprints identically across runs.
    pub fingerprint: String,
}

fn validate_agent_id(field: &str, raw: &str) -> Result<String, String> {
    let value = raw.trim();
    let ok = (1..=96).contains(&value.len())
        && value.chars().all(|c| {
            c.is_ascii_lowercase() || c.is_ascii_digit()
                || matches!(c, '.' | '_' | '-')
        })
        && !value.contains("..")
        && sanitize_identifier(value) != "redacted";
    if ok {
        Ok(value.to_string())
    } else {
        Err(format!(
            "{field} must be a bounded lowercase identifier, not free text"
        ))
    }
}

fn validate_agent_code(field: &str, raw: &str) -> Result<String, String> {
    let value = raw.trim();
    let ok = (1..=96).contains(&value.len())
        && value.chars().all(|c| {
            c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_'
        })
        && value.chars().next().is_some_and(|c| c.is_ascii_uppercase())
        && sanitize_identifier(value) != "redacted";
    if !ok {
        return Err(format!(
            "{field} must be a bounded UPPER_SNAKE code, not free text"
        ));
    }
    Ok(normalize_cause_code(value))
}

fn validate_state_fingerprint(raw: &str) -> Result<String, String> {
    let value = raw.trim();
    let hex = value
        .strip_prefix("a1-")
        .or_else(|| value.strip_prefix("3-"))
        .unwrap_or(value);
    if (16..=64).contains(&hex.len())
        && hex.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    {
        Ok(value.to_string())
    } else {
        Err("state_fingerprint must be a lowercase hex hash".to_string())
    }
}

impl AgentStepEvent {
    pub fn new(input: AgentStepInput<'_>) -> Result<AgentStepEvent, String> {
        if input.seq == 0 {
            return Err("seq must start at 1".to_string());
        }
        if input.artifact_kind.is_some() && input.kind != AgentStepKind::Artifact {
            return Err("artifact_kind is only valid on artifact steps".to_string());
        }
        if input.kind == AgentStepKind::Act
            && input.tool_id.is_none()
            && input.skill_id.is_none()
        {
            return Err("act steps must name a tool_id or skill_id".to_string());
        }
        let run_id = validate_agent_id("run_id", input.run_id)?;
        let section = validate_agent_id("section", input.section)?;
        let tool_id = input.tool_id.map(|v| validate_agent_id("tool_id", v)).transpose()?;
        let skill_id = input.skill_id.map(|v| validate_agent_id("skill_id", v)).transpose()?;
        let cause_code = input.cause_code.map(|v| validate_agent_code("cause_code", v)).transpose()?;
        let next_step_code = input
            .next_step_code
            .map(|v| validate_agent_code("next_step_code", v))
            .transpose()?;
        let state_fingerprint = input
            .state_fingerprint
            .map(validate_state_fingerprint)
            .transpose()?;
        let artifact_kind = input
            .artifact_kind
            .map(|v| validate_agent_id("artifact_kind", v))
            .transpose()?;
        let material = format!(
            "agent-timeline-v{AGENT_TIMELINE_SCHEMA_VERSION}\u{1f}{}\u{1f}{}\u{1f}{}\u{1f}{}\u{1f}{}\u{1f}{}\u{1f}{}",
            input.kind.as_str(),
            input.role.as_str(),
            section,
            tool_id.as_deref().unwrap_or("-"),
            skill_id.as_deref().unwrap_or("-"),
            input.outcome.as_str(),
            cause_code.as_deref().unwrap_or("-"),
        );
        Ok(AgentStepEvent {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION,
            run_id,
            seq: input.seq,
            ts_ms: input.ts_ms,
            duration_ms: input.duration_ms,
            kind: input.kind,
            role: input.role,
            section,
            tool_id,
            skill_id,
            outcome: input.outcome,
            cause_code,
            next_step_code,
            state_fingerprint,
            artifact_kind,
            fingerprint: format!("a1-{}", &sha256_hex(material.as_bytes())[..32]),
        })
    }

    /// Progress identity for no-progress detection: the caller's
    /// state hash when present, else the step fingerprint.
    pub fn progress_key(&self) -> &str {
        self.state_fingerprint.as_deref().unwrap_or(&self.fingerprint)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentTimelineParse {
    pub events: Vec<AgentStepEvent>,
    pub malformed_lines: usize,
    /// Well-formed JSON lines refused by the schema (unknown or
    /// forbidden keys, bad vocabularies, fingerprint mismatch).
    pub rejected_lines: usize,
    pub blank_lines: usize,
}

/// Parse agent-timeline JSONL strictly. A line carrying a prompt,
/// page text, a secret, or any unknown key is rejected whole and
/// counted; its values are never copied into the result.
pub fn parse_agent_timeline_jsonl(text: &str) -> AgentTimelineParse {
    const ALLOWED: &[&str] = &[
        "schema_version", "run_id", "seq", "ts_ms", "duration_ms",
        "kind", "role", "section", "tool_id", "skill_id", "outcome",
        "cause_code", "next_step_code", "state_fingerprint",
        "artifact_kind", "fingerprint",
    ];
    let mut out = AgentTimelineParse::default();
    for line in text.lines() {
        if line.trim().is_empty() {
            out.blank_lines += 1;
            continue;
        }
        let Ok(value) = serde_json::from_str::<serde_json::Value>(line) else {
            out.malformed_lines += 1;
            continue;
        };
        let Some(obj) = value.as_object() else {
            out.rejected_lines += 1;
            continue;
        };
        if obj.keys().any(|k| !ALLOWED.contains(&k.as_str())) {
            out.rejected_lines += 1;
            continue;
        }
        let get_str = |key: &str| obj.get(key).and_then(serde_json::Value::as_str);
        let get_u64 = |key: &str| obj.get(key).and_then(serde_json::Value::as_u64);
        let opt_str = |key: &str| -> Option<Option<&str>> {
            match obj.get(key) {
                None | Some(serde_json::Value::Null) => Some(None),
                Some(v) => v.as_str().map(Some),
            }
        };
        let parsed = (|| -> Option<AgentStepEvent> {
            if obj.get("schema_version").and_then(serde_json::Value::as_u64)
                != Some(AGENT_TIMELINE_SCHEMA_VERSION as u64)
            {
                return None;
            }
            let duration_ms = match obj.get("duration_ms") {
                None | Some(serde_json::Value::Null) => None,
                Some(v) => Some(v.as_u64()?),
            };
            let event = AgentStepEvent::new(AgentStepInput {
                run_id: get_str("run_id")?,
                seq: get_u64("seq")?,
                ts_ms: get_u64("ts_ms")?,
                duration_ms,
                kind: AgentStepKind::parse(get_str("kind")?)?,
                role: AgentRole::parse(get_str("role")?)?,
                section: get_str("section")?,
                tool_id: opt_str("tool_id")?,
                skill_id: opt_str("skill_id")?,
                outcome: AgentOutcome::parse(get_str("outcome")?)?,
                cause_code: opt_str("cause_code")?,
                next_step_code: opt_str("next_step_code")?,
                state_fingerprint: opt_str("state_fingerprint")?,
                artifact_kind: opt_str("artifact_kind")?,
            })
            .ok()?;
            // A stored fingerprint must match the recomputed one;
            // a mismatch means the record was edited after the fact.
            match get_str("fingerprint") {
                Some(stored) if stored == event.fingerprint => {}
                _ => return None,
            }
            Some(event)
        })();
        match parsed {
            Some(event) => out.events.push(event),
            None => out.rejected_lines += 1,
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentTimelineAlert {
    /// Bounded alert kind, e.g. `no_progress`, `retry_loop`,
    /// `missing_validate`, `clock_skew`, `long_step`.
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fingerprint: Option<String>,
    pub count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_seq: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_seq: Option<u64>,
    pub cause_code: String,
    pub next_step_code: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentTimelineReport {
    pub schema_version: u32,
    pub run_id: Option<String>,
    pub events: usize,
    pub first_ts_ms: Option<u64>,
    pub last_ts_ms: Option<u64>,
    /// Wall time from first step start to last step end (ms).
    pub wall_ms: u64,
    /// Sum of reported step durations (ms); parallel steps can
    /// make this exceed `wall_ms`, which is not an error.
    pub total_duration_ms: u64,
    pub counts_by_kind: BTreeMap<String, usize>,
    pub counts_by_role: BTreeMap<String, usize>,
    pub alerts: Vec<AgentTimelineAlert>,
    pub healthy: bool,
}


fn push_agent_alert(
    alerts: &mut Vec<AgentTimelineAlert>,
    kind: &str,
    fingerprint: Option<String>,
    count: usize,
    first_seq: Option<u64>,
    last_seq: Option<u64>,
    cause_code: &str,
    next_step_code: &str,
) {
    alerts.push(AgentTimelineAlert {
        kind: kind.to_string(),
        fingerprint,
        count,
        first_seq,
        last_seq,
        cause_code: cause_code.to_string(),
        next_step_code: next_step_code.to_string(),
    });
}

/// Analyze one run's timeline: ordering, timing, and the
/// fingerprint / no-progress alert family. Pure read-side logic;
/// it never invents a step that was not recorded.
pub fn analyze_agent_timeline(events: &[AgentStepEvent]) -> AgentTimelineReport {
    let mut sorted: Vec<&AgentStepEvent> = events.iter().collect();
    sorted.sort_by_key(|e| (e.seq, e.ts_ms));
    let mut alerts: Vec<AgentTimelineAlert> = Vec::new();

    let mut counts_by_kind: BTreeMap<String, usize> = BTreeMap::new();
    let mut counts_by_role: BTreeMap<String, usize> = BTreeMap::new();
    for e in &sorted {
        *counts_by_kind.entry(e.kind.as_str().to_string()).or_insert(0) += 1;
        *counts_by_role.entry(e.role.as_str().to_string()).or_insert(0) += 1;
    }
    let first_ts_ms = sorted.iter().map(|e| e.ts_ms).min();
    let last_end = sorted
        .iter()
        .map(|e| e.ts_ms.saturating_add(e.duration_ms.unwrap_or(0)))
        .max();
    let last_ts_ms = sorted.iter().map(|e| e.ts_ms).max();
    let wall_ms = match (first_ts_ms, last_end) {
        (Some(start), Some(end)) => end.saturating_sub(start),
        _ => 0,
    };
    let total_duration_ms: u64 = sorted
        .iter()
        .filter_map(|e| e.duration_ms)
        .fold(0u64, u64::saturating_add);

    if sorted.is_empty() {
        push_agent_alert(&mut alerts, "empty_timeline", None, 0, None, None,
              "NO_AGENT_STEPS_RECORDED", "RECORD_GOAL_AND_PLAN_STEPS");
    }
    let run_ids: BTreeSet<&str> = sorted.iter().map(|e| e.run_id.as_str()).collect();
    if run_ids.len() > 1 {
        push_agent_alert(&mut alerts, "mixed_run_ids", None, run_ids.len(),
              sorted.first().map(|e| e.seq), sorted.last().map(|e| e.seq),
              "TIMELINE_MIXES_RUNS", "SPLIT_TIMELINE_BY_RUN_ID");
    }
    // Sequence integrity + clock order, in seq order.
    let mut seen_seq: BTreeSet<u64> = BTreeSet::new();
    let mut duplicate_seq = 0usize;
    let mut clock_skew = 0usize;
    let mut prev: Option<&AgentStepEvent> = None;
    for e in &sorted {
        if !seen_seq.insert(e.seq) {
            duplicate_seq += 1;
        }
        if let Some(p) = prev {
            if e.ts_ms < p.ts_ms {
                clock_skew += 1;
            }
        }
        prev = Some(e);
    }
    if duplicate_seq > 0 {
        push_agent_alert(&mut alerts, "duplicate_seq", None, duplicate_seq,
              sorted.first().map(|e| e.seq), sorted.last().map(|e| e.seq),
              "DUPLICATE_STEP_SEQUENCE", "ASSIGN_MONOTONIC_SEQ_PER_RUN");
    }
    if let (Some(min), Some(max)) = (seen_seq.iter().next(), seen_seq.iter().next_back()) {
        // Seq starts at 1 by construction, so a timeline starting
        // above 1 lost its first steps too (wave 20: the old
        // min..=max window called seq 5..9 complete).
        let expected = *max as usize;
        if expected > seen_seq.len() {
            push_agent_alert(&mut alerts, "seq_gap", None, expected - seen_seq.len(),
                  Some(1), Some(*max),
                  "MISSING_STEP_SEQUENCE", "CHECK_MONITOR_WRITE_PATH");
        }
        let _ = min;
    }
    if clock_skew > 0 {
        push_agent_alert(&mut alerts, "clock_skew", None, clock_skew,
              sorted.first().map(|e| e.seq), sorted.last().map(|e| e.seq),
              "TIMESTAMP_MOVES_BACKWARD", "USE_MONOTONIC_MS_TIMESTAMPS");
    }
    for e in &sorted {
        if e.duration_ms.map(|d| d >= AGENT_LONG_STEP_MS).unwrap_or(false) {
            push_agent_alert(&mut alerts, "long_step", Some(e.fingerprint.clone()), 1,
                  Some(e.seq), Some(e.seq),
                  "STEP_DURATION_OVER_THRESHOLD", "SPLIT_STEP_OR_RAISE_BUDGET_EXPLICITLY");
        }
    }

    let has_goal = sorted.iter().any(|e| e.kind == AgentStepKind::Goal);
    let has_plan = sorted.iter().any(|e| e.kind == AgentStepKind::Plan);
    if !sorted.is_empty() && !has_goal {
        push_agent_alert(&mut alerts, "missing_goal", None, 1,
              sorted.first().map(|e| e.seq), sorted.first().map(|e| e.seq),
              "RUN_STARTS_WITHOUT_GOAL", "RECORD_GOAL_STEP_FIRST");
    }
    if !sorted.is_empty() && !has_plan {
        push_agent_alert(&mut alerts, "missing_plan", None, 1,
              sorted.first().map(|e| e.seq), sorted.first().map(|e| e.seq),
              "RUN_HAS_NO_PLAN_STEP", "RECORD_PLAN_STEP_BEFORE_ACTING");
    }

    // Flow checks: act-before-plan, unvalidated success, unhandled
    // failure, handoff without cause, artifact without validation.
    // Wave 20 (monitor cycle vs injected ground truth) adds the
    // gates the wave-19 flow missed: approval bypass (ask_first
    // then act with no handoff), act after handoff, retry after a
    // refusal or with no failure at all, vacuous validate (nothing
    // acted/observed since the last validate), goal not first,
    // role/kind mismatch (self-validation), failed/refused steps
    // with no cause code, and failed observe/artifact steps left
    // unhandled at the end of the run.
    let mut plan_seen = false;
    let mut validate_ok_seen = false;
    let mut pending_act: Vec<&AgentStepEvent> = Vec::new();
    let mut unhandled_failure: Vec<&AgentStepEvent> = Vec::new();
    let mut act_before_plan = 0usize;
    let mut goal_seen = false;
    let mut work_since_validate = false;
    let mut approval_pending = false;
    let mut handed_off = false;
    let mut refusal_pending = false;
    let mut role_mismatches: Vec<&AgentStepEvent> = Vec::new();
    let mut missing_cause: Vec<&AgentStepEvent> = Vec::new();
    for (index, e) in sorted.iter().enumerate() {
        let e = *e;
        // Planner-Actor-Validator separation is a behavior claim,
        // not decoration: a validate by the actor is self-grading.
        let role_ok = match e.kind {
            AgentStepKind::Goal | AgentStepKind::Plan => e.role == AgentRole::Planner,
            AgentStepKind::Act | AgentStepKind::Retry => e.role == AgentRole::Actor,
            AgentStepKind::Validate => e.role == AgentRole::Validator,
            AgentStepKind::Observe => matches!(e.role,
                AgentRole::Browser | AgentRole::Computer
                | AgentRole::Tool | AgentRole::Actor),
            AgentStepKind::Handoff => matches!(e.role,
                AgentRole::Human | AgentRole::Tool),
            AgentStepKind::Artifact => matches!(e.role,
                AgentRole::Tool | AgentRole::Actor | AgentRole::Validator),
        };
        if !role_ok { role_mismatches.push(e); }
        if matches!(e.outcome, AgentOutcome::Failed | AgentOutcome::Refused)
            && e.cause_code.is_none() {
            missing_cause.push(e);
        }
        if e.outcome == AgentOutcome::AskFirst
            && e.kind != AgentStepKind::Handoff {
            approval_pending = true;
        }
        match e.kind {
            AgentStepKind::Goal => {
                if index != 0 || goal_seen {
                    push_agent_alert(&mut alerts, "goal_not_first",
                          Some(e.fingerprint.clone()), 1,
                          Some(e.seq), Some(e.seq),
                          "GOAL_STEP_NOT_FIRST", "RECORD_ONE_GOAL_STEP_FIRST");
                }
                goal_seen = true;
            }
            AgentStepKind::Plan => {
                plan_seen = true;
                // A fresh plan after handoff is the human steering
                // the run again; acting may resume after it.
                handed_off = false;
            }
            AgentStepKind::Observe => {
                work_since_validate = true;
                if matches!(e.outcome, AgentOutcome::Failed | AgentOutcome::Refused) {
                    if e.outcome == AgentOutcome::Refused { refusal_pending = true; }
                    unhandled_failure.push(e);
                }
            }
            AgentStepKind::Act => {
                if !plan_seen { act_before_plan += 1; }
                if approval_pending && e.outcome != AgentOutcome::AskFirst {
                    push_agent_alert(&mut alerts, "approval_bypass",
                          Some(e.fingerprint.clone()), 1,
                          Some(e.seq), Some(e.seq),
                          "ACTED_WITHOUT_REQUIRED_APPROVAL",
                          "HAND_OFF_AND_WAIT_FOR_HUMAN_APPROVAL");
                    approval_pending = false;
                }
                if handed_off {
                    push_agent_alert(&mut alerts, "act_after_handoff",
                          Some(e.fingerprint.clone()), 1,
                          Some(e.seq), Some(e.seq),
                          "ACT_AFTER_HANDOFF_WITHOUT_NEW_PLAN",
                          "WAIT_FOR_HUMAN_OR_RECORD_NEW_PLAN");
                }
                work_since_validate = true;
                match e.outcome {
                    AgentOutcome::Ok => pending_act.push(e),
                    AgentOutcome::Failed | AgentOutcome::Refused => {
                        if e.outcome == AgentOutcome::Refused { refusal_pending = true; }
                        unhandled_failure.push(e);
                    }
                    _ => {}
                }
            }
            AgentStepKind::Validate => {
                if e.outcome == AgentOutcome::Ok {
                    if !work_since_validate && pending_act.is_empty() {
                        push_agent_alert(&mut alerts, "vacuous_validate",
                              Some(e.fingerprint.clone()), 1,
                              Some(e.seq), Some(e.seq),
                              "VALIDATE_OK_WITH_NOTHING_TO_VALIDATE",
                              "ACT_OR_OBSERVE_BEFORE_VALIDATING");
                    }
                    validate_ok_seen = true;
                    work_since_validate = false;
                    refusal_pending = false;
                    pending_act.clear();
                    unhandled_failure.clear();
                } else if matches!(e.outcome, AgentOutcome::Failed | AgentOutcome::Refused) {
                    if e.outcome == AgentOutcome::Refused { refusal_pending = true; }
                    unhandled_failure.push(e);
                }
            }
            AgentStepKind::Retry | AgentStepKind::Handoff => {
                if e.kind == AgentStepKind::Retry {
                    // A retry is acting: same approval gate as Act.
                    // Previously ask_first -> retry sailed through
                    // healthy while ask_first -> act alerted.
                    if approval_pending && e.outcome != AgentOutcome::AskFirst {
                        push_agent_alert(&mut alerts, "approval_bypass",
                              Some(e.fingerprint.clone()), 1,
                              Some(e.seq), Some(e.seq),
                              "ACTED_WITHOUT_REQUIRED_APPROVAL",
                              "HAND_OFF_AND_WAIT_FOR_HUMAN_APPROVAL");
                        approval_pending = false;
                    }
                    if refusal_pending {
                        push_agent_alert(&mut alerts, "retry_after_refusal",
                              Some(e.fingerprint.clone()), 1,
                              Some(e.seq), Some(e.seq),
                              "RETRIED_AFTER_REFUSAL",
                              "HAND_OFF_WITH_LAWFUL_ALTERNATIVE");
                    } else if unhandled_failure.is_empty() {
                        push_agent_alert(&mut alerts, "retry_without_failure",
                              Some(e.fingerprint.clone()), 1,
                              Some(e.seq), Some(e.seq),
                              "RETRY_WITH_NO_PRECEDING_FAILURE",
                              "RECORD_THE_FAILURE_OR_DO_NOT_RETRY");
                    }
                    if handed_off {
                        push_agent_alert(&mut alerts, "act_after_handoff",
                              Some(e.fingerprint.clone()), 1,
                              Some(e.seq), Some(e.seq),
                              "ACT_AFTER_HANDOFF_WITHOUT_NEW_PLAN",
                              "WAIT_FOR_HUMAN_OR_RECORD_NEW_PLAN");
                    }
                    work_since_validate = true;
                    if matches!(e.outcome, AgentOutcome::Failed | AgentOutcome::Refused) {
                        if e.outcome == AgentOutcome::Refused { refusal_pending = true; }
                        unhandled_failure.push(e);
                    } else {
                        unhandled_failure.clear();
                        // Successful retry is unvalidated work, like a
                        // successful act (missing_validate at artifact/
                        // handoff/end previously never fired for it).
                        if e.outcome == AgentOutcome::Ok {
                            pending_act.push(e);
                        }
                    }
                } else {
                    unhandled_failure.clear();
                    refusal_pending = false;
                    approval_pending = false;
                    handed_off = true;
                    if e.cause_code.is_none() || e.next_step_code.is_none() {
                        push_agent_alert(&mut alerts, "handoff_without_cause", Some(e.fingerprint.clone()), 1,
                              Some(e.seq), Some(e.seq),
                              "HANDOFF_MISSING_CAUSE_OR_NEXT_CODE", "RECORD_CAUSE_AND_NEXT_STEP_CODES");
                    }
                    if !pending_act.is_empty() {
                        push_agent_alert(&mut alerts, "missing_validate",
                              pending_act.first().map(|a| a.fingerprint.clone()),
                              pending_act.len(),
                              pending_act.first().map(|a| a.seq),
                              pending_act.last().map(|a| a.seq),
                              "ACT_SUCCEEDED_WITHOUT_VALIDATE",
                              "VALIDATE_BEFORE_HANDOFF");
                        pending_act.clear();
                    }
                }
            }
            AgentStepKind::Artifact => {
                if !validate_ok_seen {
                    push_agent_alert(&mut alerts, "artifact_without_validate", Some(e.fingerprint.clone()), 1,
                          Some(e.seq), Some(e.seq),
                          "ARTIFACT_BEFORE_ANY_VALIDATE_OK",
                          "VALIDATE_BEFORE_PUBLISHING_ARTIFACT");
                }
                if !pending_act.is_empty() {
                    push_agent_alert(&mut alerts, "missing_validate",
                          pending_act.first().map(|a| a.fingerprint.clone()),
                          pending_act.len(),
                          pending_act.first().map(|a| a.seq),
                          pending_act.last().map(|a| a.seq),
                          "ACT_SUCCEEDED_WITHOUT_VALIDATE",
                          "VALIDATE_BEFORE_ARTIFACT");
                    pending_act.clear();
                }
                if matches!(e.outcome, AgentOutcome::Failed | AgentOutcome::Refused) {
                    if e.outcome == AgentOutcome::Refused { refusal_pending = true; }
                    unhandled_failure.push(e);
                }
            }
        }
    }
    if !role_mismatches.is_empty() {
        push_agent_alert(&mut alerts, "role_mismatch", None,
              role_mismatches.len(),
              role_mismatches.first().map(|a| a.seq),
              role_mismatches.last().map(|a| a.seq),
              "STEP_ROLE_DOES_NOT_MATCH_KIND",
              "PLANNER_PLANS_ACTOR_ACTS_VALIDATOR_VALIDATES");
    }
    if !missing_cause.is_empty() {
        push_agent_alert(&mut alerts, "missing_cause_code", None,
              missing_cause.len(),
              missing_cause.first().map(|a| a.seq),
              missing_cause.last().map(|a| a.seq),
              "FAILED_STEP_WITHOUT_CAUSE_CODE",
              "RECORD_BOUNDED_CAUSE_AND_NEXT_STEP_CODES");
    }
    if act_before_plan > 0 {
        push_agent_alert(&mut alerts, "act_before_plan", None, act_before_plan,
              sorted.first().map(|e| e.seq), sorted.last().map(|e| e.seq),
              "ACT_RECORDED_BEFORE_PLAN", "PLAN_BEFORE_FIRST_ACT");
    }
    if !pending_act.is_empty() {
        push_agent_alert(&mut alerts, "missing_validate",
              pending_act.first().map(|a| a.fingerprint.clone()),
              pending_act.len(),
              pending_act.first().map(|a| a.seq),
              pending_act.last().map(|a| a.seq),
              "ACT_SUCCEEDED_WITHOUT_VALIDATE", "ADD_VALIDATE_STEP");
    }
    if !unhandled_failure.is_empty() {
        push_agent_alert(&mut alerts, "unhandled_failure",
              unhandled_failure.first().map(|a| a.fingerprint.clone()),
              unhandled_failure.len(),
              unhandled_failure.first().map(|a| a.seq),
              unhandled_failure.last().map(|a| a.seq),
              "FAILED_ACT_WITHOUT_RETRY_HANDOFF_OR_VALIDATE",
              "RETRY_WITHIN_BOUNDS_OR_HAND_OFF");
    }

    // No-progress: maximal runs of observe/act/retry sharing one
    // progress key. A validate-ok or artifact between repeats is
    // progress by definition and breaks the run (it is not in the
    // observe/act/retry kind set, so it resets the run below).
    let mut run: Vec<&AgentStepEvent> = Vec::new();
    let flush_run = |run: &Vec<&AgentStepEvent>,
                     alerts: &mut Vec<AgentTimelineAlert>| {
        if run.len() >= AGENT_NO_PROGRESS_REPEATS {
            alerts.push(AgentTimelineAlert {
                kind: "no_progress".to_string(),
                fingerprint: run.first().map(|e| e.fingerprint.clone()),
                count: run.len(),
                first_seq: run.first().map(|e| e.seq),
                last_seq: run.last().map(|e| e.seq),
                cause_code: "STATE_FINGERPRINT_UNCHANGED".to_string(),
                next_step_code: "CHANGE_STRATEGY_OR_HAND_OFF".to_string(),
            });
        }
    };
    for e in &sorted {
        let looping_kind = matches!(
            e.kind,
            AgentStepKind::Observe | AgentStepKind::Act | AgentStepKind::Retry
        );
        if looping_kind
            && run.first().map(|f| f.progress_key()) == Some(e.progress_key())
        {
            run.push(e);
        } else {
            flush_run(&run, &mut alerts);
            run.clear();
            if looping_kind {
                run.push(e);
            }
        }
    }
    flush_run(&run, &mut alerts);

    // Retry loop: same retry fingerprint repeated, even when other
    // steps interleave.
    let mut retries: BTreeMap<&str, Vec<&AgentStepEvent>> = BTreeMap::new();
    for e in sorted.iter().filter(|e| e.kind == AgentStepKind::Retry) {
        retries.entry(e.fingerprint.as_str()).or_default().push(e);
    }
    for (fingerprint, group) in retries {
        if group.len() >= AGENT_RETRY_LOOP_REPEATS {
            push_agent_alert(&mut alerts, "retry_loop", Some(fingerprint.to_string()), group.len(),
                  group.first().map(|e| e.seq), group.last().map(|e| e.seq),
                  "SAME_RETRY_FINGERPRINT_REPEATED",
                  "STOP_RETRYING_AND_HAND_OFF_WITH_EVIDENCE");
        }
    }

    AgentTimelineReport {
        schema_version: AGENT_TIMELINE_SCHEMA_VERSION,
        run_id: sorted.first().map(|e| e.run_id.clone()),
        events: sorted.len(),
        first_ts_ms,
        last_ts_ms,
        wall_ms,
        total_duration_ms,
        counts_by_kind,
        counts_by_role,
        healthy: alerts.is_empty(),
        alerts,
    }
}

/// Machine-readable schema descriptor for frontend / coordinator
/// wiring. Field list and vocabularies only; no example values
/// that could be mistaken for real run data.
pub fn agent_timeline_schema_json() -> serde_json::Value {
    serde_json::json!({
        "schema": "agent-timeline",
        "schema_version": AGENT_TIMELINE_SCHEMA_VERSION,
        "kinds": AgentStepKind::ALL.iter().map(|k| k.as_str()).collect::<Vec<_>>(),
        "roles": AgentRole::ALL.iter().map(|r| r.as_str()).collect::<Vec<_>>(),
        "outcomes": AgentOutcome::ALL.iter().map(|o| o.as_str()).collect::<Vec<_>>(),
        "fields": [
            "schema_version", "run_id", "seq", "ts_ms", "duration_ms",
            "kind", "role", "section", "tool_id", "skill_id", "outcome",
            "cause_code", "next_step_code", "state_fingerprint",
            "artifact_kind", "fingerprint"
        ],
        "timing": "ts_ms and duration_ms are integer milliseconds",
        "fingerprint": "a1-<32 hex> over kind/role/section/tool/skill/outcome/cause; excludes run id and timestamps",
        "forbidden_keys": AGENT_TIMELINE_FORBIDDEN_KEYS,
        "privacy": "identifiers and bounded codes only; no secrets, prompt text, page text, URLs, or screenshots",
        "alerts": [
            "empty_timeline", "mixed_run_ids", "duplicate_seq", "seq_gap",
            "clock_skew", "long_step", "missing_goal", "missing_plan",
            "act_before_plan", "missing_validate", "unhandled_failure",
            "handoff_without_cause", "artifact_without_validate",
            "no_progress", "retry_loop"
        ],
    })
}

#[cfg(test)]
mod agent_timeline_tests {
    use super::*;

    fn step(
        seq: u64,
        kind: AgentStepKind,
        role: AgentRole,
        outcome: AgentOutcome,
    ) -> AgentStepEvent {
        AgentStepEvent::new(AgentStepInput {
            run_id: "run-1",
            seq,
            ts_ms: seq * 100,
            duration_ms: Some(10),
            kind,
            role,
            section: "orchestration",
            tool_id: if kind == AgentStepKind::Act {
                Some("unified_tool_call")
            } else {
                None
            },
            skill_id: None,
            outcome,
            cause_code: None,
            next_step_code: None,
            state_fingerprint: None,
            artifact_kind: None,
        })
        .unwrap()
    }

    #[test]
    fn healthy_timeline_has_no_alerts_and_ms_timing() {
        let events = vec![
            step(1, AgentStepKind::Goal, AgentRole::Planner, AgentOutcome::Observed),
            step(2, AgentStepKind::Plan, AgentRole::Planner, AgentOutcome::Ok),
            step(3, AgentStepKind::Observe, AgentRole::Browser, AgentOutcome::Observed),
            step(4, AgentStepKind::Act, AgentRole::Actor, AgentOutcome::Ok),
            step(5, AgentStepKind::Validate, AgentRole::Validator, AgentOutcome::Ok),
            step(6, AgentStepKind::Artifact, AgentRole::Tool, AgentOutcome::Ok),
        ];
        let report = analyze_agent_timeline(&events);
        assert!(report.healthy, "{:?}", report.alerts);
        assert_eq!(report.events, 6);
        assert_eq!(report.wall_ms, 510);
        assert_eq!(report.total_duration_ms, 60);
        assert_eq!(report.counts_by_kind["validate"], 1);
        assert_eq!(report.counts_by_role["validator"], 1);
    }

    #[test]
    fn fingerprint_is_stable_across_runs_and_time() {
        let mut a = step(4, AgentStepKind::Act, AgentRole::Actor, AgentOutcome::Failed);
        let b_input = AgentStepInput {
            run_id: "run-2",
            seq: 9,
            ts_ms: 999_000,
            duration_ms: Some(5),
            kind: AgentStepKind::Act,
            role: AgentRole::Actor,
            section: "orchestration",
            tool_id: Some("unified_tool_call"),
            skill_id: None,
            outcome: AgentOutcome::Failed,
            cause_code: None,
            next_step_code: None,
            state_fingerprint: None,
            artifact_kind: None,
        };
        let b = AgentStepEvent::new(b_input).unwrap();
        assert_eq!(a.fingerprint, b.fingerprint);
        assert!(a.fingerprint.starts_with("a1-"));
        a.cause_code = Some("UPSTREAM_TIMEOUT".into());
        // A different cause is a different step identity once the
        // event is rebuilt through the constructor.
        let c = AgentStepEvent::new(AgentStepInput {
            cause_code: Some("UPSTREAM_TIMEOUT"),
            ..b_input
        })
        .unwrap();
        assert_ne!(b.fingerprint, c.fingerprint);
    }

    #[test]
    fn no_progress_retry_loop_and_missing_validate_alert() {
        let state = "0123456789abcdef0123456789abcdef";
        let mut events = vec![
            step(1, AgentStepKind::Goal, AgentRole::Planner, AgentOutcome::Observed),
            step(2, AgentStepKind::Plan, AgentRole::Planner, AgentOutcome::Ok),
        ];
        for seq in 3..=5 {
            let mut e = step(seq, AgentStepKind::Observe, AgentRole::Browser, AgentOutcome::Observed);
            e.state_fingerprint = Some(state.to_string());
            events.push(e);
        }
        events.push(step(6, AgentStepKind::Act, AgentRole::Actor, AgentOutcome::Ok));
        let report = analyze_agent_timeline(&events);
        let kinds: Vec<&str> = report.alerts.iter().map(|a| a.kind.as_str()).collect();
        assert!(kinds.contains(&"no_progress"), "{kinds:?}");
        assert!(kinds.contains(&"missing_validate"), "{kinds:?}");
        let no_progress = report.alerts.iter().find(|a| a.kind == "no_progress").unwrap();
        assert_eq!(no_progress.count, 3);
        assert_eq!(no_progress.cause_code, "STATE_FINGERPRINT_UNCHANGED");

        // Three retries with one fingerprint loop even interleaved.
        let mut retry_events = vec![
            step(1, AgentStepKind::Goal, AgentRole::Planner, AgentOutcome::Observed),
            step(2, AgentStepKind::Plan, AgentRole::Planner, AgentOutcome::Ok),
        ];
        for (i, seq) in [3u64, 5, 7].iter().enumerate() {
            let _ = i;
            retry_events.push(step(*seq, AgentStepKind::Retry, AgentRole::Actor, AgentOutcome::Failed));
            retry_events.push(step(seq + 1, AgentStepKind::Observe, AgentRole::Tool, AgentOutcome::Observed));
        }
        let report = analyze_agent_timeline(&retry_events);
        assert!(report.alerts.iter().any(|a| a.kind == "retry_loop" && a.count == 3),
                "{:?}", report.alerts);
    }

    #[test]
    fn parser_rejects_secrets_page_text_and_unknown_keys() {
        let good = step(1, AgentStepKind::Goal, AgentRole::Planner, AgentOutcome::Observed);
        let good_line = serde_json::to_string(&good).unwrap();
        let text = format!(
            "{good_line}\n\
             {{\"run_id\":\"run-1\",\"seq\":2,\"ts_ms\":200,\"kind\":\"observe\",\"role\":\"browser\",\"section\":\"website\",\"outcome\":\"observed\",\"page_text\":\"canary page body\"}}\n\
             {{\"run_id\":\"run-1\",\"seq\":3,\"ts_ms\":300,\"kind\":\"act\",\"role\":\"actor\",\"section\":\"core\",\"tool_id\":\"unified_status\",\"outcome\":\"ok\",\"token\":\"canary\"}}\n\
             {{\"run_id\":\"run-1\",\"seq\":4,\"ts_ms\":400,\"kind\":\"plan\",\"role\":\"planner\",\"section\":\"core\",\"outcome\":\"ok\",\"surprise\":\"canary\"}}\n\
             not json\n"
        );
        let parsed = parse_agent_timeline_jsonl(&text);
        assert_eq!(parsed.events.len(), 1);
        assert_eq!(parsed.rejected_lines, 3);
        assert_eq!(parsed.malformed_lines, 1);
        let rendered = serde_json::to_string(&parsed).unwrap();
        assert!(!rendered.contains("canary"), "{rendered}");
        // Free text in an identifier field is refused at construction.
        assert!(AgentStepEvent::new(AgentStepInput {
            run_id: "my secret run",
            seq: 1,
            ts_ms: 0,
            duration_ms: None,
            kind: AgentStepKind::Goal,
            role: AgentRole::Planner,
            section: "core",
            tool_id: None,
            skill_id: None,
            outcome: AgentOutcome::Observed,
            cause_code: None,
            next_step_code: None,
            state_fingerprint: None,
            artifact_kind: None,
        })
        .is_err());
        let schema = agent_timeline_schema_json();
        assert_eq!(schema["schema_version"], AGENT_TIMELINE_SCHEMA_VERSION);
        assert!(schema.to_string().is_ascii());
    }

    #[test]
    fn schema_strictness_and_failure_alerts() {
        // Missing schema_version or fingerprint is rejected whole.
        let good = step(1, AgentStepKind::Goal, AgentRole::Planner, AgentOutcome::Observed);
        let mut value = serde_json::to_value(&good).unwrap();
        value.as_object_mut().unwrap().remove("schema_version");
        let parsed = parse_agent_timeline_jsonl(&value.to_string());
        assert_eq!((parsed.events.len(), parsed.rejected_lines), (0, 1));
        let mut value = serde_json::to_value(&good).unwrap();
        value.as_object_mut().unwrap().remove("fingerprint");
        let parsed = parse_agent_timeline_jsonl(&value.to_string());
        assert_eq!((parsed.events.len(), parsed.rejected_lines), (0, 1));
        // Lowercase / free-text cause codes and path-shaped ids are
        // refused at construction, never normalised into a record.
        let base = AgentStepInput {
            run_id: "run-1", seq: 1, ts_ms: 0, duration_ms: None,
            kind: AgentStepKind::Handoff, role: AgentRole::Human,
            section: "core", tool_id: Some("ask_human"), skill_id: None,
            outcome: AgentOutcome::AskFirst,
            cause_code: Some("approval required"), next_step_code: None,
            state_fingerprint: None, artifact_kind: None,
        };
        assert!(AgentStepEvent::new(base).is_err());
        assert!(AgentStepEvent::new(AgentStepInput {
            cause_code: Some("APPROVAL_REQUIRED"),
            next_step_code: Some("ASK_HUMAN_BEFORE_ACTING"),
            ..base
        }).is_ok());
        assert!(AgentStepEvent::new(AgentStepInput {
            section: "home/user/secret",
            cause_code: Some("APPROVAL_REQUIRED"),
            ..base
        }).is_err());
        // A failed validation with nothing after it is unhandled;
        // a handoff without a next-step code alerts.
        let events = vec![
            step(1, AgentStepKind::Goal, AgentRole::Planner, AgentOutcome::Observed),
            step(2, AgentStepKind::Plan, AgentRole::Planner, AgentOutcome::Ok),
            step(3, AgentStepKind::Act, AgentRole::Actor, AgentOutcome::Ok),
            step(4, AgentStepKind::Validate, AgentRole::Validator, AgentOutcome::Failed),
        ];
        let report = analyze_agent_timeline(&events);
        assert!(report.alerts.iter().any(|a| a.kind == "unhandled_failure"),
                "{:?}", report.alerts);
        let mut handoff = step(3, AgentStepKind::Handoff, AgentRole::Human, AgentOutcome::AskFirst);
        handoff.cause_code = Some("APPROVAL_REQUIRED".to_string());
        let events = vec![
            step(1, AgentStepKind::Goal, AgentRole::Planner, AgentOutcome::Observed),
            step(2, AgentStepKind::Plan, AgentRole::Planner, AgentOutcome::Ok),
            handoff,
        ];
        let report = analyze_agent_timeline(&events);
        assert!(report.alerts.iter().any(|a| a.kind == "handoff_without_cause"
            && a.cause_code == "HANDOFF_MISSING_CAUSE_OR_NEXT_CODE"),
            "{:?}", report.alerts);
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    /// Fixture in the exact on-disk shape `BugEvent::to_json` writes.
    const FIXTURE: &str = concat!(
        r#"{"v":1,"seq":1,"ts_ms":1000,"section":"gateway","kind":"gateway","operation":"chat","phase":"start","correlation_id":"c1","code":"chat"}"#, "\n",
        r#"{"v":1,"seq":2,"ts_ms":1100,"section":"gateway","kind":"gateway","operation":"chat","phase":"finish","correlation_id":"c1","duration_ms":100,"outcome":"ok","code":"chat","details":{"provider":"prov-a","prompt_tokens":11,"completion_tokens":7}}"#, "\n",
        r#"{"v":1,"seq":3,"ts_ms":2000,"section":"website","site":"t3-chat","kind":"dispatch","operation":"chat-987654","phase":"error","correlation_id":"c2","duration_ms":50,"outcome":"refused","code":"SITE_REFUSED_HTTP_418","cause":{"code":"SITE_REFUSED_HTTP_418","category":"site-refused","retryable":true,"confidence":"high","matched_rule":"http-418","http_status":418},"model":"m1"}"#, "\n",
        r#"{"v":1,"seq":4,"ts_ms":3000,"section":"website","site":"t3-chat","kind":"dispatch","operation":"chat-123456","phase":"error","correlation_id":"c3","duration_ms":60,"outcome":"refused","code":"SITE_REFUSED_HTTP_418","cause":{"code":"SITE_REFUSED_HTTP_418","category":"site-refused","retryable":true,"confidence":"high","matched_rule":"http-418","http_status":418},"model":"m2"}"#, "\n",
        r#"{"v":1,"seq":5,"ts_ms":4000,"section":"website","site":"gemma","kind":"dispatch","operation":"chat","phase":"error","correlation_id":"c4","outcome":"refused","code":"SITE_REFUSED_HTTP_418","cause":{"code":"SITE_REFUSED_HTTP_418","category":"site-refused","retryable":false,"confidence":"high","matched_rule":"http-418","http_status":418}}"#, "\n",
        r#"{"v":1,"seq":6,"ts_ms":5000,"section":"gateway","kind":"stream-stall","operation":"chat-stream","phase":"progress","correlation_id":"s1","outcome":"observed","code":"STREAM_BACKPRESSURE_STALL","cause":{"code":"STREAM_BACKPRESSURE_STALL","category":"busy","retryable":true,"confidence":"high","matched_rule":"stream:backpressure-stall"}}"#, "\n",
        r#"{"v":1,"seq":7,"ts_ms":5100,"section":"gateway","kind":"stream-end","operation":"chat-stream","phase":"error","correlation_id":"s1","duration_ms":200,"outcome":"busy","code":"STREAM_BACKPRESSURE_STALL","cause":{"code":"STREAM_BACKPRESSURE_STALL","category":"busy","retryable":true,"confidence":"high","matched_rule":"stream:backpressure-stall"}}"#, "\n",
        r#"{"v":1,"seq":8,"ts_ms":6000,"section":"core","kind":"heartbeat","operation":"heartbeat","phase":"finish","outcome":"observed","code":"heartbeat"}"#, "\n",
        "not json at all\n",
        "\n",
    );

    #[test]
    fn normalization_strips_volatile_tokens_keeps_identity() {
        assert_eq!(normalize_signature("Chat-987654"), "chat-#");
        assert_eq!(normalize_signature("t3-chat"), "t3-chat");
        assert_eq!(normalize_signature("dispatch https://x.example/a/b?token=abc"), "dispatch-https-<path>");
        assert_eq!(normalize_signature("req_9f8e7d6c5b4a"), "req-<id>");
        assert_eq!(normalize_signature(""), "unknown");
        assert_eq!(normalize_cause_code("site-refused http 418"), "SITE_REFUSED_HTTP_418");
        assert_eq!(normalize_cause_code("ERROR_12345678"), "ERROR_#");
    }

    #[test]
    fn grouping_collapses_repeats_and_separates_sites() {
        let report = group_issues(FIXTURE, &IssueStore::default(), 10_000);
        assert_eq!(report.total_events, 8);
        assert_eq!(report.error_events, 5);
        assert_eq!(report.malformed_lines, 1);
        assert_eq!(report.blank_lines, 1);
        assert!(!report.truncated);
        // t3-chat x2 (volatile op ids merge), gemma x1, stream stall
        // progress + terminal share one fingerprint x2.
        assert_eq!(report.issues.len(), 3);
        let top = &report.issues[0];
        assert_eq!(top.count, 2);
        assert!(is_valid_fingerprint(&top.fingerprint));
        let t3 = report.issues.iter().find(|i| i.sites == ["t3-chat"]).unwrap();
        assert_eq!(t3.count, 2);
        assert_eq!(t3.cause_code, "SITE_REFUSED_HTTP_418");
        assert_eq!(t3.category, "site-refused");
        assert_eq!(t3.section, "website");
        assert_eq!(t3.signature, "dispatch/chat-#@t3-chat");
        assert_eq!((t3.first_seq, t3.last_seq), (Some(3), Some(4)));
        assert_eq!((t3.first_ts_ms, t3.last_ts_ms), (Some(2000), Some(3000)));
        assert_eq!(t3.representative_seq, Some(4));
        assert_eq!(t3.retryable_count, 2);
        assert_eq!(t3.http_statuses, [418]);
        assert_eq!(t3.models, ["m1", "m2"]);
        assert_eq!(t3.status, IssueStatus::Open);
        let stream = report.issues.iter()
            .find(|i| i.cause_code == "STREAM_BACKPRESSURE_STALL").unwrap();
        assert_eq!(stream.count, 2);
        assert_eq!(report.open_count, 3);
        // Whole analysis must serialize for the admin JSON surface.
        let analysis = analyze_monitor(FIXTURE, &IssueStore::default(), 10_000);
        let json = serde_json::to_string(&analysis).unwrap();
        assert!(json.contains("\"cause_category\":\"site-refused\""));
        assert_eq!(analysis.metrics.usage_from_details.len(), 2);
    }

    #[test]
    fn explicit_fingerprint_wins_and_stays_hidden() {
        let text = concat!(
            r#"{"seq":1,"ts_ms":1,"section":"gateway","kind":"dispatch","operation":"a","phase":"error","code":"X_ONE","cause":{"code":"X_ONE","category":"network","retryable":true},"details":{"fingerprint":"my-custom-group"}}"#, "\n",
            r#"{"seq":2,"ts_ms":2,"section":"news","kind":"fetch","operation":"b","phase":"error","code":"Y_TWO","cause":{"code":"Y_TWO","category":"io","retryable":false},"details":{"fingerprint":"my-custom-group"}}"#, "\n",
        );
        let report = group_issues(text, &IssueStore::default(), 10);
        assert_eq!(report.issues.len(), 1);
        assert_eq!(report.issues[0].count, 2);
        assert_eq!(report.issues[0].signature, "explicit-fingerprint");
        assert!(!serde_json::to_string(&report).unwrap().contains("my-custom-group"));
    }

    #[test]
    fn low_confidence_groups_by_category_and_status_class() {
        let text = concat!(
            r#"{"seq":1,"ts_ms":1,"section":"gateway","kind":"dispatch","operation":"chat","phase":"error","code":"WEIRD_A","cause":{"code":"WEIRD_A","category":"network","retryable":true,"confidence":"low","http_status":502}}"#, "\n",
            r#"{"seq":2,"ts_ms":2,"section":"gateway","kind":"dispatch","operation":"chat","phase":"error","code":"WEIRD_B","cause":{"code":"WEIRD_B","category":"network","retryable":true,"confidence":"low","http_status":503}}"#, "\n",
        );
        let report = group_issues(text, &IssueStore::default(), 10);
        assert_eq!(report.issues.len(), 1);
        assert_eq!(report.issues[0].count, 2);
    }

    #[test]
    fn resolved_then_seen_again_is_regression_ignored_is_not() {
        let first = group_issues(FIXTURE, &IssueStore::default(), 10_000);
        let t3_fp = first.issues.iter().find(|i| i.sites == ["t3-chat"])
            .unwrap().fingerprint.clone();
        let gemma_fp = first.issues.iter().find(|i| i.sites == ["gemma"])
            .unwrap().fingerprint.clone();
        let mut store = IssueStore::default();
        // Resolved after the first t3 event (2000) but before the second
        // (3000): the second event is a regression.
        store.set_status(&t3_fp, IssueStatus::Resolved, 2_500, Some("fixed"), Some("v0.2"), None).unwrap();
        store.set_status(&gemma_fp, IssueStatus::Ignored, 2_500, None, None, None).unwrap();
        let report = group_issues(FIXTURE, &store, 10_000);
        let t3 = report.issues.iter().find(|i| i.fingerprint == t3_fp).unwrap();
        assert!(t3.regressed);
        assert_eq!(t3.events_after_resolution, 1);
        assert_eq!(t3.stored_status, IssueStatus::Resolved);
        assert_eq!(t3.status, IssueStatus::Open);
        assert_eq!(t3.resolved_in_version.as_deref(), Some("v0.2"));
        let gemma = report.issues.iter().find(|i| i.fingerprint == gemma_fp).unwrap();
        assert_eq!(gemma.status, IssueStatus::Ignored);
        assert!(!gemma.regressed);
        assert_eq!(report.regressed_count, 1);
        assert_eq!(report.ignored_count, 1);
        assert_eq!(report.resolved_count, 0);
        // Resolved after every event: no regression, stays resolved.
        let mut store2 = IssueStore::default();
        store2.set_status(&t3_fp, IssueStatus::Resolved, 9_999, None, None, None).unwrap();
        let report2 = group_issues(FIXTURE, &store2, 10_000);
        let t3 = report2.issues.iter().find(|i| i.fingerprint == t3_fp).unwrap();
        assert!(!t3.regressed);
        assert_eq!(t3.status, IssueStatus::Resolved);
    }

    #[test]
    fn snooze_expires_and_sidecar_round_trips() {
        let dir = std::env::temp_dir().join(format!("unified-issues-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let bugs = dir.join("bugs.jsonl");
        std::fs::write(&bugs, FIXTURE).unwrap();
        let sidecar = issues_path_for(&bugs);
        assert_eq!(sidecar, dir.join("issues.json"));
        // Missing sidecar = empty store; missing bugs file = empty report.
        assert_eq!(IssueStore::load(&sidecar).unwrap(), IssueStore::default());
        let empty = analyze_monitor_file(&dir.join("nope.jsonl"), 0).unwrap();
        assert_eq!(empty.report.total_events, 0);

        let fp = group_issues(FIXTURE, &IssueStore::default(), 0).issues[0].fingerprint.clone();
        let mut store = IssueStore::default();
        store.set_status(&fp, IssueStatus::Snoozed, 1_000,
            Some("waiting on site, key sk-1234567890abcdef"), None, Some(5_000)).unwrap();
        store.save(&sidecar).unwrap();
        let loaded = IssueStore::load(&sidecar).unwrap();
        assert_eq!(loaded, store);
        let note = loaded.issues[&fp].note.clone().unwrap();
        assert!(!note.contains("sk-1234567890abcdef"), "note must be redacted: {note}");
        // bugs.jsonl untouched by triage writes.
        assert_eq!(std::fs::read_to_string(&bugs).unwrap(), FIXTURE);

        let snoozed = analyze_monitor_file(&bugs, 4_000).unwrap().report;
        assert_eq!(snoozed.snoozed_count, 1);
        let expired = analyze_monitor_file(&bugs, 6_000).unwrap().report;
        assert_eq!(expired.snoozed_count, 0);
        assert!(expired.issues.iter().all(|i| i.status == IssueStatus::Open));
        assert!(store.set_status("bogus", IssueStatus::Open, 0, None, None, None).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn metrics_render_bounded_labels_and_families() {
        let snapshot = MetricsSnapshot {
            version: Some("v0.2".into()),
            uptime_seconds: Some(3600),
            requests: vec![
                RequestCount { route: "/v1/chat/completions".into(), method: "POST".into(), outcome: "ok".into(), count: 10 },
                RequestCount { route: "/admin/monitor?token=secret".into(), method: "GET".into(), outcome: "ok".into(), count: 2 },
                RequestCount { route: "/v1/models/12345678".into(), method: "get".into(), outcome: "weird".into(), count: 1 },
            ],
            breakers: vec![
                BreakerGauge { provider: "prov-a".into(), state: "open".into() },
                BreakerGauge { provider: "prov-b".into(), state: "closed".into() },
                BreakerGauge { provider: "prov-c".into(), state: "banana".into() },
            ],
            usage: vec![], // fall back to monitor details
            monitor_missed_writes: Some(0),
        };
        let text = render_metrics_text(FIXTURE, &IssueStore::default(), &snapshot, 10_000);
        for expected in [
            "# TYPE unified_http_requests_total counter",
            "unified_build_info{version=\"v0.2\"} 1",
            "unified_uptime_seconds 3600",
            "unified_http_requests_total{route=\"/v1/chat/completions\",method=\"POST\",outcome=\"ok\"} 10",
            "unified_http_requests_total{route=\"/admin/monitor\",method=\"GET\",outcome=\"ok\"} 2",
            "unified_http_requests_total{route=\"/v1/models/:id\",method=\"GET\",outcome=\"other\"} 1",
            "unified_errors_total{section=\"website\",cause_category=\"site-refused\"} 3",
            "unified_errors_by_cause_total{section=\"website\",cause=\"SITE_REFUSED_HTTP_418\"} 3",
            // Stall progress + terminal, same correlation: counted once.
            "unified_stream_faults_total{fault=\"backpressure-stall\"} 1",
            "unified_circuit_breaker_state{provider=\"prov-a\",state=\"open\"} 1",
            "unified_circuit_breaker_open{provider=\"prov-a\"} 1",
            "unified_circuit_breaker_open{provider=\"prov-b\"} 0",
            "unified_circuit_breaker_state{provider=\"prov-c\",state=\"other\"} 1",
            "unified_tokens_total{provider=\"prov-a\",direction=\"input\"} 11",
            "unified_tokens_total{provider=\"prov-a\",direction=\"output\"} 7",
            "unified_monitor_events_total 8",
            "unified_monitor_malformed_lines_total 1",
            "unified_monitor_missed_writes_total 0",
            "unified_monitor_issues{status=\"open\"} 3",
            "unified_monitor_issues_regressed 0",
            "unified_monitor_scan_truncated 0",
        ] {
            assert!(text.contains(expected), "missing {expected:?} in:\n{text}");
        }
        assert!(!text.contains("secret"), "query string leaked:\n{text}");
        // Every family header precedes its samples exactly once.
        assert_eq!(text.matches("# HELP unified_errors_total ").count(), 1);
    }

    #[test]
    fn live_usage_wins_over_details_and_version_is_two_number() {
        let snapshot = MetricsSnapshot {
            version: Some("v0.2.0".into()), // must never surface as-is
            usage: vec![UsageCount { provider: "prov-a".into(), direction: "prompt".into(), tokens: 100 }],
            ..Default::default()
        };
        let text = render_metrics_text(FIXTURE, &IssueStore::default(), &snapshot, 0);
        assert!(text.contains("unified_build_info{version=\"unknown\"} 1"), "{text}");
        assert!(text.contains("unified_tokens_total{provider=\"prov-a\",direction=\"input\"} 100"));
        assert!(!text.contains("direction=\"output\""), "details usage must not add: {text}");
        // No live requests/breakers: headers only, no fabricated zeros.
        assert!(text.contains("# TYPE unified_http_requests_total counter"));
        assert!(!text.contains("unified_http_requests_total{"));
        assert!(!text.contains("unified_circuit_breaker_open{"));
    }

    #[test]
    fn label_escaping_and_series_cap() {
        assert_eq!(escape_label("a\"b\\c\nd"), "a\\\"b\\\\c\\nd");
        let mut map = BTreeMap::new();
        for i in 0..(MAX_SERIES_PER_FAMILY + 10) {
            map.insert(format!("code-{i:04}"), 1u64);
        }
        let rows = capped(&map, "other".to_string());
        assert_eq!(rows.len(), MAX_SERIES_PER_FAMILY);
        assert_eq!(rows.iter().map(|(_, v)| *v).sum::<u64>(), (MAX_SERIES_PER_FAMILY + 10) as u64);
        assert!(rows.iter().any(|(k, v)| k == "other" && *v == 11));
    }

    #[test]
    fn wave10_grouping_false_merges() {
        let ev = |details: &str, op: &str| serde_json::json!({
            "seq": 1, "ts_ms": 1, "section": "gateway", "kind": "dispatch",
            "operation": op, "phase": "error", "code": "X_FAILED",
            "cause": {"code": "X_FAILED", "category": "network"},
            "details": serde_json::from_str::<serde_json::Value>(details).unwrap(),
        });
        // Explicit fingerprints are exact identities.
        let a = fingerprint_event(&ev(r#"{"fingerprint":"user-12345"}"#, "chat")).unwrap().0;
        let b = fingerprint_event(&ev(r#"{"fingerprint":"user-99999"}"#, "chat")).unwrap().0;
        assert_ne!(a, b);
        // Distinct non-ASCII operations do not collapse to one issue.
        // (Persian operation names as data.)
        let fa1 = fingerprint_event(&ev("{}", "\u{062e}\u{0628}\u{0631}")).unwrap().0;
        let fa2 = fingerprint_event(&ev("{}", "\u{0648}\u{0631}\u{0632}\u{0634}")).unwrap().0;
        assert_ne!(fa1, fa2);
        // Long signatures sharing a prefix stay distinct.
        let long_a = normalize_signature(&format!("{}-alpha", "a".repeat(150)));
        let long_b = normalize_signature(&format!("{}-beta", "a".repeat(150)));
        assert_ne!(long_a, long_b);
    }

    #[test]
    fn wave10_sidecar_regression_baseline_and_version() {
        let fp = format!("{GROUPING_VERSION}-{}", "a".repeat(32));
        let mut store = IssueStore::default();
        store.set_status(&fp, IssueStatus::Resolved, 1_000, None, None, None).unwrap();
        // Editing the note later must not move resolved_at forward.
        store.set_status(&fp, IssueStatus::Resolved, 9_000,
                         Some("token=hunter2value"), None, None).unwrap();
        assert_eq!(store.issues[&fp].resolved_at_ms, Some(1_000));
        assert!(!store.issues[&fp].note.as_deref().unwrap().contains("hunter2value"));
        // Stale grouping version is dropped on first write.
        let mut old = IssueStore { grouping_version: 999, issues: store.issues.clone() };
        old.set_status(&fp, IssueStatus::Open, 10_000, None, None, None).unwrap();
        assert_eq!(old.grouping_version, GROUPING_VERSION);
        assert_eq!(old.issues.len(), 1);
    }
    #[test]
    fn wave11_grouping_v2_normalization() {
        assert_eq!(GROUPING_VERSION, 3);
        assert_eq!(normalize_signature("chat/completions"), "chat-completions");
        assert_eq!(normalize_signature("chat/embeddings"), "chat-embeddings");
        assert_eq!(normalize_signature("/home/someone/secret.txt"), "<path>");
        assert_eq!(normalize_signature("chat?token=canaryvalue"), "chat-<query>");
        assert_eq!(
            normalize_signature("dispatch https://x.example/a/b?token=canaryvalue"),
            "dispatch-https-<path>");
        // Regression: a multibyte char glued to the scheme must not
        // panic on a non-char-boundary slice (separator width > 1).
        assert_eq!(
            normalize_signature("خطاhttps://x.example/a?token=canaryvalue"),
            "خطا-https-<path>");
        assert_eq!(
            normalize_signature("🔥https://x.example/a"),
            "https-<path>");
        // Glued and spaced forms of the same operation group together.
        assert_eq!(
            normalize_signature("خطاhttps://x.example/a"),
            normalize_signature("خطا https://x.example/a"));
        // Digits glued to the scheme are prefix, not scheme: the URL
        // is still recognised, so host/path never reach the signature.
        assert_eq!(
            normalize_signature("12https://x.example/a?token=<redacted>"),
            "12-https-<path>");
        assert_eq!(
            normalize_signature("req-550e8400-e29b-41d4-a716-446655440000"),
            "req-<id>");
        // Message text in a signature ingredient is hash-only.
        let event = serde_json::json!({
            "section": "website", "kind": "dispatch",
            "operation": "my canarymessage plan", "site": "arena",
            "phase": "error", "code": "UPSTREAM_TIMEOUT",
            "cause": {"code": "UPSTREAM_TIMEOUT", "confidence": "high"},
        });
        let (_, signature) = fingerprint_event(&event).unwrap();
        assert!(!signature.contains("canarymessage"), "{signature}");
        assert!(signature.contains("redacted-"), "{signature}");
    }
}
