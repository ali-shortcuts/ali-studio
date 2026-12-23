//! Exact response cache + singleflight coalescing (wave 7, lane G).
//!
//! Pattern source: `docs/research/gateway-patterns.md` top-3 — exact
//! cache first (LiteLLM whole-request hash, Cloudflare
//! SHA-256(provider+endpoint+model+auth+body) with TTL and per-request
//! header override, Helicone in-memory exact cache). Implemented from
//! first principles, native Rust, no new dependency: SHA-256 is the
//! existing std-only implementation in `unified_core::bug_monitor`.
//!
//! Safety rules (all enforced here, not left to the caller):
//! * Only deterministic requests are eligible: `temperature` present
//!   and exactly `0`, non-streaming (`stream` absent or `false`),
//!   single choice (`n` absent or `1`), and no `tools` in the
//!   request. An absent temperature is *not* assumed deterministic —
//!   provider defaults are non-zero.
//! * The key is SHA-256 over a canonical form of
//!   provider + model + protocol + auth *scope* + request body.
//!   The scope is a non-secret tenant identity (virtual-key id / team
//!   id / `Anonymous`); the API-key *value* is never an input, and
//!   secret-bearing fields inside the body (`api_key`,
//!   `authorization`, …) are stripped before hashing. If the caller
//!   cannot name a stable non-secret scope for an authenticated
//!   request it must pass [`AuthScope::Unknown`], which bypasses the
//!   cache entirely — auth-varying responses are never shared.
//! * Errors are never stored. Responses carrying tool calls (side
//!   effects), refusals, or signed thinking blocks are never stored
//!   ([`outcome_cacheable`]); generic callers supply their own
//!   classifier and the same rule applies. Upstream `Set-Cookie` /
//!   `Cache-Control: no-store|private` responses are rejected by
//!   [`response_headers_cacheable`].
//! * Bounded: TTL per entry, LRU eviction, max entries, max total
//!   bytes, max single-entry bytes. Disabled by default in
//!   [`CacheConfig::default`] (opt-in, like Cloudflare).
//! * Singleflight: concurrent identical requests coalesce onto one
//!   leader execution; followers receive the leader's result
//!   (including its error, which is shared but not stored, so the
//!   next request retries). A panicking leader wakes followers with
//!   [`FlightError::LeaderPanicked`] instead of hanging them, then
//!   the panic resumes on the leader thread.
//!
//! Wired into the request path in wave 8 (lane B): the gateway
//! holds one `ResponseCache<ChatOutcome, GatewayError>` (opt-in,
//! default off — `Gateway::with_cache` / `UNIFIED_GATEWAY_CACHE=1`),
//! pins the first routing candidate as the provider, builds the
//! key from the guardrail-masked request with a hashed auth scope,
//! and wraps the whole routing call in
//! [`ResponseCache::get_or_execute`] with [`outcome_cacheable`] and
//! [`outcome_size`]. Hits/coalesced followers record no served
//! usage against quota, clear `quota_warnings`/credential label,
//! write a zero-token ledger record, and carry [`cache_headers`];
//! rate-limit admission stays *before* the cache so hits still
//! count against the caller's bucket, while the key-quota
//! pre-flight runs only inside the leader. Known cap: an entry is
//! stored under the pinned provider even when the leader failed
//! over to a later candidate (TTL-bounded; the serving provider is
//! still reported truthfully).

use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use crate::ChatOutcome;

/// Response header naming the cache outcome: `HIT`, `MISS`,
/// `COALESCED`, or `BYPASS`.
pub const HEADER_CACHE: &str = "x-unified-cache";
/// Response header with a truncated key fingerprint
/// (`sha256:<16 hex>`). Truncated on purpose: the full hash of a
/// prompt would let anyone confirm a guessed prompt.
pub const HEADER_CACHE_KEY: &str = "x-unified-cache-key";
/// Request header for per-request control: `off`/`bypass` (skip read
/// and write), `refresh` (skip read, execute, store). Standard
/// `Cache-Control: no-cache` maps to refresh, `no-store` to bypass.
pub const HEADER_CACHE_CONTROL: &str = "x-unified-cache-control";

const KEY_VERSION: &str = "unified-cache-v1";
/// Hard caps so a hostile/buggy config cannot unbound memory.
const MAX_ENTRIES_CAP: usize = 100_000;
const MAX_BYTES_CAP: usize = 512 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub struct CacheConfig {
    pub enabled: bool,
    pub ttl: Duration,
    pub max_entries: usize,
    pub max_bytes: usize,
    pub max_entry_bytes: usize,
    /// How long a singleflight follower waits for the leader before
    /// giving up with [`FlightError::WaitTimeout`]. `None` waits as
    /// long as the leader takes (the upstream timeout bounds it).
    pub flight_wait: Option<Duration>,
}

impl Default for CacheConfig {
    fn default() -> Self {
        Self {
            enabled: false, // opt-in
            ttl: Duration::from_secs(300),
            max_entries: 1024,
            max_bytes: 32 * 1024 * 1024,
            max_entry_bytes: 1024 * 1024,
            flight_wait: None,
        }
    }
}

impl CacheConfig {
    pub fn enabled() -> Self {
        Self { enabled: true, ..Self::default() }
    }
    fn sanitized(mut self) -> Self {
        self.max_entries = self.max_entries.min(MAX_ENTRIES_CAP);
        self.max_bytes = self.max_bytes.min(MAX_BYTES_CAP);
        self.max_entry_bytes = self.max_entry_bytes.min(self.max_bytes.max(1));
        if self.max_entries == 0 || self.max_bytes == 0 || self.ttl.is_zero() {
            self.enabled = false;
        }
        self
    }
}

/// Non-secret identity the cached response may be shared within.
/// Never put an API-key value here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthScope {
    /// No authentication; response is public by construction.
    Anonymous,
    /// Stable non-secret tenant id (virtual-key id, team id, …).
    Scoped(String),
    /// Authenticated, but no stable non-secret scope is known:
    /// bypass — the response may vary by credential.
    Unknown,
}

/// Per-request client cache control.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CacheControl {
    #[default]
    Normal,
    /// Skip the read, execute, store the fresh result.
    Refresh,
    /// Skip read and write (and singleflight).
    Bypass,
}

impl CacheControl {
    /// Parse from request headers (case-insensitive names/values).
    /// Unknown values are ignored (`Normal`), never an error.
    pub fn from_headers(headers: &[(String, String)]) -> Self {
        let mut control = CacheControl::Normal;
        for (name, value) in headers {
            let v = value.trim().to_ascii_lowercase();
            if name.eq_ignore_ascii_case(HEADER_CACHE_CONTROL) {
                match v.as_str() {
                    "off" | "bypass" | "no-store" => return CacheControl::Bypass,
                    "refresh" | "no-cache" => control = CacheControl::Refresh,
                    _ => {}
                }
            } else if name.eq_ignore_ascii_case("cache-control") {
                if v.split(',').any(|p| p.trim() == "no-store") {
                    return CacheControl::Bypass;
                }
                if v.split(',').any(|p| p.trim() == "no-cache") {
                    control = CacheControl::Refresh;
                }
            }
        }
        control
    }
}

/// Why a request must not use the cache. Stable strings for the
/// monitor/ledger via [`BypassReason::as_str`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BypassReason {
    Disabled,
    ClientBypass,
    Streaming,
    TemperatureAbsent,
    TemperatureNotZero,
    ToolsPresent,
    MultipleChoices,
    AuthScopeUnknown,
    NonDeterministic,
}

impl BypassReason {
    pub fn as_str(&self) -> &'static str {
        match self {
            BypassReason::Disabled => "cache_disabled",
            BypassReason::ClientBypass => "client_bypass",
            BypassReason::Streaming => "streaming",
            BypassReason::TemperatureAbsent => "temperature_absent",
            BypassReason::TemperatureNotZero => "temperature_not_zero",
            BypassReason::ToolsPresent => "tools_present",
            BypassReason::MultipleChoices => "multiple_choices",
            BypassReason::AuthScopeUnknown => "auth_scope_unknown",
            BypassReason::NonDeterministic => "non_deterministic",
        }
    }
}

/// SHA-256 hex of the canonical request. Safe to log in truncated
/// form ([`CacheKey::fingerprint`]); contains no secret material.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CacheKey(String);

impl CacheKey {
    pub fn as_str(&self) -> &str {
        &self.0
    }
    /// `sha256:<first 16 hex>` for headers/logs.
    pub fn fingerprint(&self) -> String {
        format!("sha256:{}", &self.0[..16.min(self.0.len())])
    }
}

/// Field names (exact, case-insensitive) stripped from the body
/// before hashing — top level only. A nested field with one of
/// these names (tool arguments, structured content, metadata) can
/// change the answer, so it must change the key; only a top-level
/// credential field is known not to affect output. The key is a
/// hash either way, so no secret material is stored.
const SECRET_FIELDS: &[&str] = &[
    "api_key", "apikey", "x-api-key", "authorization", "cookie",
    "set-cookie", "password", "secret", "access_token",
    "refresh_token", "auth_token", "private_key",
];

fn is_secret_field(name: &str) -> bool {
    SECRET_FIELDS.iter().any(|f| f.eq_ignore_ascii_case(name))
}

/// Canonical JSON: object keys sorted, secret fields stripped,
/// `stream: false` dropped (same request as absent), numbers
/// normalized (`0`, `0.0`, `-0.0`, `1e2`/`100` collapse). Array
/// order and string bytes are preserved exactly.
pub fn canonical_json(value: &Value) -> String {
    let mut out = String::new();
    write_canonical(value, &mut out, true);
    out
}

fn write_canonical(value: &Value, out: &mut String, top: bool) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => out.push_str(&canonical_number(n)),
        Value::String(s) => {
            out.push_str(&serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into()))
        }
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_canonical(item, out, false);
            }
            out.push(']');
        }
        Value::Object(map) => {
            let mut keys: Vec<&String> = map
                .keys()
                .filter(|k| !(top && is_secret_field(k)))
                .filter(|k| {
                    !(top && k.as_str() == "stream" && map[*k] == Value::Bool(false))
                })
                .collect();
            keys.sort();
            out.push('{');
            for (i, k) in keys.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&serde_json::to_string(k).unwrap_or_else(|_| "\"\"".into()));
                out.push(':');
                write_canonical(&map[*k], out, false);
            }
            out.push('}');
        }
    }
}

fn canonical_number(n: &serde_json::Number) -> String {
    if let Some(i) = n.as_i64() {
        return i.to_string();
    }
    if let Some(u) = n.as_u64() {
        return u.to_string();
    }
    match n.as_f64() {
        Some(f) if f == 0.0 => "0".to_string(), // also -0.0
        Some(f) if f.is_finite() && f.fract() == 0.0 && f.abs() < 9.0e15 => {
            (f as i64).to_string()
        }
        Some(f) => serde_json::Number::from_f64(f)
            .map(|n| n.to_string())
            .unwrap_or_else(|| "null".to_string()),
        None => "null".to_string(),
    }
}

fn push_field(out: &mut String, name: &str, value: &str) {
    // Length-prefixed so field boundaries can never be smuggled.
    out.push_str(name);
    out.push('=');
    out.push_str(&value.len().to_string());
    out.push(':');
    out.push_str(value);
    out.push('\n');
}

/// Canonical request key, or `None` for [`AuthScope::Unknown`].
/// Includes provider, model, protocol, auth scope and the full
/// (secret-stripped) parameter body; excludes any API-key value.
pub fn canonical_request_key(
    provider: &str,
    model: &str,
    protocol: &str,
    scope: &AuthScope,
    body: &Value,
) -> Option<CacheKey> {
    let scope_str = match scope {
        AuthScope::Anonymous => "anonymous".to_string(),
        AuthScope::Scoped(id) => format!("scoped:{id}"),
        AuthScope::Unknown => return None,
    };
    let mut material = String::from(KEY_VERSION);
    material.push('\n');
    push_field(&mut material, "provider", provider);
    push_field(&mut material, "model", model);
    push_field(&mut material, "protocol", protocol);
    push_field(&mut material, "scope", &scope_str);
    push_field(&mut material, "body", &canonical_json(body));
    Some(CacheKey(unified_core::bug_monitor::sha256_hex(material.as_bytes())))
}

/// Eligibility gate. `Ok(())` only for deterministic, non-streaming,
/// tool-free, single-choice requests with a known auth scope.
pub fn eligibility(
    body: &Value,
    scope: &AuthScope,
    config: &CacheConfig,
    control: CacheControl,
) -> Result<(), BypassReason> {
    if !config.enabled {
        return Err(BypassReason::Disabled);
    }
    if control == CacheControl::Bypass {
        return Err(BypassReason::ClientBypass);
    }
    if matches!(scope, AuthScope::Unknown) {
        return Err(BypassReason::AuthScopeUnknown);
    }
    // Fail closed on malformed shapes: only an explicit `false`
    // (or absence) is non-streaming; `stream: "true"` must not slip
    // a streaming request into the exact cache.
    match body.get("stream") {
        None | Some(Value::Null) | Some(Value::Bool(false)) => {}
        Some(_) => return Err(BypassReason::Streaming),
    }
    // Extended thinking samples even at temperature 0 on current
    // providers; it is not deterministic-cacheable.
    let thinking_on = match body.get("thinking") {
        None | Some(Value::Null) => false,
        Some(Value::Object(t)) => {
            t.get("type").and_then(Value::as_str) != Some("disabled")
        }
        Some(_) => true,
    };
    let reasoning_on = match body.get("reasoning_effort") {
        None | Some(Value::Null) => false,
        Some(Value::String(r)) => r != "none",
        Some(_) => true,
    };
    if thinking_on || reasoning_on {
        return Err(BypassReason::NonDeterministic);
    }
    match body.get("temperature") {
        None | Some(Value::Null) => return Err(BypassReason::TemperatureAbsent),
        Some(v) => match v.as_f64() {
            Some(t) if t == 0.0 => {}
            _ => return Err(BypassReason::TemperatureNotZero),
        },
    }
    match body.get("tools") {
        None | Some(Value::Null) => {}
        Some(Value::Array(t)) if t.is_empty() => {}
        Some(_) => return Err(BypassReason::ToolsPresent),
    }
    if body.get("tool_choice").is_some_and(|v| !v.is_null()) {
        return Err(BypassReason::ToolsPresent);
    }
    match body.get("n") {
        None | Some(Value::Null) => {}
        Some(v) if v.as_u64() == Some(1) => {}
        // n: 2.0 / "2" / 0 all bypassed the old as_u64 check.
        Some(_) => return Err(BypassReason::MultipleChoices),
    }
    Ok(())
}

/// Eligibility + key in one step (the coordinator's entry point).
pub fn prepare_key(
    provider: &str,
    model: &str,
    protocol: &str,
    scope: &AuthScope,
    body: &Value,
    config: &CacheConfig,
    control: CacheControl,
) -> Result<CacheKey, BypassReason> {
    eligibility(body, scope, config, control)?;
    canonical_request_key(provider, model, protocol, scope, body)
        .ok_or(BypassReason::AuthScopeUnknown)
}

/// A gateway outcome may be stored only when it is a plain final
/// answer: no tool calls (side effects), no refusal, no signed
/// thinking blocks (session-bound), and not a tool-call stop.
pub fn outcome_cacheable(outcome: &ChatOutcome) -> bool {
    outcome.tool_calls.is_empty()
        && outcome.refusal.is_none()
        && outcome.thinking.is_empty()
        && outcome.finish_reason != "tool_calls"
}

/// Rough stored size of an outcome, for the byte bound.
pub fn outcome_size(outcome: &ChatOutcome) -> usize {
    outcome.text.len()
        + outcome.provider.len()
        + outcome.reasoning.as_ref().map_or(0, |r| r.len())
        + 256
}

/// Upstream response headers that forbid storing: `Set-Cookie`
/// (auth-varying) or `Cache-Control: no-store|private`. Also only
/// HTTP 200 is ever cacheable.
pub fn response_headers_cacheable(status: u16, headers: &[(String, String)]) -> bool {
    if status != 200 {
        return false;
    }
    for (name, value) in headers {
        if name.eq_ignore_ascii_case("set-cookie") {
            return false;
        }
        if name.eq_ignore_ascii_case("cache-control") {
            let v = value.to_ascii_lowercase();
            if v.split(',').any(|p| matches!(p.trim(), "no-store" | "private")) {
                return false;
            }
        }
    }
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CacheSource {
    Hit,
    Miss,
    Coalesced,
    Bypass,
}

impl CacheSource {
    pub fn as_str(&self) -> &'static str {
        match self {
            CacheSource::Hit => "HIT",
            CacheSource::Miss => "MISS",
            CacheSource::Coalesced => "COALESCED",
            CacheSource::Bypass => "BYPASS",
        }
    }
}

/// Headers to attach to the client response. `Age` and a `private`
/// max-age appear only on hits; the key is truncated (see
/// [`HEADER_CACHE_KEY`]).
pub fn cache_headers(
    source: CacheSource,
    key: Option<&CacheKey>,
    age: Option<Duration>,
    ttl_remaining: Option<Duration>,
) -> Vec<(String, String)> {
    let mut headers = vec![(HEADER_CACHE.to_string(), source.as_str().to_string())];
    if let Some(key) = key {
        headers.push((HEADER_CACHE_KEY.to_string(), key.fingerprint()));
    }
    if source == CacheSource::Hit {
        if let Some(age) = age {
            headers.push(("Age".to_string(), age.as_secs().to_string()));
        }
        if let Some(remaining) = ttl_remaining {
            headers.push((
                "Cache-Control".to_string(),
                format!("private, max-age={}", remaining.as_secs()),
            ));
        }
    }
    headers
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CacheStats {
    pub hits: u64,
    pub misses: u64,
    pub coalesced: u64,
    pub stores: u64,
    pub rejected_stores: u64,
    pub evictions: u64,
    pub expirations: u64,
    pub entries: usize,
    pub bytes: usize,
    pub in_flight: usize,
}

#[derive(Debug, Clone)]
pub struct Execution<V> {
    pub value: V,
    pub source: CacheSource,
    /// Age of the stored entry; `Some` only on [`CacheSource::Hit`].
    pub age: Option<Duration>,
    pub ttl_remaining: Option<Duration>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FlightError<E> {
    /// Leader (or this request) failed upstream. Shared with
    /// followers, never stored.
    Upstream(E),
    /// Leader panicked; follower should retry uncached.
    LeaderPanicked,
    /// Follower waited longer than `flight_wait`.
    WaitTimeout,
}

struct Entry<V> {
    value: V,
    size: usize,
    stored_at: Instant,
    expires_at: Instant,
    seq: u64,
}

enum FlightResult<V, E> {
    Done(Result<V, E>),
    Panicked,
}

struct Flight<V, E> {
    result: Mutex<Option<FlightResult<V, E>>>,
    done: Condvar,
    /// Set by invalidate/clear while the leader runs: the leader
    /// still answers its followers but must not store afterwards.
    suppress_store: std::sync::atomic::AtomicBool,
}

struct Inner<V, E> {
    entries: HashMap<CacheKey, Entry<V>>,
    /// (access seq, key) ordered LRU index.
    lru: BTreeMap<(u64, CacheKey), ()>,
    flights: HashMap<CacheKey, Arc<Flight<V, E>>>,
    bytes: usize,
    next_seq: u64,
    stats: CacheStats,
}

/// Bounded TTL+LRU exact cache with singleflight coalescing.
/// Thread-safe; share behind an `Arc` or inside the gateway.
pub struct ResponseCache<V, E> {
    config: CacheConfig,
    inner: Mutex<Inner<V, E>>,
}

impl<V: Clone, E: Clone> ResponseCache<V, E> {
    pub fn new(config: CacheConfig) -> Self {
        Self {
            config: config.sanitized(),
            inner: Mutex::new(Inner {
                entries: HashMap::new(),
                lru: BTreeMap::new(),
                flights: HashMap::new(),
                bytes: 0,
                next_seq: 0,
                stats: CacheStats::default(),
            }),
        }
    }

    pub fn config(&self) -> &CacheConfig {
        &self.config
    }

    pub fn stats(&self) -> CacheStats {
        let inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        CacheStats {
            entries: inner.entries.len(),
            bytes: inner.bytes,
            in_flight: inner.flights.len(),
            ..inner.stats
        }
    }

    /// Look up without executing. Expired entries are removed and
    /// reported as a miss.
    pub fn get(&self, key: &CacheKey) -> Option<Execution<V>> {
        self.get_at(key, Instant::now())
    }

    fn get_at(&self, key: &CacheKey, now: Instant) -> Option<Execution<V>> {
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        Self::lookup(&mut inner, key, now)
    }

    fn lookup(inner: &mut Inner<V, E>, key: &CacheKey, now: Instant) -> Option<Execution<V>> {
        let expired = inner
            .entries
            .get(key)
            .is_some_and(|e| now >= e.expires_at);
        if expired {
            Self::remove(inner, key);
            inner.stats.expirations += 1;
            return None;
        }
        let entry = inner.entries.get_mut(key)?;
        inner.next_seq += 1;
        let seq = inner.next_seq;
        inner.lru.remove(&(entry.seq, key.clone()));
        entry.seq = seq;
        inner.lru.insert((seq, key.clone()), ());
        inner.stats.hits += 1;
        Some(Execution {
            value: entry.value.clone(),
            source: CacheSource::Hit,
            age: Some(now.saturating_duration_since(entry.stored_at)),
            ttl_remaining: Some(entry.expires_at.saturating_duration_since(now)),
        })
    }

    fn remove(inner: &mut Inner<V, E>, key: &CacheKey) {
        if let Some(entry) = inner.entries.remove(key) {
            inner.lru.remove(&(entry.seq, key.clone()));
            inner.bytes = inner.bytes.saturating_sub(entry.size);
        }
    }

    /// Store if it fits the bounds; returns whether it was stored.
    /// Evicts least-recently-used entries until it fits.
    pub fn put(&self, key: &CacheKey, value: V, size: usize) -> bool {
        self.put_at(key, value, size, Instant::now())
    }

    fn put_at(&self, key: &CacheKey, value: V, size: usize, now: Instant) -> bool {
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        Self::store(&self.config, &mut inner, key, value, size, now)
    }

    fn store(
        config: &CacheConfig,
        inner: &mut Inner<V, E>,
        key: &CacheKey,
        value: V,
        size: usize,
        now: Instant,
    ) -> bool {
        if !config.enabled || size > config.max_entry_bytes || size > config.max_bytes {
            inner.stats.rejected_stores += 1;
            return false;
        }
        Self::remove(inner, key);
        while inner.entries.len() >= config.max_entries
            || inner.bytes + size > config.max_bytes
        {
            let Some(((_, victim), _)) = inner.lru.iter().next() else { break };
            let victim = victim.clone();
            Self::remove(inner, &victim);
            inner.stats.evictions += 1;
        }
        inner.next_seq += 1;
        let seq = inner.next_seq;
        inner.bytes += size;
        inner.lru.insert((seq, key.clone()), ());
        inner.entries.insert(
            key.clone(),
            Entry {
                value,
                size,
                stored_at: now,
                expires_at: now + config.ttl,
                seq,
            },
        );
        inner.stats.stores += 1;
        true
    }

    pub fn invalidate(&self, key: &CacheKey) {
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        Self::remove(&mut inner, key);
        if let Some(flight) = inner.flights.get(key) {
            flight
                .suppress_store
                .store(true, std::sync::atomic::Ordering::SeqCst);
        }
    }

    pub fn clear(&self) {
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        inner.entries.clear();
        inner.lru.clear();
        inner.bytes = 0;
        for flight in inner.flights.values() {
            flight
                .suppress_store
                .store(true, std::sync::atomic::Ordering::SeqCst);
        }
    }

    /// Drop every expired entry; returns how many were dropped.
    pub fn prune_expired(&self) -> usize {
        let now = Instant::now();
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let expired: Vec<CacheKey> = inner
            .entries
            .iter()
            .filter(|(_, e)| now >= e.expires_at)
            .map(|(k, _)| k.clone())
            .collect();
        let n = expired.len();
        for key in &expired {
            Self::remove(&mut inner, key);
        }
        inner.stats.expirations += n as u64;
        n
    }

    /// Cache-or-execute with singleflight coalescing.
    ///
    /// * Hit: returns the stored value, `execute` never runs.
    /// * Miss + no flight: this caller is the leader, runs
    ///   `execute` outside all locks, stores the result iff
    ///   `cacheable(&value)`, wakes followers.
    /// * Miss + flight in progress: waits for the leader and
    ///   returns its result as [`CacheSource::Coalesced`]; its own
    ///   `execute` never runs.
    /// * `refresh`: skips the read but still coalesces and stores.
    ///
    /// Errors are shared with followers but never stored.
    pub fn get_or_execute<F, C, S>(
        &self,
        key: &CacheKey,
        refresh: bool,
        execute: F,
        cacheable: C,
        size_of: S,
    ) -> Result<Execution<V>, FlightError<E>>
    where
        F: FnOnce() -> Result<V, E>,
        C: Fn(&V) -> bool,
        S: Fn(&V) -> usize,
    {
        enum Role<V, E> {
            Leader(Arc<Flight<V, E>>),
            Follower(Arc<Flight<V, E>>),
        }
        let role = {
            let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            if !refresh {
                if let Some(hit) = Self::lookup(&mut inner, key, Instant::now()) {
                    return Ok(hit);
                }
            }
            // A refresh caller must not coalesce onto a flight that
            // started before the refresh: it would receive exactly
            // the stale result refresh exists to avoid. It leads a
            // new flight instead (the old flight's followers still
            // get the old leader's result).
            let existing = if refresh {
                None
            } else {
                inner.flights.get(key).cloned()
            };
            match existing {
                Some(flight) => {
                    inner.stats.coalesced += 1;
                    Role::Follower(flight)
                }
                None => {
                    inner.stats.misses += 1;
                    if refresh {
                        // The superseded leader must not overwrite
                        // the refreshed value when it finishes last.
                        if let Some(old) = inner.flights.get(key) {
                            old.suppress_store
                                .store(true, std::sync::atomic::Ordering::SeqCst);
                        }
                    }
                    let flight = Arc::new(Flight {
                        result: Mutex::new(None),
                        done: Condvar::new(),
                        suppress_store: std::sync::atomic::AtomicBool::new(false),
                    });
                    inner.flights.insert(key.clone(), Arc::clone(&flight));
                    Role::Leader(flight)
                }
            }
        };

        match role {
            Role::Follower(flight) => {
                let deadline = self.config.flight_wait.map(|w| Instant::now() + w);
                let mut result =
                    flight.result.lock().unwrap_or_else(|p| p.into_inner());
                loop {
                    if let Some(done) = &*result {
                        return match done {
                            FlightResult::Done(Ok(value)) => Ok(Execution {
                                value: value.clone(),
                                source: CacheSource::Coalesced,
                                age: None,
                                ttl_remaining: None,
                            }),
                            FlightResult::Done(Err(e)) => {
                                Err(FlightError::Upstream(e.clone()))
                            }
                            FlightResult::Panicked => Err(FlightError::LeaderPanicked),
                        };
                    }
                    match deadline {
                        None => {
                            result = flight
                                .done
                                .wait(result)
                                .unwrap_or_else(|p| p.into_inner());
                        }
                        Some(deadline) => {
                            let remaining =
                                deadline.saturating_duration_since(Instant::now());
                            if remaining.is_zero() {
                                return Err(FlightError::WaitTimeout);
                            }
                            let (guard, _) = flight
                                .done
                                .wait_timeout(result, remaining)
                                .unwrap_or_else(|p| p.into_inner());
                            result = guard;
                        }
                    }
                }
            }
            Role::Leader(flight) => {
                let outcome = catch_unwind(AssertUnwindSafe(execute));
                // Store + unregister before waking followers, so a
                // request arriving in between sees the cached value
                // (or starts a fresh flight after an error).
                {
                    let mut inner =
                        self.inner.lock().unwrap_or_else(|p| p.into_inner());
                    if let Ok(Ok(value)) = &outcome {
                        if flight
                            .suppress_store
                            .load(std::sync::atomic::Ordering::SeqCst)
                        {
                            inner.stats.rejected_stores += 1;
                        } else if cacheable(value) {
                            let size = size_of(value);
                            Self::store(
                                &self.config,
                                &mut inner,
                                key,
                                value.clone(),
                                size,
                                Instant::now(),
                            );
                        } else {
                            inner.stats.rejected_stores += 1;
                        }
                    }
                    // Only unregister our own flight: a refresh may
                    // have replaced it with a newer leader.
                    if inner
                        .flights
                        .get(key)
                        .is_some_and(|f| Arc::ptr_eq(f, &flight))
                    {
                        inner.flights.remove(key);
                    }
                }
                {
                    let mut result =
                        flight.result.lock().unwrap_or_else(|p| p.into_inner());
                    *result = Some(match &outcome {
                        Ok(res) => FlightResult::Done(res.clone()),
                        Err(_) => FlightResult::Panicked,
                    });
                    flight.done.notify_all();
                }
                match outcome {
                    Ok(Ok(value)) => Ok(Execution {
                        value,
                        source: CacheSource::Miss,
                        age: None,
                        ttl_remaining: None,
                    }),
                    Ok(Err(e)) => Err(FlightError::Upstream(e)),
                    Err(payload) => resume_unwind(payload),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Barrier;

    fn body() -> Value {
        json!({"model":"m1","temperature":0,"messages":[{"role":"user","content":"hi"}]})
    }
    fn key_for(b: &Value) -> CacheKey {
        canonical_request_key("prov", "m1", "openai", &AuthScope::Anonymous, b).unwrap()
    }
    fn cache() -> ResponseCache<String, String> {
        ResponseCache::new(CacheConfig::enabled())
    }

    #[test]
    fn key_is_canonical_and_secret_free() {
        // Field order, 0 vs 0.0, stream:false vs absent: same key.
        let a = key_for(&body());
        let b = key_for(&json!({"messages":[{"content":"hi","role":"user"}],
            "stream":false,"temperature":0.0,"model":"m1"}));
        assert_eq!(a, b);
        // API-key value inside the body never changes the key.
        let mut with_secret = body();
        with_secret["api_key"] = json!("sk-live-123");
        // A nested secret-named field can change the answer, so
        // it must change the key (wave 12).
        let mut nested = body();
        nested["messages"][0]["authorization"] = json!("Bearer x");
        assert_ne!(a, key_for(&nested));
        assert_eq!(a, key_for(&with_secret));
        // Provider / model / protocol / params / scope all matter.
        assert_ne!(a, canonical_request_key("other", "m1", "openai",
            &AuthScope::Anonymous, &body()).unwrap());
        assert_ne!(a, canonical_request_key("prov", "m2", "openai",
            &AuthScope::Anonymous, &body()).unwrap());
        assert_ne!(a, canonical_request_key("prov", "m1", "anthropic",
            &AuthScope::Anonymous, &body()).unwrap());
        let mut hotter = body();
        hotter["temperature"] = json!(0.5);
        assert_ne!(a, key_for(&hotter));
        assert_ne!(a, canonical_request_key("prov", "m1", "openai",
            &AuthScope::Scoped("team-1".into()), &body()).unwrap());
        // Unknown auth scope: no key at all.
        assert!(canonical_request_key("prov", "m1", "openai",
            &AuthScope::Unknown, &body()).is_none());
        assert_eq!(a.as_str().len(), 64);
        assert!(a.fingerprint().starts_with("sha256:"));
        assert_eq!(a.fingerprint().len(), 7 + 16);
    }

    #[test]
    fn eligibility_gates() {
        let cfg = CacheConfig::enabled();
        let anon = AuthScope::Anonymous;
        let ok = |b: Value| eligibility(&b, &anon, &cfg, CacheControl::Normal);
        assert_eq!(ok(body()), Ok(()));
        let mut b = body(); b["stream"] = json!(true);
        assert_eq!(ok(b), Err(BypassReason::Streaming));
        let mut b = body(); b.as_object_mut().unwrap().remove("temperature");
        assert_eq!(ok(b), Err(BypassReason::TemperatureAbsent));
        let mut b = body(); b["temperature"] = json!(0.7);
        assert_eq!(ok(b), Err(BypassReason::TemperatureNotZero));
        let mut b = body(); b["tools"] = json!([{"type":"function"}]);
        assert_eq!(ok(b), Err(BypassReason::ToolsPresent));
        let mut b = body(); b["n"] = json!(3);
        assert_eq!(ok(b), Err(BypassReason::MultipleChoices));
        assert_eq!(
            eligibility(&body(), &AuthScope::Unknown, &cfg, CacheControl::Normal),
            Err(BypassReason::AuthScopeUnknown));
        assert_eq!(
            eligibility(&body(), &anon, &CacheConfig::default(), CacheControl::Normal),
            Err(BypassReason::Disabled));
        assert_eq!(
            eligibility(&body(), &anon, &cfg, CacheControl::Bypass),
            Err(BypassReason::ClientBypass));
        assert_eq!(
            eligibility(&body(), &anon, &cfg, CacheControl::Refresh),
            Ok(()));
    }

    #[test]
    fn client_control_headers() {
        let h = |n: &str, v: &str| vec![(n.to_string(), v.to_string())];
        assert_eq!(CacheControl::from_headers(&[]), CacheControl::Normal);
        assert_eq!(CacheControl::from_headers(&h("X-Unified-Cache-Control", "off")),
            CacheControl::Bypass);
        assert_eq!(CacheControl::from_headers(&h("cache-control", "no-cache")),
            CacheControl::Refresh);
        assert_eq!(CacheControl::from_headers(&h("Cache-Control", "max-age=0, no-store")),
            CacheControl::Bypass);
        assert_eq!(CacheControl::from_headers(&h("x-unified-cache-control", "bogus")),
            CacheControl::Normal);
    }

    #[test]
    fn ttl_expiry_and_lru_and_byte_bounds() {
        let cfg = CacheConfig {
            enabled: true,
            ttl: Duration::from_millis(50),
            max_entries: 2,
            max_bytes: 100,
            max_entry_bytes: 60,
            flight_wait: None,
        };
        let c: ResponseCache<String, String> = ResponseCache::new(cfg);
        let k = |s: &str| CacheKey(s.repeat(64 / s.len() + 1)[..64].to_string());
        assert!(c.put(&k("a"), "A".into(), 10));
        assert!(c.put(&k("b"), "B".into(), 10));
        assert!(c.get(&k("a")).is_some()); // a now most-recent
        assert!(c.put(&k("c"), "C".into(), 10)); // evicts b (LRU)
        assert!(c.get(&k("b")).is_none());
        assert!(c.get(&k("a")).is_some());
        assert_eq!(c.stats().evictions, 1);
        // Oversize entry rejected, cache unchanged.
        assert!(!c.put(&k("d"), "D".into(), 61));
        assert_eq!(c.stats().rejected_stores, 1);
        // Byte bound evicts until it fits.
        assert!(c.put(&k("e"), "E".into(), 60));
        assert!(c.stats().bytes <= 100);
        // TTL: entry stored 100ms ago with 50ms TTL is expired.
        let past = Instant::now() - Duration::from_millis(100);
        assert!(c.put_at(&k("f"), "F".into(), 10, past));
        assert!(c.get(&k("f")).is_none());
        assert!(c.stats().expirations >= 1);
    }

    #[test]
    fn errors_and_uncacheable_are_never_stored() {
        let c = cache();
        let key = key_for(&body());
        let calls = AtomicUsize::new(0);
        for _ in 0..2 {
            let r = c.get_or_execute(&key, false,
                || { calls.fetch_add(1, Ordering::SeqCst);
                     Err::<String, String>("boom".into()) },
                |_| true, |v: &String| v.len());
            assert_eq!(r.unwrap_err(), FlightError::Upstream("boom".to_string()));
        }
        assert_eq!(calls.load(Ordering::SeqCst), 2, "error must not be cached");
        // Uncacheable success (e.g. tool-call outcome) also re-executes.
        for _ in 0..2 {
            let r = c.get_or_execute(&key, false,
                || { calls.fetch_add(1, Ordering::SeqCst);
                     Ok::<String, String>("tool!".into()) },
                |_| false, |v: &String| v.len()).unwrap();
            assert_eq!(r.source, CacheSource::Miss);
        }
        assert_eq!(calls.load(Ordering::SeqCst), 4);
        assert_eq!(c.stats().entries, 0);
        // Cacheable success: second call is a hit, execute not run.
        let r1 = c.get_or_execute(&key, false,
            || Ok::<String, String>("answer".into()), |_| true,
            |v: &String| v.len()).unwrap();
        assert_eq!(r1.source, CacheSource::Miss);
        let r2 = c.get_or_execute(&key, false,
            || -> Result<String, String> { panic!("must not execute on hit") },
            |_| true, |v: &String| v.len()).unwrap();
        assert_eq!(r2.source, CacheSource::Hit);
        assert_eq!(r2.value, "answer");
        assert!(r2.age.is_some() && r2.ttl_remaining.is_some());
        // Refresh re-executes and overwrites.
        let r3 = c.get_or_execute(&key, true,
            || Ok::<String, String>("fresh".into()), |_| true,
            |v: &String| v.len()).unwrap();
        assert_eq!(r3.source, CacheSource::Miss);
        assert_eq!(c.get(&key).unwrap().value, "fresh");
    }

    #[test]
    fn singleflight_coalesces_concurrent_identical() {
        let c = Arc::new(cache());
        let key = key_for(&body());
        let calls = Arc::new(AtomicUsize::new(0));
        let barrier = Arc::new(Barrier::new(9));
        let mut handles = Vec::new();
        for _ in 0..8 {
            let (c, key, calls, barrier) =
                (Arc::clone(&c), key.clone(), Arc::clone(&calls), Arc::clone(&barrier));
            handles.push(std::thread::spawn(move || {
                barrier.wait();
                c.get_or_execute(&key, false,
                    || {
                        calls.fetch_add(1, Ordering::SeqCst);
                        std::thread::sleep(Duration::from_millis(80));
                        Ok::<String, String>("shared".into())
                    },
                    |_| true, |v: &String| v.len())
                    .map(|e| (e.value, e.source))
            }));
        }
        barrier.wait();
        let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap().unwrap()).collect();
        assert_eq!(calls.load(Ordering::SeqCst), 1, "exactly one leader execution");
        assert!(results.iter().all(|(v, _)| v == "shared"));
        let misses = results.iter().filter(|(_, s)| *s == CacheSource::Miss).count();
        let others = results.iter()
            .filter(|(_, s)| matches!(s, CacheSource::Coalesced | CacheSource::Hit))
            .count();
        assert_eq!(misses, 1);
        assert_eq!(others, 7);
        assert_eq!(c.stats().in_flight, 0);
    }

    #[test]
    fn singleflight_shares_error_but_does_not_store_it() {
        let c = Arc::new(cache());
        let key = key_for(&body());
        let calls = Arc::new(AtomicUsize::new(0));
        let barrier = Arc::new(Barrier::new(5));
        let mut handles = Vec::new();
        for _ in 0..4 {
            let (c, key, calls, barrier) =
                (Arc::clone(&c), key.clone(), Arc::clone(&calls), Arc::clone(&barrier));
            handles.push(std::thread::spawn(move || {
                barrier.wait();
                c.get_or_execute(&key, false,
                    || {
                        calls.fetch_add(1, Ordering::SeqCst);
                        std::thread::sleep(Duration::from_millis(60));
                        Err::<String, String>("upstream down".into())
                    },
                    |_| true, |v: &String| v.len())
            }));
        }
        barrier.wait();
        for h in handles {
            assert_eq!(h.join().unwrap().unwrap_err(),
                FlightError::Upstream("upstream down".to_string()));
        }
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(c.stats().entries, 0);
        // Next request retries upstream (error was not cached).
        let r = c.get_or_execute(&key, false,
            || Ok::<String, String>("recovered".into()), |_| true,
            |v: &String| v.len()).unwrap();
        assert_eq!(r.value, "recovered");
    }

    #[test]
    fn distinct_keys_do_not_coalesce() {
        let c = Arc::new(cache());
        let calls = Arc::new(AtomicUsize::new(0));
        let mut handles = Vec::new();
        for i in 0..4 {
            let (c, calls) = (Arc::clone(&c), Arc::clone(&calls));
            handles.push(std::thread::spawn(move || {
                let mut b = body();
                b["messages"][0]["content"] = json!(format!("q{i}"));
                let key = key_for(&b);
                c.get_or_execute(&key, false,
                    || {
                        calls.fetch_add(1, Ordering::SeqCst);
                        Ok::<String, String>(format!("a{i}"))
                    },
                    |_| true, |v: &String| v.len())
                    .unwrap().value
            }));
        }
        let mut values: Vec<_> =
            handles.into_iter().map(|h| h.join().unwrap()).collect();
        values.sort();
        assert_eq!(values, vec!["a0", "a1", "a2", "a3"]);
        assert_eq!(calls.load(Ordering::SeqCst), 4);
    }

    #[test]
    fn leader_panic_wakes_followers() {
        let c = Arc::new(cache());
        let key = key_for(&body());
        let barrier = Arc::new(Barrier::new(3));
        let mut handles = Vec::new();
        for _ in 0..2 {
            let (c, key, barrier) =
                (Arc::clone(&c), key.clone(), Arc::clone(&barrier));
            handles.push(std::thread::spawn(move || {
                barrier.wait();
                // Leader panics; follower must get LeaderPanicked,
                // not hang. catch_unwind here so both threads report.
                let r = catch_unwind(AssertUnwindSafe(|| {
                    c.get_or_execute(&key, false,
                        || -> Result<String, String> {
                            std::thread::sleep(Duration::from_millis(50));
                            panic!("leader boom")
                        },
                        |_| true, |v: &String| v.len())
                }));
                match r {
                    Ok(Err(FlightError::LeaderPanicked)) => "follower",
                    Err(_) => "leader-panicked",
                    other => panic!("unexpected: {other:?}"),
                }
            }));
        }
        barrier.wait();
        let mut roles: Vec<_> =
            handles.into_iter().map(|h| h.join().unwrap()).collect();
        roles.sort();
        assert_eq!(roles, vec!["follower", "leader-panicked"]);
        assert_eq!(c.stats().in_flight, 0);
        assert_eq!(c.stats().entries, 0);
    }

    #[test]
    fn follower_wait_timeout() {
        let cfg = CacheConfig {
            flight_wait: Some(Duration::from_millis(30)),
            ..CacheConfig::enabled()
        };
        let c = Arc::new(ResponseCache::<String, String>::new(cfg));
        let key = key_for(&body());
        let leader = {
            let (c, key) = (Arc::clone(&c), key.clone());
            std::thread::spawn(move || {
                c.get_or_execute(&key, false,
                    || {
                        std::thread::sleep(Duration::from_millis(300));
                        Ok::<String, String>("slow".into())
                    },
                    |_| true, |v: &String| v.len())
            })
        };
        std::thread::sleep(Duration::from_millis(50)); // leader in flight
        let r = c.get_or_execute(&key, false,
            || Ok::<String, String>("mine".into()), |_| true,
            |v: &String| v.len());
        assert_eq!(r.unwrap_err(), FlightError::WaitTimeout);
        assert_eq!(leader.join().unwrap().unwrap().value, "slow");
    }

    #[test]
    fn outcome_and_header_classifiers() {
        let mut outcome = ChatOutcome {
            text: "hi".into(),
            provider: "prov".into(),
            tool_calls: Vec::new(),
            refusal: None,
            reasoning: None,
            thinking: Vec::new(),
            stop: crate::streaming::StopReason::EndTurn,
            finish_reason: "stop".into(),
            usage: crate::streaming::Usage::default(),
            credential_id: None,
            upstream_protocol: None,
            quota_warnings: Vec::new(),
            stream_terminal: None,
            cache_source: None,
            cache_headers: Vec::new(),
            hedged: false,
            hedge_attempts: 0,
        };
        assert!(outcome_cacheable(&outcome));
        outcome.finish_reason = "tool_calls".into();
        assert!(!outcome_cacheable(&outcome));
        outcome.finish_reason = "stop".into();
        outcome.refusal = Some("no".into());
        assert!(!outcome_cacheable(&outcome));
        outcome.refusal = None;
        outcome.thinking = vec![json!({"type":"thinking","signature":"s"})];
        assert!(!outcome_cacheable(&outcome));

        assert!(response_headers_cacheable(200, &[]));
        assert!(!response_headers_cacheable(500, &[]));
        assert!(!response_headers_cacheable(200,
            &[("Set-Cookie".into(), "session=1".into())]));
        assert!(!response_headers_cacheable(200,
            &[("Cache-Control".into(), "private, max-age=60".into())]));
        assert!(response_headers_cacheable(200,
            &[("Cache-Control".into(), "public, max-age=60".into())]));
    }

    #[test]
    fn headers_design() {
        let key = key_for(&body());
        let hit = cache_headers(CacheSource::Hit, Some(&key),
            Some(Duration::from_secs(12)), Some(Duration::from_secs(288)));
        assert!(hit.contains(&(HEADER_CACHE.into(), "HIT".into())));
        assert!(hit.contains(&("Age".into(), "12".into())));
        assert!(hit.iter().any(|(n, v)| n == "Cache-Control" && v.contains("private")));
        let miss = cache_headers(CacheSource::Miss, Some(&key), None, None);
        assert!(miss.contains(&(HEADER_CACHE.into(), "MISS".into())));
        assert!(!miss.iter().any(|(n, _)| n == "Age"));
        let bypass = cache_headers(CacheSource::Bypass, None, None, None);
        assert_eq!(bypass, vec![(HEADER_CACHE.to_string(), "BYPASS".to_string())]);
    }
    #[test]
    fn wave12_refresh_does_not_join_stale_flight_and_invalidate_suppresses_store() {
        use std::sync::mpsc;
        let cache = Arc::new(cache());
        let key = key_for(&body());
        let (started_tx, started_rx) = mpsc::channel::<()>();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let leader_cache = Arc::clone(&cache);
        let leader_key = key.clone();
        let leader = std::thread::spawn(move || {
            leader_cache.get_or_execute(
                &leader_key,
                false,
                move || {
                    started_tx.send(()).unwrap();
                    release_rx.recv().unwrap();
                    Ok::<String, String>("stale".into())
                },
                |_| true,
                |v| v.len(),
            )
        });
        started_rx.recv().unwrap();
        // Refresh while the stale flight runs: must execute fresh,
        // not coalesce onto the pre-refresh leader.
        let refreshed = cache
            .get_or_execute(&key, true, || Ok::<String, String>("fresh".into()), |_| true, |v| v.len())
            .unwrap();
        assert_eq!(refreshed.value, "fresh");
        assert_eq!(refreshed.source, CacheSource::Miss);
        release_tx.send(()).unwrap();
        let leader_out = leader.join().unwrap().unwrap();
        assert_eq!(leader_out.value, "stale");
        // The stale leader finishing last must not overwrite fresh.
        assert_eq!(cache.get(&key).unwrap().value, "fresh");
    }

    #[test]
    fn wave12_invalidate_during_flight_suppresses_store() {
        use std::sync::mpsc;
        let cache = Arc::new(cache());
        let key = key_for(&body());
        let (started_tx, started_rx) = mpsc::channel::<()>();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let leader_cache = Arc::clone(&cache);
        let leader_key = key.clone();
        let leader = std::thread::spawn(move || {
            leader_cache.get_or_execute(
                &leader_key,
                false,
                move || {
                    started_tx.send(()).unwrap();
                    release_rx.recv().unwrap();
                    Ok::<String, String>("value".into())
                },
                |_| true,
                |v| v.len(),
            )
        });
        started_rx.recv().unwrap();
        cache.invalidate(&key);
        release_tx.send(()).unwrap();
        assert_eq!(leader.join().unwrap().unwrap().value, "value");
        assert!(cache.get(&key).is_none(), "invalidated flight stored anyway");
    }
}
