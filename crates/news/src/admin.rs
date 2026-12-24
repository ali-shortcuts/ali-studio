//! Editorial/admin domain (wave 17 traceability fill).
//!
//! The afghanistan-news Go backend exposes an authenticated admin
//! surface (`/admin/api/*`): session login with a role matrix,
//! dashboard stats, feed registry CRUD, OPML import history,
//! activation waves, push preview/send with dedup + throttle, audit
//! log, reference data, plus `/health/*` and `/metrics`. The pure
//! decisions behind those endpoints live here so a transport layer
//! (HTTP server in another crate) only maps routes, cookies and
//! persistence. Nothing here sends push, hashes passwords for
//! storage, or touches the network: push planning is honest about
//! `DRY_RUN` when no FCM credential is configured, exactly like the
//! Go `DryRunSender`.
//!
//! Product strings are English-only; fa/ps article content is data.

use crate::api::{ApiError, PushRegistry};
use crate::normalize::{format_rfc3339_ms, sha256_hex, stable_id};
use crate::opml::{FeedPack, FeedSource, OpmlImportReport};
use crate::pipeline::FeedState;
use crate::store::NewsDb;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;

// ---------------------------------------------------------------------------
// Roles + session tokens (Go admin.go roleActions + sessionManager)
// ---------------------------------------------------------------------------

/// Admin roles (Go `model.Role*`).
pub const ROLES: &[&str] = &["SUPER_ADMIN", "EDITOR", "SOURCE_MANAGER", "VIEWER"];

/// Permission matrix: may `role` perform `action`? Unknown role or
/// action is refused (fail closed), mirroring Go `can`.
pub fn can(role: &str, action: &str) -> bool {
    let actions: &[&str] = match role {
        "SUPER_ADMIN" => &[
            "view", "feed_edit", "feed_disable", "feed_test", "import_dryrun",
            "import_commit", "breaking", "push_send", "users", "audit",
        ],
        "EDITOR" => &["view", "feed_test", "breaking", "push_send", "audit"],
        "SOURCE_MANAGER" => &[
            "view", "feed_edit", "feed_disable", "feed_test", "import_dryrun", "audit",
        ],
        "VIEWER" => &["view", "audit"],
        _ => return false,
    };
    actions.contains(&action)
}

fn b64url_encode(data: &[u8]) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
        out.push(ALPHABET[(n >> 18) as usize & 63] as char);
        out.push(ALPHABET[(n >> 12) as usize & 63] as char);
        if chunk.len() > 1 {
            out.push(ALPHABET[(n >> 6) as usize & 63] as char);
        }
        if chunk.len() > 2 {
            out.push(ALPHABET[n as usize & 63] as char);
        }
    }
    out
}

fn b64url_decode(text: &str) -> Option<Vec<u8>> {
    let mut vals = Vec::with_capacity(text.len());
    for c in text.bytes() {
        vals.push(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'-' => 62,
            b'_' => 63,
            _ => return None,
        });
    }
    let mut out = Vec::new();
    for chunk in vals.chunks(4) {
        if chunk.len() == 1 {
            return None;
        }
        let mut n: u32 = 0;
        for (i, v) in chunk.iter().enumerate() {
            n |= (*v as u32) << (18 - 6 * i);
        }
        out.push((n >> 16) as u8);
        if chunk.len() > 2 {
            out.push((n >> 8) as u8);
        }
        if chunk.len() > 3 {
            out.push(n as u8);
        }
    }
    Some(out)
}

fn hex_bytes(hex: &str) -> Vec<u8> {
    (0..hex.len())
        .step_by(2)
        .filter_map(|i| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok())
        .collect()
}

/// HMAC-SHA256 over the crate's SHA-256 (Go `sessionManager.sign`).
fn hmac_sha256(key: &[u8], message: &[u8]) -> Vec<u8> {
    let mut key_block = [0u8; 64];
    if key.len() > 64 {
        key_block[..32].copy_from_slice(&hex_bytes(&sha256_hex(key)));
    } else {
        key_block[..key.len()].copy_from_slice(key);
    }
    let inner: Vec<u8> = key_block
        .iter()
        .map(|b| b ^ 0x36)
        .chain(message.iter().copied())
        .collect();
    let inner_hash = hex_bytes(&sha256_hex(&inner));
    let outer: Vec<u8> = key_block
        .iter()
        .map(|b| b ^ 0x5c)
        .chain(inner_hash.iter().copied())
        .collect();
    hex_bytes(&sha256_hex(&outer))
}

/// Verified session claims (Go `sessionClaims`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionClaims {
    pub username: String,
    pub role: String,
    pub expires_unix: i64,
}

/// Issue a signed session token in the Go wire format:
/// `base64url({"u":..,"r":..,"e":..}).base64url(hmac)`.
/// The caller authenticates the password first; this only signs.
pub fn issue_session(
    signing_key: &str,
    username: &str,
    role: &str,
    now_unix: i64,
    ttl_secs: i64,
) -> Result<String, ApiError> {
    if signing_key.len() < 16 {
        return Err(ApiError::invalid("session signing key is too short"));
    }
    if username.trim().is_empty() || !ROLES.contains(&role) {
        return Err(ApiError::invalid("unknown user or role"));
    }
    let payload = json!({ "u": username, "r": role, "e": now_unix + ttl_secs.max(60) });
    let enc = b64url_encode(payload.to_string().as_bytes());
    let sig = b64url_encode(&hmac_sha256(signing_key.as_bytes(), enc.as_bytes()));
    Ok(format!("{enc}.{sig}"))
}

/// Verify a session token (signature, shape, expiry) at `now_unix`.
/// Constant-time signature comparison; every failure is the same
/// 401-shaped error so the reason is not an oracle.
pub fn verify_session(
    signing_key: &str,
    token: &str,
    now_unix: i64,
) -> Result<SessionClaims, ApiError> {
    let unauthorized = || ApiError {
        status: 401,
        code: "UNAUTHORIZED",
        message: "Authentication required".into(),
    };
    let (enc, sig) = token.split_once('.').ok_or_else(unauthorized)?;
    let expected = b64url_encode(&hmac_sha256(signing_key.as_bytes(), enc.as_bytes()));
    let (a, b) = (expected.as_bytes(), sig.as_bytes());
    if a.len() != b.len() {
        return Err(unauthorized());
    }
    let mut diff = 0u8;
    for i in 0..a.len() {
        diff |= a[i] ^ b[i];
    }
    if diff != 0 {
        return Err(unauthorized());
    }
    let raw = b64url_decode(enc).ok_or_else(unauthorized)?;
    let payload: Value = serde_json::from_slice(&raw).map_err(|_| unauthorized())?;
    let claims = SessionClaims {
        username: payload["u"].as_str().unwrap_or_default().to_string(),
        role: payload["r"].as_str().unwrap_or_default().to_string(),
        expires_unix: payload["e"].as_i64().unwrap_or(0),
    };
    if claims.username.is_empty() || !ROLES.contains(&claims.role.as_str()) {
        return Err(unauthorized());
    }
    if now_unix > claims.expires_unix {
        return Err(unauthorized());
    }
    Ok(claims)
}

/// `GET /admin/api/me` shape.
pub fn me(claims: &SessionClaims) -> Value {
    json!({
        "username": claims.username,
        "role": claims.role,
        "expiresAt": format_rfc3339_ms(claims.expires_unix.saturating_mul(1000)),
    })
}

// ---------------------------------------------------------------------------
// Activation waves (Go store/activation.go)
// ---------------------------------------------------------------------------

/// Canonical source type for an OPML `sourceType` attribute
/// (Go `model.ParseSourceType`); already-canonical values pass.
pub fn canonical_source_type(raw: Option<&str>) -> &'static str {
    match raw.unwrap_or_default().trim().to_ascii_lowercase().as_str() {
        "validated-direct" | "validated_direct" => "VALIDATED_DIRECT",
        "direct" | "direct-publisher" | "direct_publisher" => "DIRECT_PUBLISHER",
        "official-realtime" | "official_realtime" => "OFFICIAL_REALTIME",
        "official" | "official-institution" | "official_institution" => "OFFICIAL_INSTITUTION",
        "aggregator-topic" | "aggregator_topic" => "AGGREGATOR_TOPIC",
        "aggregator-search" | "aggregator_search" => "AGGREGATOR_SEARCH",
        "opportunity" | "opportunity-feed" | "opportunity_feed" => "OPPORTUNITY_FEED",
        "tender" | "tender-feed" | "tender_feed" => "TENDER_FEED",
        "bundled-verified" => "VALIDATED_DIRECT",
        _ => "UNKNOWN",
    }
}

/// Numeric priority for a pack priority label (Go `mapPriority`).
pub fn priority_value(priority: Option<&str>, source_type: Option<&str>) -> u8 {
    match source_type.unwrap_or_default().trim().to_ascii_lowercase().as_str() {
        "official-realtime" => return 5,
        "validated-direct" | "bundled-verified" => {
            return if priority.is_some_and(|p| p.eq_ignore_ascii_case("low")) {
                4
            } else {
                5
            }
        }
        "experimental" => return 1,
        _ => {}
    }
    match priority.unwrap_or_default().trim().to_ascii_lowercase().as_str() {
        "high" | "urgent" | "5" => 4,
        "low" | "2" => 2,
        "1" => 1,
        "4" => 4,
        _ => 3,
    }
}

/// Which activation wave first enables this feed (1 core, 2 topic
/// discovery, 3 selected search, 4 long tail). Unknown types are
/// only in wave 4's catalog count in Go but are disabled there too,
/// so they report wave 5 = never auto-enabled.
pub fn feed_wave(feed: &FeedSource) -> u8 {
    match canonical_source_type(feed.source_type.as_deref()) {
        "VALIDATED_DIRECT" | "DIRECT_PUBLISHER" | "OFFICIAL_REALTIME"
        | "OFFICIAL_INSTITUTION" | "OPPORTUNITY_FEED" | "TENDER_FEED" => 1,
        "AGGREGATOR_TOPIC" => 2,
        "AGGREGATOR_SEARCH" => {
            if priority_value(feed.priority.as_deref(), feed.source_type.as_deref()) >= 3 {
                3
            } else {
                4
            }
        }
        _ => 5,
    }
}

/// `GET /admin/api/activation` — the four rollout waves with the
/// feed count each would enable (Go `ActivationWaves` labels).
pub fn activation_waves(pack: &FeedPack) -> Value {
    let total = pack.feeds.len();
    let enabled = |wave: u8| pack.feeds.iter().filter(|f| feed_wave(f) <= wave).count();
    json!({ "items": [
        { "wave": 1, "label": "CORE — direct / validated / official",
          "detail": "Wave 1 activation candidate set",
          "enabledFeeds": enabled(1), "totalFeeds": total },
        { "wave": 2, "label": "DISCOVERY TOPICS",
          "detail": "Wave 1 + aggregator topic feeds",
          "enabledFeeds": enabled(2), "totalFeeds": total },
        { "wave": 3, "label": "SELECTED SEARCH",
          "detail": "Wave 2 + high-value Afghanistan/province/economy searches",
          "enabledFeeds": enabled(3), "totalFeeds": total },
        { "wave": 4, "label": "LONG TAIL",
          "detail": "Full catalog (adaptive polling required)",
          "enabledFeeds": enabled(4), "totalFeeds": total },
    ]})
}

/// `POST /admin/api/activation` plan: which feed URLs the wave
/// enables/disables. Persistence of the enabled flag (and
/// `next_poll_at`) is the transport/store owner's job; runtime
/// history is never part of the plan.
pub fn activation_plan(pack: &FeedPack, wave: u8) -> Result<Value, ApiError> {
    if !(1..=4).contains(&wave) {
        return Err(ApiError::invalid("wave must be 1..=4"));
    }
    let (mut enabled, mut disabled) = (Vec::new(), Vec::new());
    for feed in &pack.feeds {
        if feed_wave(feed) <= wave {
            enabled.push(feed.xml_url.clone());
        } else {
            disabled.push(feed.xml_url.clone());
        }
    }
    Ok(json!({
        "wave": wave,
        "enabled": enabled.len(),
        "disabled": disabled.len(),
        "enabledFeedUrls": enabled,
        "disabledFeedUrls": disabled,
    }))
}

// ---------------------------------------------------------------------------
// Feed registry (Go /admin/api/feeds*)
// ---------------------------------------------------------------------------

fn feed_row(feed: &FeedSource, state: Option<&FeedState>) -> Value {
    json!({
        "id": stable_id("feed", &feed.xml_url),
        "title": feed.title,
        "xmlUrl": feed.xml_url,
        "htmlUrl": feed.html_url,
        "folder": feed.folder_path(),
        "categoryKey": feed.category_key,
        "language": feed.language,
        "scope": feed.scope,
        "priority": priority_value(feed.priority.as_deref(), feed.source_type.as_deref()),
        "sourceType": canonical_source_type(feed.source_type.as_deref()),
        "wave": feed_wave(feed),
        "health": state.map(|s| s.health.clone()),
        "healthScore": state.map(|s| s.health_score),
        "consecutiveFailures": state.map(|s| s.consecutive_failures),
        "lastStatus": state.and_then(|s| s.last_status),
        "nextPollMs": state.map(|s| s.next_poll_ms),
    })
}

/// `GET /admin/api/feeds` — filtered, offset-paged registry list
/// with `total` (console contract). Filters: `q` (title/url),
/// `health`, `sourceType`, `language`, `categoryKey`.
#[allow(clippy::too_many_arguments)]
pub fn list_feeds(
    pack: &FeedPack,
    states: &[FeedState],
    q: Option<&str>,
    health: Option<&str>,
    source_type: Option<&str>,
    language: Option<&str>,
    category_key: Option<&str>,
    limit: usize,
    offset: usize,
) -> Value {
    let limit = if limit == 0 { 50 } else { limit.min(500) };
    let q = q.map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty());
    let rows: Vec<Value> = pack
        .feeds
        .iter()
        .filter(|f| {
            q.as_ref().is_none_or(|q| {
                f.title.to_lowercase().contains(q) || f.xml_url.to_lowercase().contains(q)
            })
        })
        .filter(|f| {
            source_type.is_none_or(|t| {
                canonical_source_type(f.source_type.as_deref())
                    == canonical_source_type(Some(t))
            })
        })
        .filter(|f| language.is_none_or(|l| f.language.as_deref() == Some(l)))
        .filter(|f| category_key.is_none_or(|c| f.category_key.as_deref() == Some(c)))
        .filter(|f| {
            health.is_none_or(|h| {
                states
                    .iter()
                    .find(|s| s.feed_url == f.xml_url)
                    .is_some_and(|s| s.health.eq_ignore_ascii_case(h))
            })
        })
        .map(|f| feed_row(f, states.iter().find(|s| s.feed_url == f.xml_url)))
        .collect();
    let total = rows.len();
    json!({
        "items": rows.into_iter().skip(offset).take(limit).collect::<Vec<_>>(),
        "total": total, "limit": limit, "offset": offset,
    })
}

/// `GET /admin/api/feeds/{id}` — flat detail; `id` is the stable
/// feed id from [`list_feeds`] (or the raw feed URL).
pub fn feed_detail(pack: &FeedPack, states: &[FeedState], id: &str) -> Result<Value, ApiError> {
    pack.feeds
        .iter()
        .find(|f| f.xml_url == id || stable_id("feed", &f.xml_url) == id)
        .map(|f| feed_row(f, states.iter().find(|s| s.feed_url == f.xml_url)))
        .ok_or_else(|| ApiError::not_found(format!("feed {id} not found")))
}

/// `POST /admin/api/feeds` — register one feed manually. The URL
/// must pass the SSRF guard and not duplicate a canonical URL
/// already in the pack (409).
pub fn create_feed(pack: &mut FeedPack, feed: FeedSource) -> Result<Value, ApiError> {
    if feed.title.trim().is_empty() {
        return Err(ApiError::invalid("title is required"));
    }
    crate::fetch::check_url(&feed.xml_url, false)
        .map_err(|e| ApiError::invalid(format!("feed url refused: {e}")))?;
    let canonical = crate::normalize::canonicalize_url(&feed.xml_url)
        .map(|(_, c)| c)
        .unwrap_or_else(|_| feed.xml_url.trim().to_lowercase());
    let duplicate = pack.feeds.iter().any(|f| {
        crate::normalize::canonicalize_url(&f.xml_url)
            .map(|(_, c)| c == canonical)
            .unwrap_or(false)
    });
    if duplicate {
        return Err(ApiError::conflict("feed already registered"));
    }
    if pack.feeds.len() >= crate::opml::MAX_OPML_FEEDS {
        return Err(ApiError::invalid("feed pack is full"));
    }
    let row = feed_row(&feed, None);
    pack.feeds.push(feed);
    Ok(row)
}

/// Patch for `PATCH /admin/api/feeds/{id}` (audited by the caller).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct FeedPatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<String>,
    #[serde(default, rename = "categoryKey", skip_serializing_if = "Option::is_none")]
    pub category_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    #[serde(default, rename = "sourceType", skip_serializing_if = "Option::is_none")]
    pub source_type: Option<String>,
}

/// Apply a feed patch; returns the updated row. The feed URL itself
/// is identity and cannot be patched (delete + recreate instead).
pub fn update_feed(
    pack: &mut FeedPack,
    states: &[FeedState],
    id: &str,
    patch: &FeedPatch,
) -> Result<Value, ApiError> {
    let feed = pack
        .feeds
        .iter_mut()
        .find(|f| f.xml_url == id || stable_id("feed", &f.xml_url) == id)
        .ok_or_else(|| ApiError::not_found(format!("feed {id} not found")))?;
    if let Some(title) = &patch.title {
        if title.trim().is_empty() {
            return Err(ApiError::invalid("title must not be empty"));
        }
        feed.title = title.trim().to_string();
    }
    if let Some(v) = &patch.priority {
        feed.priority = Some(v.clone());
    }
    if let Some(v) = &patch.category_key {
        feed.category_key = Some(v.clone());
    }
    if let Some(v) = &patch.language {
        feed.language = Some(v.clone());
    }
    if let Some(v) = &patch.source_type {
        feed.source_type = Some(v.clone());
    }
    Ok(feed_row(feed, states.iter().find(|s| s.feed_url == feed.xml_url)))
}

/// Remove a feed from the registry (console disable-by-removal for
/// the pack model; polling disable is the activation plan).
pub fn remove_feed(pack: &mut FeedPack, id: &str) -> bool {
    let before = pack.feeds.len();
    pack.feeds
        .retain(|f| f.xml_url != id && stable_id("feed", &f.xml_url) != id);
    pack.feeds.len() != before
}

// ---------------------------------------------------------------------------
// Audit log + import history (Go store Audit / FeedPackImportHistory)
// ---------------------------------------------------------------------------

/// One audit entry. `before`/`after` are short JSON snapshots the
/// caller supplies; secrets must never be placed in them.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AuditEntry {
    pub actor: String,
    pub action: String,
    pub entity: String,
    #[serde(rename = "entityId")]
    pub entity_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
    #[serde(rename = "atMs")]
    pub at_ms: u128,
}

/// Bounded in-memory audit log (caller persists via JSON).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct AuditLog {
    pub entries: Vec<AuditEntry>,
}

pub const MAX_AUDIT_ENTRIES: usize = 10_000;

impl AuditLog {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn record(&mut self, entry: AuditEntry) {
        self.entries.push(entry);
        if self.entries.len() > MAX_AUDIT_ENTRIES {
            let excess = self.entries.len() - MAX_AUDIT_ENTRIES;
            self.entries.drain(..excess);
        }
    }

    /// `GET /admin/api/audit?limit=&offset=&entity=` newest first.
    pub fn list(&self, entity: Option<&str>, limit: usize, offset: usize) -> Value {
        let limit = if limit == 0 { 50 } else { limit.min(500) };
        let rows: Vec<&AuditEntry> = self
            .entries
            .iter()
            .rev()
            .filter(|e| entity.is_none_or(|x| e.entity == x))
            .collect();
        json!({
            "items": rows.iter().skip(offset).take(limit).map(|e| json!({
                "actor": e.actor, "action": e.action, "entity": e.entity,
                "entityId": e.entity_id, "before": e.before, "after": e.after,
                "at": format_rfc3339_ms(e.at_ms as i64),
            })).collect::<Vec<_>>(),
            "total": rows.len(), "limit": limit, "offset": offset,
        })
    }

    pub fn to_json(&self) -> Result<String, String> {
        serde_json::to_string(self).map_err(|e| format!("audit encode: {e}"))
    }

    pub fn from_json(json_text: &str) -> Result<AuditLog, String> {
        serde_json::from_str(json_text).map_err(|e| format!("audit decode: {e}"))
    }
}

/// One recorded OPML import (dry-run or committed).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ImportRecord {
    pub version: String,
    pub actor: String,
    #[serde(rename = "dryRun")]
    pub dry_run: bool,
    pub seen: usize,
    pub added: usize,
    pub duplicates: usize,
    pub invalid: usize,
    pub blocked: usize,
    pub total: usize,
    #[serde(rename = "atMs")]
    pub at_ms: u128,
}

/// Bounded import history (`GET /admin/api/feedpacks`).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ImportHistory {
    pub records: Vec<ImportRecord>,
}

impl ImportHistory {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn record(
        &mut self,
        version: &str,
        actor: &str,
        dry_run: bool,
        report: &OpmlImportReport,
        at_ms: u128,
    ) {
        self.records.push(ImportRecord {
            version: version.to_string(),
            actor: actor.to_string(),
            dry_run,
            seen: report.seen,
            added: report.added,
            duplicates: report.duplicates,
            invalid: report.invalid,
            blocked: report.blocked,
            total: report.total,
            at_ms,
        });
        if self.records.len() > 1_000 {
            let excess = self.records.len() - 1_000;
            self.records.drain(..excess);
        }
    }

    /// Newest first, bounded.
    pub fn list(&self, limit: usize) -> Value {
        let limit = if limit == 0 { 20 } else { limit.min(200) };
        json!({ "items": self.records.iter().rev().take(limit).map(|r| json!({
            "version": r.version, "actor": r.actor, "dryRun": r.dry_run,
            "seen": r.seen, "added": r.added, "duplicates": r.duplicates,
            "invalid": r.invalid, "blocked": r.blocked, "total": r.total,
            "at": format_rfc3339_ms(r.at_ms as i64),
        })).collect::<Vec<_>>() })
    }

    /// Latest committed version, for `/v1/feed-pack/version`.
    pub fn latest_committed_version(&self) -> Option<&str> {
        self.records
            .iter()
            .rev()
            .find(|r| !r.dry_run)
            .map(|r| r.version.as_str())
    }
}

// ---------------------------------------------------------------------------
// Push preview / send planning (Go /admin/api/push/* + ingest throttle)
// ---------------------------------------------------------------------------

/// Go config defaults `PUSH_MAX_PER_HOUR` / `PUSH_MAX_PER_DAY`.
pub const PUSH_MAX_PER_HOUR: usize = 6;
pub const PUSH_MAX_PER_DAY: usize = 40;

/// One recorded push event. Status is honest: `DRY_RUN` when no FCM
/// credential is configured, never a fake `SENT`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PushEvent {
    pub id: String,
    #[serde(rename = "articleId", default, skip_serializing_if = "Option::is_none")]
    pub article_id: Option<String>,
    pub topic: String,
    pub title: String,
    pub body: String,
    #[serde(rename = "dedupKey")]
    pub dedup_key: String,
    pub status: String,
    pub audience: usize,
    pub actor: String,
    #[serde(rename = "atMs")]
    pub at_ms: u128,
}

/// Push event ledger with dedup + hourly/daily throttle decisions.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct PushLedger {
    pub events: Vec<PushEvent>,
}

/// Send request (console payload; `confirm` must be true to send).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct PushSendRequest {
    #[serde(rename = "articleId", default)]
    pub article_id: Option<String>,
    pub topic: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub confirm: bool,
}

impl PushLedger {
    pub fn new() -> Self {
        Self::default()
    }

    fn count_since(&self, since_ms: u128, topic: Option<&str>) -> usize {
        self.events
            .iter()
            .filter(|e| e.at_ms >= since_ms && topic.is_none_or(|t| e.topic == t))
            .count()
    }

    /// `POST /admin/api/push/preview` — audience + throttle headroom,
    /// writes nothing.
    pub fn preview(
        &self,
        registry: &PushRegistry,
        req: &PushSendRequest,
        now_ms: u128,
    ) -> Value {
        let hour = self.count_since(now_ms.saturating_sub(3_600_000), None);
        let day = self.count_since(now_ms.saturating_sub(86_400_000), None);
        json!({
            "topic": req.topic,
            "title": req.title,
            "body": req.body,
            "articleId": req.article_id,
            "deepLink": req.article_id.as_ref().map(|id| format!("app://article/{id}")),
            "audience": registry.audience(&req.topic),
            "throttle": {
                "lastHour": hour, "maxPerHour": PUSH_MAX_PER_HOUR,
                "lastDay": day, "maxPerDay": PUSH_MAX_PER_DAY,
                "headroomHour": PUSH_MAX_PER_HOUR.saturating_sub(hour),
                "headroomDay": PUSH_MAX_PER_DAY.saturating_sub(day),
            },
        })
    }

    /// `POST /admin/api/push/send` decision + recording. Refuses
    /// without `confirm`, on duplicate dedup key (409, Go contract),
    /// and when the hourly/daily throttle is exhausted (429).
    /// `fcm_configured=false` records `DRY_RUN`; the actual FCM call
    /// remains the transport owner's job.
    pub fn send(
        &mut self,
        registry: &PushRegistry,
        req: &PushSendRequest,
        actor: &str,
        fcm_configured: bool,
        now_ms: u128,
    ) -> Result<Value, ApiError> {
        if !req.confirm {
            return Err(ApiError::invalid("confirm: true is required to send push"));
        }
        let topic = req.topic.trim().to_lowercase();
        if topic.is_empty() || topic.len() > 64 {
            return Err(ApiError::invalid("topic is required"));
        }
        if req.title.trim().is_empty() && req.article_id.is_none() {
            return Err(ApiError::invalid("title or articleId is required"));
        }
        let dedup_key = format!(
            "{}:{}:{}",
            topic,
            req.article_id.as_deref().unwrap_or_default(),
            sha256_hex(req.title.trim().as_bytes())[..16].to_string()
        );
        if let Some(existing) = self.events.iter().find(|e| e.dedup_key == dedup_key) {
            return Err(ApiError::conflict(format!(
                "duplicate push already recorded as {}",
                existing.id
            )));
        }
        if self.count_since(now_ms.saturating_sub(3_600_000), None) >= PUSH_MAX_PER_HOUR {
            return Err(ApiError {
                status: 429,
                code: "RESOURCE_EXHAUSTED",
                message: "push hourly throttle exhausted".into(),
            });
        }
        if self.count_since(now_ms.saturating_sub(86_400_000), None) >= PUSH_MAX_PER_DAY {
            return Err(ApiError {
                status: 429,
                code: "RESOURCE_EXHAUSTED",
                message: "push daily throttle exhausted".into(),
            });
        }
        let body: String = req.body.chars().take(180).collect();
        let event = PushEvent {
            id: stable_id("push", &dedup_key),
            article_id: req.article_id.clone(),
            topic: topic.clone(),
            title: req.title.trim().to_string(),
            body,
            dedup_key,
            status: if fcm_configured { "QUEUED" } else { "DRY_RUN" }.into(),
            audience: registry.audience(&topic),
            actor: actor.to_string(),
            at_ms: now_ms,
        };
        let value = json!({
            "id": event.id, "topic": event.topic, "status": event.status,
            "audience": event.audience, "articleId": event.article_id,
            "deepLink": event.article_id.as_ref().map(|id| format!("app://article/{id}")),
        });
        self.events.push(event);
        if self.events.len() > 10_000 {
            let excess = self.events.len() - 10_000;
            self.events.drain(..excess);
        }
        Ok(value)
    }

    /// `GET /admin/api/push/events` newest first.
    pub fn list(&self, limit: usize) -> Value {
        let limit = if limit == 0 { 50 } else { limit.min(500) };
        json!({ "items": self.events.iter().rev().take(limit).map(|e| json!({
            "id": e.id, "articleId": e.article_id, "topic": e.topic,
            "title": e.title, "body": e.body, "status": e.status,
            "audience": e.audience, "actor": e.actor,
            "at": format_rfc3339_ms(e.at_ms as i64),
        })).collect::<Vec<_>>() })
    }

    pub fn to_json(&self) -> Result<String, String> {
        serde_json::to_string(self).map_err(|e| format!("push ledger encode: {e}"))
    }

    pub fn from_json(json_text: &str) -> Result<PushLedger, String> {
        serde_json::from_str(json_text).map_err(|e| format!("push ledger decode: {e}"))
    }
}

// ---------------------------------------------------------------------------
// Dashboard, reference, health, metrics
// ---------------------------------------------------------------------------

/// `GET /admin/api/dashboard` — Go `DashboardStats` shape plus top
/// failing domains and recent imports/pushes (console widgets).
pub fn dashboard(
    db: &NewsDb,
    pack: &FeedPack,
    states: &[FeedState],
    imports: &ImportHistory,
    pushes: &PushLedger,
    now_ms: u128,
) -> Value {
    let mut feeds_by_health: HashMap<String, usize> = HashMap::new();
    for s in states {
        *feeds_by_health.entry(s.health.clone()).or_insert(0) += 1;
    }
    let day_ago = now_ms.saturating_sub(86_400_000);
    let hour_ago = now_ms.saturating_sub(3_600_000);
    let public: Vec<_> = db.articles.iter().filter(|a| a.is_public_at(now_ms)).collect();
    let mut failing: HashMap<String, usize> = HashMap::new();
    for s in states.iter().filter(|s| s.consecutive_failures > 0) {
        let host = crate::fetch::parse_url(&s.feed_url)
            .map(|p| p.host)
            .unwrap_or_default();
        if !host.is_empty() {
            *failing.entry(host).or_insert(0) += s.consecutive_failures;
        }
    }
    let mut top_failing: Vec<(String, usize)> = failing.into_iter().collect();
    top_failing.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    top_failing.truncate(10);
    json!({
        "feedsByHealth": feeds_by_health,
        "feedsTotal": pack.feeds.len(),
        "feedsEnabled": pack.feeds.iter().filter(|f| feed_wave(f) <= 1).count(),
        "sourcesTotal": db.stats().sources,
        "articlesTotal": public.len(),
        "articlesLast24h": db.articles.iter().filter(|a| a.discovered_ms >= day_ago).count(),
        "articlesLastHour": db.articles.iter().filter(|a| a.discovered_ms >= hour_ago).count(),
        "breakingActive": public.iter()
            .filter(|a| a.is_breaking && a.discovered_ms >= now_ms.saturating_sub(12 * 3_600_000))
            .count(),
        "fetchFailuresLast24h": states.iter()
            .filter(|s| s.consecutive_failures > 0
                && s.last_success_ms.is_none_or(|t| t < day_ago))
            .count(),
        "pushSentLast24h": pushes.count_since(day_ago, None),
        "topFailingDomains": top_failing.iter()
            .map(|(domain, failures)| json!({ "domain": domain, "failures": failures }))
            .collect::<Vec<_>>(),
        "recentImports": imports.list(5)["items"].clone(),
        "recentPushes": pushes.list(5)["items"].clone(),
        "editorial": crate::api::editorial_stats(db),
    })
}

/// `GET /admin/api/reference` — categories + provinces for dropdowns.
pub fn reference(db: &NewsDb) -> Value {
    json!({
        "categories": crate::api::categories()["items"].clone(),
        "provinces": crate::api::provinces(db)["items"].clone(),
    })
}

/// `GET /health/live`.
pub fn liveness(started_ms: u128, now_ms: u128) -> Value {
    json!({
        "status": "ok",
        "uptimeSeconds": now_ms.saturating_sub(started_ms) / 1000,
        "time": format_rfc3339_ms(now_ms as i64),
    })
}

/// `GET /health/ready` — caller probes its store and passes the
/// verdict; this only shapes it (503 semantics stay transport-side).
pub fn readiness(store_ok: bool, article_count: usize, feed_count: usize) -> Value {
    json!({
        "status": if store_ok { "ready" } else { "unavailable" },
        "database": if store_ok { "ok" } else { "unreachable" },
        "articles": article_count,
        "feeds": feed_count,
    })
}

/// `GET /metrics` — Prometheus text exposition (Go observability
/// gauges: per-health feed counts, article/feed totals, push).
pub fn prometheus_metrics(
    db: &NewsDb,
    pack: &FeedPack,
    states: &[FeedState],
    pushes: &PushLedger,
    now_ms: u128,
) -> String {
    let mut out = String::new();
    let mut gauge = |name: &str, help: &str, labels: &str, value: usize| {
        out.push_str(&format!("# HELP {name} {help}\n# TYPE {name} gauge\n"));
        if labels.is_empty() {
            out.push_str(&format!("{name} {value}\n"));
        } else {
            out.push_str(&format!("{name}{{{labels}}} {value}\n"));
        }
    };
    gauge("afnews_feeds_total", "Registered feeds", "", pack.feeds.len());
    for health in [
        "HEALTHY", "DEGRADED", "UNSTABLE", "STALE", "EMPTY", "PARSER_ERROR",
        "HTTP_ERROR", "RATE_LIMITED", "QUARANTINED", "DISABLED", "UNKNOWN",
    ] {
        let n = states.iter().filter(|s| s.health == health).count();
        gauge(
            "afnews_feeds_by_health",
            "Feeds by health status",
            &format!("health=\"{health}\""),
            n,
        );
    }
    let stats = db.stats();
    gauge("afnews_articles_total", "Stored articles", "", stats.total);
    gauge("afnews_articles_breaking", "Breaking articles", "", stats.breaking);
    gauge("afnews_clusters_total", "Story clusters", "", stats.clusters);
    gauge("afnews_sources_total", "Article sources", "", stats.sources);
    gauge(
        "afnews_push_events_last_24h",
        "Push events in the last 24h",
        "",
        pushes.count_since(now_ms.saturating_sub(86_400_000), None),
    );
    out
}

// ---------------------------------------------------------------------------
// Source registry (Go /v1/sources transparency + trust)
// ---------------------------------------------------------------------------

/// Trust weight 1..=5 for a canonical source type (Go `TrustWeight`).
pub fn trust_weight(canonical_type: &str) -> u8 {
    match canonical_type {
        "OFFICIAL_REALTIME" | "OFFICIAL_INSTITUTION" | "VALIDATED_DIRECT" => 5,
        "DIRECT_PUBLISHER" => 4,
        "OPPORTUNITY_FEED" | "TENDER_FEED" | "AGGREGATOR_TOPIC" => 3,
        "AGGREGATOR_SEARCH" => 2,
        _ => 1,
    }
}

/// Transparency badge for a canonical source type (Go `Label`).
pub fn transparency_label(canonical_type: &str) -> &'static str {
    match canonical_type {
        "DIRECT_PUBLISHER" | "VALIDATED_DIRECT" => "Direct RSS",
        "OFFICIAL_REALTIME" | "OFFICIAL_INSTITUTION" => "Official institution",
        "AGGREGATOR_TOPIC" | "AGGREGATOR_SEARCH" => "Aggregated discovery",
        _ => "Unclassified",
    }
}

/// `GET /v1/sources` with registry-grade metadata: the operator
/// feed pack is the source registry (type, trust, transparency
/// label, website, language, wave), merged with public article
/// counts from the store. Sources present only in the store (pack
/// since edited) still appear, honestly typed `UNKNOWN`.
pub fn sources_registry(db: &NewsDb, pack: &FeedPack) -> Value {
    let mut items: Vec<Value> = Vec::new();
    let mut seen_names: Vec<String> = Vec::new();
    for feed in &pack.feeds {
        if seen_names.contains(&feed.title) {
            continue;
        }
        seen_names.push(feed.title.clone());
        let canonical = canonical_source_type(feed.source_type.as_deref());
        let count = db
            .articles
            .iter()
            .filter(|a| a.is_public() && a.source_name == feed.title)
            .count();
        items.push(json!({
            "id": stable_id("src", &feed.title),
            "name": feed.title,
            "websiteUrl": feed.html_url,
            "feedUrl": feed.xml_url,
            "type": canonical,
            "trustWeight": trust_weight(canonical),
            "transparencyLabel": transparency_label(canonical),
            "language": feed.language,
            "scope": feed.scope,
            "wave": feed_wave(feed),
            "enabled": feed_wave(feed) <= 4,
            "articleCount": count,
        }));
    }
    for article in db.articles.iter().filter(|a| a.is_public()) {
        if !seen_names.contains(&article.source_name) {
            seen_names.push(article.source_name.clone());
            let count = db
                .articles
                .iter()
                .filter(|a| a.is_public() && a.source_name == article.source_name)
                .count();
            items.push(json!({
                "id": article.source_id,
                "name": article.source_name,
                "websiteUrl": Value::Null,
                "feedUrl": Value::Null,
                "type": "UNKNOWN",
                "trustWeight": trust_weight("UNKNOWN"),
                "transparencyLabel": transparency_label("UNKNOWN"),
                "language": article.language,
                "scope": Value::Null,
                "wave": 5,
                "enabled": true,
                "articleCount": count,
            }));
        }
    }
    items.sort_by(|a, b| {
        b["trustWeight"].as_u64().cmp(&a["trustWeight"].as_u64())
            .then_with(|| a["name"].as_str().cmp(&b["name"].as_str()))
    });
    json!({ "items": items, "nextCursor": Value::Null })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bundled::bundled_pack;

    fn feed(title: &str, url: &str, source_type: &str, priority: &str) -> FeedSource {
        FeedSource {
            title: title.into(),
            xml_url: url.into(),
            html_url: None,
            folder: vec![],
            category_key: Some("afghanistan".into()),
            language: Some("fa".into()),
            scope: Some("afghanistan".into()),
            priority: Some(priority.into()),
            source_type: Some(source_type.into()),
        }
    }

    #[test]
    fn wave17_roles_session_and_activation() {
        assert!(can("SUPER_ADMIN", "users"));
        assert!(can("EDITOR", "push_send") && !can("EDITOR", "feed_edit"));
        assert!(can("SOURCE_MANAGER", "import_dryrun") && !can("SOURCE_MANAGER", "import_commit"));
        assert!(can("VIEWER", "view") && !can("VIEWER", "push_send"));
        assert!(!can("NOPE", "view") && !can("EDITOR", "nope"));

        let key = "test-signing-key-0123456789";
        let token = issue_session(key, "admin", "EDITOR", 1_000, 3_600).unwrap();
        let claims = verify_session(key, &token, 2_000).unwrap();
        assert_eq!(claims.username, "admin");
        assert_eq!(claims.role, "EDITOR");
        assert!(verify_session(key, &token, 99_999).is_err(), "expired");
        assert!(verify_session("other-signing-key-0123456", &token, 2_000).is_err());
        let tampered = format!("{}.{}", &token[..token.len() - 2], "AA");
        assert!(verify_session(key, &tampered, 2_000).is_err());
        assert!(issue_session("short", "admin", "EDITOR", 0, 60).is_err());
        assert_eq!(me(&claims)["role"], "EDITOR");

        // Activation waves over a synthetic pack + the bundled pack
        // (bundled-verified counts as core).
        let pack = FeedPack {
            title: "t".into(),
            feeds: vec![
                feed("Direct", "https://a.example.com/feed", "validated-direct", "high"),
                feed("Topic", "https://b.example.com/feed", "aggregator-topic", "normal"),
                feed("SearchHi", "https://c.example.com/feed", "aggregator-search", "high"),
                feed("SearchLo", "https://d.example.com/feed", "aggregator-search", "low"),
                feed("Mystery", "https://e.example.com/feed", "experimental", "low"),
            ],
        };
        let waves = activation_waves(&pack);
        let counts: Vec<u64> = waves["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|w| w["enabledFeeds"].as_u64().unwrap())
            .collect();
        assert_eq!(counts, vec![1, 2, 3, 4]);
        let plan = activation_plan(&pack, 3).unwrap();
        assert_eq!(plan["enabled"], 3);
        assert_eq!(plan["disabled"], 2);
        assert!(activation_plan(&pack, 5).is_err());
        assert_eq!(activation_waves(&bundled_pack())["items"][0]["enabledFeeds"], 7);
        assert_eq!(priority_value(Some("high"), Some("aggregator-search")), 4);
        assert_eq!(priority_value(Some("low"), Some("validated-direct")), 4);
    }

    #[test]
    fn wave17_feed_registry_audit_imports() {
        let mut pack = bundled_pack();
        let listed = list_feeds(&pack, &[], Some("bbc"), None, None, None, None, 50, 0);
        assert_eq!(listed["total"], 4);
        let id = listed["items"][0]["id"].as_str().unwrap().to_string();
        assert_eq!(feed_detail(&pack, &[], &id).unwrap()["title"], "BBC Persian");
        assert!(feed_detail(&pack, &[], "feed_missing").is_err());

        let created = create_feed(
            &mut pack,
            feed("New", "https://new.example.com/rss.xml", "direct", "normal"),
        )
        .unwrap();
        assert_eq!(created["sourceType"], "DIRECT_PUBLISHER");
        // Duplicate canonical URL and SSRF targets are refused.
        assert_eq!(
            create_feed(&mut pack, feed("Dup", "https://www.new.example.com/rss.xml?utm_source=x", "direct", "normal"))
                .unwrap_err()
                .status,
            409
        );
        assert!(create_feed(&mut pack, feed("Bad", "http://127.0.0.1/feed", "direct", "normal")).is_err());

        let updated = update_feed(
            &mut pack,
            &[],
            "https://new.example.com/rss.xml",
            &FeedPatch { priority: Some("high".into()), ..Default::default() },
        )
        .unwrap();
        assert_eq!(updated["priority"], 4);
        assert!(remove_feed(&mut pack, "https://new.example.com/rss.xml"));
        assert!(!remove_feed(&mut pack, "https://new.example.com/rss.xml"));

        let mut audit = AuditLog::new();
        audit.record(AuditEntry {
            actor: "admin".into(),
            action: "feed.update".into(),
            entity: "feed".into(),
            entity_id: id.clone(),
            before: None,
            after: Some("{}".into()),
            at_ms: 1_700_000_000_000,
        });
        assert_eq!(audit.list(Some("feed"), 10, 0)["total"], 1);
        assert_eq!(audit.list(Some("article"), 10, 0)["total"], 0);
        assert_eq!(AuditLog::from_json(&audit.to_json().unwrap()).unwrap(), audit);

        let mut imports = ImportHistory::new();
        let report = OpmlImportReport {
            pack_title: "p".into(), seen: 10, added: 3, duplicates: 6,
            invalid: 1, invalid_urls: vec![], total: 13, blocked: 0,
            blocked_urls: vec![], truncated: 0,
        };
        imports.record("v0.3", "admin", true, &report, 1_000);
        assert_eq!(imports.latest_committed_version(), None, "dry-run is not a version");
        imports.record("v0.3", "admin", false, &report, 2_000);
        assert_eq!(imports.latest_committed_version(), Some("v0.3"));
        assert_eq!(imports.list(10)["items"][0]["dryRun"], false);
    }

    #[test]
    fn wave17_push_dashboard_metrics_health() {
        let mut registry = PushRegistry::new();
        registry
            .register(
                &crate::api::PushRegisterRequest {
                    token: "device-token-123456".into(),
                    platform: Some("ANDROID".into()),
                    app_version: None,
                    language: Some("fa".into()),
                    topics: vec!["breaking".into()],
                },
                1_000,
            )
            .unwrap();
        let mut ledger = PushLedger::new();
        let req = PushSendRequest {
            article_id: Some("art_1".into()),
            topic: "Breaking".into(),
            title: "Headline".into(),
            body: "Summary".into(),
            confirm: false,
        };
        let preview = ledger.preview(&registry, &req, 10_000);
        assert_eq!(preview["audience"], 1);
        assert_eq!(preview["deepLink"], "app://article/art_1");
        assert_eq!(preview["throttle"]["headroomHour"], PUSH_MAX_PER_HOUR);
        // No confirm -> refused; confirm -> honest DRY_RUN; repeat -> 409.
        assert!(ledger.send(&registry, &req, "admin", false, 10_000).is_err());
        let sent = ledger
            .send(&registry, &PushSendRequest { confirm: true, ..req.clone() }, "admin", false, 10_000)
            .unwrap();
        assert_eq!(sent["status"], "DRY_RUN");
        assert_eq!(
            ledger
                .send(&registry, &PushSendRequest { confirm: true, ..req.clone() }, "admin", false, 11_000)
                .unwrap_err()
                .status,
            409
        );
        // Throttle: fill the hour, next distinct send is 429.
        for i in 0..PUSH_MAX_PER_HOUR {
            let r = PushSendRequest {
                article_id: Some(format!("art_x{i}")),
                title: format!("H{i}"),
                confirm: true,
                ..req.clone()
            };
            let _ = ledger.send(&registry, &r, "admin", true, 12_000 + i as u128);
        }
        let over = PushSendRequest {
            article_id: Some("art_over".into()),
            title: "Over".into(),
            confirm: true,
            ..req.clone()
        };
        assert_eq!(ledger.send(&registry, &over, "admin", true, 13_000).unwrap_err().status, 429);
        assert_eq!(PushLedger::from_json(&ledger.to_json().unwrap()).unwrap(), ledger);

        let db = NewsDb::new();
        let pack = bundled_pack();
        let dash = dashboard(&db, &pack, &[], &ImportHistory::new(), &ledger, 20_000);
        assert_eq!(dash["feedsTotal"], 7);
        assert_eq!(dash["articlesTotal"], 0);
        assert!(dash["pushSentLast24h"].as_u64().unwrap() >= 1);
        let metrics = prometheus_metrics(&db, &pack, &[], &ledger, 20_000);
        assert!(metrics.contains("afnews_feeds_total 7"));
        assert!(metrics.contains("afnews_feeds_by_health{health=\"HEALTHY\"} 0"));
        assert_eq!(liveness(0, 65_000)["uptimeSeconds"], 65);
        assert_eq!(readiness(true, 3, 7)["status"], "ready");
        assert_eq!(readiness(false, 0, 0)["database"], "unreachable");
        let reference = reference(&db);
        assert!(!reference["categories"].as_array().unwrap().is_empty());
        assert_eq!(reference["provinces"].as_array().unwrap().len(), 34);
    }

    #[test]
    fn wave17_sources_registry_trust_and_labels() {
        let db = NewsDb::new();
        let registry = sources_registry(&db, &bundled_pack());
        let items = registry["items"].as_array().unwrap();
        assert_eq!(items.len(), 7);
        // Bundled-verified = validated direct: trust 5, Direct RSS.
        assert_eq!(items[0]["trustWeight"], 5);
        assert_eq!(items[0]["transparencyLabel"], "Direct RSS");
        assert_eq!(items[0]["type"], "VALIDATED_DIRECT");
        assert!(items[0]["websiteUrl"].as_str().unwrap().starts_with("https://"));
        assert_eq!(trust_weight("AGGREGATOR_SEARCH"), 2);
        assert_eq!(transparency_label("OFFICIAL_REALTIME"), "Official institution");
        assert_eq!(transparency_label("UNKNOWN"), "Unclassified");
    }
}
