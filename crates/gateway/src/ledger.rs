//! Request ledger + cost accounting (wave-7 lane F; research
//! `docs/research/gateway-patterns.md` §9.1, top-1 pattern).
//!
//! One append-only JSONL record per routed gateway request in
//! `usage.jsonl`, beside `bugs.jsonl` in the same data dir. A record
//! carries only accounting metadata — timestamp, protocol (the
//! serving provider's kind: `openai` / `anthropic` / `echo` /
//! `website`), model, provider, credential *label*, token counts
//! (uncached input / cache read / cache write / output), latency,
//! TTFT when measured, the fallback chain of providers considered in
//! order, status/error category, and a cost estimate. **Prompt or
//! message text and secrets are never written** — there is no field
//! that could hold them.
//!
//! Cost comes from an editable price map, `prices.json` beside
//! `usage.jsonl` (or `$UNIFIED_PRICES_FILE`), reloaded automatically
//! when the file changes:
//!
//! ```json
//! { "currency": "USD",
//!   "models": {
//!     "provider-id/model-name": {"input_per_1m": 3.0, "output_per_1m": 15.0,
//!                                "cache_read_per_1m": 0.3, "cache_write_per_1m": 3.75},
//!     "model-name":             {"input_per_1m": 1.0, "output_per_1m": 5.0},
//!     "*":                      {"input_per_1m": 0.5, "output_per_1m": 2.0} } }
//! ```
//!
//! Prices are currency units per 1M tokens. Lookup order:
//! `provider/model` > `model` > `provider/*` > `*`. Missing
//! `cache_read_per_1m` defaults to 0.1x input and missing
//! `cache_write_per_1m` to 1.25x input (the common provider
//! multipliers; still an estimate). A model with no price entry gets
//! `cost_micros: null` — never a silent 0 — so aggregates can count
//! unpriced requests separately.
//!
//! Token normalisation: OpenAI reports `prompt_tokens` *including*
//! cached tokens, Anthropic reports `input_tokens` *excluding*
//! `cache_read_input_tokens` / `cache_creation_input_tokens`. Records
//! store the normalised split (`in_uncached`, `cache_read`,
//! `cache_write`, `in_total`, `out`) so cost is never double-counted
//! and both protocols aggregate together.
//!
//! Paths: `$UNIFIED_USAGE_FILE` (`off` disables) > sibling of
//! `$UNIFIED_BUG_FILE` > `$UNIFIED_HOME/usage.jsonl` >
//! `.unified/usage.jsonl`. Under `cfg(test)` with no env override the
//! global recorder is disabled, so unit tests never pollute the repo
//! (the same reason monitor tests inject paths). Appends are
//! fail-open: a ledger write error never fails the request; dropped
//! records are counted ([`dropped_count`]). Rotation at
//! `$UNIFIED_USAGE_MAX_BYTES` (default 64 MiB) to `usage.jsonl.1`;
//! [`aggregate_file`] reads the rotated generation too.
//! Durability is group-committed (wave 10, same pattern as the core
//! bug monitor): the line is written under the recorder lock, but
//! `sync_data` runs outside it, at most once per
//! `$UNIFIED_USAGE_SYNC_INTERVAL_MS` (default 250 ms; `0` syncs
//! every record), coalescing concurrent records into one flush; a
//! background thread syncs the tail when traffic stops, and
//! [`flush`] is the shutdown barrier. A crash can therefore lose
//! at most ~one interval of records (they are still in the OS page
//! cache, so only an OS crash/power loss, not a process crash,
//! loses them). `$UNIFIED_USAGE_SYNC=0` disables syncing entirely.
//! The explicit [`Ledger::append`] tooling path keeps its
//! per-record sync (it is not the request hot path).
//!
//! Aggregation for the console: [`aggregate_file`] /
//! [`aggregate_records`] grouped by day (UTC), model, or provider.
//!
//! Known limits (honest): records are written at the routing layer
//! (the one call site in `lib.rs`), so ingress rejections that never
//! reach routing (validation 400s, per-key rate-limit at admission)
//! are not in the ledger yet, and `ttft_ms` is `null` until the
//! streaming layer exposes first-frame timing to this layer — the
//! field and API already carry it when measured.

use crate::errors::GatewayError;
use crate::streaming::{StreamTerminal, Usage};
use crate::{ChatOutcome, ChatRequestFull};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use unified_core::Config;

pub const LEDGER_VERSION: u32 = 1;
pub const DEFAULT_MAX_BYTES: u64 = 64 * 1024 * 1024;

// ---------------------------------------------------------------------------
// Record
// ---------------------------------------------------------------------------

/// Normalised token split for one request (see module docs).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenCounts {
    pub in_uncached: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    /// `in_uncached + cache_read + cache_write`.
    pub in_total: u64,
    pub out: u64,
}

/// Normalise a provider-reported [`Usage`] into the ledger split.
/// `protocol` is the serving provider's kind (kept for call-site
/// stability; since wave 11 `Usage::prompt_tokens` is the total
/// prompt with cache as a subset in both dialects, so the split no
/// longer depends on it).
pub fn normalize_tokens(usage: &Usage, _protocol: &str) -> TokenCounts {
    let prompt = usage.prompt_tokens as u64;
    let read = usage.cache_read_tokens as u64;
    let write = usage.cache_creation_tokens as u64;
    let cached = read.saturating_add(write);
    let (in_uncached, in_total) =
        (prompt.saturating_sub(cached), prompt.max(cached));
    TokenCounts {
        in_uncached,
        cache_read: read,
        cache_write: write,
        in_total,
        out: usage.completion_tokens as u64,
    }
}

/// One ledger line. No prompt/message text, no secrets — by
/// construction there is nowhere to put them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LedgerRecord {
    pub v: u32,
    /// Unix epoch milliseconds (request completion time).
    pub ts_ms: u64,
    /// Same instant, ISO-8601 UTC (`2026-01-01T00:00:00.000Z`).
    pub ts: String,
    pub req_id: String,
    /// Serving (or last considered) provider kind:
    /// `openai` | `anthropic` | `echo` | `website` | `none`.
    pub protocol: String,
    pub model: String,
    /// Serving provider id; `null` when nothing served.
    pub provider: Option<String>,
    /// Credential label only (never key material), when pooled.
    #[serde(default)]
    pub credential_id: Option<String>,
    pub stream: bool,
    /// `ok` | `error` | `stream_upstream_error` | `client_disconnect`.
    pub status: String,
    /// Stable error category (`GatewayError::category`), on error.
    pub error_kind: Option<String>,
    pub error_code: Option<String>,
    pub http_status: u16,
    pub tokens: TokenCounts,
    pub latency_ms: f64,
    /// Time to first token when the streaming layer measured it;
    /// `null` when unmeasured (never fabricated from latency).
    pub ttft_ms: Option<f64>,
    /// Providers considered in order (attempted or skipped by
    /// quota/breaker gates); the serving provider is last on success.
    pub fallback_chain: Vec<String>,
    /// Estimated cost in micro-units of `currency`; `null` when the
    /// model has no price entry (never a silent 0).
    pub cost_micros: Option<i64>,
    pub currency: String,
    /// Price-map key that matched (`provider/model`, `model`, …).
    pub price_source: Option<String>,
}

fn sanitize_label(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).take(200).collect()
}

fn next_req_id(ts_ms: u64) -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("req-{ts_ms}-{}-{n}", std::process::id())
}

/// Build the record for one routed request. Pure (no IO) so the
/// shape is unit-testable; [`record_request`] adds price + append.
#[allow(clippy::too_many_arguments)]
pub fn build_record(
    ts_ms: u64,
    protocol: &str,
    model: &str,
    provider: Option<&str>,
    credential_id: Option<&str>,
    stream: bool,
    status: &str,
    error: Option<&GatewayError>,
    tokens: TokenCounts,
    latency: Duration,
    ttft: Option<Duration>,
    fallback_chain: &[String],
) -> LedgerRecord {
    LedgerRecord {
        v: LEDGER_VERSION,
        ts_ms,
        ts: iso8601_utc(ts_ms),
        req_id: next_req_id(ts_ms),
        protocol: sanitize_label(protocol),
        model: sanitize_label(model),
        provider: provider.map(sanitize_label),
        credential_id: credential_id.map(sanitize_label),
        stream,
        status: status.to_string(),
        error_kind: error.map(|e| e.category().to_string()),
        error_code: error.map(|e| e.effective_code().to_string()),
        http_status: match (status, error) {
            ("ok", _) => 200,
            (_, Some(e)) => e.openai_status(),
            // Committed stream that ended badly already sent 200.
            _ => 200,
        },
        tokens,
        latency_ms: (latency.as_secs_f64() * 1000.0 * 1000.0).round() / 1000.0,
        ttft_ms: ttft.map(|d| (d.as_secs_f64() * 1000.0 * 1000.0).round() / 1000.0),
        fallback_chain: fallback_chain.iter().map(|p| sanitize_label(p)).collect(),
        cost_micros: None,
        currency: "USD".to_string(),
        price_source: None,
    }
}

// ---------------------------------------------------------------------------
// Price map (editable config)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
pub struct ModelPrice {
    #[serde(alias = "input")]
    pub input_per_1m: f64,
    #[serde(alias = "output")]
    pub output_per_1m: f64,
    #[serde(default, alias = "cache_read")]
    pub cache_read_per_1m: Option<f64>,
    #[serde(default, alias = "cache_write")]
    pub cache_write_per_1m: Option<f64>,
}

impl ModelPrice {
    fn valid(&self) -> bool {
        let ok = |v: f64| v.is_finite() && v >= 0.0;
        ok(self.input_per_1m)
            && ok(self.output_per_1m)
            && self.cache_read_per_1m.map(ok).unwrap_or(true)
            && self.cache_write_per_1m.map(ok).unwrap_or(true)
    }
    /// Cost in micro-units: `tokens * price_per_1m` is already
    /// micros (1M tokens x $P/1M = $P = P*1e6 micros).
    fn cost_micros(&self, t: &TokenCounts) -> i64 {
        let cache_read = self.cache_read_per_1m.unwrap_or(self.input_per_1m * 0.1);
        let cache_write = self.cache_write_per_1m.unwrap_or(self.input_per_1m * 1.25);
        (t.in_uncached as f64 * self.input_per_1m
            + t.cache_read as f64 * cache_read
            + t.cache_write as f64 * cache_write
            + t.out as f64 * self.output_per_1m)
            .round() as i64
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct PriceMap {
    #[serde(default = "default_currency")]
    pub currency: String,
    #[serde(default)]
    pub models: HashMap<String, ModelPrice>,
}

fn default_currency() -> String {
    "USD".to_string()
}

impl PriceMap {
    pub fn from_json(text: &str) -> Result<Self, serde_json::Error> {
        let mut map: PriceMap = serde_json::from_str(text)?;
        // Invalid entries (negative / non-finite) are dropped, so a
        // typo prices as unknown (null), never as a wrong number.
        map.models.retain(|_, p| p.valid());
        if map.currency.trim().is_empty() {
            map.currency = default_currency();
        }
        map.currency = sanitize_label(map.currency.trim());
        Ok(map)
    }

    /// Load from `path`; a missing/unreadable/invalid file yields an
    /// empty map (all costs `null`), never an error that could block
    /// serving.
    pub fn load(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|text| Self::from_json(&text).ok())
            .unwrap_or_default()
    }

    /// `(cost_micros, matched_key)` for one request, or `None` when
    /// no price entry matches.
    pub fn estimate(
        &self,
        provider: Option<&str>,
        model: &str,
        tokens: &TokenCounts,
    ) -> Option<(i64, String)> {
        let mut keys: Vec<String> = Vec::with_capacity(4);
        if let Some(p) = provider {
            keys.push(format!("{p}/{model}"));
        }
        keys.push(model.to_string());
        if let Some(p) = provider {
            keys.push(format!("{p}/*"));
        }
        keys.push("*".to_string());
        for key in keys {
            if let Some(price) = self.models.get(&key) {
                return Some((price.cost_micros(tokens), key));
            }
        }
        None
    }

    /// Fill `cost_micros` / `currency` / `price_source` on a record.
    pub fn apply(&self, record: &mut LedgerRecord) {
        record.currency = self.currency.clone();
        match self.estimate(record.provider.as_deref(), &record.model, &record.tokens) {
            Some((micros, source)) => {
                record.cost_micros = Some(micros);
                record.price_source = Some(source);
            }
            None => {
                record.cost_micros = None;
                record.price_source = None;
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Paths
// ---------------------------------------------------------------------------

/// `usage.jsonl` location (see module docs). `None` = disabled.
pub fn default_usage_path() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("UNIFIED_USAGE_FILE") {
        let p = p.trim();
        if p.eq_ignore_ascii_case("off") || p.eq_ignore_ascii_case("none") {
            return None;
        }
        if !p.is_empty() {
            return Some(PathBuf::from(p));
        }
    }
    if let Ok(bug) = std::env::var("UNIFIED_BUG_FILE") {
        let bug = bug.trim();
        if !bug.is_empty() {
            // Beside bugs.jsonl, wherever the monitor was pointed.
            return Some(PathBuf::from(bug).with_file_name("usage.jsonl"));
        }
    }
    if let Ok(home) = std::env::var("UNIFIED_HOME") {
        if !home.trim().is_empty() {
            return Some(PathBuf::from(home.trim()).join("usage.jsonl"));
        }
    }
    if cfg!(test) {
        // Unit tests must not append into the repo's .unified/.
        return None;
    }
    Some(PathBuf::from(".unified").join("usage.jsonl"))
}

/// `prices.json` location: `$UNIFIED_PRICES_FILE`, else beside the
/// usage file.
pub fn default_prices_path(usage_path: &Path) -> PathBuf {
    if let Ok(p) = std::env::var("UNIFIED_PRICES_FILE") {
        if !p.trim().is_empty() {
            return PathBuf::from(p.trim());
        }
    }
    usage_path.with_file_name("prices.json")
}

fn max_bytes() -> u64 {
    std::env::var("UNIFIED_USAGE_MAX_BYTES")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|v| *v > 0)
        .unwrap_or(DEFAULT_MAX_BYTES)
}

/// Default group-commit interval for the global recorder.
pub const DEFAULT_SYNC_INTERVAL_MS: u64 = 250;
/// Records pending sync that force an immediate group commit.
const SYNC_BATCH_RECORDS: u64 = 128;

fn sync_interval() -> Duration {
    std::env::var("UNIFIED_USAGE_SYNC_INTERVAL_MS")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .map(Duration::from_millis)
        .unwrap_or_else(|| Duration::from_millis(DEFAULT_SYNC_INTERVAL_MS))
}

fn sync_on_write() -> bool {
    !matches!(
        std::env::var("UNIFIED_USAGE_SYNC").as_deref(),
        Ok("0") | Ok("false") | Ok("off")
    )
}

// ---------------------------------------------------------------------------
// Append-only ledger file
// ---------------------------------------------------------------------------

/// An explicit ledger file + price map (tests, console, tooling).
/// The gateway path uses the process-global recorder below.
#[derive(Debug, Clone)]
pub struct Ledger {
    pub path: PathBuf,
    pub prices: PriceMap,
    pub max_bytes: u64,
    pub sync: bool,
}

impl Ledger {
    pub fn new(path: impl Into<PathBuf>, prices: PriceMap) -> Self {
        Self { path: path.into(), prices, max_bytes: DEFAULT_MAX_BYTES, sync: true }
    }

    /// Price (if not already priced) and append one record as a
    /// single JSON line. Creates the parent dir lazily.
    pub fn append(&self, record: &mut LedgerRecord) -> std::io::Result<()> {
        if record.cost_micros.is_none() && record.price_source.is_none() {
            self.prices.apply(record);
        }
        append_line(&self.path, record, self.max_bytes, self.sync)
    }
}

fn append_line(
    path: &Path,
    record: &LedgerRecord,
    max_bytes: u64,
    sync: bool,
) -> std::io::Result<()> {
    let file = write_line(path, record, max_bytes, sync)?;
    if sync {
        file.sync_data()?;
    }
    Ok(())
}

/// Write one line (no `sync_data` — group commit decides that
/// outside the lock) and return the open file so the caller can
/// sync it. When rotation is due and `sync` is on, the old
/// generation is synced before the rename (rotation is rare, so
/// this stays on the write path).
fn write_line(
    path: &Path,
    record: &LedgerRecord,
    max_bytes: u64,
    sync: bool,
) -> std::io::Result<std::fs::File> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let mut line = serde_json::to_string(record)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    line.push('\n');
    // Rotate one generation when the next line would cross the cap.
    if let Ok(meta) = std::fs::metadata(path) {
        if meta.len() > 0 && meta.len() + line.len() as u64 > max_bytes {
            if sync {
                if let Ok(old) = std::fs::OpenOptions::new().append(true).open(path) {
                    let _ = old.sync_data();
                }
            }
            let rotated = rotated_path(path);
            let _ = std::fs::remove_file(&rotated);
            let _ = std::fs::rename(path, &rotated);
        }
    }
    let mut file = std::fs::OpenOptions::new().create(true).append(true).open(path)?;
    file.write_all(line.as_bytes())?;
    file.flush()?;
    Ok(file)
}

fn rotated_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".1");
    path.with_file_name(name)
}

/// Read all parseable records; corrupt/torn lines are skipped and
/// counted, never fatal. Missing file = empty.
pub fn read_records(path: &Path) -> std::io::Result<(Vec<LedgerRecord>, usize)> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((Vec::new(), 0)),
        Err(e) => return Err(e),
    };
    let mut records = Vec::new();
    let mut skipped = 0usize;
    for line in text.lines() {
        if line.trim().is_empty() {
            continue;
        }
        match serde_json::from_str::<LedgerRecord>(line) {
            Ok(r) => records.push(r),
            Err(_) => skipped += 1,
        }
    }
    Ok((records, skipped))
}

// ---------------------------------------------------------------------------
// Aggregation (console API)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupBy {
    Day,
    Model,
    Provider,
}

impl GroupBy {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "day" => Some(Self::Day),
            "model" => Some(Self::Model),
            "provider" => Some(Self::Provider),
            _ => None,
        }
    }
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Day => "day",
            Self::Model => "model",
            Self::Provider => "provider",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Aggregate {
    /// Day (`YYYY-MM-DD`, UTC), model name, or provider id
    /// (`(none)` when nothing served).
    pub key: String,
    pub requests: u64,
    pub ok: u64,
    pub errors: u64,
    pub tokens_in_uncached: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub tokens_out: u64,
    /// Sum over priced requests only.
    pub cost_micros: i64,
    /// Requests whose model had no price entry (cost unknown).
    pub cost_unknown_requests: u64,
    pub currency: String,
    pub latency_ms_avg: f64,
    /// Average over requests where TTFT was measured; `null` if none.
    pub ttft_ms_avg: Option<f64>,
    /// `cache_read / (in_uncached + cache_read + cache_write)`.
    pub cache_hit_rate: f64,
}

#[derive(Default)]
struct Acc {
    agg: Aggregate,
    latency_sum: f64,
    ttft_sum: f64,
    ttft_n: u64,
}

/// Aggregate records by day/model/provider. Day rows sort ascending;
/// model/provider rows sort by requests desc, then key.
pub fn aggregate_records(records: &[LedgerRecord], group: GroupBy) -> Vec<Aggregate> {
    let mut map: HashMap<String, Acc> = HashMap::new();
    for r in records {
        let key = match group {
            GroupBy::Day => day_key(r.ts_ms),
            GroupBy::Model => r.model.clone(),
            GroupBy::Provider => r.provider.clone().unwrap_or_else(|| "(none)".to_string()),
        };
        let acc = map.entry(key.clone()).or_insert_with(|| Acc {
            agg: Aggregate { key, currency: r.currency.clone(), ..Default::default() },
            ..Default::default()
        });
        let a = &mut acc.agg;
        a.requests += 1;
        if r.status == "ok" {
            a.ok += 1;
        } else {
            a.errors += 1;
        }
        a.tokens_in_uncached += r.tokens.in_uncached;
        a.cache_read_tokens += r.tokens.cache_read;
        a.cache_write_tokens += r.tokens.cache_write;
        a.tokens_out += r.tokens.out;
        match r.cost_micros {
            Some(m) => a.cost_micros += m,
            None => a.cost_unknown_requests += 1,
        }
        acc.latency_sum += r.latency_ms;
        if let Some(ttft) = r.ttft_ms {
            acc.ttft_sum += ttft;
            acc.ttft_n += 1;
        }
    }
    let mut out: Vec<Aggregate> = map
        .into_values()
        .map(|acc| {
            let mut a = acc.agg;
            if a.requests > 0 {
                a.latency_ms_avg = acc.latency_sum / a.requests as f64;
            }
            if acc.ttft_n > 0 {
                a.ttft_ms_avg = Some(acc.ttft_sum / acc.ttft_n as f64);
            }
            let in_total = a.tokens_in_uncached + a.cache_read_tokens + a.cache_write_tokens;
            if in_total > 0 {
                a.cache_hit_rate = a.cache_read_tokens as f64 / in_total as f64;
            }
            a
        })
        .collect();
    match group {
        GroupBy::Day => out.sort_by(|a, b| a.key.cmp(&b.key)),
        _ => out.sort_by(|a, b| {
            b.requests.cmp(&a.requests).then_with(|| a.key.cmp(&b.key))
        }),
    }
    out
}

/// Aggregate a ledger file (rotated generation included), optionally
/// only records at/after `since_ms`. This is the console entry point:
/// `aggregate_file(&default_usage_path().unwrap(), GroupBy::Day, None)`.
pub fn aggregate_file(
    path: &Path,
    group: GroupBy,
    since_ms: Option<u64>,
) -> std::io::Result<Vec<Aggregate>> {
    let (mut records, _) = read_records(&rotated_path(path))?;
    let (current, _) = read_records(path)?;
    records.extend(current);
    if let Some(since) = since_ms {
        records.retain(|r| r.ts_ms >= since);
    }
    Ok(aggregate_records(&records, group))
}

// ---------------------------------------------------------------------------
// Global recorder (the gateway's one call site)
// ---------------------------------------------------------------------------

struct GlobalState {
    prices_path: Option<PathBuf>,
    prices: PriceMap,
    prices_mtime: Option<std::time::SystemTime>,
    dropped: u64,
    /// Group-commit state (wave 10): records written / synced,
    /// last completed sync, and whether a sync is running outside
    /// the lock right now (concurrent records coalesce into it or
    /// the next interval instead of queueing behind fsync).
    written_seq: u64,
    synced_seq: u64,
    last_sync: Option<std::time::Instant>,
    sync_in_progress: bool,
    sync_count: u64,
    usage_path: Option<PathBuf>,
    syncer_started: bool,
}

fn global() -> &'static Mutex<GlobalState> {
    static GLOBAL: OnceLock<Mutex<GlobalState>> = OnceLock::new();
    GLOBAL.get_or_init(|| {
        Mutex::new(GlobalState {
            prices_path: None,
            prices: PriceMap::default(),
            prices_mtime: None,
            dropped: 0,
            written_seq: 0,
            synced_seq: 0,
            last_sync: None,
            sync_in_progress: false,
            sync_count: 0,
            usage_path: None,
            syncer_started: false,
        })
    })
}

/// Records dropped because the append failed (disk full, …).
pub fn dropped_count() -> u64 {
    global().lock().unwrap_or_else(|e| e.into_inner()).dropped
}

/// Completed group-commit syncs of the global recorder
/// (tests/doctor: proves coalescing — far fewer than records).
pub fn sync_count() -> u64 {
    global().lock().unwrap_or_else(|e| e.into_inner()).sync_count
}

/// Durability barrier: sync everything written so far (shutdown,
/// before handing the file to someone). No-op when sync is off or
/// nothing is pending. Waits out a sync already in progress, then
/// syncs again if records landed during it.
pub fn flush() -> std::io::Result<()> {
    if !sync_on_write() {
        return Ok(());
    }
    loop {
        let job = {
            let mut state = global().lock().unwrap_or_else(|e| e.into_inner());
            if state.synced_seq >= state.written_seq {
                return Ok(());
            }
            if state.sync_in_progress {
                None
            } else {
                state.sync_in_progress = true;
                Some((state.usage_path.clone(), state.written_seq))
            }
        };
        match job {
            Some((Some(path), target)) => run_group_sync(&path, target)?,
            Some((None, _)) => return Ok(()),
            None => std::thread::sleep(Duration::from_millis(2)),
        }
    }
}

/// Run one group-commit sync outside the recorder lock and record
/// its completion. Caller has set `sync_in_progress`.
fn run_group_sync(path: &Path, target_seq: u64) -> std::io::Result<()> {
    let result = std::fs::OpenOptions::new()
        .append(true)
        .open(path)
        .and_then(|f| f.sync_data());
    let mut state = global().lock().unwrap_or_else(|e| e.into_inner());
    state.sync_in_progress = false;
    state.last_sync = Some(std::time::Instant::now());
    state.sync_count += 1;
    if result.is_ok() {
        state.synced_seq = state.synced_seq.max(target_seq);
    }
    result
}

/// Background tail syncer: when traffic stops inside a group-commit
/// interval, the last records still reach disk within ~interval.
/// Started lazily on the first synced record; lives for the process.
fn ensure_syncer(state: &mut GlobalState) {
    if state.syncer_started {
        return;
    }
    state.syncer_started = true;
    std::thread::spawn(|| loop {
        std::thread::sleep(Duration::from_millis(50));
        if !sync_on_write() {
            continue;
        }
        let job = {
            let mut state = global().lock().unwrap_or_else(|e| e.into_inner());
            let due = state.written_seq > state.synced_seq
                && !state.sync_in_progress
                && state
                    .last_sync
                    .map(|t| t.elapsed() >= sync_interval())
                    .unwrap_or(true);
            if due {
                state.sync_in_progress = true;
                Some((state.usage_path.clone(), state.written_seq))
            } else {
                None
            }
        };
        if let Some((Some(path), target)) = job {
            let _ = run_group_sync(&path, target);
        }
    });
}

/// Record one routed request. Fail-open: returns whether a line was
/// written; errors only bump [`dropped_count`]. Called exactly once
/// per request from `Gateway::route_candidates` (buffered and
/// streaming paths both funnel through it).
pub fn record_request(
    config: &Config,
    req: &ChatRequestFull,
    result: &Result<ChatOutcome, GatewayError>,
    fallback_chain: &[String],
    latency: Duration,
) -> bool {
    let Some(usage_path) = default_usage_path() else {
        return false;
    };
    let kind_of = |provider_id: &str| {
        config
            .providers
            .iter()
            .find(|p| p.id == provider_id)
            .map(|p| p.kind.clone())
    };
    let stream = req.normalized.as_ref().map(|n| n.stream).unwrap_or(false);
    let ts_ms = unified_core::now_ms() as u64;
    let mut record = match result {
        Ok(outcome) => {
            let protocol = kind_of(&outcome.provider).unwrap_or_else(|| "unknown".into());
            let status = match outcome.stream_terminal {
                Some(StreamTerminal::UpstreamError) => "stream_upstream_error",
                Some(StreamTerminal::ClientDisconnected) => "client_disconnect",
                _ => "ok",
            };
            build_record(
                ts_ms,
                &protocol,
                &req.model,
                Some(&outcome.provider),
                outcome.credential_id.as_deref(),
                stream,
                status,
                None,
                normalize_tokens(&outcome.usage, &protocol),
                latency,
                None, // TTFT not exposed at the routing layer yet.
                fallback_chain,
            )
        }
        Err(e) => {
            let last = fallback_chain.last();
            let protocol = last
                .and_then(|id| kind_of(id))
                .unwrap_or_else(|| "none".into());
            build_record(
                ts_ms,
                &protocol,
                &req.model,
                None,
                None,
                stream,
                "error",
                Some(e),
                TokenCounts::default(),
                latency,
                None,
                fallback_chain,
            )
        }
    };

    let mut state = global().lock().unwrap_or_else(|e| e.into_inner());
    // (Re)load the price map when the path or file mtime changes, so
    // editing prices.json takes effect without a restart.
    let prices_path = default_prices_path(&usage_path);
    let mtime = std::fs::metadata(&prices_path).and_then(|m| m.modified()).ok();
    if state.prices_path.as_deref() != Some(prices_path.as_path())
        || state.prices_mtime != mtime
    {
        state.prices = PriceMap::load(&prices_path);
        state.prices_path = Some(prices_path);
        state.prices_mtime = mtime;
    }
    state.prices.apply(&mut record);
    let sync = sync_on_write();
    match write_line(&usage_path, &record, max_bytes(), sync) {
        Ok(_file) => {
            state.written_seq += 1;
            // Path changed (env repointed): the old file's pending
            // tail must not be marked synced by a sync of the new
            // file, so it gets its own sync below.
            let old_pending = match &state.usage_path {
                Some(old) if *old != usage_path
                    && state.written_seq - 1 > state.synced_seq =>
                {
                    Some(old.clone())
                }
                _ => None,
            };
            state.usage_path = Some(usage_path.clone());
            if sync {
                ensure_syncer(&mut state);
            }
            // Group commit: sync outside the lock, at most once per
            // interval (or per batch); records landing while a sync
            // runs are covered by it or the next one — never queued
            // behind fsync on the request path.
            let urgent = sync
                && !state.sync_in_progress
                && (state.written_seq - state.synced_seq >= SYNC_BATCH_RECORDS
                    || state
                        .last_sync
                        .map(|t| t.elapsed() >= sync_interval())
                        .unwrap_or(true));
            let target = state.written_seq;
            if urgent {
                state.sync_in_progress = true;
            }
            drop(state);
            if let Some(old) = old_pending {
                if let Ok(f) = std::fs::OpenOptions::new().append(true).open(&old) {
                    let _ = f.sync_data();
                }
            }
            if urgent {
                // Fail-open like the write itself: a sync error
                // never fails the (already served) request.
                let _ = run_group_sync(&usage_path, target);
            }
            true
        }
        Err(_) => {
            state.dropped += 1;
            false
        }
    }
}

// ---------------------------------------------------------------------------
// UTC date helpers (no chrono; civil-from-days algorithm)
// ---------------------------------------------------------------------------

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// `YYYY-MM-DD` (UTC) for an epoch-ms timestamp.
pub fn day_key(ts_ms: u64) -> String {
    let (y, m, d) = civil_from_days((ts_ms / 86_400_000) as i64);
    format!("{y:04}-{m:02}-{d:02}")
}

/// ISO-8601 UTC with milliseconds.
pub fn iso8601_utc(ts_ms: u64) -> String {
    let secs = ts_ms / 1000;
    let (y, m, d) = civil_from_days((secs / 86_400) as i64);
    let tod = secs % 86_400;
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{:03}Z",
        tod / 3600,
        (tod % 3600) / 60,
        tod % 60,
        ts_ms % 1000
    )
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use std::net::TcpListener;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "unified-ledger-{tag}-{}-{}",
            std::process::id(),
            unified_core::now_ms()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn tokens(uncached: u64, read: u64, write: u64, out: u64) -> TokenCounts {
        TokenCounts {
            in_uncached: uncached,
            cache_read: read,
            cache_write: write,
            in_total: uncached + read + write,
            out,
        }
    }

    #[test]
    fn dates_are_correct_utc() {
        assert_eq!(day_key(0), "1970-01-01");
        assert_eq!(iso8601_utc(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(day_key(1_735_689_600_000), "2025-01-01");
        assert_eq!(iso8601_utc(1_767_225_600_123), "2026-01-01T00:00:00.123Z");
        // Leap day.
        assert_eq!(day_key(1_709_164_800_000), "2024-02-29");
    }

    #[test]
    fn token_normalisation_differs_by_protocol() {
        // OpenAI: prompt includes cached.
        let u = Usage::new(1000, 100).with_cache(800, 0);
        assert_eq!(normalize_tokens(&u, "openai"), tokens(200, 800, 0, 100));
        // Anthropic wire input 200 + 800 read + 50 write parses to
        // a 1050 total prompt; the split is identical either way.
        let u = Usage::from_anthropic_parts(200, 100, 800, 50);
        assert_eq!(u.prompt_tokens, 1050);
        assert_eq!(normalize_tokens(&u, "anthropic"), tokens(200, 800, 50, 100));
        assert_eq!(normalize_tokens(&u, "openai"), tokens(200, 800, 50, 100));
        // Inconsistent upstream (cached > prompt) never underflows.
        let u = Usage::new(10, 1).with_cache(50, 0);
        let t = normalize_tokens(&u, "openai");
        assert_eq!(t.in_uncached, 0);
        assert_eq!(t.in_total, 50);
    }

    #[test]
    fn price_lookup_precedence_and_cache_defaults() {
        let map = PriceMap::from_json(
            r#"{"currency":"USD","models":{
                "prov-a/m1":{"input_per_1m":3.0,"output_per_1m":15.0,
                             "cache_read_per_1m":0.3,"cache_write_per_1m":3.75},
                "m1":{"input_per_1m":1.0,"output_per_1m":5.0},
                "prov-a/*":{"input_per_1m":2.0,"output_per_1m":8.0},
                "*":{"input_per_1m":0.5,"output_per_1m":2.0},
                "bad":{"input_per_1m":-1.0,"output_per_1m":1.0}}}"#,
        )
        .unwrap();
        // provider/model wins: 200*3 + 800*0.3 + 50*3.75 + 100*15
        let (micros, src) = map.estimate(Some("prov-a"), "m1", &tokens(200, 800, 50, 100)).unwrap();
        assert_eq!(src, "prov-a/m1");
        assert_eq!(micros, 600 + 240 + 188 + 1500); // 187.5 rounds to 188
        // model next, cache defaults 0.1x / 1.25x of input=1.0:
        // 200*1 + 800*0.1 + 50*1.25 + 100*5 = 200+80+62.5+500
        let (micros, src) = map.estimate(Some("other"), "m1", &tokens(200, 800, 50, 100)).unwrap();
        assert_eq!(src, "m1");
        assert_eq!(micros, 843);
        // provider/* then *
        assert_eq!(map.estimate(Some("prov-a"), "zz", &tokens(1, 0, 0, 0)).unwrap().1, "prov-a/*");
        assert_eq!(map.estimate(Some("other"), "zz", &tokens(1, 0, 0, 0)).unwrap().1, "*");
        // Invalid entry dropped; without "*" it would be unknown.
        let map2 = PriceMap::from_json(
            r#"{"models":{"bad":{"input_per_1m":-1.0,"output_per_1m":1.0}}}"#,
        )
        .unwrap();
        assert!(map2.estimate(None, "bad", &tokens(1, 0, 0, 1)).is_none());
        assert!(PriceMap::default().estimate(None, "m1", &tokens(1, 0, 0, 1)).is_none());
    }

    #[test]
    fn append_read_aggregate_and_rotation() {
        let dir = temp_dir("agg");
        let path = dir.join("usage.jsonl");
        let prices = PriceMap::from_json(
            r#"{"models":{"m1":{"input_per_1m":1.0,"output_per_1m":2.0}}}"#,
        )
        .unwrap();
        let ledger = Ledger::new(&path, prices);
        let day1 = 1_735_689_600_000; // 2025-01-01
        let day2 = day1 + 86_400_000;
        for (ts, model, provider, status, t) in [
            (day1, "m1", Some("p-a"), "ok", tokens(100, 900, 0, 50)),
            (day1 + 1000, "m1", Some("p-a"), "ok", tokens(100, 0, 0, 50)),
            (day2, "m2", Some("p-b"), "ok", tokens(10, 0, 0, 5)),
            (day2 + 1000, "m1", None, "error", TokenCounts::default()),
        ] {
            let err = (status == "error").then(|| GatewayError::upstream("boom SECRET-TEXT"));
            let mut rec = build_record(
                ts, "openai", model, provider, None, false, status, err.as_ref(), t,
                Duration::from_millis(10), None, &["p-a".into()],
            );
            ledger.append(&mut rec).unwrap();
        }
        // Corrupt line is skipped, not fatal.
        std::fs::OpenOptions::new().append(true).open(&path).unwrap()
            .write_all(b"{torn line\n").unwrap();
        let (records, skipped) = read_records(&path).unwrap();
        assert_eq!(records.len(), 4);
        assert_eq!(skipped, 1);
        // No error message / secret text anywhere in the file.
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(!raw.contains("SECRET-TEXT"));
        assert!(!raw.contains("boom"));

        let by_day = aggregate_file(&path, GroupBy::Day, None).unwrap();
        assert_eq!(by_day.len(), 2);
        assert_eq!(by_day[0].key, "2025-01-01");
        assert_eq!(by_day[0].requests, 2);
        assert_eq!(by_day[0].cache_read_tokens, 900);
        assert!((by_day[0].cache_hit_rate - 900.0 / 1100.0).abs() < 1e-9);
        assert_eq!(by_day[1].errors, 1);

        let by_model = aggregate_records(&records, GroupBy::Model);
        assert_eq!(by_model[0].key, "m1");
        assert_eq!(by_model[0].requests, 3);
        // m1 priced: (100 + 900*0.1 + 50*2) + (100 + 50*2) + 0 = 290+200
        assert_eq!(by_model[0].cost_micros, 490);
        assert_eq!(by_model[1].key, "m2");
        assert_eq!(by_model[1].cost_unknown_requests, 1);
        assert_eq!(by_model[1].cost_micros, 0);

        let by_provider = aggregate_records(&records, GroupBy::Provider);
        assert!(by_provider.iter().any(|a| a.key == "(none)" && a.errors == 1));
        assert!(by_provider.iter().any(|a| a.key == "p-a" && a.ok == 2));

        // since filter
        let recent = aggregate_file(&path, GroupBy::Day, Some(day2)).unwrap();
        assert_eq!(recent.len(), 1);
        assert_eq!(recent[0].requests, 2);

        // Rotation: tiny cap moves the file to usage.jsonl.1 and
        // aggregate_file still sees both generations.
        let mut small = Ledger::new(&path, PriceMap::default());
        small.max_bytes = 1;
        let mut rec = build_record(
            day2 + 2000, "echo", "m3", Some("p-c"), None, true, "ok", None,
            tokens(1, 0, 0, 1), Duration::from_millis(1),
            Some(Duration::from_millis(1)), &["p-c".into()],
        );
        small.append(&mut rec).unwrap();
        assert!(dir.join("usage.jsonl.1").exists());
        let all = aggregate_file(&path, GroupBy::Model, None).unwrap();
        assert_eq!(all.iter().map(|a| a.requests).sum::<u64>(), 5);
        let m3 = all.iter().find(|a| a.key == "m3").unwrap();
        assert_eq!(m3.ttft_ms_avg, Some(1.0));
        std::fs::remove_dir_all(&dir).ok();
    }

    /// One-shot mock upstream: reads one HTTP request, replies with
    /// the given status/body. Returns its base URL.
    fn mock_upstream(status: u16, body: String) -> String {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = Vec::new();
                let mut tmp = [0u8; 8192];
                // Read headers, then body per Content-Length.
                let mut content_len = 0usize;
                let mut header_end = None;
                loop {
                    match stream.read(&mut tmp) {
                        Ok(0) => break,
                        Ok(n) => {
                            buf.extend_from_slice(&tmp[..n]);
                            if header_end.is_none() {
                                if let Some(pos) =
                                    buf.windows(4).position(|w| w == b"\r\n\r\n")
                                {
                                    header_end = Some(pos + 4);
                                    let head =
                                        String::from_utf8_lossy(&buf[..pos]).to_lowercase();
                                    for line in head.lines() {
                                        if let Some(v) =
                                            line.strip_prefix("content-length:")
                                        {
                                            content_len =
                                                v.trim().parse().unwrap_or(0);
                                        }
                                    }
                                }
                            }
                            if let Some(he) = header_end {
                                if buf.len() >= he + content_len {
                                    break;
                                }
                            }
                        }
                        Err(_) => break,
                    }
                }
                let resp = format!(
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\n\
                     Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        });
        format!("http://127.0.0.1:{port}")
    }

    /// Live-path proof through the real `Gateway`: fallback chain +
    /// cache-aware cost from a mock OpenAI upstream, a streamed echo
    /// request, and an unknown-model error — all recorded correctly,
    /// with no prompt text in the ledger. Env-pointed ledger, unique
    /// model names so parallel tests' records cannot confuse asserts.
    /// Tests that repoint the global recorder via env must not run
    /// concurrently with each other.
    static ENV_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn gateway_records_success_streaming_and_error() {
        let _env_guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        use crate::Gateway;
        use serde_json::json;
        use unified_core::ProviderConfig;

        let dir = temp_dir("gw");
        let usage = dir.join("usage.jsonl");
        let prices = dir.join("prices.json");
        std::fs::write(
            &prices,
            r#"{"currency":"USD","models":{
                "ledger-mock-1":{"input_per_1m":3.0,"output_per_1m":15.0,
                                 "cache_read_per_1m":0.3},
                "ledger-echo-1":{"input_per_1m":0.0,"output_per_1m":0.0}}}"#,
        )
        .unwrap();
        std::env::set_var("UNIFIED_USAGE_FILE", &usage);
        std::env::set_var("UNIFIED_PRICES_FILE", &prices);

        let bad = mock_upstream(500, r#"{"error":{"message":"mock down"}}"#.into());
        let good = mock_upstream(
            200,
            json!({
                "id": "chatcmpl-mock", "model": "ledger-mock-1",
                "choices": [{"index": 0,
                             "message": {"role": "assistant", "content": "salam"},
                             "finish_reason": "stop"}],
                "usage": {"prompt_tokens": 1000, "completion_tokens": 100,
                          "total_tokens": 1100,
                          "prompt_tokens_details": {"cached_tokens": 800}}
            })
            .to_string(),
        );
        let provider = |id: &str, kind: &str, base: String, models: &[&str], prio: i32| {
            ProviderConfig {
                id: id.into(),
                kind: kind.into(),
                base_url: base,
                api_key_env: None,
                models: models.iter().map(|m| m.to_string()).collect(),
                priority: prio,
                enabled: true,
            }
        };
        let mut cfg = Config::default();
        cfg.providers = vec![
            provider("ledger-bad", "openai", bad, &["ledger-mock-1"], 1),
            provider("ledger-good", "openai", good, &["ledger-mock-1"], 2),
            provider("ledger-echo", "echo", String::new(), &["ledger-echo-1"], 3),
        ];
        let gw = Gateway::new(cfg);

        // 1) Buffered success after fallback, secret prompt marker.
        let (status, _) = gw.openai_chat(&json!({
            "model": "ledger-mock-1",
            "messages": [{"role": "user", "content": "PROMPT-SECRET-MARKER"}]
        }));
        assert_eq!(status, 200);

        // 2) Streaming success via handle_streaming (echo provider).
        let mut frames = String::new();
        let resp = gw.handle_streaming(
            "openai",
            &json!({"model": "ledger-echo-1", "stream": true,
                    "messages": [{"role": "user", "content": "hi"}]}),
            None,
            &mut |_, _, _| Ok(()),
            &mut |frame| {
                frames.push_str(frame);
                Ok(())
            },
        );
        assert_eq!(resp.status, 200);
        assert!(resp.streamed);
        assert!(frames.contains("[DONE]"));

        // 3) Unknown model error.
        let (status, _) = gw.openai_chat(&json!({
            "model": "ledger-nope-1",
            "messages": [{"role": "user", "content": "x"}]
        }));
        assert_eq!(status, 404);

        std::env::remove_var("UNIFIED_USAGE_FILE");
        std::env::remove_var("UNIFIED_PRICES_FILE");

        let (records, skipped) = read_records(&usage).unwrap();
        assert_eq!(skipped, 0);
        let raw = std::fs::read_to_string(&usage).unwrap();
        assert!(!raw.contains("PROMPT-SECRET-MARKER"), "prompt text leaked into ledger");

        let mock = records.iter().find(|r| r.model == "ledger-mock-1").unwrap();
        assert_eq!(mock.status, "ok");
        assert_eq!(mock.protocol, "openai");
        assert_eq!(mock.provider.as_deref(), Some("ledger-good"));
        assert_eq!(mock.fallback_chain, vec!["ledger-bad", "ledger-good"]);
        assert_eq!(mock.tokens, tokens(200, 800, 0, 100));
        // 200*3 + 800*0.3 + 100*15 = 600 + 240 + 1500
        assert_eq!(mock.cost_micros, Some(2340));
        assert_eq!(mock.price_source.as_deref(), Some("ledger-mock-1"));
        assert!(mock.latency_ms >= 0.0);
        assert_eq!(mock.ttft_ms, None);

        let echo = records.iter().find(|r| r.model == "ledger-echo-1").unwrap();
        assert_eq!(echo.status, "ok");
        assert!(echo.stream);
        assert_eq!(echo.provider.as_deref(), Some("ledger-echo"));
        assert!(echo.tokens.out > 0);
        assert_eq!(echo.cost_micros, Some(0)); // explicitly priced free

        let err = records.iter().find(|r| r.model == "ledger-nope-1").unwrap();
        assert_eq!(err.status, "error");
        assert_eq!(err.error_kind.as_deref(), Some("model_not_found"));
        assert_eq!(err.http_status, 404);
        assert_eq!(err.provider, None);
        assert!(err.fallback_chain.is_empty());
        assert_eq!(err.cost_micros, None);

        // Console aggregation over the same file.
        let by_model = aggregate_file(&usage, GroupBy::Model, None).unwrap();
        let mock_agg = by_model.iter().find(|a| a.key == "ledger-mock-1").unwrap();
        assert_eq!(mock_agg.cost_micros, 2340);
        assert!((mock_agg.cache_hit_rate - 0.8).abs() < 1e-9);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn global_recorder_group_commit_coalesces_syncs() {
        use unified_core::Config;
        let _env_guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = temp_dir("groupcommit");
        let usage = dir.join("usage.jsonl");
        std::env::set_var("UNIFIED_USAGE_FILE", &usage);
        std::env::set_var("UNIFIED_USAGE_SYNC_INTERVAL_MS", "60000");
        let cfg = Config::default();
        let req = crate::ChatRequestFull {
            model: "gc-model-1".into(),
            messages: Vec::new(),
            system: None,
            tools: Vec::new(),
            tool_choice: None,
            max_tokens: None,
            temperature: None,
            normalized: None,
            cache_control: crate::cache::CacheControl::Normal,
            session_key: None,
            session_scope: None,
            traceparent: None,
        };
        let before = sync_count();
        for _ in 0..50 {
            let result: Result<ChatOutcome, GatewayError> =
                Err(GatewayError::upstream("gc"));
            assert!(record_request(&cfg, &req, &result, &[], Duration::from_millis(1)));
        }
        let syncs = sync_count() - before;
        assert!(syncs <= 3, "50 records coalesced, got {syncs} syncs");
        flush().unwrap();
        std::env::remove_var("UNIFIED_USAGE_FILE");
        std::env::remove_var("UNIFIED_USAGE_SYNC_INTERVAL_MS");
        let (records, skipped) = read_records(&usage).unwrap();
        assert_eq!(skipped, 0);
        assert_eq!(
            records.iter().filter(|r| r.model == "gc-model-1").count(),
            50
        );
        std::fs::remove_dir_all(&dir).ok();
    }
}
