//! Shared alert-rules engine for news + scanner (wave 8, lane F;
//! research `docs/research/news-scanner-patterns.md` §2.5/§3.4, top-4).
//!
//! One declarative engine serves both sections:
//! - **news**: keywords (fa/ps/en), province/category tags, minimum
//!   distinct-source count, minimum breaking score — **one alert per
//!   story cluster** (dedupe key prefers `cluster_id`, so ten outlets
//!   covering the same story produce one notification, not ten);
//! - **scanner**: section + cause-code matching (`TLS_EXPIRY_*`,
//!   `DNS_CHANGED`, `UPTIME_DOWN`, …) with severity floors.
//!
//! Channels are user-configured only — generic **webhook** JSON POST,
//! **ntfy** text POST, **Telegram** Bot API `sendMessage`. No bundled
//! credentials: a token is read from an environment variable named in
//! config (`token_env`, preferred) or from config itself (`token`,
//! accepted for local files, never re-serialized), and is **never**
//! logged, never in `Debug`, and scrubbed out of any transport error
//! before it reaches a report (Telegram puts the token in the URL, so
//! an echoing error must not leak it).
//!
//! # Transport / HTTPS honesty
//! Core is std+serde only and its HTTP client is http://-only (see
//! [`crate::http_request`]). Delivery therefore goes through the
//! [`AlertTransport`] trait: the default [`HttpTransport`] honestly
//! fails `https://` URLs with `HTTPS_UNSUPPORTED_IN_LEAN_CORE`, and the
//! binary/gateway injects a rustls-backed transport (integration note
//! below). Nothing silently downgrades to plain HTTP.
//!
//! # Integration note (for the wiring lanes — not done here)
//! ```ignore
//! // 1. Config: `unified.json` gains an "alerts" object (core `Config`
//! //    is untouched by this lane; parse the raw value):
//! let raw: serde_json::Value = /* unified.json */;
//! let cfg = unified_core::alerts::AlertConfig::from_json_value(
//!     raw.get("alerts").cloned().unwrap_or_default())?;
//! cfg.validate()?; // Vec<String> of problems, empty = ok
//!
//! // 2. Engine with the gateway's verified-HTTPS transport:
//! struct GatewayTransport;
//! impl unified_core::alerts::AlertTransport for GatewayTransport {
//!     fn post(&self, url: &str, headers: &[(String, String)], body: &str)
//!         -> Result<u16, String> {
//!         unified_gateway::tls::http_or_https_request(
//!             "POST", url, headers, Some(body),
//!             std::time::Duration::from_secs(10), None)
//!             .map(|(status, _)| status)
//!     }
//! }
//! let mut engine = unified_core::alerts::AlertEngine::with_transport(
//!     cfg, Box::new(GatewayTransport));
//! // Persist cooldowns across restarts in the data dir:
//! //   engine.export_state() -> JSON file; engine.import_state(&json)
//!
//! // 3a. News ingest (store.rs, after cluster assignment): one event
//! //     per inserted article; the cluster dedupe collapses coverage.
//! let report = engine.dispatch(&unified_core::alerts::AlertEvent {
//!     section: "news".into(), cause: "BREAKING".into(),
//!     title: article.title.clone(), body: article.summary.clone(),
//!     severity: unified_core::alerts::Severity::High,
//!     cluster_id: Some(article.cluster_id.clone()),
//!     fingerprint: Some(article.title_fingerprint.clone()),
//!     tags: vec![province, category], url: Some(article.url.clone()),
//!     source_count: Some(cluster_sources), score: Some(breaking_score),
//!     ts_ms: 0, // 0 = now
//! });
//! // 3b. Scanner watch (TLS/DNS/uptime lanes): same engine, e.g.
//! //     section "scanner", cause "TLS_EXPIRY_14D", fingerprint =
//! //     "example.com:cert-serial", severity High.
//! // 4. Before enabling a rule, preview it against stored events:
//! //    engine.preview(&events_last_7d, now_ms) — sends nothing,
//! //    consumes no cooldown. `dry_run: true` in config does the
//! //    same for live dispatch.
//! ```
//! Example config:
//! ```json
//! { "alerts": {
//!   "enabled": true, "dry_run": false, "lang": "en",
//!   "default_cooldown_secs": 3600,
//!   "channels": [
//!     {"kind":"webhook","id":"hook","url":"https://example.com/hook",
//!      "token_env":"UNIFIED_WEBHOOK_TOKEN"},
//!     {"kind":"ntfy","id":"phone","url":"https://ntfy.sh/my-topic",
//!      "token_env":"UNIFIED_NTFY_TOKEN"},
//!     {"kind":"telegram","id":"tg","chat_id":"123456",
//!      "token_env":"UNIFIED_TELEGRAM_BOT_TOKEN"}],
//!   "rules": [
//!     {"id":"herat-breaking","sections":["news"],
//!      "keywords_any":["herat","earthquake"],"tags_any":["herat"],
//!      "min_source_count":2,"channels":["tg","phone"],
//!      "cooldown_secs":21600,
//!      "quiet_hours":{"start_hour":23,"end_hour":7,
//!                     "utc_offset_minutes":270}},
//!     {"id":"cert-expiry","sections":["scanner"],
//!      "causes":["TLS_EXPIRY_*"],"min_severity":"high",
//!      "channels":["hook"]}]
//! } }
//! ```

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::time::Duration;

// Caps (honest bounds; exceeding config is a validation error, never
// silently truncated into different behaviour).
pub const MAX_RULES: usize = 128;
pub const MAX_CHANNELS: usize = 32;
pub const MAX_KEYWORDS_PER_RULE: usize = 64;
pub const MAX_COOLDOWN_SECS: u64 = 30 * 24 * 3600;
pub const MAX_MESSAGE_CHARS: usize = 1000;
pub const DELIVERY_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_STATE_ENTRIES: usize = 10_000;

// ---------------------------------------------------------------------------
// Severity / language
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Info,
    Low,
    Medium,
    High,
    Critical,
}
impl Default for Severity {
    fn default() -> Self { Severity::Info }
}
impl Severity {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "info" => Some(Self::Info),
            "low" => Some(Self::Low),
            "medium" | "med" | "warning" | "warn" => Some(Self::Medium),
            "high" => Some(Self::High),
            "critical" | "crit" => Some(Self::Critical),
            _ => None,
        }
    }
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Info => "info", Self::Low => "low", Self::Medium => "medium",
            Self::High => "high", Self::Critical => "critical",
        }
    }
    /// Compatibility alias: shipped output is English-only.
    pub fn label_fa(&self) -> &'static str { self.as_str() }
    /// ntfy priority 1 (min) .. 5 (max).
    fn ntfy_priority(&self) -> u8 {
        match self {
            Self::Info => 2, Self::Low => 2, Self::Medium => 3,
            Self::High => 4, Self::Critical => 5,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Lang {
    Fa,
    En,
}
impl Default for Lang {
    fn default() -> Self { Lang::En }
}

// ---------------------------------------------------------------------------
// Event (what news / scanner hand the engine)
// ---------------------------------------------------------------------------

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct AlertEvent {
    /// "news" | "scanner" | any section name.
    pub section: String,
    /// Stable cause code, e.g. "BREAKING", "TLS_EXPIRY_14D", "DNS_CHANGED".
    #[serde(default)]
    pub cause: String,
    pub title: String,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub severity: Severity,
    /// Story cluster id (news). When present it is THE dedupe identity:
    /// one alert per cluster per rule per cooldown, however many
    /// outlets/titles cover the story.
    #[serde(default)]
    pub cluster_id: Option<String>,
    /// Stable per-thing fingerprint (title fingerprint, host+serial…).
    /// Dedupe identity when there is no cluster.
    #[serde(default)]
    pub fingerprint: Option<String>,
    /// Province / category / host / check tags, matched by `tags_any`.
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub url: Option<String>,
    /// Distinct sources covering the cluster (news), if known.
    #[serde(default)]
    pub source_count: Option<u32>,
    /// Breaking/trending score (news), if known.
    #[serde(default)]
    pub score: Option<f64>,
    /// Event time, ms since epoch; 0 = dispatch time.
    #[serde(default)]
    pub ts_ms: u128,
}

impl std::fmt::Debug for AlertEvent {
    // Title/body/url/tags are message text and may carry PII or a
    // token-bearing link: Debug shows shape, never content.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AlertEvent")
            .field("section", &crate::bug_monitor::safe_stored_identifier(&self.section))
            .field("cause", &crate::bug_monitor::safe_stored_identifier(&self.cause))
            .field("severity", &self.severity)
            .field("title_chars", &self.title.chars().count())
            .field("body_chars", &self.body.chars().count())
            .field("has_url", &self.url.is_some())
            .field("tags", &self.tags.len())
            .finish()
    }
}

impl AlertEvent {
    /// Dedupe identity: cluster > fingerprint > section+cause+title.
    /// The identity is persisted in cooldown state and copied into
    /// reports, so it is a hash of the identifying material, never
    /// the title/cluster/fingerprint text itself (wave 15).
    fn dedupe_identity(&self) -> String {
        let hash = |material: &str| {
            crate::bug_monitor::sha256_hex(material.as_bytes())[..16].to_string()
        };
        if let Some(c) = self.cluster_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            return format!("cluster:{}", hash(c));
        }
        if let Some(f) = self.fingerprint.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            return format!("fp:{}", hash(f));
        }
        format!("auto:{}", hash(&format!(
            "{}:{}:{}", self.section, self.cause, normalize(&self.title))))
    }
}

// ---------------------------------------------------------------------------
// Rules + channels (config)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuietHours {
    /// Local start hour 0..=23 (inclusive); wraps past midnight when
    /// `end_hour <= start_hour` (23→7 means 23:00–06:59).
    pub start_hour: u8,
    /// Local end hour 0..=23 (exclusive).
    pub end_hour: u8,
    /// Minutes east of UTC (Afghanistan = 270). Default 270.
    #[serde(default = "default_utc_offset")]
    pub utc_offset_minutes: i32,
    /// Events at/above this severity ignore quiet hours. Default critical.
    #[serde(default = "default_quiet_bypass")]
    pub bypass_severity: Severity,
}
fn default_utc_offset() -> i32 { 270 }
fn default_quiet_bypass() -> Severity { Severity::Critical }

impl QuietHours {
    fn contains(&self, ts_ms: u128) -> bool {
        let local_ms = ts_ms as i128 + self.utc_offset_minutes as i128 * 60_000;
        let hour = (local_ms.div_euclid(3_600_000).rem_euclid(24)) as u8;
        if self.start_hour == self.end_hour {
            return false; // empty window, not "all day"
        }
        if self.start_hour < self.end_hour {
            hour >= self.start_hour && hour < self.end_hour
        } else {
            hour >= self.start_hour || hour < self.end_hour
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AlertRule {
    pub id: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Empty = any section. Case-insensitive exact match.
    #[serde(default)]
    pub sections: Vec<String>,
    /// Empty = any cause. Exact, or prefix with trailing `*`
    /// (`TLS_EXPIRY_*`). Case-insensitive.
    #[serde(default)]
    pub causes: Vec<String>,
    /// At least one must appear in title/body/cause/tags (normalized,
    /// fa variants folded). Empty = no requirement.
    #[serde(default)]
    pub keywords_any: Vec<String>,
    /// All must appear. Empty = no requirement.
    #[serde(default)]
    pub keywords_all: Vec<String>,
    /// Any hit vetoes the rule.
    #[serde(default)]
    pub exclude_keywords: Vec<String>,
    /// At least one event tag must be listed (province/category/host).
    #[serde(default)]
    pub tags_any: Vec<String>,
    #[serde(default)]
    pub min_severity: Severity,
    /// News: distinct-source floor; events without a count fail it.
    #[serde(default)]
    pub min_source_count: Option<u32>,
    /// News: breaking-score floor; events without a score fail it.
    #[serde(default)]
    pub min_score: Option<f64>,
    /// Channel ids to deliver to. Empty = rule matches but sends
    /// nowhere (validation warns via error list).
    #[serde(default)]
    pub channels: Vec<String>,
    /// Per-identity cooldown; `None` = config default, 0 = no cooldown
    /// (still deduped within a single dispatch).
    #[serde(default)]
    pub cooldown_secs: Option<u64>,
    #[serde(default)]
    pub quiet_hours: Option<QuietHours>,
    /// Per-rule language override; `None` = config language.
    #[serde(default)]
    pub lang: Option<Lang>,
}
fn default_true() -> bool { true }

/// A delivery channel. Tokens: `token_env` (name of an env var,
/// preferred) or `token` in the local config file. Either way the
/// value is never logged/`Debug`-printed and never re-serialized.
#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum AlertChannel {
    Webhook {
        id: String,
        url: String,
        /// Header carrying the token; default `Authorization: Bearer …`.
        #[serde(default)]
        token_header: Option<String>,
        #[serde(default)]
        token_env: Option<String>,
        #[serde(default, skip_serializing)]
        token: Option<String>,
    },
    Ntfy {
        id: String,
        /// Full topic URL, e.g. `https://ntfy.sh/my-topic`
        /// (self-hosted servers work the same).
        url: String,
        #[serde(default)]
        token_env: Option<String>,
        #[serde(default, skip_serializing)]
        token: Option<String>,
    },
    Telegram {
        id: String,
        chat_id: String,
        /// Bot API base; default `https://api.telegram.org`.
        /// Overridable for a local mock / Bot API server.
        #[serde(default)]
        api_base: Option<String>,
        #[serde(default)]
        token_env: Option<String>,
        #[serde(default, skip_serializing)]
        token: Option<String>,
    },
}

// Manual Debug: ids/kinds only — URLs may embed secrets, tokens never print.
impl std::fmt::Debug for AlertChannel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "AlertChannel::{}({})", self.kind(), self.id())
    }
}

impl AlertChannel {
    pub fn id(&self) -> &str {
        match self {
            Self::Webhook { id, .. } | Self::Ntfy { id, .. } | Self::Telegram { id, .. } => id,
        }
    }
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Webhook { .. } => "webhook",
            Self::Ntfy { .. } => "ntfy",
            Self::Telegram { .. } => "telegram",
        }
    }
    fn token_parts(&self) -> (Option<&str>, Option<&str>) {
        match self {
            Self::Webhook { token_env, token, .. }
            | Self::Ntfy { token_env, token, .. }
            | Self::Telegram { token_env, token, .. } => {
                (token_env.as_deref(), token.as_deref())
            }
        }
    }
    /// Resolve the token: env var first (named by `token_env`, or the
    /// channel-kind default for Telegram), then config value.
    /// Empty/whitespace counts as absent.
    fn resolve_token(&self) -> Option<String> {
        let (env_name, config_token) = self.token_parts();
        let env_name = env_name.map(str::trim).filter(|s| !s.is_empty()).or_else(|| {
            if matches!(self, Self::Telegram { .. }) {
                Some("UNIFIED_TELEGRAM_BOT_TOKEN")
            } else {
                None
            }
        });
        if let Some(name) = env_name {
            if let Ok(v) = std::env::var(name) {
                let v = v.trim().to_string();
                if !v.is_empty() {
                    return Some(v);
                }
            }
        }
        config_token.map(str::trim).filter(|s| !s.is_empty()).map(str::to_string)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AlertConfig {
    #[serde(default)]
    pub enabled: bool,
    /// Evaluate + render + report, send nothing, consume no cooldown.
    #[serde(default)]
    pub dry_run: bool,
    #[serde(default)]
    pub lang: Lang,
    #[serde(default = "default_cooldown")]
    pub default_cooldown_secs: u64,
    #[serde(default)]
    pub channels: Vec<AlertChannel>,
    #[serde(default)]
    pub rules: Vec<AlertRule>,
}
fn default_cooldown() -> u64 { 3600 }

impl Default for AlertConfig {
    fn default() -> Self {
        Self {
            enabled: false, dry_run: false, lang: Lang::En,
            default_cooldown_secs: default_cooldown(),
            channels: Vec::new(), rules: Vec::new(),
        }
    }
}

impl AlertConfig {
    /// Parse the `"alerts"` object of `unified.json` (or a whole
    /// alerts-only document). `Null`/missing = disabled default.
    pub fn from_json_value(v: serde_json::Value) -> Result<Self, String> {
        if v.is_null() {
            return Ok(Self::default());
        }
        serde_json::from_value(v).map_err(|e| format!("alerts config: {e}"))
    }
    pub fn from_json_str(s: &str) -> Result<Self, String> {
        let v: serde_json::Value =
            serde_json::from_str(s).map_err(|e| format!("alerts config: {e}"))?;
        // Accept either the alerts object itself or a full config
        // document carrying it under "alerts".
        match v.get("alerts") {
            Some(inner) => Self::from_json_value(inner.clone()),
            None => Self::from_json_value(v),
        }
    }

    /// All configuration problems (empty = valid). Never includes
    /// token values.
    pub fn validate(&self) -> Vec<String> {
        // Ids are echoed to locate the problem, in safe-stored form:
        // a secret pasted as an id must not echo into logs/reports.
        let safe = |id: &str| crate::bug_monitor::safe_stored_identifier(id);
        let mut errs = Vec::new();
        if self.rules.len() > MAX_RULES {
            errs.push(format!("too many rules: {} > {MAX_RULES}", self.rules.len()));
        }
        if self.channels.len() > MAX_CHANNELS {
            errs.push(format!("too many channels: {} > {MAX_CHANNELS}", self.channels.len()));
        }
        if self.default_cooldown_secs > MAX_COOLDOWN_SECS {
            errs.push("default_cooldown_secs exceeds 30 days".into());
        }
        let mut channel_ids = HashSet::new();
        for ch in &self.channels {
            if ch.id().trim().is_empty() {
                errs.push("channel with empty id".into());
            } else if !channel_ids.insert(ch.id().to_string()) {
                errs.push(format!("duplicate channel id: {}", safe(ch.id())));
            }
            // A prefix check is not a URL check: `https://api.telegram.org@evil`
            // and CR/LF-bearing URLs passed it and carried the token
            // to the wrong host / into a smuggled request (wave 15).
            let check_url = |errs: &mut Vec<String>, id: &str, what: &str, url: &str| {
                if let Err(reason) = crate::validate::validate_http_url(url) {
                    errs.push(format!("channel {}: {what} is invalid: {reason}", safe(id)));
                }
            };
            match ch {
                AlertChannel::Webhook { id, url, token_header, .. } => {
                    check_url(&mut errs, id, "url", url);
                    if let Some(name) = token_header.as_deref()
                        .map(str::trim).filter(|n| !n.is_empty()) {
                        if !valid_header_name(name) {
                            errs.push(format!(
                                "channel {}: token_header is not a valid header name", safe(id)));
                        }
                    }
                }
                AlertChannel::Ntfy { id, url, .. } => {
                    check_url(&mut errs, id, "url", url);
                }
                AlertChannel::Telegram { id, chat_id, api_base, .. } => {
                    if chat_id.trim().is_empty()
                        || chat_id.chars().any(|c| c.is_whitespace() || c.is_control()) {
                        errs.push(format!(
                            "channel {}: telegram chat_id is empty or malformed", safe(id)));
                    }
                    if let Some(base) = api_base.as_deref()
                        .map(str::trim).filter(|b| !b.is_empty()) {
                        check_url(&mut errs, id, "api_base", base);
                        if base.contains('?') || base.contains('#') {
                            errs.push(format!(
                                "channel {}: api_base must not contain a query or fragment", safe(id)));
                        }
                    }
                }
            }
            if let (Some(env_name), _) = ch.token_parts() {
                let env_name = env_name.trim();
                if !env_name.is_empty()
                    && !(env_name.chars().next()
                        .map(|c| c.is_ascii_alphabetic() || c == '_').unwrap_or(false)
                        && env_name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')) {
                    errs.push(format!(
                        "channel {}: token_env is not a valid environment variable name",
                        safe(ch.id())));
                }
            }
        }
        let mut rule_ids = HashSet::new();
        for rule in &self.rules {
            if rule.id.trim().is_empty() {
                errs.push("rule with empty id".into());
            } else if !rule_ids.insert(rule.id.clone()) {
                errs.push(format!("duplicate rule id: {}", safe(&rule.id)));
            }
            let kw = rule.keywords_any.len() + rule.keywords_all.len()
                + rule.exclude_keywords.len();
            if kw > MAX_KEYWORDS_PER_RULE {
                errs.push(format!("rule {}: too many keywords ({kw} > {MAX_KEYWORDS_PER_RULE})", safe(&rule.id)));
            }
            if rule.channels.is_empty() {
                errs.push(format!("rule {}: no channels (matches but sends nowhere)", safe(&rule.id)));
            }
            for cid in &rule.channels {
                if !channel_ids.contains(cid) {
                    errs.push(format!("rule {}: unknown channel {}", safe(&rule.id), safe(cid)));
                }
            }
            if rule.cooldown_secs.map_or(false, |c| c > MAX_COOLDOWN_SECS) {
                errs.push(format!("rule {}: cooldown_secs exceeds 30 days", safe(&rule.id)));
            }
            if let Some(q) = &rule.quiet_hours {
                if q.start_hour > 23 || q.end_hour > 23 {
                    errs.push(format!("rule {}: quiet_hours hours must be 0..=23", safe(&rule.id)));
                }
                if !(-720..=840).contains(&q.utc_offset_minutes) {
                    errs.push(format!("rule {}: quiet_hours utc_offset_minutes out of range", safe(&rule.id)));
                }
            }
        }
        errs
    }
}

// ---------------------------------------------------------------------------
// Transport
// ---------------------------------------------------------------------------

/// Delivery transport. Implementations must return the HTTP status;
/// error strings are scrubbed of the channel token by the engine
/// before reporting, but should still avoid embedding URLs/secrets.
pub trait AlertTransport: Send {
    fn post(&self, url: &str, headers: &[(String, String)], body: &str)
        -> Result<u16, String>;
}

/// Default transport: core's lean http://-only client. https:// fails
/// honestly (`HTTPS_UNSUPPORTED_IN_LEAN_CORE`) — inject the gateway's
/// rustls transport for real webhook/ntfy/Telegram endpoints.
fn valid_header_name(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric()
        || matches!(b, b'!' | b'#' | b'$' | b'%' | b'&' | b'\'' | b'*'
            | b'+' | b'-' | b'.' | b'^' | b'_' | b'`' | b'|' | b'~'))
}

pub struct HttpTransport;
impl AlertTransport for HttpTransport {
    fn post(&self, url: &str, headers: &[(String, String)], body: &str)
        -> Result<u16, String>
    {
        crate::http_request("POST", url, headers, Some(body), DELIVERY_TIMEOUT)
            .map(|(status, _)| status)
    }
}

// ---------------------------------------------------------------------------
// Decisions / report
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DecisionOutcome {
    /// Matched and (in dispatch) delivery attempted.
    Fire,
    /// Matched but the same identity already alerted inside cooldown.
    SuppressedCooldown,
    /// Matched but inside the rule's quiet hours.
    SuppressedQuietHours,
    /// Rule did not match the event.
    NoMatch,
    /// Rule or whole engine disabled.
    Disabled,
}

#[derive(Debug, Clone, Serialize)]
pub struct Decision {
    pub rule_id: String,
    pub outcome: DecisionOutcome,
    /// Dedupe identity used (cluster/fingerprint/auto), for diagnosis.
    pub identity: String,
    /// Rendered message when the rule fired (or would, in dry-run).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Delivery {
    pub rule_id: String,
    pub channel_id: String,
    pub channel_kind: &'static str,
    /// HTTP status when the transport answered.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    pub ok: bool,
    /// True when nothing was sent because of dry-run.
    pub dry_run: bool,
    /// Token-scrubbed error, when delivery failed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct AlertReport {
    pub decisions: Vec<Decision>,
    pub deliveries: Vec<Delivery>,
}
impl AlertReport {
    pub fn fired(&self) -> usize {
        self.decisions.iter().filter(|d| d.outcome == DecisionOutcome::Fire).count()
    }
    pub fn delivered_ok(&self) -> usize {
        self.deliveries.iter().filter(|d| d.ok && !d.dry_run).count()
    }
}

// ---------------------------------------------------------------------------
// Engine
// ---------------------------------------------------------------------------

pub struct AlertEngine {
    config: AlertConfig,
    transport: Box<dyn AlertTransport>,
    /// "rule_id|identity" -> last successful (or dry-run-free) alert ms.
    last_alert_ms: HashMap<String, u128>,
}

impl AlertEngine {
    /// Engine with the lean http:// transport (local/LAN webhooks,
    /// tests). For https endpoints use [`Self::with_transport`].
    pub fn new(config: AlertConfig) -> Self {
        Self::with_transport(config, Box::new(HttpTransport))
    }
    pub fn with_transport(config: AlertConfig, transport: Box<dyn AlertTransport>) -> Self {
        Self { config, transport, last_alert_ms: HashMap::new() }
    }
    pub fn config(&self) -> &AlertConfig { &self.config }

    /// Persist cooldown state (caller stores it in the data dir).
    pub fn export_state(&self) -> String {
        serde_json::to_string(&self.last_alert_ms).unwrap_or_else(|_| "{}".into())
    }
    /// Restore cooldown state; malformed input is an error, state
    /// is left untouched. Entries are capped.
    pub fn import_state(&mut self, json: &str) -> Result<(), String> {
        let map: HashMap<String, u128> =
            serde_json::from_str(json).map_err(|e| format!("alert state: {e}"))?;
        if map.len() > MAX_STATE_ENTRIES {
            return Err(format!("alert state: too many entries ({} > {MAX_STATE_ENTRIES})", map.len()));
        }
        if map.keys().any(|k| k.len() > 256
            || k.chars().any(char::is_control)) {
            return Err("alert state: malformed entry key".into());
        }
        self.last_alert_ms = map;
        Ok(())
    }
    /// Drop cooldown entries older than the maximum possible cooldown.
    pub fn prune_state(&mut self, now_ms: u128) {
        let horizon = MAX_COOLDOWN_SECS as u128 * 1000;
        // Future timestamps are poisoned/clock-skewed state: keeping
        // them would suppress alerts until the clock catches up.
        self.last_alert_ms.retain(|_, &mut ts|
            ts <= now_ms && now_ms - ts < horizon);
    }

    /// Evaluate rules against one event at `now_ms` without sending
    /// or mutating cooldowns (rule test/preview, §2.5).
    pub fn evaluate(&self, event: &AlertEvent, now_ms: u128) -> Vec<Decision> {
        let ts = if event.ts_ms == 0 { now_ms } else { event.ts_ms };
        self.config.rules.iter()
            .map(|rule| self.decide(rule, event, ts, now_ms))
            .collect()
    }

    /// Preview many stored events (e.g. last 7 days) before enabling
    /// a rule: decisions only, nothing sent, no cooldown consumed.
    /// Note: preview does not simulate cooldown *between* the given
    /// events — it answers "would this event match now".
    pub fn preview(&self, events: &[AlertEvent], now_ms: u128) -> Vec<Vec<Decision>> {
        events.iter().map(|e| self.evaluate(e, now_ms)).collect()
    }

    /// Evaluate + deliver. Cooldown is recorded only when at least
    /// one channel actually accepted the alert, so a total delivery
    /// failure can retry on the next event instead of going silent.
    /// Dry-run sends nothing and records nothing.
    pub fn dispatch(&mut self, event: &AlertEvent) -> AlertReport {
        self.dispatch_at(event, crate::now_ms())
    }

    pub fn dispatch_at(&mut self, event: &AlertEvent, now_ms: u128) -> AlertReport {
        let ts = if event.ts_ms == 0 { now_ms } else { event.ts_ms };
        let mut report = AlertReport::default();
        // One delivery per channel per event, even if two rules fire
        // into the same channel (the second rule still records its
        // own cooldown — it did alert, via the shared delivery).
        // channel id -> whether its one delivery for this event succeeded
        let mut delivered_channels: HashMap<String, bool> = HashMap::new();
        for rule in &self.config.rules.clone() {
            let decision = self.decide(rule, event, ts, now_ms);
            let fired = decision.outcome == DecisionOutcome::Fire;
            report.decisions.push(decision);
            if !fired {
                continue;
            }
            let lang = rule.lang.unwrap_or(self.config.lang);
            let (title, text) = render_message(event, rule, lang);
            let mut any_ok = false;
            let mut attempted = false;
            for cid in &rule.channels {
                let Some(channel) = self.config.channels.iter().find(|c| c.id() == cid)
                else {
                    // An unknown channel is a failed delivery attempt:
                    // it must not record a cooldown as if alerted.
                    attempted = true;
                    report.deliveries.push(Delivery {
                        rule_id: rule.id.clone(), channel_id: cid.clone(),
                        channel_kind: "unknown", status: None, ok: false,
                        dry_run: self.config.dry_run,
                        error: Some("unknown channel id (see validate())".into()),
                    });
                    continue;
                };
                if let Some(previous_ok) = delivered_channels.get(cid) {
                    // Already sent to this channel for this event: the
                    // shared delivery's real outcome decides whether
                    // this rule alerted (a failed first delivery must
                    // not silence the second rule via cooldown).
                    attempted = true;
                    any_ok |= *previous_ok;
                    continue;
                }
                attempted = true;
                let delivery = self.deliver(rule, channel, event, &title, &text, ts);
                any_ok |= delivery.ok;
                delivered_channels.insert(cid.clone(), delivery.ok);
                report.deliveries.push(delivery);
            }
            if !self.config.dry_run && attempted && any_ok {
                // Cooldown only on a proven delivery. No channels, an
                // unknown channel, or every delivery failing leaves
                // the next event free to retry instead of going
                // silent for the cooldown window.
                let key = format!("{}|{}", rule.id, event.dedupe_identity());
                self.last_alert_ms.insert(key, now_ms);
                if self.last_alert_ms.len() > MAX_STATE_ENTRIES {
                    self.prune_state(now_ms);
                    // Still over cap (all fresh): evict oldest so the
                    // map stays bounded however many identities fire.
                    while self.last_alert_ms.len() > MAX_STATE_ENTRIES {
                        let Some(oldest) = self.last_alert_ms.iter()
                            .min_by_key(|(_, ts)| **ts).map(|(k, _)| k.clone())
                        else { break };
                        self.last_alert_ms.remove(&oldest);
                    }
                }
            }
        }
        report
    }

    fn decide(&self, rule: &AlertRule, event: &AlertEvent, ts: u128, now_ms: u128)
        -> Decision
    {
        let identity = event.dedupe_identity();
        let mk = |outcome, message| Decision {
            rule_id: rule.id.clone(), outcome, identity: identity.clone(), message,
        };
        if !self.config.enabled || !rule.enabled {
            return mk(DecisionOutcome::Disabled, None);
        }
        if !rule_matches(rule, event) {
            return mk(DecisionOutcome::NoMatch, None);
        }
        if let Some(q) = &rule.quiet_hours {
            if event.severity < q.bypass_severity && q.contains(ts) {
                return mk(DecisionOutcome::SuppressedQuietHours, None);
            }
        }
        let cooldown_ms = rule.cooldown_secs
            .unwrap_or(self.config.default_cooldown_secs) as u128 * 1000;
        if cooldown_ms > 0 {
            let key = format!("{}|{}", rule.id, identity);
            if let Some(&last) = self.last_alert_ms.get(&key) {
                if last <= now_ms && now_ms - last < cooldown_ms {
                    return mk(DecisionOutcome::SuppressedCooldown, None);
                }
            }
        }
        let lang = rule.lang.unwrap_or(self.config.lang);
        let (_, text) = render_message(event, rule, lang);
        mk(DecisionOutcome::Fire, Some(text))
    }

    fn deliver(&self, rule: &AlertRule, channel: &AlertChannel,
               event: &AlertEvent, title: &str, text: &str, ts: u128) -> Delivery {
        let base = Delivery {
            rule_id: rule.id.clone(), channel_id: channel.id().to_string(),
            channel_kind: channel.kind(), status: None, ok: false,
            dry_run: self.config.dry_run, error: None,
        };
        let token = channel.resolve_token();
        let (url, headers, body) = match build_request(channel, rule, event, title, text, ts, token.as_deref()) {
            Ok(req) => req,
            Err(e) => return Delivery { error: Some(scrub_own(&e, token.as_deref())), ..base },
        };
        if self.config.dry_run {
            return Delivery { ok: true, ..base };
        }
        match self.transport.post(&url, &headers, &body) {
            Ok(status) if (200..300).contains(&status) => {
                Delivery { status: Some(status), ok: true, ..base }
            }
            Ok(status) => Delivery {
                status: Some(status),
                error: Some(format!("channel returned HTTP {status}")),
                ..base
            },
            Err(e) => Delivery { error: Some(scrub(&e, token.as_deref())), ..base },
        }
    }
}

/// Remove every occurrence of the token from an error string.
fn scrub(text: &str, token: Option<&str>) -> String {
    scrub_inner(text, token, true)
}

/// Token-only scrub for errors this module constructed itself:
/// running the full redactor over them mangles honest messages
/// (`telegram token missing` lost its `missing` to the armed
/// trigger-word rule).
fn scrub_own(text: &str, token: Option<&str>) -> String {
    scrub_inner(text, token, false)
}

fn scrub_inner(text: &str, token: Option<&str>, redact_rest: bool) -> String {
    let mut out = text.to_string();
    if let Some(t) = token.map(str::trim).filter(|t| !t.is_empty()) {
        out = out.replace(t, "***");
        // A transport may echo the URL percent-encoded (`%3A` for the
        // colon in a Telegram token): scrub that spelling too.
        for (raw, encoded) in [(":", "%3A"), (":", "%3a"), ("/", "%2F"),
                               ("/", "%2f"), ("+", "%2B"), ("=", "%3D")] {
            if t.contains(raw) {
                out = out.replace(&t.replace(raw, encoded), "***");
            }
        }
    }
    if !redact_rest {
        return out;
    }
    // The error may carry other secrets (a token-bearing URL the
    // channel was configured with): same redactor as the bug file.
    crate::bug_monitor::redact_text(&out)
}

/// Build (url, headers, body) for one channel. The token appears only
/// in the header / Telegram URL — never in the body or any report.
fn build_request(channel: &AlertChannel, rule: &AlertRule, event: &AlertEvent,
                 title: &str, text: &str, ts: u128, token: Option<&str>)
    -> Result<(String, Vec<(String, String)>, String), String>
{
    // Dispatch does not require validate() to have run, so the
    // request builder is the auth gate: no token ever rides to a
    // malformed/userinfo URL, in a malformed header, or with CR/LF
    // that an injected transport would write verbatim (wave 15).
    let check_token = |tok: &str| -> Result<(), String> {
        if tok.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err("channel token is malformed".to_string());
        }
        Ok(())
    };
    let check_url = |url: &str| -> Result<(), String> {
        crate::validate::validate_http_url(url)
            .map_err(|reason| format!("channel url is invalid: {reason}"))
    };
    match channel {
        AlertChannel::Webhook { url, token_header, .. } => {
            check_url(url)?;
            let mut headers = vec![("Content-Type".into(), "application/json".into())];
            if let Some(tok) = token {
                check_token(tok)?;
                match token_header.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    Some(name) if valid_header_name(name) =>
                        headers.push((name.to_string(), tok.to_string())),
                    Some(_) => return Err(
                        "token_header is not a valid header name".to_string()),
                    None => headers.push(("Authorization".into(), format!("Bearer {tok}"))),
                }
            }
            let body = serde_json::json!({
                "rule_id": rule.id,
                "section": event.section,
                "cause": event.cause,
                "severity": event.severity.as_str(),
                "title": title,
                "message": text,
                "cluster_id": event.cluster_id,
                "fingerprint": event.fingerprint,
                "tags": event.tags,
                "url": event.url.as_deref()
                    .map(crate::bug_monitor::redact_text),
                "source_count": event.source_count,
                "score": event.score,
                "ts_ms": ts,
            }).to_string();
            Ok((url.clone(), headers, body))
        }
        AlertChannel::Ntfy { url, .. } => {
            check_url(url)?;
            // Event fields are attacker-influenced (news titles): a
            // CR/LF in section/title/url is header injection into
            // whatever transport the binary injected.
            let tag_section: String = event.section.chars()
                .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
                .take(32).collect();
            let mut headers = vec![
                ("Content-Type".into(), "text/plain; charset=utf-8".into()),
                ("Priority".into(), event.severity.ntfy_priority().to_string()),
                ("Tags".into(), format!("{},{}",
                    if tag_section.is_empty() { "alert" } else { &tag_section },
                    event.severity.as_str())),
            ];
            // ntfy Title is an HTTP header: only send it when it is
            // plain ASCII (fa titles ride in the body instead).
            if title.is_ascii() && !title.is_empty()
                && !title.chars().any(char::is_control) {
                headers.push(("Title".into(), title.chars().take(120).collect()));
            }
            if let Some(link) = event.url.as_deref().filter(|u| u.is_ascii()) {
                // Only a well-formed http(s) link with no credential
                // query rides in a header to a third-party server.
                let sensitive_query = link.split('?').nth(1).map(|q| {
                    q.split('&').any(|pair| {
                        let key = pair.split('=').next().unwrap_or("");
                        crate::bug_monitor::is_sensitive_key(key)
                    })
                }).unwrap_or(false);
                if !sensitive_query
                    && crate::validate::validate_http_url(link).is_ok() {
                    headers.push(("Click".into(), link.to_string()));
                }
            }
            if let Some(tok) = token {
                check_token(tok)?;
                headers.push(("Authorization".into(), format!("Bearer {tok}")));
            }
            Ok((url.clone(), headers, text.to_string()))
        }
        AlertChannel::Telegram { chat_id, api_base, .. } => {
            let tok = token.ok_or_else(|| {
                "telegram token missing: set token_env (default \
                 UNIFIED_TELEGRAM_BOT_TOKEN) or config token".to_string()
            })?;
            // The token becomes a URL path segment: anything outside
            // the bot-token alphabet (`/`, `?`, `#`, CR/LF, `..`)
            // would rewrite the endpoint it is sent to.
            if tok.is_empty() || !tok.chars().all(|c|
                c.is_ascii_alphanumeric() || matches!(c, ':' | '-' | '_')) {
                return Err("telegram token is malformed".to_string());
            }
            if chat_id.trim().is_empty()
                || chat_id.chars().any(|c| c.is_whitespace() || c.is_control()) {
                return Err("telegram chat_id is malformed".to_string());
            }
            let base = api_base.as_deref().map(str::trim).filter(|s| !s.is_empty())
                .unwrap_or("https://api.telegram.org").trim_end_matches('/');
            check_url(base)?;
            if base.contains('?') || base.contains('#') {
                return Err(
                    "telegram api_base must not contain a query or fragment".to_string());
            }
            let url = format!("{base}/bot{tok}/sendMessage");
            let body = serde_json::json!({
                "chat_id": chat_id,
                "text": text,
                "disable_web_page_preview": true,
            }).to_string();
            Ok((url, vec![("Content-Type".into(), "application/json".into())], body))
        }
    }
}

// ---------------------------------------------------------------------------
// Matching + rendering
// ---------------------------------------------------------------------------

/// Fold text for matching: lowercase, Arabic-script variants → Persian
/// forms (Arabic yeh/kaf/teh-marbuta/alef-maksura to Persian),
/// fa/ar digits → ASCII. Pashto letters are preserved.
pub fn normalize(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\u{64a}' | '\u{649}' => out.push('\u{6cc}'),
            '\u{643}' => out.push('\u{6a9}'),
            '\u{629}' => out.push('\u{647}'),
            '\u{624}' => out.push('\u{648}'),
            '\u{625}' | '\u{623}' | '\u{622}' => out.push('\u{627}'),
            '\u{200c}' | '\u{200d}' => out.push(' '), // ZWNJ/ZWJ → space
            '\u{0640}' => {}                          // tatweel
            '\u{064b}'..='\u{0652}' | '\u{0670}' => {} // diacritics
            '\u{6f0}'..='\u{6f9}' => out.push(char::from_digit(ch as u32 - '\u{6f0}' as u32, 10).unwrap()),
            '\u{660}'..='\u{669}' => out.push(char::from_digit(ch as u32 - '\u{660}' as u32, 10).unwrap()),
            _ => out.extend(ch.to_lowercase()),
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn cause_matches(pattern: &str, cause: &str) -> bool {
    let p = pattern.trim().to_ascii_lowercase();
    let c = cause.trim().to_ascii_lowercase();
    match p.strip_suffix('*') {
        Some(prefix) => c.starts_with(prefix),
        None => p == c,
    }
}

pub fn rule_matches(rule: &AlertRule, event: &AlertEvent) -> bool {
    if event.severity < rule.min_severity {
        return false;
    }
    if !rule.sections.is_empty()
        && !rule.sections.iter().any(|s| s.trim().eq_ignore_ascii_case(event.section.trim()))
    {
        return false;
    }
    if !rule.causes.is_empty()
        && !rule.causes.iter().any(|p| cause_matches(p, &event.cause))
    {
        return false;
    }
    if !rule.tags_any.is_empty() {
        let tags: Vec<String> = event.tags.iter().map(|t| normalize(t)).collect();
        if !rule.tags_any.iter().any(|t| tags.contains(&normalize(t))) {
            return false;
        }
    }
    if let Some(min) = rule.min_source_count {
        if event.source_count.map_or(true, |n| n < min) {
            return false;
        }
    }
    if let Some(min) = rule.min_score {
        // NaN compares false against everything: without the finite
        // checks a NaN score passed every floor and a NaN floor
        // matched every event.
        if event.score.map_or(true, |s| !s.is_finite() || !min.is_finite() || s < min) {
            return false;
        }
    }
    let haystack = normalize(&format!(
        "{} {} {} {}", event.title, event.body, event.cause, event.tags.join(" ")));
    let has = |kw: &str| {
        let kw = normalize(kw);
        !kw.is_empty() && haystack.contains(&kw)
    };
    if !rule.keywords_any.is_empty() && !rule.keywords_any.iter().any(|k| has(k)) {
        return false;
    }
    if !rule.keywords_all.iter().all(|k| has(k)) {
        return false;
    }
    if rule.exclude_keywords.iter().any(|k| has(k)) {
        return false;
    }
    true
}

/// Render (title, full text) with the English template (event title/body are data and pass through unchanged). Body is capped at
/// [`MAX_MESSAGE_CHARS`] chars on a char boundary.
pub fn render_message(event: &AlertEvent, rule: &AlertRule, lang: Lang)
    -> (String, String)
{
    let title: String = event.title.trim().chars().take(200).collect();
    let body: String = event.body.trim().chars().take(MAX_MESSAGE_CHARS).collect();
    let mut lines: Vec<String> = Vec::new();
    match lang {
        // English-only shipped output; Lang::Fa is a legacy config value.
        Lang::Fa | Lang::En => {
            lines.push(format!(
                "🔔 {} alert — {}", event.severity.as_str().to_uppercase(), title));
            if !body.is_empty() {
                lines.push(body);
            }
            let mut meta = format!("section: {}",
                crate::bug_monitor::safe_stored_identifier(&event.section));
            if !event.cause.is_empty() {
                meta.push_str(&format!(" | cause: {}",
                    crate::bug_monitor::safe_stored_identifier(&event.cause)));
            }
            if let Some(n) = event.source_count {
                meta.push_str(&format!(" | sources: {n}"));
            }
            meta.push_str(&format!(" | rule: {}",
                crate::bug_monitor::safe_stored_identifier(&rule.id)));
            lines.push(meta);
        }
    }
    if let Some(url) = event.url.as_deref().map(str::trim).filter(|u| !u.is_empty()) {
        // The rendered text lands in reports as well as on the
        // channel: a token-bearing article URL keeps its host/path
        // but never its query/userinfo.
        lines.push(crate::bug_monitor::redact_text(url));
    }
    (title, lines.join("\n"))
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    fn news_event() -> AlertEvent {
        AlertEvent {
            section: "news".into(), cause: "BREAKING".into(),
            title: "زلزله در هرات".into(), body: "زمین‌لرزه‌ای هرات را لرزاند".into(),
            severity: Severity::High,
            cluster_id: Some("cluster-1".into()),
            fingerprint: Some("fp-1".into()),
            tags: vec!["herat".into(), "disaster".into()],
            url: Some("https://example.com/a".into()),
            source_count: Some(3), score: Some(8.5), ts_ms: 0,
        }
    }
    fn rule(id: &str) -> AlertRule {
        serde_json::from_value(serde_json::json!({
            "id": id, "channels": ["hook"]
        })).unwrap()
    }
    fn config(rules: Vec<AlertRule>) -> AlertConfig {
        AlertConfig {
            enabled: true, dry_run: false, lang: Lang::En,
            default_cooldown_secs: 3600,
            channels: vec![AlertChannel::Webhook {
                id: "hook".into(), url: "http://127.0.0.1:9/hook".into(),
                token_header: None, token_env: None, token: None,
            }],
            rules,
        }
    }

    #[derive(Default)]
    struct MockTransport {
        calls: Arc<Mutex<Vec<(String, Vec<(String, String)>, String)>>>,
        status: u16,
        fail_with_url: bool,
    }
    impl AlertTransport for MockTransport {
        fn post(&self, url: &str, headers: &[(String, String)], body: &str)
            -> Result<u16, String>
        {
            self.calls.lock().unwrap()
                .push((url.to_string(), headers.to_vec(), body.to_string()));
            if self.fail_with_url {
                return Err(format!("connect failed for {url}"));
            }
            Ok(if self.status == 0 { 200 } else { self.status })
        }
    }
    fn mock_engine(cfg: AlertConfig) -> (AlertEngine, Arc<Mutex<Vec<(String, Vec<(String, String)>, String)>>>) {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let engine = AlertEngine::with_transport(cfg, Box::new(MockTransport {
            calls: calls.clone(), status: 0, fail_with_url: false,
        }));
        (engine, calls)
    }

    #[test]
    fn matching_section_cause_keyword_severity_tags() {
        let ev = news_event();
        let mut r = rule("r");
        r.sections = vec!["news".into()];
        r.keywords_any = vec!["زلزله".into()];
        r.min_severity = Severity::High;
        r.tags_any = vec!["herat".into()];
        r.min_source_count = Some(2);
        r.min_score = Some(5.0);
        assert!(rule_matches(&r, &ev));

        // Arabic-script keyword folds to Persian (ي/ك), ZWNJ-insensitive.
        r.keywords_any = vec!["زمين لرزه".into()];
        assert!(rule_matches(&r, &ev), "fa normalization must fold ي and ZWNJ");

        r.keywords_any = vec!["کابل".into()];
        assert!(!rule_matches(&r, &ev));
        r.keywords_any = vec![];
        r.exclude_keywords = vec!["هرات".into()];
        assert!(!rule_matches(&r, &ev), "exclude vetoes");
        r.exclude_keywords = vec![];
        r.min_severity = Severity::Critical;
        assert!(!rule_matches(&r, &ev), "severity floor");
        r.min_severity = Severity::Info;
        r.sections = vec!["scanner".into()];
        assert!(!rule_matches(&r, &ev), "section mismatch");
        r.sections = vec!["news".into()];
        r.min_source_count = Some(9);
        assert!(!rule_matches(&r, &ev), "source floor");
    }

    #[test]
    fn scanner_cause_wildcard() {
        let mut ev = news_event();
        ev.section = "scanner".into();
        ev.cause = "TLS_EXPIRY_14D".into();
        ev.cluster_id = None;
        let mut r = rule("cert");
        r.sections = vec!["scanner".into()];
        r.causes = vec!["TLS_EXPIRY_*".into(), "DNS_CHANGED".into()];
        assert!(rule_matches(&r, &ev));
        ev.cause = "TLS_OK".into();
        assert!(!rule_matches(&r, &ev));
        ev.cause = "dns_changed".into();
        assert!(rule_matches(&r, &ev), "cause match is case-insensitive");
    }

    #[test]
    fn one_alert_per_cluster_then_cooldown_expiry() {
        let (mut engine, calls) = mock_engine(config(vec![rule("r")]));
        let t0 = 1_000_000u128;
        let first = engine.dispatch_at(&news_event(), t0);
        assert_eq!(first.fired(), 1);
        assert_eq!(first.delivered_ok(), 1);

        // Same story, different outlet/title/fingerprint, same cluster.
        let mut again = news_event();
        again.title = "هرات لرزید؛ جزئیات تازه".into();
        again.fingerprint = Some("fp-other".into());
        let second = engine.dispatch_at(&again, t0 + 60_000);
        assert_eq!(second.decisions[0].outcome, DecisionOutcome::SuppressedCooldown);
        assert_eq!(calls.lock().unwrap().len(), 1, "one alert per cluster");

        // A different cluster fires immediately.
        let mut other = news_event();
        other.cluster_id = Some("cluster-2".into());
        assert_eq!(engine.dispatch_at(&other, t0 + 60_000).fired(), 1);

        // After the 1h cooldown the same cluster may alert again.
        let third = engine.dispatch_at(&again, t0 + 3_600_000);
        assert_eq!(third.fired(), 1);
        assert_eq!(calls.lock().unwrap().len(), 3);
    }

    #[test]
    fn dry_run_sends_nothing_and_consumes_no_cooldown() {
        let mut cfg = config(vec![rule("r")]);
        cfg.dry_run = true;
        let (mut engine, calls) = mock_engine(cfg);
        let report = engine.dispatch_at(&news_event(), 5_000);
        assert_eq!(report.fired(), 1);
        assert!(report.deliveries[0].dry_run && report.deliveries[0].ok);
        assert!(calls.lock().unwrap().is_empty(), "dry-run must not POST");
        assert!(report.decisions[0].message.as_deref().unwrap().contains("alert"));
        // Still fires next time (no cooldown recorded).
        assert_eq!(engine.dispatch_at(&news_event(), 6_000).fired(), 1);
    }

    #[test]
    fn failed_delivery_does_not_consume_cooldown() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let mut engine = AlertEngine::with_transport(config(vec![rule("r")]),
            Box::new(MockTransport { calls, status: 500, fail_with_url: false }));
        let report = engine.dispatch_at(&news_event(), 10_000);
        assert_eq!(report.delivered_ok(), 0);
        assert_eq!(report.deliveries[0].status, Some(500));
        // Retry is allowed immediately.
        let retry = engine.dispatch_at(&news_event(), 11_000);
        assert_eq!(retry.fired(), 1);
    }

    #[test]
    fn quiet_hours_wrap_and_critical_bypass() {
        let mut r = rule("r");
        r.quiet_hours = Some(QuietHours {
            start_hour: 23, end_hour: 7, utc_offset_minutes: 270,
            bypass_severity: Severity::Critical,
        });
        let (engine, _) = mock_engine(config(vec![r]));
        // 2026-01-01T20:00Z = 00:30 Kabul (UTC+4:30) → quiet.
        let quiet_ts = 1_767_297_600_000u128; // 2026-01-01 20:00 UTC
        let d = engine.evaluate(&news_event(), quiet_ts);
        assert_eq!(d[0].outcome, DecisionOutcome::SuppressedQuietHours);
        // Critical bypasses.
        let mut ev = news_event();
        ev.severity = Severity::Critical;
        assert_eq!(engine.evaluate(&ev, quiet_ts)[0].outcome, DecisionOutcome::Fire);
        // 2026-01-01T08:00Z = 12:30 Kabul → not quiet.
        let day_ts = quiet_ts - 12 * 3_600_000;
        assert_eq!(engine.evaluate(&news_event(), day_ts)[0].outcome, DecisionOutcome::Fire);
    }

    #[test]
    fn telegram_payload_and_token_never_leaks() {
        std::env::set_var("UNIFIED_TEST_TG_TOKEN", "SECRET-TOKEN-12345");
        let mut cfg = config(vec![rule("r")]);
        cfg.channels = vec![AlertChannel::Telegram {
            id: "hook".into(), chat_id: "4242".into(),
            api_base: Some("http://127.0.0.1:9".into()),
            token_env: Some("UNIFIED_TEST_TG_TOKEN".into()), token: None,
        }];
        // Debug + serialized config must not contain the token.
        assert!(!format!("{:?}", cfg.channels[0]).contains("SECRET"));
        assert!(!serde_json::to_string(&cfg).unwrap().contains("SECRET"));

        let (mut engine, calls) = mock_engine(cfg.clone());
        let report = engine.dispatch_at(&news_event(), 1_000);
        assert_eq!(report.delivered_ok(), 1);
        {
            let calls = calls.lock().unwrap();
            assert_eq!(calls[0].0, "http://127.0.0.1:9/botSECRET-TOKEN-12345/sendMessage");
            let body: serde_json::Value = serde_json::from_str(&calls[0].2).unwrap();
            assert_eq!(body["chat_id"], "4242");
            assert!(body["text"].as_str().unwrap().contains("زلزله"));
            assert!(!calls[0].2.contains("SECRET"), "token never in body");
        }
        assert!(!serde_json::to_string(&report).unwrap().contains("SECRET"));

        // Transport error echoing the URL is scrubbed before reporting.
        let mut engine = AlertEngine::with_transport(cfg, Box::new(MockTransport {
            calls: Arc::new(Mutex::new(Vec::new())), status: 0, fail_with_url: true,
        }));
        let report = engine.dispatch_at(&news_event(), 2_000);
        let err = report.deliveries[0].error.as_deref().unwrap();
        assert!(!err.contains("SECRET-TOKEN-12345"), "scrubbed: {err}");
        assert!(err.contains("***"));
        std::env::remove_var("UNIFIED_TEST_TG_TOKEN");
    }

    #[test]
    fn telegram_missing_token_is_honest_error() {
        std::env::remove_var("UNIFIED_TELEGRAM_BOT_TOKEN");
        let mut cfg = config(vec![rule("r")]);
        cfg.channels = vec![AlertChannel::Telegram {
            id: "hook".into(), chat_id: "1".into(), api_base: None,
            token_env: Some("UNIFIED_TEST_TG_TOKEN_ABSENT".into()), token: None,
        }];
        let (mut engine, calls) = mock_engine(cfg);
        let report = engine.dispatch_at(&news_event(), 1_000);
        assert_eq!(report.delivered_ok(), 0);
        assert!(report.deliveries[0].error.as_deref().unwrap().contains("token missing"));
        assert!(calls.lock().unwrap().is_empty());
    }

    #[test]
    fn ntfy_headers_and_fa_body() {
        let mut cfg = config(vec![rule("r")]);
        cfg.channels = vec![AlertChannel::Ntfy {
            id: "hook".into(), url: "http://127.0.0.1:9/topic".into(),
            token_env: None, token: Some("ntfy-secret".into()),
        }];
        let (mut engine, calls) = mock_engine(cfg);
        assert_eq!(engine.dispatch_at(&news_event(), 1_000).delivered_ok(), 1);
        let calls = calls.lock().unwrap();
        let headers = &calls[0].1;
        assert!(headers.contains(&("Priority".into(), "4".into())), "high -> 4");
        assert!(headers.contains(&("Authorization".into(), "Bearer ntfy-secret".into())));
        assert!(headers.iter().all(|(k, _)| k != "Title"),
            "fa title must not go in an HTTP header");
        assert!(calls[0].2.contains("HIGH alert"));
        assert!(!calls[0].2.contains("ntfy-secret"));
    }

    #[test]
    fn two_rules_same_channel_deliver_once() {
        let (mut engine, calls) = mock_engine(config(vec![rule("a"), rule("b")]));
        let report = engine.dispatch_at(&news_event(), 1_000);
        assert_eq!(report.fired(), 2);
        assert_eq!(calls.lock().unwrap().len(), 1, "channel deduped per event");
        // Both rules recorded cooldown.
        let again = engine.dispatch_at(&news_event(), 2_000);
        assert!(again.decisions.iter()
            .all(|d| d.outcome == DecisionOutcome::SuppressedCooldown));
    }

    #[test]
    fn config_parse_validate_and_state_roundtrip() {
        let cfg = AlertConfig::from_json_str(r#"{"alerts":{
            "enabled":true,"lang":"en",
            "channels":[{"kind":"webhook","id":"hook","url":"https://x.example/h",
                         "token_env":"HOOK_TOKEN"}],
            "rules":[{"id":"r","sections":["news"],"channels":["hook","ghost"]}]
        }}"#).unwrap();
        assert!(cfg.enabled && cfg.lang == Lang::En);
        let errs = cfg.validate();
        assert_eq!(errs.len(), 1);
        assert!(errs[0].contains("ghost"));

        let (mut engine, _) = mock_engine(config(vec![rule("r")]));
        engine.dispatch_at(&news_event(), 42_000);
        let state = engine.export_state();
        let (mut restored, _) = mock_engine(config(vec![rule("r")]));
        restored.import_state(&state).unwrap();
        let d = restored.evaluate(&news_event(), 43_000);
        assert_eq!(d[0].outcome, DecisionOutcome::SuppressedCooldown);
        assert!(restored.import_state("not json").is_err());
    }

    #[test]
    fn render_english_template_for_both_legacy_langs() {
        let ev = news_event();
        let r = rule("herat");
        let (_, fa) = render_message(&ev, &r, Lang::Fa);
        assert!(fa.contains("HIGH alert") && fa.contains("section: news")
            && fa.contains("sources: 3") && fa.contains("https://example.com/a"), "{fa}");
        let (_, en) = render_message(&ev, &r, Lang::En);
        assert!(en.contains("HIGH alert") && en.contains("sources: 3"));
    }

    #[test]
    fn https_with_default_transport_fails_honestly_without_token() {
        let mut cfg = config(vec![rule("r")]);
        cfg.channels = vec![AlertChannel::Webhook {
            id: "hook".into(), url: "https://example.com/hook".into(),
            token_header: None, token_env: None,
            token: Some("webhook-secret".into()),
        }];
        let mut engine = AlertEngine::new(cfg); // lean http-only transport
        let report = engine.dispatch_at(&news_event(), 1_000);
        let err = report.deliveries[0].error.as_deref().unwrap();
        assert!(err.contains("HTTPS_UNSUPPORTED"), "{err}");
        assert!(!err.contains("webhook-secret"));
    }

    /// Live proof: real HTTP POST to a local mock webhook server
    /// through the default transport (no mocks in the path).
    #[test]
    fn live_local_mock_webhook_receives_alert() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let mut raw = Vec::new();
            let mut buf = [0u8; 4096];
            // Read headers, then exactly Content-Length body bytes.
            let mut header_end = None;
            while header_end.is_none() {
                let n = sock.read(&mut buf).unwrap();
                assert!(n > 0);
                raw.extend_from_slice(&buf[..n]);
                header_end = raw.windows(4).position(|w| w == b"\r\n\r\n")
                    .map(|i| i + 4);
            }
            let head = String::from_utf8_lossy(&raw[..header_end.unwrap()]).to_string();
            let len: usize = head.lines()
                .find_map(|l| l.to_ascii_lowercase()
                    .strip_prefix("content-length:").map(|v| v.trim().parse().unwrap()))
                .unwrap();
            while raw.len() < header_end.unwrap() + len {
                let n = sock.read(&mut buf).unwrap();
                raw.extend_from_slice(&buf[..n]);
            }
            sock.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
                .unwrap();
            String::from_utf8_lossy(&raw).to_string()
        });

        std::env::set_var("UNIFIED_TEST_HOOK_TOKEN", "live-secret");
        let mut cfg = config(vec![rule("herat-breaking")]);
        cfg.channels = vec![AlertChannel::Webhook {
            id: "hook".into(), url: format!("http://{addr}/alerts"),
            token_header: None,
            token_env: Some("UNIFIED_TEST_HOOK_TOKEN".into()), token: None,
        }];
        let mut engine = AlertEngine::new(cfg); // default real transport
        let report = engine.dispatch_at(&news_event(), 123_000);
        assert_eq!(report.delivered_ok(), 1, "{report:?}");
        assert_eq!(report.deliveries[0].status, Some(200));

        let request = server.join().unwrap();
        assert!(request.starts_with("POST /alerts HTTP/1.1"), "{request}");
        assert!(request.contains("Authorization: Bearer live-secret"));
        let body = request.split("\r\n\r\n").nth(1).unwrap();
        let json: serde_json::Value = serde_json::from_str(body).unwrap();
        assert_eq!(json["rule_id"], "herat-breaking");
        assert_eq!(json["section"], "news");
        assert_eq!(json["severity"], "high");
        assert_eq!(json["cluster_id"], "cluster-1");
        assert!(json["message"].as_str().unwrap().contains("زلزله در هرات"));
        assert!(!body.contains("live-secret"), "token in header only");
        std::env::remove_var("UNIFIED_TEST_HOOK_TOKEN");
    }

    #[test]
    fn wave15_failed_delivery_never_records_cooldown() {
        // Two rules share one failing channel: neither alerted, so
        // neither may be silenced by cooldown on the next event.
        let mut cfg = config(vec![rule("r1"), rule("r2")]);
        cfg.channels[0] = AlertChannel::Webhook {
            id: "hook".into(), url: "http://127.0.0.1:9/hook".into(),
            token_header: None, token_env: None, token: None,
        };
        let calls = Arc::new(Mutex::new(Vec::new()));
        let mut engine = AlertEngine::with_transport(cfg, Box::new(MockTransport {
            calls: calls.clone(), status: 500, fail_with_url: false,
        }));
        let report = engine.dispatch_at(&news_event(), 1_000_000);
        assert_eq!(report.delivered_ok(), 0);
        let report = engine.dispatch_at(&news_event(), 1_001_000);
        assert_eq!(report.fired(), 2, "failed delivery silenced a rule: {report:?}");
        // Unknown channel: same rule.
        let mut cfg = config(vec![rule("r1")]);
        cfg.rules[0].channels = vec!["nope".into()];
        let (mut engine, _) = mock_engine(cfg);
        assert_eq!(engine.dispatch_at(&news_event(), 1_000_000).fired(), 1);
        assert_eq!(engine.dispatch_at(&news_event(), 1_001_000).fired(), 1);
        // Identity in reports/state is a hash, never the cluster text.
        let report = engine.dispatch_at(&news_event(), 1_002_000);
        assert!(!report.decisions[0].identity.contains("cluster-1"));
        assert!(!engine.export_state().contains("cluster-1"));
        // Poisoned future state must not suppress.
        let mut cfg = config(vec![rule("r1")]);
        cfg.default_cooldown_secs = 3600;
        let (mut engine, _) = mock_engine(cfg);
        let key = format!("r1|{}", news_event().dedupe_identity());
        engine.import_state(&serde_json::json!({key: 9_999_999_999u128}).to_string())
            .unwrap();
        assert_eq!(engine.dispatch_at(&news_event(), 1_000_000).fired(), 1);
    }

    #[test]
    fn wave15_token_never_rides_to_evil_or_smuggled_request() {
        // api_base userinfo trick + token path rewriting + CRLF token.
        for (base, token) in [
            ("https://api.telegram.org@evil.example", "123:canarytoken"),
            ("https://evil.example/x?y=1", "123:canarytoken"),
            ("https://api.telegram.org", "../../getMe?x="),
            ("https://api.telegram.org", "123:canary\r\nInjected: 1"),
        ] {
            let mut cfg = config(vec![rule("r1")]);
            cfg.rules[0].channels = vec!["tg".into()];
            cfg.channels = vec![AlertChannel::Telegram {
                id: "tg".into(), chat_id: "42".into(),
                api_base: Some(base.into()), token_env: None,
                token: Some(token.into()),
            }];
            assert!(!cfg.validate().is_empty() || token.contains("..")
                || token.contains('\r'), "validate passed {base}");
            let (mut engine, calls) = mock_engine(cfg);
            let report = engine.dispatch_at(&news_event(), 1_000_000);
            assert_eq!(report.delivered_ok(), 0, "{base} {token:?}");
            assert!(calls.lock().unwrap().is_empty(),
                "transport called for {base} {token:?}");
            assert!(!format!("{report:?}").contains("canary"),
                "token leaked in report: {report:?}");
        }
        // Event-field header injection into ntfy headers.
        let mut cfg = config(vec![rule("r1")]);
        cfg.rules[0].channels = vec!["nt".into()];
        cfg.channels = vec![AlertChannel::Ntfy {
            id: "nt".into(), url: "https://ntfy.example/topic".into(),
            token_env: None, token: Some("canaryntfytoken".into()),
        }];
        let (mut engine, calls) = mock_engine(cfg);
        let mut event = news_event();
        event.section = "news\r\nInjected: 1".into();
        event.title = "Title\r\nInjected: 1".into();
        event.url = Some("https://example.com/a?token=canaryurltoken".into());
        let report = engine.dispatch_at(&event, 1_000_000);
        assert_eq!(report.delivered_ok(), 1);
        let calls = calls.lock().unwrap();
        for (name, value) in &calls[0].1 {
            assert!(!name.contains('\r') && !value.contains('\r'),
                "header injection: {name}: {value}");
            assert!(!value.contains("canaryurltoken"), "{name}: {value}");
        }
        assert!(!calls[0].2.contains("canaryurltoken"), "{}", calls[0].2);
        // Debug of the event itself carries no message text.
        assert!(!format!("{:?}", news_event()).contains("cluster-1"));
    }
}
