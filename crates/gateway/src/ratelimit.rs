//! Token-bucket rate limits, per API key and per provider.
//!
//! Each bucket holds up to `burst` tokens and refills continuously at
//! `refill_per_sec`. A request costs 1 token from the caller's key
//! bucket *and* 1 from the serving provider's bucket; either empty
//! bucket yields a 429 with a `Retry-After` derived from the refill
//! rate (ceil, at least 1s). Time is injected as monotonic milliseconds
//! so behaviour is deterministic in tests; production passes
//! [`now_ms_monotonic`].
//!
//! Memory bound: buckets that have refilled to full are indistinguishable
//! from absent ones and are pruned once a map grows past
//! [`MAX_BUCKETS`], so key churn cannot grow the maps without limit.

use serde::Serialize;
use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::time::Instant;

pub const MAX_BUCKETS: usize = 10_000;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BucketConfig {
    /// Maximum burst (bucket capacity). 0 disables the limit.
    pub burst: u32,
    /// Sustained refill, tokens per second.
    pub refill_per_sec: f64,
}

impl BucketConfig {
    pub fn new(burst: u32, refill_per_sec: f64) -> Self {
        let refill_per_sec = if refill_per_sec.is_finite() && refill_per_sec > 0.0 {
            refill_per_sec
        } else { 0.0 };
        Self { burst, refill_per_sec }
    }
    /// `n` requests per minute, allowing the whole minute as a burst.
    pub fn per_minute(n: u32) -> Self {
        Self { burst: n, refill_per_sec: n as f64 / 60.0 }
    }
    pub fn disabled() -> Self {
        Self { burst: 0, refill_per_sec: 0.0 }
    }
    pub fn is_disabled(&self) -> bool {
        self.burst == 0
    }
}

impl Default for BucketConfig {
    /// Generous local default: 600/min sustained, 120 burst. Tighten via
    /// `Gateway::with_rate_limits` (proof server: env vars).
    fn default() -> Self {
        Self { burst: 120, refill_per_sec: 10.0 }
    }
}

#[derive(Debug, Clone)]
struct Bucket {
    tokens: f64,
    last_ms: u64,
}

impl Bucket {
    fn refill(&mut self, cfg: &BucketConfig, now_ms: u64) {
        if now_ms > self.last_ms {
            let elapsed = (now_ms - self.last_ms) as f64 / 1000.0;
            let rate = if cfg.refill_per_sec.is_finite() && cfg.refill_per_sec > 0.0 { cfg.refill_per_sec } else { 0.0 };
            self.tokens = (self.tokens + elapsed * rate).min(cfg.burst as f64);
            self.last_ms = now_ms;
        }
    }
    fn is_full(&self, cfg: &BucketConfig, now_ms: u64) -> bool {
        let mut probe = self.clone();
        probe.refill(cfg, now_ms);
        probe.tokens >= cfg.burst as f64
    }
}

/// Outcome of a rejected acquisition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RateLimited {
    /// Which scope rejected: `"api key"` or `"provider <id>"`.
    pub scope: String,
    pub retry_after_secs: u64,
}

fn retry_after_secs(cfg: &BucketConfig, tokens: f64) -> u64 {
    if cfg.refill_per_sec <= 0.0 {
        return 60; // no refill configured: advise a minute
    }
    let deficit = (1.0 - tokens).max(0.0);
    ((deficit / cfg.refill_per_sec).ceil() as u64).max(1)
}


/// Make room for a new bucket key: prune refilled-to-full buckets
/// first (indistinguishable from absent), then evict the bucket
/// closest to full (oldest on ties). Without the second step, churn
/// of distinct keys each spending one token grew the map without
/// bound, since no bucket was ever full.
fn make_room(map: &mut HashMap<String, Bucket>, cfg: &BucketConfig, key: &str, now_ms: u64) {
    if map.len() < MAX_BUCKETS || map.contains_key(key) {
        return;
    }
    map.retain(|_, b| !b.is_full(cfg, now_ms));
    while map.len() >= MAX_BUCKETS {
        // Deterministic victim: most tokens, then oldest, then
        // smallest key (hash iteration order must not decide).
        let mut victim: Option<(String, f64, u64)> = None;
        for (k, b) in map.iter() {
            let mut probe = b.clone();
            probe.refill(cfg, now_ms);
            let better = match &victim {
                None => true,
                Some((vk, vt, vlast)) => {
                    probe.tokens > *vt
                        || (probe.tokens == *vt
                            && (b.last_ms < *vlast
                                || (b.last_ms == *vlast && k < vk)))
                }
            };
            if better {
                victim = Some((k.clone(), probe.tokens, b.last_ms));
            }
        }
        let victim = victim.map(|(k, _, _)| k);
        match victim {
            Some(v) => {
                map.remove(&v);
            }
            None => break,
        }
    }
}

fn refund(map: &mut HashMap<String, Bucket>, cfg: &BucketConfig, key: &str, cost: u32, now_ms: u64) {
    if let Some(bucket) = map.get_mut(key) {
        bucket.refill(cfg, now_ms);
        bucket.tokens = (bucket.tokens + cost as f64).min(cfg.burst as f64);
    }
}

fn acquire(
    map: &mut HashMap<String, Bucket>,
    cfg: &BucketConfig,
    key: &str,
    now_ms: u64,
) -> Result<(), u64> {
    if cfg.is_disabled() {
        return Ok(());
    }
    make_room(map, cfg, key, now_ms);
    let bucket = map
        .entry(key.to_string())
        .or_insert(Bucket { tokens: cfg.burst as f64, last_ms: now_ms });
    bucket.refill(cfg, now_ms);
    if bucket.tokens >= 1.0 {
        bucket.tokens -= 1.0;
        Ok(())
    } else {
        Err(retry_after_secs(cfg, bucket.tokens))
    }
}

fn acquire_n(
    map: &mut HashMap<String, Bucket>, cfg: &BucketConfig, key: &str,
    cost: u32, now_ms: u64,
) -> Result<(), u64> {
    if cfg.is_disabled() || cost == 0 { return Ok(()); }
    make_room(map, cfg, key, now_ms);
    let bucket = map.entry(key.to_string())
        .or_insert(Bucket { tokens: cfg.burst as f64, last_ms: now_ms });
    bucket.refill(cfg, now_ms);
    if bucket.tokens >= cost as f64 {
        bucket.tokens -= cost as f64;
        Ok(())
    } else if cfg.refill_per_sec <= 0.0 {
        Err(60)
    } else {
        Err((((cost as f64 - bucket.tokens) / cfg.refill_per_sec).ceil() as u64).max(1))
    }
}

/// Per-key + per-provider limiter. Thread-safe; one per [`super::Gateway`].
pub struct RateLimiter {
    pub per_key: BucketConfig,
    pub per_provider: BucketConfig,
    keys: Mutex<HashMap<String, Bucket>>,
    providers: Mutex<HashMap<String, Bucket>>,
    usage: Mutex<UsageState>,
    /// Optional per-key / per-provider quota over `quota_window_ms`;
    /// `None` (default) = accounting only, no warnings/exceeded.
    pub quota: Option<Quota>,
    pub quota_window_ms: u64,
}

impl Default for RateLimiter {
    fn default() -> Self {
        Self::new(BucketConfig::default(), BucketConfig::default())
    }
}

impl RateLimiter {
    pub fn new(per_key: BucketConfig, per_provider: BucketConfig) -> Self {
        Self {
            per_key,
            per_provider,
            keys: Mutex::new(HashMap::new()),
            providers: Mutex::new(HashMap::new()),
            usage: Mutex::new(UsageState::default()),
            quota: None,
            quota_window_ms: DEFAULT_USAGE_WINDOW_MS,
        }
    }
    pub fn disabled() -> Self {
        Self::new(BucketConfig::disabled(), BucketConfig::disabled())
    }

    /// Charge the caller's key bucket. `None`/empty key shares the
    /// `"anonymous"` bucket so unauthenticated local use is still bounded.
    pub fn check_key_at(&self, api_key: Option<&str>, now_ms: u64) -> Result<(), RateLimited> {
        let key = api_key.filter(|k| !k.is_empty()).unwrap_or("anonymous");
        // Never store the raw key as a map key longer than needed; a
        // truncated fingerprint bounds memory and avoids keeping secrets
        // in a long-lived map. Collisions only merge two keys' limits.
        let fingerprint = fingerprint(key);
        let mut map = self.keys.lock().unwrap();
        acquire(&mut map, &self.per_key, &fingerprint, now_ms)
            .map_err(|retry_after_secs| RateLimited { scope: "api key".into(), retry_after_secs })
    }

    /// Charge a provider bucket (called per failover candidate, so a
    /// limited provider is skipped in favour of the next candidate).
    pub fn check_provider_at(&self, provider_id: &str, now_ms: u64) -> Result<(), RateLimited> {
        let mut map = self.providers.lock().unwrap();
        acquire(&mut map, &self.per_provider, provider_id, now_ms).map_err(|retry_after_secs| {
            RateLimited { scope: format!("provider {provider_id}"), retry_after_secs }
        })
    }

    /// Charge `cost` tokens (e.g. estimated input tokens for a TPM
    /// limit) instead of 1. `cost == 0` is a no-op; a cost above burst
    /// can never pass and reports the refill time for the full cost.
    pub fn check_key_weighted_at(
        &self, api_key: Option<&str>, cost: u32, now_ms: u64,
    ) -> Result<(), RateLimited> {
        if cost == 0 || self.per_key.is_disabled() { return Ok(()); }
        let key = api_key.filter(|k| !k.is_empty()).unwrap_or("anonymous");
        let mut map = self.keys.lock().unwrap();
        acquire_n(&mut map, &self.per_key, &fingerprint(key), cost, now_ms)
            .map_err(|retry_after_secs| RateLimited { scope: "api key".into(), retry_after_secs })
    }
    pub fn check_provider_weighted_at(
        &self, provider_id: &str, cost: u32, now_ms: u64,
    ) -> Result<(), RateLimited> {
        if cost == 0 || self.per_provider.is_disabled() { return Ok(()); }
        let mut map = self.providers.lock().unwrap();
        acquire_n(&mut map, &self.per_provider, provider_id, cost, now_ms).map_err(
            |retry_after_secs| RateLimited {
                scope: format!("provider {provider_id}"), retry_after_secs,
            })
    }
    /// Remaining whole tokens in a provider bucket (diagnostics/tests).
    pub fn provider_remaining_at(&self, provider_id: &str, now_ms: u64) -> u32 {
        if self.per_provider.is_disabled() { return u32::MAX; }
        let mut map = self.providers.lock().unwrap();
        match map.get_mut(provider_id) {
            Some(b) => { b.refill(&self.per_provider, now_ms); b.tokens.floor() as u32 }
            None => self.per_provider.burst,
        }
    }

    pub fn check_key(&self, api_key: Option<&str>) -> Result<(), RateLimited> {
        self.check_key_at(api_key, now_ms_monotonic())
    }
    pub fn check_provider(&self, provider_id: &str) -> Result<(), RateLimited> {
        self.check_provider_at(provider_id, now_ms_monotonic())
    }

    /// Remaining whole tokens in a key bucket (diagnostics/tests).
    pub fn key_remaining_at(&self, api_key: Option<&str>, now_ms: u64) -> u32 {
        if self.per_key.is_disabled() {
            return u32::MAX;
        }
        let key = api_key.filter(|k| !k.is_empty()).unwrap_or("anonymous");
        let mut map = self.keys.lock().unwrap();
        match map.get_mut(&fingerprint(key)) {
            Some(b) => {
                b.refill(&self.per_key, now_ms);
                b.tokens.floor() as u32
            }
            None => self.per_key.burst,
        }
    }
}

/// FNV-1a fingerprint of an API key (not a security primitive; only a
/// bounded, non-secret map key).
fn fingerprint(key: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in key.bytes() {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("k{hash:016x}")
}

/// Monotonic milliseconds for bucket refill (immune to wall-clock jumps).
pub fn now_ms_monotonic() -> u64 {
    use std::sync::OnceLock;
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}


// ---------------------------------------------------------------------
// Usage accounting (NexaRoute `internal/usage` parity, native shape):
// per-key + per-provider request/token counters, lifetime and windowed,
// with quota warnings. Keys are stored only as fingerprints (never the
// raw secret). Upstream token counts are untrusted: each report is
// clamped to MAX_TOKENS_PER_RECORD and totals saturate instead of
// wrapping, mirroring NexaRoute's sanitize/saturating-add guards.
// ---------------------------------------------------------------------

pub const DEFAULT_USAGE_WINDOW_MS: u64 = 3_600_000; // 1h
/// Window history resolution: one bucket per minute, kept 25h so a 24h
/// summary is always answerable; older buckets are pruned on record.
pub const USAGE_BUCKET_MS: u64 = 60_000;
pub const USAGE_RETENTION_MS: u64 = 25 * 3_600_000;
pub const MAX_TOKENS_PER_RECORD: u64 = 1 << 40;
pub const MAX_USAGE_ENTITIES: usize = 10_000;

/// One completed request's reported usage. Zero-token records still
/// count as a request (unlike NexaRoute probes, gateway callers only
/// record real completions; use `record_rejection_at` for 429s).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct UsageRecord {
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
}

impl UsageRecord {
    pub fn new(prompt_tokens: u64, completion_tokens: u64) -> Self {
        Self { prompt_tokens, completion_tokens, ..Self::default() }
    }
    fn sanitized(self) -> Self {
        let c = |v: u64| v.min(MAX_TOKENS_PER_RECORD);
        Self {
            prompt_tokens: c(self.prompt_tokens),
            completion_tokens: c(self.completion_tokens),
            cache_read_tokens: c(self.cache_read_tokens),
            cache_write_tokens: c(self.cache_write_tokens),
        }
    }
    pub fn total_tokens(&self) -> u64 {
        self.prompt_tokens.saturating_add(self.completion_tokens)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct UsageTotals {
    pub requests: u64,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    /// Requests rejected by rate limit / quota (not served).
    pub rejected: u64,
    /// Served attempts that ended in an upstream/gateway error.
    pub errors: u64,
}

impl UsageTotals {
    pub fn total_tokens(&self) -> u64 {
        self.prompt_tokens.saturating_add(self.completion_tokens)
    }
    fn add_record(&mut self, r: &UsageRecord) {
        self.requests = self.requests.saturating_add(1);
        self.prompt_tokens = self.prompt_tokens.saturating_add(r.prompt_tokens);
        self.completion_tokens = self.completion_tokens.saturating_add(r.completion_tokens);
        self.cache_read_tokens = self.cache_read_tokens.saturating_add(r.cache_read_tokens);
        self.cache_write_tokens = self.cache_write_tokens.saturating_add(r.cache_write_tokens);
    }
    fn add_totals(&mut self, o: &UsageTotals) {
        self.requests = self.requests.saturating_add(o.requests);
        self.prompt_tokens = self.prompt_tokens.saturating_add(o.prompt_tokens);
        self.completion_tokens = self.completion_tokens.saturating_add(o.completion_tokens);
        self.cache_read_tokens = self.cache_read_tokens.saturating_add(o.cache_read_tokens);
        self.cache_write_tokens = self.cache_write_tokens.saturating_add(o.cache_write_tokens);
        self.rejected = self.rejected.saturating_add(o.rejected);
        self.errors = self.errors.saturating_add(o.errors);
    }
}

/// Per-entity quota over the limiter's quota window. `0` = no cap on
/// that dimension. Warnings fire at `warn_at_percent` (default 80).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Quota {
    pub max_requests: u64,
    pub max_tokens: u64,
    pub warn_at_percent: u8,
}

impl Default for Quota {
    fn default() -> Self { Self { max_requests: 0, max_tokens: 0, warn_at_percent: 80 } }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct QuotaWarning {
    /// `"api key"` or `"provider <id>"` (key fingerprint never exposed
    /// beyond its bounded hash in summaries; warnings carry no secret).
    pub scope: String,
    /// `"requests"` or `"tokens"`.
    pub dimension: &'static str,
    pub used: u64,
    pub limit: u64,
    pub percent: u8,
    pub exceeded: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct EntityUsage {
    /// Key fingerprint (`k<hex>`) or provider id.
    pub id: String,
    pub totals: UsageTotals,
}

/// Windowed summary: totals over the last `window_ms` (bucket-aligned,
/// so the effective span may exceed the window by <1 bucket), broken
/// down per key and per provider, busiest first.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct UsageSummary {
    pub window_ms: u64,
    pub totals: UsageTotals,
    pub by_key: Vec<EntityUsage>,
    pub by_provider: Vec<EntityUsage>,
    pub warnings: Vec<QuotaWarning>,
}

#[derive(Default)]
struct Entity {
    lifetime: UsageTotals,
    buckets: VecDeque<(u64, UsageTotals)>, // (bucket_start_ms, totals)
    last_seen_ms: u64,
}

impl Entity {
    fn bucket_mut(&mut self, now_ms: u64) -> &mut UsageTotals {
        let start = now_ms - now_ms % USAGE_BUCKET_MS;
        // Injected clocks can go backwards (tests, wall-clock
        // callers): reuse the existing bucket for this start and
        // keep buckets sorted, instead of appending a duplicate
        // out-of-order bucket that retention pruning never reaches.
        self.last_seen_ms = self.last_seen_ms.max(now_ms);
        self.buckets.retain(|(s, _)| {
            *s == start || now_ms.saturating_sub(*s) <= USAGE_RETENTION_MS
        });
        if let Some(pos) = self.buckets.iter().position(|(s, _)| *s == start) {
            return &mut self.buckets[pos].1;
        }
        let pos = self.buckets.iter().position(|(s, _)| *s > start)
            .unwrap_or(self.buckets.len());
        self.buckets.insert(pos, (start, UsageTotals::default()));
        &mut self.buckets[pos].1
    }
    fn window_totals(&self, now_ms: u64, window_ms: u64) -> UsageTotals {
        let mut out = UsageTotals::default();
        for (start, t) in &self.buckets {
            // Bucket counts if any part of it lies inside the window.
            if start.saturating_add(USAGE_BUCKET_MS) > now_ms.saturating_sub(window_ms)
                && *start <= now_ms
            {
                out.add_totals(t);
            }
        }
        out
    }
}

#[derive(Default)]
struct UsageState {
    keys: HashMap<String, Entity>,
    providers: HashMap<String, Entity>,
    /// In-flight quota reservations (wave 11): key fingerprint /
    /// provider id -> (requests, estimated tokens). Counted in
    /// quota warnings so concurrent requests cannot all pass a
    /// pre-flight check against the same unspent quota.
    inflight_keys: HashMap<String, (u64, u64)>,
    inflight_providers: HashMap<String, (u64, u64)>,
    /// Live reservation ids: a reservation is Clone, so release must
    /// be exactly-once by identity, not by scope arithmetic — a
    /// stale second release otherwise frees another request's slot.
    live_reservations: std::collections::HashSet<u64>,
    next_reservation_id: u64,
}

/// One in-flight quota reservation; release it when the request
/// completes (served usage is recorded separately, exactly once).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuotaReservation {
    id: u64,
    key_fingerprint: Option<String>,
    provider_id: Option<String>,
    est_tokens: u64,
}

fn entity_mut<'a>(map: &'a mut HashMap<String, Entity>, id: &str) -> &'a mut Entity {
    if map.len() >= MAX_USAGE_ENTITIES && !map.contains_key(id) {
        // Evict least-recently-seen entity; accounting is best-effort
        // under key churn, memory is not.
        if let Some(oldest) = map.iter().min_by_key(|(_, e)| e.last_seen_ms)
            .map(|(k, _)| k.clone())
        {
            map.remove(&oldest);
        }
    }
    map.entry(id.to_string()).or_default()
}

fn quota_warnings_for(
    scope: &str, totals: &UsageTotals, quota: &Quota,
) -> Vec<QuotaWarning> {
    let mut out = Vec::new();
    for (dimension, used, limit) in [
        ("requests", totals.requests, quota.max_requests),
        ("tokens", totals.total_tokens(), quota.max_tokens),
    ] {
        if limit == 0 { continue; }
        let percent = ((used as u128 * 100) / limit as u128).min(255) as u8;
        if used >= limit || (used > 0 && percent >= quota.warn_at_percent.clamp(1, 100)) {
            out.push(QuotaWarning {
                scope: scope.to_string(), dimension, used, limit,
                percent, exceeded: used >= limit,
            });
        }
    }
    out
}

impl RateLimiter {
    pub fn with_quota(mut self, quota: Quota, window_ms: u64) -> Self {
        self.quota = Some(quota);
        self.quota_window_ms = window_ms.max(USAGE_BUCKET_MS);
        self
    }

    /// Record one served request against key + provider; returns any
    /// quota warnings the record triggered (empty without a quota).
    pub fn record_usage_at(
        &self, api_key: Option<&str>, provider_id: &str,
        record: UsageRecord, now_ms: u64,
    ) -> Vec<QuotaWarning> {
        let record = record.sanitized();
        let key = api_key.filter(|k| !k.is_empty()).unwrap_or("anonymous");
        let fp = fingerprint(key);
        let mut st = self.usage.lock().unwrap();
        {
            let e = entity_mut(&mut st.keys, &fp);
            e.lifetime.add_record(&record);
            e.bucket_mut(now_ms).add_record(&record);
        }
        {
            let e = entity_mut(&mut st.providers, provider_id);
            e.lifetime.add_record(&record);
            e.bucket_mut(now_ms).add_record(&record);
        }
        self.warnings_locked(&st, &fp, provider_id, now_ms)
    }
    pub fn record_usage(
        &self, api_key: Option<&str>, provider_id: &str, record: UsageRecord,
    ) -> Vec<QuotaWarning> {
        self.record_usage_at(api_key, provider_id, record, now_ms_monotonic())
    }

    /// Count a rejected (429/quota) or errored attempt without tokens.
    pub fn record_rejection_at(
        &self, api_key: Option<&str>, provider_id: Option<&str>, now_ms: u64,
    ) {
        self.record_outcome_at(api_key, provider_id, true, now_ms);
    }
    pub fn record_error_at(
        &self, api_key: Option<&str>, provider_id: Option<&str>, now_ms: u64,
    ) {
        self.record_outcome_at(api_key, provider_id, false, now_ms);
    }
    fn record_outcome_at(
        &self, api_key: Option<&str>, provider_id: Option<&str>,
        rejected: bool, now_ms: u64,
    ) {
        let key = api_key.filter(|k| !k.is_empty()).unwrap_or("anonymous");
        let fp = fingerprint(key);
        let mut st = self.usage.lock().unwrap();
        let bump = |map: &mut HashMap<String, Entity>, id: &str| {
            let e = entity_mut(map, id);
            if rejected { e.lifetime.rejected = e.lifetime.rejected.saturating_add(1); }
            else { e.lifetime.errors = e.lifetime.errors.saturating_add(1); }
            let b = e.bucket_mut(now_ms);
            if rejected { b.rejected = b.rejected.saturating_add(1); }
            else { b.errors = b.errors.saturating_add(1); }
        };
        bump(&mut st.keys, &fp);
        if let Some(p) = provider_id { bump(&mut st.providers, p); }
    }

    fn warnings_locked(
        &self, st: &UsageState, fp: &str, provider_id: &str, now_ms: u64,
    ) -> Vec<QuotaWarning> {
        let Some(quota) = self.quota else { return Vec::new() };
        let mut out = Vec::new();
        // Window totals plus in-flight reservations: a request that
        // has been admitted but not yet recorded still spends quota.
        let adjusted = |totals: UsageTotals, inflight: Option<&(u64, u64)>| {
            let mut totals = totals;
            if let Some((reqs, tokens)) = inflight {
                totals.requests = totals.requests.saturating_add(*reqs);
                totals.prompt_tokens = totals.prompt_tokens.saturating_add(*tokens);
            }
            totals
        };
        let key_totals = adjusted(
            st.keys.get(fp)
                .map(|e| e.window_totals(now_ms, self.quota_window_ms))
                .unwrap_or_default(),
            st.inflight_keys.get(fp),
        );
        out.extend(quota_warnings_for("api key", &key_totals, &quota));
        if !provider_id.is_empty() {
            let provider_totals = adjusted(
                st.providers.get(provider_id)
                    .map(|e| e.window_totals(now_ms, self.quota_window_ms))
                    .unwrap_or_default(),
                st.inflight_providers.get(provider_id),
            );
            out.extend(quota_warnings_for(
                &format!("provider {provider_id}"), &provider_totals, &quota));
        }
        out
    }

    /// Atomically reserve one in-flight request against the key
    /// quota (wave 11 quota-race fix). Admission semantics match
    /// the old pre-flight check — a request is admitted while
    /// recorded + in-flight usage is below the cap — but the
    /// reservation makes concurrent requests see each other, so a
    /// burst cannot overshoot by more than the first wave's
    /// estimates. Without a configured quota this is a no-op
    /// reservation. Release with
    /// [`RateLimiter::release_quota_reservation`].
    pub fn try_reserve_quota(
        &self, api_key: Option<&str>, provider_id: Option<&str>,
        est_tokens: u64, now_ms: u64,
    ) -> Result<QuotaReservation, QuotaWarning> {
        let key = api_key.filter(|k| !k.is_empty()).unwrap_or("anonymous");
        let fp = fingerprint(key);
        self.reserve_scopes(Some(fp), provider_id.map(|p| p.to_string()),
                            est_tokens, now_ms)
    }

    /// Provider-scope-only reservation (the key scope is reserved
    /// once per request by the caller).
    pub fn try_reserve_provider_quota(
        &self, provider_id: &str, est_tokens: u64, now_ms: u64,
    ) -> Result<QuotaReservation, QuotaWarning> {
        self.reserve_scopes(None, Some(provider_id.to_string()), est_tokens, now_ms)
    }

    fn reserve_scopes(
        &self, fp: Option<String>, provider_id: Option<String>,
        est_tokens: u64, now_ms: u64,
    ) -> Result<QuotaReservation, QuotaWarning> {
        // Clamp like recorded usage: an unclamped estimate saturates
        // the in-flight sum, and releasing one such reservation then
        // subtracts the full estimate and wipes other live ones.
        let est_tokens = est_tokens.min(MAX_TOKENS_PER_RECORD);
        let Some(quota) = self.quota else {
            return Ok(QuotaReservation {
                id: 0,
                key_fingerprint: fp,
                provider_id,
                est_tokens,
            });
        };
        let mut st = self.usage.lock().unwrap();
        // Check both scopes before mutating either.
        let mut checks: Vec<(String, UsageTotals)> = Vec::new();
        if let Some(fp) = &fp {
            let mut totals = st.keys.get(fp)
                .map(|e| e.window_totals(now_ms, self.quota_window_ms))
                .unwrap_or_default();
            if let Some((reqs, tokens)) = st.inflight_keys.get(fp) {
                totals.requests = totals.requests.saturating_add(*reqs);
                totals.prompt_tokens = totals.prompt_tokens.saturating_add(*tokens);
            }
            checks.push(("api key".to_string(), totals));
        }
        if let Some(provider_id) = &provider_id {
            let mut totals = st.providers.get(provider_id)
                .map(|e| e.window_totals(now_ms, self.quota_window_ms))
                .unwrap_or_default();
            if let Some((reqs, tokens)) = st.inflight_providers.get(provider_id) {
                totals.requests = totals.requests.saturating_add(*reqs);
                totals.prompt_tokens = totals.prompt_tokens.saturating_add(*tokens);
            }
            checks.push((format!("provider {provider_id}"), totals));
        }
        for (scope, totals) in &checks {
            for warning in quota_warnings_for(scope, totals, &quota) {
                if warning.exceeded {
                    return Err(warning);
                }
            }
        }
        if let Some(fp) = &fp {
            let entry = st.inflight_keys.entry(fp.clone()).or_default();
            entry.0 = entry.0.saturating_add(1);
            entry.1 = entry.1.saturating_add(est_tokens);
        }
        if let Some(provider_id) = &provider_id {
            let entry = st.inflight_providers.entry(provider_id.clone()).or_default();
            entry.0 = entry.0.saturating_add(1);
            entry.1 = entry.1.saturating_add(est_tokens);
        }
        st.next_reservation_id = st.next_reservation_id.wrapping_add(1).max(1);
        let id = st.next_reservation_id;
        st.live_reservations.insert(id);
        Ok(QuotaReservation { id, key_fingerprint: fp, provider_id, est_tokens })
    }

    /// Release an in-flight reservation (request completed or
    /// failed; served usage was recorded separately).
    pub fn release_quota_reservation(&self, reservation: &QuotaReservation) {
        let mut st = self.usage.lock().unwrap();
        if reservation.id == 0 || !st.live_reservations.remove(&reservation.id) {
            return; // no-op reservation, or already released
        }
        let release = |map: &mut HashMap<String, (u64, u64)>, id: &str, est: u64| {
            if let Some(entry) = map.get_mut(id) {
                entry.0 = entry.0.saturating_sub(1);
                entry.1 = entry.1.saturating_sub(est);
                if entry.0 == 0 {
                    map.remove(id);
                }
            }
        };
        if let Some(fp) = &reservation.key_fingerprint {
            release(&mut st.inflight_keys, fp, reservation.est_tokens);
        }
        if let Some(provider_id) = &reservation.provider_id {
            release(&mut st.inflight_providers, provider_id, reservation.est_tokens);
        }
    }

    /// Pre-flight quota check for a key/provider pair: warnings when
    /// near the cap, `exceeded` warnings when at/over it (caller maps
    /// those to `GatewayError::quota_exceeded`).
    pub fn quota_status_at(
        &self, api_key: Option<&str>, provider_id: &str, now_ms: u64,
    ) -> Vec<QuotaWarning> {
        let key = api_key.filter(|k| !k.is_empty()).unwrap_or("anonymous");
        let st = self.usage.lock().unwrap();
        self.warnings_locked(&st, &fingerprint(key), provider_id, now_ms)
    }

    /// Lifetime totals for one key / provider (`None` if never seen).
    pub fn key_usage(&self, api_key: Option<&str>) -> Option<UsageTotals> {
        let key = api_key.filter(|k| !k.is_empty()).unwrap_or("anonymous");
        self.usage.lock().unwrap().keys.get(&fingerprint(key)).map(|e| e.lifetime)
    }
    pub fn provider_usage(&self, provider_id: &str) -> Option<UsageTotals> {
        self.usage.lock().unwrap().providers.get(provider_id).map(|e| e.lifetime)
    }

    /// Windowed summary across all keys/providers, busiest first,
    /// with current quota warnings for every entity.
    pub fn usage_summary_at(&self, now_ms: u64, window_ms: u64) -> UsageSummary {
        let st = self.usage.lock().unwrap();
        let summarize = |map: &HashMap<String, Entity>| -> Vec<EntityUsage> {
            let mut rows: Vec<EntityUsage> = map.iter()
                .map(|(id, e)| EntityUsage {
                    id: id.clone(), totals: e.window_totals(now_ms, window_ms),
                })
                .filter(|r| r.totals != UsageTotals::default())
                .collect();
            rows.sort_by(|a, b| b.totals.total_tokens().cmp(&a.totals.total_tokens())
                .then(b.totals.requests.cmp(&a.totals.requests))
                .then(a.id.cmp(&b.id)));
            rows
        };
        let by_key = summarize(&st.keys);
        let by_provider = summarize(&st.providers);
        // Grand totals from the key side: every served/rejected/
        // errored request is recorded there exactly once, while the
        // provider side is optional for rejections/errors (provider
        // not yet known), so provider-side totals silently dropped
        // those. Summing both sides would double-count.
        let mut totals = UsageTotals::default();
        for row in &by_key { totals.add_totals(&row.totals); }
        let mut warnings = Vec::new();
        if let Some(quota) = self.quota {
            // Include in-flight reservations, matching admission and
            // quota_status: the summary is the monitor's picture and
            // must not under-report spend still in flight. Entities
            // with only in-flight spend appear too.
            let mut key_rows: Vec<(String, UsageTotals)> =
                by_key.iter().map(|r| (r.id.clone(), r.totals)).collect();
            for (id, (reqs, tokens)) in &st.inflight_keys {
                match key_rows.iter_mut().find(|(rid, _)| rid == id) {
                    Some((_, totals)) => {
                        totals.requests = totals.requests.saturating_add(*reqs);
                        totals.prompt_tokens = totals.prompt_tokens.saturating_add(*tokens);
                    }
                    None => {
                        let mut totals = UsageTotals::default();
                        totals.requests = *reqs;
                        totals.prompt_tokens = *tokens;
                        key_rows.push((id.clone(), totals));
                    }
                }
            }
            for (_, totals) in &key_rows {
                warnings.extend(quota_warnings_for("api key", totals, &quota));
            }
            let mut provider_rows: Vec<(String, UsageTotals)> =
                by_provider.iter().map(|r| (r.id.clone(), r.totals)).collect();
            for (id, (reqs, tokens)) in &st.inflight_providers {
                match provider_rows.iter_mut().find(|(rid, _)| rid == id) {
                    Some((_, totals)) => {
                        totals.requests = totals.requests.saturating_add(*reqs);
                        totals.prompt_tokens = totals.prompt_tokens.saturating_add(*tokens);
                    }
                    None => {
                        let mut totals = UsageTotals::default();
                        totals.requests = *reqs;
                        totals.prompt_tokens = *tokens;
                        provider_rows.push((id.clone(), totals));
                    }
                }
            }
            for (id, totals) in &provider_rows {
                warnings.extend(quota_warnings_for(
                    &format!("provider {id}"), totals, &quota));
            }
        }
        UsageSummary { window_ms, totals, by_key, by_provider, warnings }
    }
    pub fn usage_summary(&self, window_ms: u64) -> UsageSummary {
        self.usage_summary_at(now_ms_monotonic(), window_ms)
    }
    /// Drop all accounting (tests / admin reset). Buckets untouched.
    pub fn reset_usage(&self) {
        let mut st = self.usage.lock().unwrap();
        // Keep the reservation id counter monotonic across resets:
        // restarting at 1 would let a stale pre-reset reservation
        // release a new reservation that reused its id.
        let next = st.next_reservation_id;
        *st = UsageState { next_reservation_id: next, ..UsageState::default() };
    }
}


// ---------------------------------------------------------------------------
// Request-path bridge: GatewayError mapping + one-call admission
//
// lib.rs only called check_key/check_provider; weighted (TPM) limits,
// quota pre-flight and usage recording were unreachable. `admit_at`
// is the single pre-flight call (quota -> key bucket -> provider
// bucket, recording rejections), and `record_served_at` is the
// single post-flight call. Failover loops that must skip a limited
// provider instead of rejecting the request keep using
// check_provider_at + RateLimited::to_gateway_error.
// ---------------------------------------------------------------------------

use crate::errors::GatewayError;
use crate::streaming::Usage;

impl RateLimited {
    pub fn to_gateway_error(&self) -> GatewayError {
        GatewayError::rate_limited(&self.scope, self.retry_after_secs)
    }
    pub fn headers(&self) -> Vec<(String, String)> {
        vec![("Retry-After".to_string(), self.retry_after_secs.to_string())]
    }
}

impl QuotaWarning {
    /// `Some(error)` when this warning is an exceeded quota.
    pub fn exceeded_error(&self, retry_after_secs: Option<u64>) -> Option<GatewayError> {
        self.exceeded.then(|| GatewayError::quota_exceeded(&self.scope, retry_after_secs))
    }
}

impl UsageRecord {
    pub fn from_usage(usage: &Usage) -> Self {
        Self {
            prompt_tokens: usage.prompt_tokens as u64,
            completion_tokens: usage.completion_tokens as u64,
            cache_read_tokens: usage.cache_read_tokens as u64,
            cache_write_tokens: usage.cache_creation_tokens as u64,
        }
    }
}

impl RateLimiter {
    /// Pre-flight admission for one request: exceeded quota rejects
    /// (429 insufficient_quota, distinct from transient rate limit),
    /// then the key bucket, then the provider bucket when known.
    /// `cost` is the weighted charge (1 = plain request count; pass
    /// estimated input tokens for a TPM-style limit, with burst sized
    /// accordingly). Rejections are recorded in usage accounting.
    pub fn admit_at(
        &self, api_key: Option<&str>, provider_id: Option<&str>,
        cost: u32, now_ms: u64,
    ) -> Result<Vec<QuotaWarning>, GatewayError> {
        self.admit_inner(api_key, provider_id, cost, now_ms, true)
    }
    /// Admission without the quota pre-flight, for paths that
    /// reserve quota separately (exact-cache hits must stay
    /// quota-free, so the gateway defers quota to execution time
    /// inside the cache leader / reservation). Rate buckets still
    /// apply. Callers must enforce quota themselves.
    pub fn admit_without_quota(
        &self, api_key: Option<&str>, cost: u32,
    ) -> Result<Vec<QuotaWarning>, GatewayError> {
        self.admit_inner(api_key, None, cost, now_ms_monotonic(), false)
    }
    fn admit_inner(
        &self, api_key: Option<&str>, provider_id: Option<&str>,
        cost: u32, now_ms: u64, check_quota: bool,
    ) -> Result<Vec<QuotaWarning>, GatewayError> {
        // Key-scope quota applies whether or not the provider is
        // known yet (empty provider id = key scope only).
        let warnings = if check_quota {
            self.quota_status_at(api_key, provider_id.unwrap_or(""), now_ms)
        } else {
            Vec::new()
        };
        if let Some(w) = warnings.iter().find(|w| w.exceeded) {
            self.record_rejection_at(api_key, provider_id, now_ms);
            let retry = (self.quota_window_ms / 1000).max(1);
            return Err(w.exceeded_error(Some(retry)).unwrap());
        }
        let cost = cost.max(1);
        if let Err(rl) = self.check_key_weighted_at(api_key, cost, now_ms) {
            self.record_rejection_at(api_key, provider_id, now_ms);
            return Err(rl.to_gateway_error());
        }
        if let Some(p) = provider_id {
            if let Err(rl) = self.check_provider_weighted_at(p, cost, now_ms) {
                // The request never ran: refund the key bucket so a
                // provider-side limit does not also burn caller quota.
                if !self.per_key.is_disabled() {
                    let key = api_key.filter(|k| !k.is_empty()).unwrap_or("anonymous");
                    let mut map = self.keys.lock().unwrap();
                    refund(&mut map, &self.per_key, &fingerprint(key), cost, now_ms);
                }
                self.record_rejection_at(api_key, provider_id, now_ms);
                return Err(rl.to_gateway_error());
            }
        }
        Ok(warnings)
    }
    pub fn admit(
        &self, api_key: Option<&str>, provider_id: Option<&str>, cost: u32,
    ) -> Result<Vec<QuotaWarning>, GatewayError> {
        self.admit_at(api_key, provider_id, cost, now_ms_monotonic())
    }

    /// Post-flight: record a served request's usage (cache included).
    pub fn record_served_at(
        &self, api_key: Option<&str>, provider_id: &str, usage: &Usage, now_ms: u64,
    ) -> Vec<QuotaWarning> {
        self.record_usage_at(api_key, provider_id, UsageRecord::from_usage(usage), now_ms)
    }
    pub fn record_served(
        &self, api_key: Option<&str>, provider_id: &str, usage: &Usage,
    ) -> Vec<QuotaWarning> {
        self.record_served_at(api_key, provider_id, usage, now_ms_monotonic())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limiter(burst: u32, refill: f64) -> RateLimiter {
        RateLimiter::new(BucketConfig::new(burst, refill), BucketConfig::new(burst, refill))
    }

    #[test]
    fn burst_then_reject_with_retry_after() {
        let rl = limiter(3, 1.0); // 1 token/sec
        for _ in 0..3 {
            assert!(rl.check_key_at(Some("k1"), 0).is_ok());
        }
        let err = rl.check_key_at(Some("k1"), 0).unwrap_err();
        assert_eq!(err.scope, "api key");
        assert_eq!(err.retry_after_secs, 1);
        // Half a second later still short; after 1s one token is back.
        assert!(rl.check_key_at(Some("k1"), 500).is_err());
        assert!(rl.check_key_at(Some("k1"), 1000).is_ok());
        assert!(rl.check_key_at(Some("k1"), 1000).is_err());
    }

    #[test]
    fn retry_after_scales_with_refill_rate() {
        let rl = limiter(1, 0.1); // one token per 10s
        assert!(rl.check_key_at(Some("k"), 0).is_ok());
        assert_eq!(rl.check_key_at(Some("k"), 0).unwrap_err().retry_after_secs, 10);
        assert_eq!(rl.check_key_at(Some("k"), 5000).unwrap_err().retry_after_secs, 5);
    }

    #[test]
    fn keys_are_independent_and_anonymous_is_shared() {
        let rl = limiter(1, 0.01);
        assert!(rl.check_key_at(Some("a"), 0).is_ok());
        assert!(rl.check_key_at(Some("b"), 0).is_ok()); // different key
        assert!(rl.check_key_at(Some("a"), 0).is_err());
        assert!(rl.check_key_at(None, 0).is_ok());
        assert!(rl.check_key_at(Some(""), 0).is_err()); // "" == anonymous
        assert!(rl.check_key_at(None, 0).is_err());
    }

    #[test]
    fn providers_are_independent_from_keys() {
        let rl = limiter(1, 0.01);
        assert!(rl.check_provider_at("p1", 0).is_ok());
        assert!(rl.check_provider_at("p2", 0).is_ok());
        let err = rl.check_provider_at("p1", 0).unwrap_err();
        assert_eq!(err.scope, "provider p1");
        // Provider exhaustion does not consume the key bucket.
        assert!(rl.check_key_at(Some("a"), 0).is_ok());
    }

    #[test]
    fn refill_caps_at_burst() {
        let rl = limiter(2, 100.0);
        assert!(rl.check_key_at(Some("k"), 0).is_ok());
        // Long idle: still only `burst` available, not 100*elapsed.
        assert_eq!(rl.key_remaining_at(Some("k"), 60_000), 2);
        assert!(rl.check_key_at(Some("k"), 60_000).is_ok());
        assert!(rl.check_key_at(Some("k"), 60_000).is_ok());
        assert!(rl.check_key_at(Some("k"), 60_000).is_err());
    }

    #[test]
    fn disabled_never_rejects() {
        let rl = RateLimiter::disabled();
        for _ in 0..1000 {
            assert!(rl.check_key_at(Some("k"), 0).is_ok());
            assert!(rl.check_provider_at("p", 0).is_ok());
        }
        assert_eq!(rl.key_remaining_at(Some("k"), 0), u32::MAX);
    }

    #[test]
    fn zero_refill_advises_a_minute() {
        let rl = limiter(1, 0.0);
        assert!(rl.check_key_at(Some("k"), 0).is_ok());
        assert_eq!(rl.check_key_at(Some("k"), 999_999).unwrap_err().retry_after_secs, 60);
    }

    #[test]
    fn per_minute_config() {
        let cfg = BucketConfig::per_minute(60);
        assert_eq!(cfg.burst, 60);
        assert_eq!(cfg.refill_per_sec, 1.0);
    }

    #[test]
    fn clock_going_backwards_does_not_mint_tokens() {
        let rl = limiter(1, 1000.0);
        assert!(rl.check_key_at(Some("k"), 10_000).is_ok());
        assert!(rl.check_key_at(Some("k"), 0).is_err());
    }
    #[test]
    fn usage_accounting_per_key_and_provider() {
        let rl = RateLimiter::disabled();
        rl.record_usage_at(Some("secret-key-1"), "p1", UsageRecord::new(100, 50), 0);
        rl.record_usage_at(Some("secret-key-1"), "p2",
            UsageRecord { prompt_tokens: 10, completion_tokens: 5,
                cache_read_tokens: 7, cache_write_tokens: 3 }, 1_000);
        rl.record_usage_at(Some("other"), "p1", UsageRecord::new(1, 1), 2_000);
        let k = rl.key_usage(Some("secret-key-1")).unwrap();
        assert_eq!((k.requests, k.prompt_tokens, k.completion_tokens), (2, 110, 55));
        assert_eq!(k.cache_read_tokens, 7);
        assert_eq!(k.total_tokens(), 165);
        let p1 = rl.provider_usage("p1").unwrap();
        assert_eq!((p1.requests, p1.total_tokens()), (2, 152));
        assert!(rl.key_usage(Some("never-seen")).is_none());
        // Raw key never appears in a summary (fingerprint only).
        let sum = rl.usage_summary_at(2_000, 3_600_000);
        let json = serde_json::to_string(&sum).unwrap();
        assert!(!json.contains("secret-key-1"), "{json}");
        assert_eq!(sum.totals.requests, 3); // key side, no double count
        assert_eq!(sum.by_key.len(), 2);
        assert_eq!(sum.by_provider[0].id, "p1"); // busiest first
        rl.reset_usage();
        assert!(rl.key_usage(Some("secret-key-1")).is_none());
    }

    #[test]
    fn usage_window_excludes_old_buckets() {
        let rl = RateLimiter::disabled();
        rl.record_usage_at(Some("k"), "p", UsageRecord::new(100, 0), 0);
        rl.record_usage_at(Some("k"), "p", UsageRecord::new(10, 0), 10 * 60_000);
        let hour = rl.usage_summary_at(10 * 60_000, 3_600_000);
        assert_eq!(hour.totals.prompt_tokens, 110);
        let five_min = rl.usage_summary_at(10 * 60_000, 5 * 60_000);
        assert_eq!(five_min.totals.prompt_tokens, 10);
        assert_eq!(five_min.totals.requests, 1);
        // Lifetime is unaffected by windows.
        assert_eq!(rl.key_usage(Some("k")).unwrap().prompt_tokens, 110);
    }

    #[test]
    fn quota_warnings_and_exceeded() {
        let rl = RateLimiter::disabled().with_quota(
            Quota { max_requests: 10, max_tokens: 1000, warn_at_percent: 80 },
            3_600_000);
        for i in 0..7 {
            assert!(rl.record_usage_at(Some("k"), "p", UsageRecord::new(10, 0), i).is_empty());
        }
        let w = rl.record_usage_at(Some("k"), "p", UsageRecord::new(10, 0), 7);
        assert!(w.iter().any(|x| x.dimension == "requests" && x.percent == 80 && !x.exceeded));
        rl.record_usage_at(Some("k"), "p", UsageRecord::new(10, 0), 8);
        let w = rl.record_usage_at(Some("k"), "p", UsageRecord::new(10, 0), 9);
        assert!(w.iter().any(|x| x.exceeded && x.scope == "api key"));
        assert!(w.iter().any(|x| x.exceeded && x.scope == "provider p"));
        // Pre-flight status agrees; a fresh key is clean on key scope.
        assert!(rl.quota_status_at(Some("k"), "p", 9).iter().any(|x| x.exceeded));
        assert!(!rl.quota_status_at(Some("fresh"), "other", 9)
            .iter().any(|x| x.scope == "api key"));
        // Summary carries warnings too.
        assert!(!rl.usage_summary_at(9, 3_600_000).warnings.is_empty());
    }

    #[test]
    fn usage_clamps_hostile_counts_and_counts_rejections() {
        let rl = RateLimiter::disabled();
        rl.record_usage_at(Some("k"), "p", UsageRecord::new(u64::MAX, u64::MAX), 0);
        let k = rl.key_usage(Some("k")).unwrap();
        assert_eq!(k.prompt_tokens, MAX_TOKENS_PER_RECORD);
        rl.record_rejection_at(Some("k"), Some("p"), 0);
        rl.record_error_at(Some("k"), Some("p"), 0);
        let k = rl.key_usage(Some("k")).unwrap();
        assert_eq!((k.rejected, k.errors, k.requests), (1, 1, 1));
        assert_eq!(rl.provider_usage("p").unwrap().rejected, 1);
    }

    #[test]
    fn weighted_acquire_charges_cost() {
        let rl = limiter(10, 1.0);
        assert!(rl.check_key_weighted_at(Some("k"), 7, 0).is_ok());
        assert_eq!(rl.key_remaining_at(Some("k"), 0), 3);
        let err = rl.check_key_weighted_at(Some("k"), 5, 0).unwrap_err();
        assert_eq!(err.retry_after_secs, 2); // deficit 2 at 1/s
        assert!(rl.check_key_weighted_at(Some("k"), 0, 0).is_ok());
        assert!(rl.check_provider_weighted_at("p", 10, 0).is_ok());
        assert_eq!(rl.provider_remaining_at("p", 0), 0);
        assert!(rl.check_provider_weighted_at("p", 1, 0).is_err());
    }
}

#[cfg(test)]
mod lane_b_tests {
    use super::*;
    use crate::errors::ErrorKind;

    #[test]
    fn admit_combines_quota_buckets_and_records_rejections() {
        let rl = RateLimiter::new(BucketConfig::new(2, 0.01), BucketConfig::new(10, 1.0))
            .with_quota(Quota { max_requests: 100, max_tokens: 0, warn_at_percent: 80 }, 3_600_000);
        assert!(rl.admit_at(Some("k"), Some("p"), 1, 0).is_ok());
        assert!(rl.admit_at(Some("k"), Some("p"), 1, 0).is_ok());
        let e = rl.admit_at(Some("k"), Some("p"), 1, 0).unwrap_err();
        assert_eq!(e.kind, ErrorKind::RateLimited);
        assert!(e.retry_after_secs.unwrap() >= 1);
        assert_eq!(rl.key_usage(Some("k")).unwrap().rejected, 1);

        // Quota exhaustion is insufficient_quota, not transient 429 class.
        let rl = RateLimiter::disabled()
            .with_quota(Quota { max_requests: 1, max_tokens: 0, warn_at_percent: 80 }, 3_600_000);
        rl.record_served_at(Some("k"), "p",
            &Usage::new(10, 5).with_cache(7, 3), 0);
        let e = rl.admit_at(Some("k"), Some("p"), 1, 0).unwrap_err();
        assert_eq!(e.kind, ErrorKind::QuotaExceeded);
        assert_eq!(e.effective_code(), "insufficient_quota");
        let totals = rl.key_usage(Some("k")).unwrap();
        assert_eq!((totals.cache_read_tokens, totals.cache_write_tokens), (7, 3));
        assert_eq!(totals.rejected, 1);
    }

    #[test]
    fn admit_weighted_and_bad_config_sanitized() {
        let rl = RateLimiter::new(BucketConfig::new(100, 1.0), BucketConfig::disabled());
        assert!(rl.admit_at(Some("k"), None, 60, 0).is_ok()); // TPM-style cost
        assert!(rl.admit_at(Some("k"), None, 60, 0).is_err());
        // NaN / negative refill cannot mint or drain tokens.
        assert_eq!(BucketConfig::new(5, f64::NAN).refill_per_sec, 0.0);
        assert_eq!(BucketConfig::new(5, -3.0).refill_per_sec, 0.0);
        let rl = RateLimiter::new(
            BucketConfig { burst: 1, refill_per_sec: f64::INFINITY },
            BucketConfig::disabled());
        assert!(rl.check_key_at(Some("k"), 0).is_ok());
        assert!(rl.check_key_at(Some("k"), 60_000).is_err());
    }
    #[test]
    fn reset_does_not_let_stale_reservation_release_new_one() {
        let rl = RateLimiter::disabled().with_quota(
            Quota { max_requests: 1, max_tokens: 0, warn_at_percent: 80 }, 3_600_000);
        let stale = rl.try_reserve_quota(Some("k"), None, 0, 0).unwrap();
        rl.reset_usage();
        let live = rl.try_reserve_quota(Some("k"), None, 0, 0).unwrap();
        rl.release_quota_reservation(&stale); // must not free `live`
        assert!(rl.try_reserve_quota(Some("k"), None, 0, 0).is_err());
        rl.release_quota_reservation(&live);
        assert!(rl.try_reserve_quota(Some("k"), None, 0, 0).is_ok());
    }

    #[test]
    fn huge_estimate_release_keeps_other_reservations() {
        let rl = RateLimiter::disabled().with_quota(
            Quota { max_requests: 0, max_tokens: MAX_TOKENS_PER_RECORD, warn_at_percent: 80 },
            3_600_000);
        let a = rl.try_reserve_quota(Some("k"), None, u64::MAX, 0).unwrap();
        // Clamped estimate already fills the token quota.
        assert!(rl.try_reserve_quota(Some("k"), None, 1, 0).is_err());
        rl.release_quota_reservation(&a);
        assert!(rl.try_reserve_quota(Some("k"), None, 1, 0).is_ok());
    }

    #[test]
    fn summary_totals_include_providerless_rejections() {
        let rl = RateLimiter::disabled();
        rl.record_usage_at(Some("k"), "p", UsageRecord::new(10, 5), 0);
        rl.record_rejection_at(Some("k"), None, 0);
        rl.record_error_at(Some("k"), None, 0);
        let sum = rl.usage_summary_at(0, 3_600_000);
        assert_eq!((sum.totals.requests, sum.totals.rejected, sum.totals.errors), (1, 1, 1));
        assert_eq!(sum.totals.total_tokens(), 15);
    }

    #[test]
    fn out_of_order_records_share_one_bucket_per_minute() {
        let rl = RateLimiter::disabled();
        rl.record_usage_at(Some("k"), "p", UsageRecord::new(1, 0), 120_000);
        rl.record_usage_at(Some("k"), "p", UsageRecord::new(2, 0), 0);
        rl.record_usage_at(Some("k"), "p", UsageRecord::new(4, 0), 120_000);
        let sum = rl.usage_summary_at(120_000, 60_000);
        assert_eq!(sum.totals.prompt_tokens, 5); // only the 120s minute
        assert_eq!(rl.usage_summary_at(120_000, 3_600_000).totals.prompt_tokens, 7);
    }

}
