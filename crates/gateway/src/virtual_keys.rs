//! Virtual keys + hierarchical budgets (wave 8, lane C; research
//! `docs/research/gateway-patterns.md` §9.2, top-2 pattern).
//!
//! Proxy-issued `sk-…` keys (LiteLLM pattern, native Rust, no new
//! dependencies): each key carries an allowed-model list and its own
//! $/RPM/TPM limits; its team's limits cap *all* of the team's keys
//! even when a key's own budget is higher. Pre-call the caller
//! [`VirtualKeyStore::authorize`]s with an estimated cost/token count,
//! which *reserves* against key **and** team sliding windows;
//! post-call it [`VirtualKeyStore::settle`]s with the actuals (from
//! the ledger) or [`VirtualKeyStore::release`]s the reservation when
//! nothing was served. Over budget → 429 `quota_exceeded` with a
//! reset/retry time; ≥80% of a $ budget → a warning the caller can
//! surface as `x-unified-budget-warning` /
//! `x-unified-budget-remaining` headers ([`Authorized::headers`]).
//!
//! Secret handling: a raw key is generated from the OS CSPRNG
//! (192-bit), returned **once** in [`CreatedKey`], and only its
//! SHA-256 hash is stored (memory + `keys.json`, 0600 on Unix,
//! atomic tmp+rename). Raw keys are never logged by this module —
//! there is no logging here — and never appear in summaries,
//! denials, `Debug` output, or the persisted file; callers must put
//! only `key_id`/`team` into the ledger/monitor, never the raw key.
//! Losing a raw key means issuing a new one ([`VirtualKeyStore::rotate_key`]
//! gives the old key a grace expiry).
//!
//! Cross-process propagation (wave 10): several gateway processes
//! may share one `keys.json`. Every auth decision
//! ([`VirtualKeyStore::authenticate`] / [`VirtualKeyStore::authorize`])
//! first stats the file and reloads it when it changed (mtime/len/
//! inode), with a content-hash recheck at least every 500 ms in case
//! a filesystem's timestamps are too coarse to see a same-size
//! rewrite — so a revocation (or disable, team change, new key)
//! made by another process is honoured by the first request that
//! arrives after the write in the normal case, and by any request
//! arriving more than ~500 ms after it in the worst case
//! ([`CROSS_PROCESS_REVOKE_BOUND_MS`] states the bound with slack).
//! Mutations serialise across processes with a lock file
//! (`<keys>.lock`, stale locks broken after 30 s) and reload before
//! writing, so one process settling usage can never resurrect a key
//! another process revoked by overwriting the file with stale state.
//! If the shared file becomes unreadable/corrupt/deleted after it
//! existed, auth fails closed (503 `key_store_unavailable`) instead
//! of deciding from stale state. In-flight reservations are *not*
//! shared: a request authorised before the revocation may complete
//! (its settle still records usage and preserves the revocation),
//! and budget reservations made concurrently by two processes can
//! together exceed a budget until they settle — revocation, not
//! distributed budget enforcement, is the guarantee here.
//!
//! Settled-usage persistence is group-committed (wave 10): a settle
//! records usage in memory immediately (budgets see it at once) but
//! the file rewrite+fsync is coalesced — at most once per
//! `$UNIFIED_VK_SETTLE_SYNC_MS` (default 250 ms; `0` persists every
//! settle), or every 128 pending settles, with a background thread
//! flushing the tail when traffic stops and
//! [`VirtualKeyStore::flush_settled`] as the shutdown barrier.
//! Key/team mutations (create, revoke, disable, rotate) still
//! persist immediately — revocation latency is never traded for
//! throughput. Pending settled events survive a cross-process
//! reload (they are re-applied onto the reloaded state) and are
//! included in any mutation's save, so group commit can neither
//! lose usage to another process's write nor resurrect its revoke.
//!
//! Honest limits: reservations are in-memory only (a crash releases
//! them), and a crash inside a group-commit interval can lose that
//! interval's settled usage (bounded by the interval/batch above),
//! so budgets can under-count by at most that window after a crash. A $ budget with an
//! unknown cost estimate fails closed (`cost_estimate_required`)
//! unless the key/team sets `allow_unpriced`. Master-key gating of
//! key CRUD (console/CLI only) is the caller's job.
//!
//! **Integration note for lane B (lib wiring):** at ingress, when a
//! presented credential starts with `sk-` and a store is configured,
//! call `authorize(raw, model, est_cost_micros, est_tokens, now)`
//! before routing (estimate from the ledger price map + `max_tokens`);
//! map [`Denial`] to the gateway error shape (`status`/`code`,
//! `Retry-After: retry_after_secs`); attach `Authorized::headers()`
//! to the response; after serving, `settle(reservation_id,
//! ledger_cost_micros, total_tokens, now)` exactly once, or
//! `release(reservation_id)` on a pre-serve failure; stamp
//! `key_id`/`team` (never the raw key) onto the ledger record.
//! [`VirtualKeyStore::authenticate`] (no reservation) serves
//! model-list filtering. Non-`sk-` credentials keep today's path.

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use unified_core::bug_monitor::sha256_hex;

pub const KEYS_FILE_VERSION: u32 = 1;
/// Raw keys are `sk-` + 48 hex chars (192 bits from the OS CSPRNG).
pub const KEY_PREFIX: &str = "sk-";
const KEY_BYTES: usize = 24;
const MAX_LABEL_CHARS: usize = 128;
const MAX_MODELS: usize = 256;
const MAX_WINDOW_SECS: u64 = 10 * 365 * 24 * 3600;
/// Settled events kept for sliding windows; older ones are pruned
/// once they fall out of every configured window (see `prune`).
const MAX_EVENTS: usize = 500_000;
const MINUTE: u64 = 60;
/// Worst-case cross-process revocation latency, in milliseconds,
/// measured from the revoking process's completed write to the
/// first auth decision in another process that is guaranteed to see
/// it (that decision must also arrive — propagation is checked on
/// the request path, there is no background thread). The mechanism
/// (stat on every decision + content-hash recheck every 500 ms)
/// normally propagates on the very next request; the bound carries
/// slack for scheduling. See the module docs.
pub const CROSS_PROCESS_REVOKE_BOUND_MS: u64 = 1_000;
/// How often the file content hash is rechecked even when the stat
/// stamp looks unchanged (coarse-timestamp filesystems).
const HASH_RECHECK_INTERVAL: Duration = Duration::from_millis(500);
/// A lock file older than this is treated as abandoned (holder
/// crashed) and broken. Saves are far quicker than this.
const STALE_LOCK_AFTER: Duration = Duration::from_secs(30);
/// How long a mutation waits for another process's lock.
const LOCK_WAIT: Duration = Duration::from_secs(10);
/// Default group-commit interval for settled usage (see module docs).
pub const DEFAULT_SETTLE_SYNC_MS: u64 = 250;
/// Default reservation TTL: a reservation neither settled nor
/// released within this window stops counting against budgets
/// (wave 13; previously a leaked reservation counted until process
/// restart). Settling after expiry still charges actuals exactly
/// once via a bounded tombstone, so expiry never erases spend.
pub const DEFAULT_RESERVATION_TTL_SECS: u64 = 3600;
/// Upper bound accepted for a configured reservation TTL.
pub const MAX_RESERVATION_TTL_SECS: u64 = 30 * 24 * 3600;
/// Cap on expired-reservation tombstones kept for settle-after-expiry.
const MAX_RESERVATION_TOMBSTONES: usize = 100_000;
/// Cap on the keys file accepted by `load` (bounded memory).
pub const MAX_KEYS_FILE_BYTES: u64 = 128 * 1024 * 1024;
/// Pending settles that force an immediate group commit.
const SETTLE_BATCH: usize = 128;

fn settle_sync_interval() -> Duration {
    std::env::var("UNIFIED_VK_SETTLE_SYNC_MS")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .map(Duration::from_millis)
        .unwrap_or_else(|| Duration::from_millis(DEFAULT_SETTLE_SYNC_MS))
}

/// $/RPM/TPM limits for one key or one team. `None` = unlimited on
/// that axis. `window_secs == 0` with a budget = lifetime budget
/// (spend never rolls off, no reset time).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Limits {
    pub budget_micros: Option<u64>,
    #[serde(default)]
    pub window_secs: u64,
    pub rpm: Option<u32>,
    pub tpm: Option<u64>,
    /// Allow requests whose cost cannot be estimated/priced even
    /// though a $ budget is set (they then count $0). Default false:
    /// fail closed so unpriced models cannot bypass a budget.
    #[serde(default)]
    pub allow_unpriced: bool,
}

impl Limits {
    pub fn monthly_budget(budget_micros: u64) -> Self {
        Self { budget_micros: Some(budget_micros), window_secs: 30 * 24 * 3600, ..Self::default() }
    }
    fn validate(&self) -> Result<(), String> {
        if self.window_secs > MAX_WINDOW_SECS {
            return Err("virtual keys: budget window too large".into());
        }
        if self.rpm == Some(0) || self.tpm == Some(0) {
            return Err("virtual keys: rpm/tpm must be > 0 when set".into());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Team {
    pub id: String,
    pub label: String,
    pub limits: Limits,
    #[serde(default)]
    pub disabled: bool,
}

/// Stored key record: hash only, never the raw key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VirtualKeyRecord {
    pub id: String,
    /// SHA-256 hex of the raw `sk-…` key.
    pub hash_hex: String,
    /// Display hint, e.g. `sk-…a1b2` (last 4 chars only).
    pub hint: String,
    pub label: String,
    pub team: Option<String>,
    /// Allowed models; empty = all. `*` = all, `gpt-*` = prefix.
    pub models: Vec<String>,
    pub limits: Limits,
    pub created_at: u64,
    pub expires_at: Option<u64>,
    pub revoked_at: Option<u64>,
    #[serde(default)]
    pub disabled: bool,
    /// May override routing config per request (Portkey pattern);
    /// enforced by the wiring layer, stored here.
    #[serde(default)]
    pub can_override: bool,
}

#[derive(Debug, Clone, Default)]
pub struct KeySpec {
    pub label: String,
    pub team: Option<String>,
    pub models: Vec<String>,
    pub limits: Limits,
    pub expires_at: Option<u64>,
    pub can_override: bool,
}

/// Returned once at creation/rotation. `raw_key` is shown to the
/// operator exactly here and nowhere else; `Debug` is redacted.
pub struct CreatedKey {
    pub id: String,
    pub raw_key: String,
    pub hint: String,
    pub team: Option<String>,
    pub expires_at: Option<u64>,
}

impl std::fmt::Debug for CreatedKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CreatedKey")
            .field("id", &self.id)
            .field("raw_key", &"<shown-once-redacted>")
            .field("hint", &self.hint)
            .field("team", &self.team)
            .field("expires_at", &self.expires_at)
            .finish()
    }
}

/// Safe-to-list view of a key: no hash, no raw key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct KeySummary {
    pub id: String,
    pub hint: String,
    pub label: String,
    pub team: Option<String>,
    pub models: Vec<String>,
    pub limits: Limits,
    pub created_at: u64,
    pub expires_at: Option<u64>,
    pub revoked_at: Option<u64>,
    pub disabled: bool,
    pub can_override: bool,
}

impl From<&VirtualKeyRecord> for KeySummary {
    fn from(r: &VirtualKeyRecord) -> Self {
        Self {
            id: r.id.clone(), hint: r.hint.clone(), label: r.label.clone(),
            team: r.team.clone(), models: r.models.clone(), limits: r.limits,
            created_at: r.created_at, expires_at: r.expires_at,
            revoked_at: r.revoked_at, disabled: r.disabled,
            can_override: r.can_override,
        }
    }
}

/// Who a presented key is, without reserving anything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyIdentity {
    pub key_id: String,
    pub label: String,
    pub team: Option<String>,
    pub models: Vec<String>,
    pub can_override: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    Key,
    Team,
}

/// ≥80% of a $ budget (projected after this reservation / settle).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BudgetWarning {
    pub scope: Scope,
    pub percent_used: f64,
    pub remaining_micros: u64,
}

/// A granted reservation. Settle or release it exactly once.
#[derive(Debug, Clone, PartialEq)]
pub struct Authorized {
    pub reservation_id: String,
    pub key_id: String,
    pub label: String,
    pub team: Option<String>,
    pub can_override: bool,
    pub warnings: Vec<BudgetWarning>,
    /// Tightest (key vs team) remaining $ budget after reserving.
    pub budget_remaining_micros: Option<u64>,
    /// When this reservation stops counting against budgets if it
    /// is neither settled nor released (`None` = TTL disabled).
    /// Settling after this time still charges actuals exactly once.
    pub reservation_expires_at: Option<u64>,
}

impl Authorized {
    /// Response headers for the wiring layer.
    pub fn headers(&self) -> Vec<(String, String)> {
        let mut h = Vec::new();
        if let Some(r) = self.budget_remaining_micros {
            h.push(("x-unified-budget-remaining".into(), format!("{:.6}", r as f64 / 1e6)));
        }
        if !self.warnings.is_empty() {
            h.push(("x-unified-budget-warning".into(), "80%".into()));
        }
        h
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SettleOutcome {
    pub key_id: String,
    pub team: Option<String>,
    pub warnings: Vec<BudgetWarning>,
    pub budget_remaining_micros: Option<u64>,
    /// True when the usage event was durably persisted before this
    /// call returned. False means group-commit deferred it (counted
    /// in memory, flushed within the interval / by
    /// [`VirtualKeyStore::flush_settled`]) or persistence failed
    /// (still counted in memory; the request was already served).
    pub persisted: bool,
}

/// Auth/budget rejection. Never contains the presented key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Denial {
    pub status: u16,
    pub code: &'static str,
    pub scope: Option<Scope>,
    pub retry_after_secs: Option<u64>,
    pub reset_at: Option<u64>,
    pub message: String,
}

impl Denial {
    fn new(status: u16, code: &'static str, message: &str) -> Self {
        Self { status, code, scope: None, retry_after_secs: None, reset_at: None, message: message.into() }
    }
}

/// Per-key/team usage snapshot for the console.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct UsageSnapshot {
    pub scope: Scope,
    pub id: String,
    pub budget_micros: Option<u64>,
    pub spent_micros: u64,
    pub remaining_micros: Option<u64>,
    pub percent_used: Option<f64>,
    pub rpm_used: u64,
    pub tpm_used: u64,
    pub reset_at: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct UsageEvent {
    ts: u64,
    key_id: String,
    team: Option<String>,
    /// `None` = unpriced (only reachable with `allow_unpriced`).
    cost_micros: Option<u64>,
    tokens: u64,
}

#[derive(Debug, Clone)]
struct Reservation {
    key_id: String,
    team: Option<String>,
    est_cost_micros: Option<u64>,
    est_tokens: u64,
    created_at: u64,
}

/// Identity of the keys file as last seen/written by this process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FileStamp {
    modified: Option<SystemTime>,
    len: u64,
    /// Unix inode/device (0 elsewhere): a rename-replace changes the
    /// inode even when mtime and length happen to match.
    ino: u64,
    dev: u64,
}

fn file_stamp(path: &Path) -> std::io::Result<FileStamp> {
    let meta = std::fs::metadata(path)?;
    #[cfg(unix)]
    let (ino, dev) = {
        use std::os::unix::fs::MetadataExt as _;
        (meta.ino(), meta.dev())
    };
    #[cfg(not(unix))]
    let (ino, dev) = (0u64, 0u64);
    Ok(FileStamp {
        modified: meta.modified().ok(),
        len: meta.len(),
        ino,
        dev,
    })
}

#[derive(Default)]
struct Inner {
    teams: HashMap<String, Team>,
    keys: HashMap<String, VirtualKeyRecord>,
    by_hash: HashMap<String, String>,
    events: VecDeque<UsageEvent>,
    reservations: HashMap<String, Reservation>,
    /// Expired reservations kept (bounded) so a late settle still
    /// charges actuals exactly once instead of erroring or
    /// silently dropping the spend. Value: (reservation, expired_at).
    expired_reservations: HashMap<String, (Reservation, u64)>,
    seq: u64,
    /// Cross-process refresh state (file-backed stores only).
    file_stamp: Option<FileStamp>,
    file_hash: Option<String>,
    last_hash_check: Option<Instant>,
    /// Set when the shared file could not be reloaded; auth fails
    /// closed while this is set (never decide from stale state).
    load_error: Option<String>,
    save_seq: u64,
    /// Local mutation that stuck in memory but failed to persist
    /// (e.g. revoke during a disk error). Refresh must not discard
    /// it; auth fails closed until a save succeeds.
    dirty: bool,
    /// Settled usage not yet persisted (group commit), with local
    /// sequence numbers so a flush clears exactly what it wrote.
    /// Re-applied onto reloaded state by refresh; cleared by any
    /// successful save whose snapshot included them.
    pending: VecDeque<(u64, UsageEvent)>,
    pending_seq: u64,
    last_settle_persist: Option<Instant>,
    /// A group-commit flush is writing outside the inner lock;
    /// refresh skips reloading meanwhile (the in-memory state is
    /// the flush snapshot plus newer settles, and the file lock
    /// the flush holds blocks cooperating writers anyway).
    settle_persist_in_progress: bool,
    /// Completed file writes (tests/doctor: proves coalescing).
    persist_writes: u64,
    flusher_started: bool,
}

#[derive(Serialize, Deserialize)]
struct FileData {
    version: u32,
    #[serde(default)]
    teams: Vec<Team>,
    #[serde(default)]
    keys: Vec<VirtualKeyRecord>,
    #[serde(default)]
    events: Vec<UsageEvent>,
}

/// Thread-safe store. `path: None` = in-memory only (tests); with a
/// path, mutations auto-persist to that JSON file (0600 on Unix).
pub struct VirtualKeyStore {
    inner: std::sync::Arc<Mutex<Inner>>,
    path: Option<PathBuf>,
    reservation_ttl_secs: u64,
}

pub fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn os_random(buf: &mut [u8]) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::io::Read;
        std::fs::File::open("/dev/urandom")
            .and_then(|mut f| f.read_exact(buf))
            .map_err(|e| format!("virtual keys: OS randomness failed: {e}"))
    }
    #[cfg(windows)]
    {
        // BCryptGenRandom, system-preferred RNG; fail closed.
        #[link(name = "bcrypt")]
        extern "system" {
            fn BCryptGenRandom(alg: *mut std::ffi::c_void, buf: *mut u8, len: u32, flags: u32) -> i32;
        }
        let status = unsafe {
            BCryptGenRandom(std::ptr::null_mut(), buf.as_mut_ptr(), buf.len() as u32, 0x0000_0002)
        };
        if status != 0 {
            return Err(format!("virtual keys: BCryptGenRandom failed: {status:#x}"));
        }
        Ok(())
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = buf;
        Err("virtual keys: no OS randomness source on this platform".into())
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for i in 0..a.len() {
        diff |= a[i] ^ b[i];
    }
    diff == 0
}

fn valid_label(s: &str) -> Result<String, String> {
    let s = s.trim();
    if s.is_empty() || s.chars().count() > MAX_LABEL_CHARS || s.chars().any(|c| c.is_control()) {
        return Err("virtual keys: label must be 1..=128 non-control chars".into());
    }
    Ok(s.to_string())
}

fn valid_team_id(s: &str) -> Result<String, String> {
    let ok = !s.is_empty()
        && s.len() <= 64
        && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'));
    if ok { Ok(s.to_string()) } else { Err("virtual keys: team id must be [A-Za-z0-9_-]{1,64}".into()) }
}

fn valid_models(models: &[String]) -> Result<Vec<String>, String> {
    if models.len() > MAX_MODELS {
        return Err("virtual keys: too many allowed models".into());
    }
    let mut out = Vec::new();
    for m in models {
        let m = m.trim();
        if m.is_empty() || m.len() > 128 || m.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err("virtual keys: invalid model name in allowlist".into());
        }
        if !out.iter().any(|x: &String| x == m) {
            out.push(m.to_string());
        }
    }
    Ok(out)
}

/// Empty allowlist or `*` = all; trailing `*` = prefix match.
pub fn model_allowed(models: &[String], model: &str) -> bool {
    models.is_empty()
        || models.iter().any(|m| {
            m == "*"
                || m == model
                || m.strip_suffix('*').is_some_and(|p| !p.is_empty() && model.starts_with(p))
        })
}

struct Sums {
    budget_cost: u64,
    minute_reqs: u64,
    minute_tokens: u64,
    /// (ts, cost) settled+reserved inside the budget window, for
    /// exact reset-time computation.
    budget_entries: Vec<(u64, u64)>,
    minute_entries: Vec<(u64, u64)>, // (ts, tokens); reqs count 1 each via separate list
    minute_req_ts: Vec<u64>,
}

impl Inner {
    fn sums(&self, scope: Scope, id: &str, window_secs: u64, now: u64) -> Sums {
        let in_scope = |key_id: &str, team: &Option<String>| match scope {
            Scope::Key => key_id == id,
            Scope::Team => team.as_deref() == Some(id),
        };
        let in_budget = |ts: u64| window_secs == 0 || ts.saturating_add(window_secs) > now;
        let mut s = Sums {
            budget_cost: 0, minute_reqs: 0, minute_tokens: 0,
            budget_entries: Vec::new(), minute_entries: Vec::new(), minute_req_ts: Vec::new(),
        };
        for e in &self.events {
            if !in_scope(&e.key_id, &e.team) {
                continue;
            }
            if in_budget(e.ts) {
                let c = e.cost_micros.unwrap_or(0);
                s.budget_cost = s.budget_cost.saturating_add(c);
                s.budget_entries.push((e.ts, c));
            }
            if e.ts.saturating_add(MINUTE) > now {
                s.minute_reqs += 1;
                s.minute_tokens = s.minute_tokens.saturating_add(e.tokens);
                s.minute_entries.push((e.ts, e.tokens));
                s.minute_req_ts.push(e.ts);
            }
        }
        for r in self.reservations.values() {
            if !in_scope(&r.key_id, &r.team) {
                continue;
            }
            // An active reservation always counts against the $
            // budget (it will settle); RPM/TPM count it only while
            // it is inside the minute window.
            let c = r.est_cost_micros.unwrap_or(0);
            s.budget_cost = s.budget_cost.saturating_add(c);
            s.budget_entries.push((r.created_at, c));
            if r.created_at.saturating_add(MINUTE) > now {
                s.minute_reqs += 1;
                s.minute_tokens = s.minute_tokens.saturating_add(r.est_tokens);
                s.minute_entries.push((r.created_at, r.est_tokens));
                s.minute_req_ts.push(r.created_at);
            }
        }
        s
    }

    /// Move reservations older than `ttl_secs` to tombstones so
    /// they stop counting against budgets. `ttl_secs == 0` disables
    /// expiry. Returns how many expired in this sweep. Tombstones
    /// older than the TTL (or beyond the cap, oldest first) are
    /// dropped; settling one of those is then unknown-reservation.
    fn expire_reservations(&mut self, now: u64, ttl_secs: u64) -> usize {
        if ttl_secs == 0 {
            return 0;
        }
        let stale: Vec<String> = self
            .reservations
            .iter()
            .filter(|(_, r)| r.created_at.saturating_add(ttl_secs) <= now)
            .map(|(id, _)| id.clone())
            .collect();
        let count = stale.len();
        for id in stale {
            if let Some(r) = self.reservations.remove(&id) {
                self.expired_reservations.insert(id, (r, now));
            }
        }
        self.expired_reservations
            .retain(|_, (_, expired_at)| expired_at.saturating_add(ttl_secs) > now);
        while self.expired_reservations.len() > MAX_RESERVATION_TOMBSTONES {
            let oldest = self
                .expired_reservations
                .iter()
                .min_by_key(|(_, (_, at))| *at)
                .map(|(id, _)| id.clone());
            match oldest {
                Some(id) => {
                    self.expired_reservations.remove(&id);
                }
                None => break,
            }
        }
        count
    }

    /// Drop settled events outside every configured window. A
    /// lifetime budget (window 0) keeps its scope's events.
    fn prune(&mut self, now: u64) {
        let mut max_window = MINUTE;
        let mut lifetime_keys: Vec<String> = Vec::new();
        let mut lifetime_teams: Vec<String> = Vec::new();
        for k in self.keys.values() {
            if k.limits.budget_micros.is_some() {
                if k.limits.window_secs == 0 { lifetime_keys.push(k.id.clone()); }
                max_window = max_window.max(k.limits.window_secs);
            }
        }
        for t in self.teams.values() {
            if t.limits.budget_micros.is_some() {
                if t.limits.window_secs == 0 { lifetime_teams.push(t.id.clone()); }
                max_window = max_window.max(t.limits.window_secs);
            }
        }
        self.events.retain(|e| {
            e.ts.saturating_add(max_window) > now
                || lifetime_keys.contains(&e.key_id)
                || e.team.as_ref().is_some_and(|t| lifetime_teams.contains(t))
        });
        if self.events.len() > MAX_EVENTS {
            // Never silently drop settled spend to fit the cap: that
            // resets budgets (lifetime ones included) under volume.
            // Compact events older than the minute window per
            // key+team into one aggregate at the newest merged
            // timestamp (conservative: spend stays in-window at
            // least as long, never less). Recent events keep their
            // exact timestamps for RPM/TPM reset arithmetic.
            let mut aggregates: std::collections::HashMap<(String, Option<String>), UsageEvent> =
                std::collections::HashMap::new();
            let mut kept: VecDeque<UsageEvent> = VecDeque::new();
            for e in self.events.drain(..) {
                if e.ts.saturating_add(MINUTE) > now {
                    kept.push_back(e);
                    continue;
                }
                let key = (e.key_id.clone(), e.team.clone());
                match aggregates.get_mut(&key) {
                    Some(agg) => {
                        agg.ts = agg.ts.max(e.ts);
                        agg.cost_micros = match (agg.cost_micros, e.cost_micros) {
                            (Some(a), Some(b)) => Some(a.saturating_add(b)),
                            (Some(a), None) => Some(a),
                            (None, b) => b,
                        };
                        agg.tokens = agg.tokens.saturating_add(e.tokens);
                    }
                    None => {
                        aggregates.insert(key, e);
                    }
                }
            }
            let mut compacted: Vec<UsageEvent> = aggregates.into_values().collect();
            compacted.sort_by_key(|e| e.ts);
            self.events = compacted.into();
            self.events.extend(kept);
        }
        // Still over the cap only with >MAX distinct scopes or a
        // minute-window flood; drop oldest non-lifetime events
        // first, lifetime aggregates last (budget correctness wins
        // over the soft cap for lifetime scopes).
        while self.events.len() > MAX_EVENTS {
            let pos = self.events.iter().position(|e| {
                !lifetime_keys.contains(&e.key_id)
                    && !e.team.as_ref().is_some_and(|t| lifetime_teams.contains(t))
            });
            match pos {
                Some(pos) => {
                    self.events.remove(pos);
                }
                None => break,
            }
        }
    }

    fn file_data(&self) -> FileData {
        let mut teams: Vec<Team> = self.teams.values().cloned().collect();
        teams.sort_by(|a, b| a.id.cmp(&b.id));
        let mut keys: Vec<VirtualKeyRecord> = self.keys.values().cloned().collect();
        keys.sort_by(|a, b| a.id.cmp(&b.id));
        FileData {
            version: KEYS_FILE_VERSION, teams, keys,
            events: self.events.iter().cloned().collect(),
        }
    }
}

/// When enough of `entries` (ts, amount) rolls out of a window of
/// `window` secs to free `need` — exact reset time. `None` for a
/// lifetime window or when reservations (unknown settle time) are
/// what blocks.
fn reset_at(entries: &[(u64, u64)], window: u64, need: u64, now: u64) -> Option<u64> {
    if window == 0 || need == 0 {
        return None;
    }
    let mut sorted: Vec<(u64, u64)> = entries.to_vec();
    sorted.sort_by_key(|e| e.0);
    let mut freed = 0u64;
    for (ts, amount) in sorted {
        freed = freed.saturating_add(amount);
        if freed >= need {
            let at = ts.saturating_add(window);
            return Some(at.max(now.saturating_add(1)));
        }
    }
    None
}

/// Cross-process mutation lock; removing the lock file on drop
/// releases it. A crashed holder leaves the file behind, broken as
/// stale after [`STALE_LOCK_AFTER`].
struct FileLockGuard {
    path: PathBuf,
}

impl Drop for FileLockGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Cross-process refresh (see module docs). Caller holds the
/// inner mutex; the file itself is replaced by atomic rename,
/// so reading it needs no cross-process lock.
fn refresh_locked_at(path: &Path, inner: &mut Inner) -> Result<bool, String> {
    if inner.settle_persist_in_progress {
        // Decide from memory: it is the flush snapshot (already
        // refreshed) plus newer settles, and no cooperating
        // process can write while the flush holds the file lock.
        return Ok(false);
    }
    if inner.dirty {
        return Err(
            "virtual keys: unsaved local changes (a previous save                  failed); refusing to reload over them"
                .into(),
        );
    }
    let stamp = match file_stamp(path) {
        Ok(stamp) => stamp,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if inner.file_hash.is_some() {
                // The file existed and is gone: deciding from
                // memory could honour a key another process
                // revoked-and-deleted. Fail closed.
                let msg = format!(
                    "virtual keys: {} disappeared; refusing to decide                          from stale state",
                    path.display()
                );
                inner.load_error = Some(msg.clone());
                return Err(msg);
            }
            return Ok(false); // not created yet (by anyone)
        }
        Err(e) => {
            let msg = format!("virtual keys: cannot stat {}: {e}", path.display());
            inner.load_error = Some(msg.clone());
            return Err(msg);
        }
    };
    let hash_due = inner
        .last_hash_check
        .map(|t| t.elapsed() >= HASH_RECHECK_INTERVAL)
        .unwrap_or(true);
    if inner.file_stamp == Some(stamp) && !hash_due && inner.load_error.is_none() {
        return Ok(false);
    }
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) => {
            let msg = format!("virtual keys: cannot read {}: {e}", path.display());
            inner.load_error = Some(msg.clone());
            return Err(msg);
        }
    };
    inner.last_hash_check = Some(Instant::now());
    let hash = sha256_hex(text.as_bytes());
    if inner.file_hash.as_deref() == Some(hash.as_str()) {
        inner.file_stamp = Some(stamp);
        inner.load_error = None;
        return Ok(false);
    }
    let data: FileData = serde_json::from_str(&text).map_err(|e| {
        let msg = format!("virtual keys: corrupt {}: {e}", path.display());
        inner.load_error = Some(msg.clone());
        msg
    })?;
    if data.version != KEYS_FILE_VERSION {
        let msg = format!(
            "virtual keys: unsupported file version {}",
            data.version
        );
        inner.load_error = Some(msg.clone());
        return Err(msg);
    }
    // Build the replacement fully before swapping, so a bad
    // file never leaves half-applied state. Reservations and
    // the reservation sequence are process-local and survive.
    let mut teams: HashMap<String, Team> = HashMap::new();
    for t in data.teams {
        if teams.insert(t.id.clone(), t).is_some() {
            let msg = "virtual keys: duplicate team id in file".to_string();
            inner.load_error = Some(msg.clone());
            return Err(msg);
        }
    }
    let mut keys: HashMap<String, VirtualKeyRecord> = HashMap::new();
    let mut by_hash: HashMap<String, String> = HashMap::new();
    for k in data.keys {
        if by_hash.insert(k.hash_hex.clone(), k.id.clone()).is_some()
            || keys.insert(k.id.clone(), k).is_some()
        {
            let msg = "virtual keys: duplicate key id/hash in file".to_string();
            inner.load_error = Some(msg.clone());
            return Err(msg);
        }
    }
    inner.teams = teams;
    inner.keys = keys;
    inner.by_hash = by_hash;
    inner.events = data.events.into();
    // Group-committed settles not yet on disk survive the reload:
    // another process's write must not erase local usage.
    for (_, event) in &inner.pending {
        inner.events.push_back(event.clone());
    }
    inner.file_stamp = Some(stamp);
    inner.file_hash = Some(hash);
    inner.load_error = None;
    Ok(true)
}

/// Atomic file replace: per-process tmp created 0600 (Unix),
/// fsync, rename, parent-dir fsync (Unix, best effort). Every
/// fallible step is before the rename, so an `Err` guarantees the
/// old file is untouched (callers may safely keep pending state).
/// Caller holds the file lock so tmp names cannot collide across
/// processes; pid+sequence also avoids a crashed predecessor's tmp.
fn write_atomic(path: &Path, text: &str, save_seq: u64) -> Result<(), String> {
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("virtual keys: cannot create {}: {e}", dir.display()))?;
    }
    let tmp = PathBuf::from(format!(
        "{}.tmp-{}-{}",
        path.display(),
        std::process::id(),
        save_seq
    ));
    let write_tmp = |tmp: &Path| -> Result<(), String> {
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            opts.mode(0o600);
        }
        let mut f = opts.open(tmp)
            .map_err(|e| format!("virtual keys: cannot write {}: {e}", tmp.display()))?;
        f.write_all(text.as_bytes())
            .and_then(|()| f.sync_all())
            .map_err(|e| format!("virtual keys: write failed: {e}"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(tmp, std::fs::Permissions::from_mode(0o600))
                .map_err(|e| format!("virtual keys: chmod 0600 failed: {e}"))?;
        }
        Ok(())
    };
    if let Err(e) = write_tmp(&tmp) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("virtual keys: rename failed: {e}"));
    }
    #[cfg(unix)]
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        if let Ok(dir_file) = std::fs::File::open(dir) {
            let _ = dir_file.sync_all();
        }
    }
    Ok(())
}

/// Cross-process mutation lock (`<keys>.lock`); see
/// [`VirtualKeyStore::acquire_file_lock`].
fn acquire_file_lock_at(path: &Path) -> Result<FileLockGuard, String> {
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).map_err(|e| {
            format!("virtual keys: cannot create {}: {e}", dir.display())
        })?;
    }
    let lock_path = PathBuf::from(format!("{}.lock", path.display()));
    let deadline = Instant::now() + LOCK_WAIT;
    loop {
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            opts.mode(0o600);
        }
        match opts.open(&lock_path) {
            Ok(mut f) => {
                let _ = writeln!(f, "{}", std::process::id());
                return Ok(FileLockGuard { path: lock_path });
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                let stale = std::fs::metadata(&lock_path)
                    .and_then(|m| m.modified())
                    .map(|t| {
                        t.elapsed().map(|age| age > STALE_LOCK_AFTER)
                            .unwrap_or(false)
                    })
                    .unwrap_or(false);
                if stale {
                    let _ = std::fs::remove_file(&lock_path);
                    continue;
                }
                if Instant::now() >= deadline {
                    return Err(format!(
                        "virtual keys: timed out waiting for the \
                         key-store lock {} (another gateway process \
                         is writing)",
                        lock_path.display()
                    ));
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(e) => {
                return Err(format!(
                    "virtual keys: cannot create lock {}: {e}",
                    lock_path.display()
                ))
            }
        }
    }
}

/// Group-commit flush of pending settled usage: reload-merge under
/// the file lock (never clobber another process's revoke), snapshot,
/// then rewrite+fsync *outside* the inner lock so auth/settle do
/// not queue behind the disk. Returns whether a write happened.
fn persist_pending_shared(
    inner_mutex: &Mutex<Inner>,
    path: &Path,
) -> Result<bool, String> {
    let _guard = acquire_file_lock_at(path)?;
    let (text, upto, save_seq) = {
        let mut inner = inner_mutex.lock().unwrap_or_else(|p| p.into_inner());
        if inner.pending.is_empty() && !inner.dirty {
            return Ok(false);
        }
        if !inner.dirty {
            // Reload first (pending re-applied by refresh): writing
            // stale state would resurrect a revoked key. With an
            // unsaved local mutation, preserving it wins.
            refresh_locked_at(path, &mut inner)?;
            if inner.pending.is_empty() && !inner.dirty {
                return Ok(false);
            }
        }
        let text = serde_json::to_string_pretty(&inner.file_data())
            .map_err(|e| format!("virtual keys: serialize failed: {e}"))?;
        inner.save_seq = inner.save_seq.wrapping_add(1);
        inner.settle_persist_in_progress = true;
        (text, inner.pending_seq, inner.save_seq)
    };
    let result = write_atomic(path, &text, save_seq);
    let mut inner = inner_mutex.lock().unwrap_or_else(|p| p.into_inner());
    inner.settle_persist_in_progress = false;
    match result {
        Ok(()) => {
            inner.pending.retain(|(seq, _)| *seq > upto);
            inner.file_stamp = file_stamp(path).ok();
            inner.file_hash = Some(sha256_hex(text.as_bytes()));
            inner.last_hash_check = Some(Instant::now());
            inner.load_error = None;
            inner.dirty = false;
            inner.last_settle_persist = Some(Instant::now());
            inner.persist_writes += 1;
            Ok(true)
        }
        Err(e) => Err(e),
    }
}

impl VirtualKeyStore {
    pub fn in_memory() -> Self {
        Self { inner: std::sync::Arc::new(Mutex::new(Inner::default())), path: None, reservation_ttl_secs: DEFAULT_RESERVATION_TTL_SECS }
    }

    /// Load from `path` (missing file = empty store bound to it).
    /// A corrupt/foreign file is an error — never silently reset,
    /// which would resurrect revoked keys and erase budgets.
    pub fn load(path: &Path) -> Result<Self, String> {
        let store = Self { inner: std::sync::Arc::new(Mutex::new(Inner::default())), path: Some(path.to_path_buf()), reservation_ttl_secs: DEFAULT_RESERVATION_TTL_SECS };
        if let Ok(meta) = std::fs::metadata(path) {
            if meta.len() > MAX_KEYS_FILE_BYTES {
                return Err(format!(
                    "virtual keys: file too large ({} bytes, cap {MAX_KEYS_FILE_BYTES})",
                    meta.len()
                ));
            }
        }
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(store),
            Err(e) => return Err(format!("virtual keys: cannot read {}: {e}", path.display())),
        };
        let data: FileData = serde_json::from_str(&text)
            .map_err(|e| format!("virtual keys: corrupt {}: {e}", path.display()))?;
        if data.version != KEYS_FILE_VERSION {
            return Err(format!("virtual keys: unsupported file version {}", data.version));
        }
        {
            let mut inner = store.lock();
            inner.file_stamp = file_stamp(path).ok();
            inner.file_hash = Some(sha256_hex(text.as_bytes()));
            inner.last_hash_check = Some(Instant::now());
            for t in data.teams {
                if inner.teams.insert(t.id.clone(), t).is_some() {
                    return Err("virtual keys: duplicate team id in file".into());
                }
            }
            for k in data.keys {
                if inner.by_hash.insert(k.hash_hex.clone(), k.id.clone()).is_some()
                    || inner.keys.insert(k.id.clone(), k).is_some()
                {
                    return Err("virtual keys: duplicate key id/hash in file".into());
                }
            }
            inner.events = data.events.into();
        }
        Ok(store)
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The backing file, if any.
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// Set the reservation TTL (clamped to
    /// [`MAX_RESERVATION_TTL_SECS`]; `0` disables expiry, restoring
    /// the pre-wave-13 count-until-settled behaviour).
    pub fn with_reservation_ttl_secs(mut self, ttl_secs: u64) -> Self {
        self.reservation_ttl_secs = ttl_secs.min(MAX_RESERVATION_TTL_SECS);
        self
    }

    pub fn reservation_ttl_secs(&self) -> u64 {
        self.reservation_ttl_secs
    }

    /// Expire stale reservations now; returns how many stopped
    /// counting against budgets. Called internally on authorize /
    /// settle / usage snapshot; public so operators (and the
    /// monitor wiring) can sweep and record the count.
    pub fn expire_reservations(&self, now: u64) -> usize {
        self.lock().expire_reservations(now, self.reservation_ttl_secs)
    }

    /// Reservations currently counting against budgets.
    pub fn active_reservation_count(&self) -> usize {
        self.lock().reservations.len()
    }

    /// Reload the shared file if another process changed it.
    /// Returns whether state was replaced. Auth decisions call this
    /// internally; it is public for operators/tests that want to
    /// force the check. A corrupt/deleted-after-existing file is an
    /// error and poisons auth (fail closed) until it reloads clean.
    pub fn reload_if_changed(&self) -> Result<bool, String> {
        let mut inner = self.lock();
        self.refresh_locked(&mut inner)
    }

    /// Cross-process refresh (see module docs).
    fn refresh_locked(&self, inner: &mut Inner) -> Result<bool, String> {
        let Some(path) = &self.path else { return Ok(false) };
        refresh_locked_at(path, inner)
    }

    /// Refresh, mapping failure to the fail-closed auth denial.
    /// The denial message never carries the file path.
    fn refresh_for_auth(&self, inner: &mut Inner) -> Result<(), Denial> {
        self.refresh_locked(inner).map(|_| ()).map_err(|_| {
            Denial::new(
                503,
                "key_store_unavailable",
                "virtual key store is unavailable",
            )
        })
    }

    /// Acquire the cross-process mutation lock (`<keys>.lock`).
    /// In-memory stores get a no-op guard. The lock is held only
    /// for reload+mutate+save; auth reads never take it.
    fn acquire_file_lock(&self) -> Result<Option<FileLockGuard>, String> {
        let Some(path) = &self.path else { return Ok(None) };
        acquire_file_lock_at(path).map(Some)
    }

    /// Atomic persist: per-process tmp file created 0600 (Unix),
    /// fsync, rename, final chmod 0600, parent-dir fsync (Unix,
    /// best effort). On Windows the file inherits the data dir's
    /// ACL (honest limit, same as companion-auth). Caller holds
    /// the file lock (mutations) so the tmp name cannot collide
    /// with another process; the pid+sequence name also keeps a
    /// crashed predecessor's tmp from being mistaken for ours.
    fn save_locked(&self, inner: &mut Inner) -> Result<(), String> {
        let Some(path) = &self.path else { return Ok(()) };
        let text = serde_json::to_string_pretty(&inner.file_data())
            .map_err(|e| format!("virtual keys: serialize failed: {e}"))?;
        inner.save_seq = inner.save_seq.wrapping_add(1);
        write_atomic(path, &text, inner.save_seq)?;
        inner.file_stamp = file_stamp(path).ok();
        inner.file_hash = Some(sha256_hex(text.as_bytes()));
        inner.last_hash_check = Some(Instant::now());
        inner.load_error = None;
        inner.dirty = false;
        // The snapshot included any group-committed settles.
        inner.pending.clear();
        inner.last_settle_persist = Some(Instant::now());
        inner.persist_writes += 1;
        Ok(())
    }

    /// Durability barrier for group-committed settled usage:
    /// persist everything pending now (shutdown, tests, handing
    /// the file to another process). No-op in memory.
    pub fn flush_settled(&self) -> Result<(), String> {
        let Some(path) = &self.path else { return Ok(()) };
        loop {
            if !persist_pending_shared(&self.inner, path)? {
                return Ok(());
            }
            if self.lock().pending.is_empty() {
                return Ok(());
            }
        }
    }

    /// Completed file writes (tests/doctor: proves group-commit
    /// coalescing — far fewer than settles under load).
    pub fn persist_write_count(&self) -> u64 {
        self.lock().persist_writes
    }

    /// Settled events waiting for the next group commit.
    pub fn pending_settled_count(&self) -> usize {
        self.lock().pending.len()
    }

    /// Start the background tail flusher once (file-backed only):
    /// when traffic stops inside a group-commit interval, pending
    /// usage still reaches disk within ~interval. Exits when the
    /// store is dropped (weak reference).
    fn ensure_flusher(&self, inner: &mut Inner) {
        let Some(path) = &self.path else { return };
        if inner.flusher_started {
            return;
        }
        inner.flusher_started = true;
        let weak = std::sync::Arc::downgrade(&self.inner);
        let path = path.clone();
        std::thread::spawn(move || loop {
            std::thread::sleep(Duration::from_millis(50));
            let Some(inner_mutex) = weak.upgrade() else { return };
            let due = {
                let inner = inner_mutex.lock().unwrap_or_else(|p| p.into_inner());
                !inner.pending.is_empty()
                    && !inner.settle_persist_in_progress
                    && inner
                        .last_settle_persist
                        .map(|t| t.elapsed() >= settle_sync_interval())
                        .unwrap_or(true)
            };
            if due {
                let _ = persist_pending_shared(&inner_mutex, &path);
            }
        });
    }

    pub fn save(&self) -> Result<(), String> {
        let _guard = self.acquire_file_lock()?;
        let mut inner = self.lock();
        if !inner.dirty {
            // Reload first: persisting stale state would clobber
            // another process's revocation. (With unsaved local
            // changes, preserving them — e.g. a revoke whose save
            // failed — wins over the reload.)
            self.refresh_locked(&mut inner)?;
        }
        self.save_locked(&mut inner)
    }

    // -- Teams / key CRUD (master/console only; caller gates) ------

    pub fn create_team(&self, id: &str, label: &str, limits: Limits) -> Result<Team, String> {
        let team = Team { id: valid_team_id(id)?, label: valid_label(label)?, limits, disabled: false };
        limits.validate()?;
        let _guard = self.acquire_file_lock()?;
        let mut inner = self.lock();
        self.refresh_locked(&mut inner)?;
        if inner.teams.contains_key(&team.id) {
            return Err(format!("virtual keys: team '{}' already exists", team.id));
        }
        inner.teams.insert(team.id.clone(), team.clone());
        if let Err(e) = self.save_locked(&mut inner) {
            inner.teams.remove(&team.id);
            return Err(e);
        }
        Ok(team)
    }

    pub fn set_team_disabled(&self, id: &str, disabled: bool) -> Result<(), String> {
        let _guard = self.acquire_file_lock()?;
        let mut inner = self.lock();
        self.refresh_locked(&mut inner)?;
        let t = inner.teams.get_mut(id).ok_or("virtual keys: unknown team")?;
        t.disabled = disabled;
        match self.save_locked(&mut inner) {
            Ok(()) => Ok(()),
            Err(e) => {
                inner.dirty = true;
                Err(e)
            }
        }
    }

    pub fn list_teams(&self) -> Vec<Team> {
        let mut inner = self.lock();
        // Best-effort cross-process freshness for display; auth
        // paths fail closed on refresh errors, listing does not.
        let _ = self.refresh_locked(&mut inner);
        let mut v: Vec<Team> = inner.teams.values().cloned().collect();
        v.sort_by(|a, b| a.id.cmp(&b.id));
        v
    }

    /// Issue a key. The raw key exists only in the return value.
    pub fn create_key(&self, spec: KeySpec, now: u64) -> Result<CreatedKey, String> {
        let _guard = self.acquire_file_lock()?;
        self.create_key_locked(spec, now)
    }

    /// [`Self::create_key`] with the cross-process lock held.
    fn create_key_locked(&self, spec: KeySpec, now: u64) -> Result<CreatedKey, String> {
        let label = valid_label(&spec.label)?;
        let models = valid_models(&spec.models)?;
        spec.limits.validate()?;
        if let Some(exp) = spec.expires_at {
            if exp <= now {
                return Err("virtual keys: expires_at must be in the future".into());
            }
        }
        let mut raw_bytes = [0u8; KEY_BYTES];
        os_random(&mut raw_bytes)?;
        let raw_key = format!("{KEY_PREFIX}{}", hex(&raw_bytes));
        let mut id_bytes = [0u8; 8];
        os_random(&mut id_bytes)?;
        let record = VirtualKeyRecord {
            id: format!("vk_{}", hex(&id_bytes)),
            hash_hex: sha256_hex(raw_key.as_bytes()),
            hint: format!("{KEY_PREFIX}…{}", &raw_key[raw_key.len() - 4..]),
            label,
            team: spec.team.clone(),
            models,
            limits: spec.limits,
            created_at: now,
            expires_at: spec.expires_at,
            revoked_at: None,
            disabled: false,
            can_override: spec.can_override,
        };
        let mut inner = self.lock();
        self.refresh_locked(&mut inner)?;
        if let Some(team) = &record.team {
            if !inner.teams.contains_key(team) {
                return Err(format!("virtual keys: unknown team '{team}'"));
            }
        }
        if inner.keys.contains_key(&record.id) || inner.by_hash.contains_key(&record.hash_hex) {
            return Err("virtual keys: id/hash collision, retry".into());
        }
        let created = CreatedKey {
            id: record.id.clone(), raw_key, hint: record.hint.clone(),
            team: record.team.clone(), expires_at: record.expires_at,
        };
        inner.by_hash.insert(record.hash_hex.clone(), record.id.clone());
        inner.keys.insert(record.id.clone(), record);
        if let Err(e) = self.save_locked(&mut inner) {
            // Never hand out a key that would vanish on restart.
            if let Some(r) = inner.keys.remove(&created.id) {
                inner.by_hash.remove(&r.hash_hex);
            }
            return Err(e);
        }
        Ok(created)
    }

    /// Issue a replacement with the same spec; the old key expires
    /// after `grace_secs` (0 = revoke immediately).
    pub fn rotate_key(&self, id: &str, grace_secs: u64, now: u64) -> Result<CreatedKey, String> {
        let _guard = self.acquire_file_lock()?;
        let spec = {
            let mut inner = self.lock();
            self.refresh_locked(&mut inner)?;
            let r = inner.keys.get(id).ok_or("virtual keys: unknown key id")?;
            if r.revoked_at.is_some() {
                return Err("virtual keys: cannot rotate a revoked key".into());
            }
            if r.disabled {
                return Err("virtual keys: cannot rotate a disabled key".into());
            }
            if r.expires_at.is_some_and(|e| e <= now) {
                return Err("virtual keys: cannot rotate an expired key".into());
            }
            KeySpec {
                label: r.label.clone(), team: r.team.clone(), models: r.models.clone(),
                limits: r.limits, expires_at: r.expires_at,
                can_override: r.can_override,
            }
        };
        let created = self.create_key_locked(spec, now)?;
        let mut inner = self.lock();
        if let Some(old) = inner.keys.get_mut(id) {
            if grace_secs == 0 {
                old.revoked_at = Some(now);
            } else {
                let grace_end = now.saturating_add(grace_secs);
                old.expires_at = Some(old.expires_at.map_or(grace_end, |e| e.min(grace_end)));
            }
        }
        // The new key is already persisted; a save failure here is
        // reported but the old key stays curtailed in memory.
        if let Err(e) = self.save_locked(&mut inner) {
            inner.dirty = true;
            return Err(e);
        }
        Ok(created)
    }

    pub fn revoke_key(&self, id: &str, now: u64) -> Result<(), String> {
        let _guard = self.acquire_file_lock()?;
        let mut inner = self.lock();
        self.refresh_locked(&mut inner)?;
        let r = inner.keys.get_mut(id).ok_or("virtual keys: unknown key id")?;
        if r.revoked_at.is_none() {
            r.revoked_at = Some(now);
        }
        // Revocation sticks in memory even if persisting fails
        // (and then blocks reload-over-it via `dirty`).
        match self.save_locked(&mut inner) {
            Ok(()) => Ok(()),
            Err(e) => {
                inner.dirty = true;
                Err(e)
            }
        }
    }

    pub fn set_key_disabled(&self, id: &str, disabled: bool) -> Result<(), String> {
        let _guard = self.acquire_file_lock()?;
        let mut inner = self.lock();
        self.refresh_locked(&mut inner)?;
        let r = inner.keys.get_mut(id).ok_or("virtual keys: unknown key id")?;
        r.disabled = disabled;
        match self.save_locked(&mut inner) {
            Ok(()) => Ok(()),
            Err(e) => {
                inner.dirty = true;
                Err(e)
            }
        }
    }

    pub fn list_keys(&self) -> Vec<KeySummary> {
        let mut inner = self.lock();
        let _ = self.refresh_locked(&mut inner);
        let mut v: Vec<KeySummary> = inner.keys.values().map(KeySummary::from).collect();
        v.sort_by(|a, b| a.id.cmp(&b.id));
        v
    }

    // -- Auth decision ----------------------------------------------

    fn resolve<'a>(&self, inner: &'a Inner, raw_key: &str, now: u64) -> Result<&'a VirtualKeyRecord, Denial> {
        let raw = raw_key.trim();
        if !raw.starts_with(KEY_PREFIX) || raw.len() < KEY_PREFIX.len() + 16 {
            return Err(Denial::new(401, "invalid_api_key", "invalid virtual key"));
        }
        let hash = sha256_hex(raw.as_bytes());
        let record = inner.by_hash.get(&hash)
            .and_then(|id| inner.keys.get(id))
            .filter(|r| ct_eq(r.hash_hex.as_bytes(), hash.as_bytes()))
            .ok_or_else(|| Denial::new(401, "invalid_api_key", "invalid virtual key"))?;
        if record.revoked_at.is_some() {
            return Err(Denial::new(401, "key_revoked", "virtual key has been revoked"));
        }
        if record.disabled {
            return Err(Denial::new(403, "key_disabled", "virtual key is disabled"));
        }
        if record.expires_at.is_some_and(|e| now >= e) {
            return Err(Denial::new(401, "key_expired", "virtual key has expired"));
        }
        if let Some(team_id) = &record.team {
            match inner.teams.get(team_id) {
                Some(t) if t.disabled => {
                    return Err(Denial::new(403, "team_disabled", "the key's team is disabled"));
                }
                Some(_) => {}
                // Team deleted out from under the key: fail closed.
                None => return Err(Denial::new(403, "team_missing", "the key's team no longer exists")),
            }
        }
        Ok(record)
    }

    /// Authenticate without reserving (model-list filtering etc.).
    pub fn authenticate(&self, raw_key: &str, now: u64) -> Result<KeyIdentity, Denial> {
        let mut inner = self.lock();
        self.refresh_for_auth(&mut inner)?;
        let r = self.resolve(&inner, raw_key, now)?;
        Ok(KeyIdentity {
            key_id: r.id.clone(), label: r.label.clone(), team: r.team.clone(),
            models: r.models.clone(), can_override: r.can_override,
        })
    }

    /// Check one scope's limits against a prospective reservation.
    /// Returns (warning, remaining_micros) on success.
    fn check_scope(
        scope: Scope, limits: &Limits, sums: &Sums,
        est_cost: Option<u64>, est_tokens: u64, now: u64,
    ) -> Result<(Option<BudgetWarning>, Option<u64>), Denial> {
        if let Some(rpm) = limits.rpm {
            if sums.minute_reqs.saturating_add(1) > rpm as u64 {
                let reset = reset_at(
                    &sums.minute_req_ts.iter().map(|ts| (*ts, 1)).collect::<Vec<_>>(),
                    MINUTE, sums.minute_reqs + 1 - rpm as u64, now);
                let mut d = Denial::new(429, "rate_limit_exceeded", "requests-per-minute limit exceeded");
                d.scope = Some(scope);
                d.reset_at = reset;
                d.retry_after_secs = reset.map(|r| r.saturating_sub(now).max(1));
                return Err(d);
            }
        }
        if let Some(tpm) = limits.tpm {
            if sums.minute_tokens.saturating_add(est_tokens) > tpm {
                let need = sums.minute_tokens.saturating_add(est_tokens) - tpm;
                let reset = reset_at(&sums.minute_entries, MINUTE, need, now);
                let mut d = Denial::new(429, "rate_limit_exceeded", "tokens-per-minute limit exceeded");
                d.scope = Some(scope);
                d.reset_at = reset;
                d.retry_after_secs = reset.map(|r| r.saturating_sub(now).max(1));
                return Err(d);
            }
        }
        let mut warning = None;
        let mut remaining = None;
        if let Some(budget) = limits.budget_micros {
            let est = match est_cost {
                Some(c) => c,
                None if limits.allow_unpriced => 0,
                None => {
                    let mut d = Denial::new(400, "cost_estimate_required",
                        "a $ budget is set but this request's cost cannot be estimated");
                    d.scope = Some(scope);
                    return Err(d);
                }
            };
            let projected = sums.budget_cost.saturating_add(est);
            if projected > budget {
                let reset = reset_at(&sums.budget_entries, limits.window_secs, projected - budget, now);
                let mut d = Denial::new(429, "quota_exceeded", "$ budget exceeded for this window");
                d.scope = Some(scope);
                d.reset_at = reset;
                d.retry_after_secs = reset.map(|r| r.saturating_sub(now).max(1));
                return Err(d);
            }
            let rem = budget - projected;
            remaining = Some(rem);
            if budget > 0 && projected.saturating_mul(100) >= budget.saturating_mul(80) {
                warning = Some(BudgetWarning {
                    scope,
                    percent_used: projected as f64 * 100.0 / budget as f64,
                    remaining_micros: rem,
                });
            }
        }
        Ok((warning, remaining))
    }

    /// Pre-call decision: authenticate, check the model allowlist,
    /// and reserve estimated cost/tokens against key **and** team.
    pub fn authorize(
        &self, raw_key: &str, model: &str,
        est_cost_micros: Option<u64>, est_tokens: u64, now: u64,
    ) -> Result<Authorized, Denial> {
        let mut inner = self.lock();
        self.refresh_for_auth(&mut inner)?;
        inner.expire_reservations(now, self.reservation_ttl_secs);
        inner.prune(now);
        let record = self.resolve(&inner, raw_key, now)?.clone();
        if !model_allowed(&record.models, model) {
            return Err(Denial::new(403, "model_not_allowed",
                "this virtual key is not allowed to use the requested model"));
        }
        let mut warnings = Vec::new();
        let mut remaining: Option<u64>;
        let key_sums = inner.sums(Scope::Key, &record.id, record.limits.window_secs, now);
        let (w, rem) = Self::check_scope(Scope::Key, &record.limits, &key_sums, est_cost_micros, est_tokens, now)?;
        if let Some(w) = w { warnings.push(w); }
        remaining = rem;
        if let Some(team_id) = &record.team {
            let team = inner.teams.get(team_id).expect("resolve checked team").clone();
            let team_sums = inner.sums(Scope::Team, team_id, team.limits.window_secs, now);
            let (w, rem) = Self::check_scope(Scope::Team, &team.limits, &team_sums, est_cost_micros, est_tokens, now)?;
            if let Some(w) = w { warnings.push(w); }
            remaining = match (remaining, rem) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
        }
        inner.seq = inner.seq.wrapping_add(1);
        // Unguessable reservation id: a predictable rsv_<now>_<seq>
        // let any key holder guess another request's reservation
        // from their own and settle/release it (budget theft /
        // exhaustion). 128 bits from the OS CSPRNG, fail closed.
        let mut id_bytes = [0u8; 16];
        if os_random(&mut id_bytes).is_err() {
            return Err(Denial::new(
                503,
                "key_store_unavailable",
                "virtual key store is unavailable",
            ));
        }
        let reservation_id = format!("rsv_{}", hex(&id_bytes));
        inner.reservations.insert(reservation_id.clone(), Reservation {
            key_id: record.id.clone(), team: record.team.clone(),
            est_cost_micros, est_tokens, created_at: now,
        });
        Ok(Authorized {
            reservation_id, key_id: record.id, label: record.label,
            team: record.team, can_override: record.can_override,
            warnings, budget_remaining_micros: remaining,
            reservation_expires_at: if self.reservation_ttl_secs == 0 {
                None
            } else {
                Some(now.saturating_add(self.reservation_ttl_secs))
            },
        })
    }

    /// Post-call: replace the reservation with actuals. An actual
    /// cost above the estimate is recorded as-is (the next request
    /// is denied); warnings fire at ≥80% including ≥100%.
    pub fn settle(
        &self, reservation_id: &str,
        actual_cost_micros: Option<u64>, actual_tokens: u64, now: u64,
    ) -> Result<SettleOutcome, String> {
        // Record in memory immediately (budgets see it at once);
        // persistence is group-committed (module docs). The flush,
        // when due, reload-merges under the file lock first, so
        // settling usage never overwrites another process's
        // revocation with stale state; if it fails the usage stays
        // pending for the next flush (the request was served).
        let (r, warnings, remaining, my_seq, due) = {
            let mut inner = self.lock();
            inner.expire_reservations(now, self.reservation_ttl_secs);
            // Settle-after-expiry still charges exactly once from
            // the tombstone; expiry frees the budget hold, it never
            // erases spend that actually happened.
            let r = inner
                .reservations
                .remove(reservation_id)
                .or_else(|| {
                    inner
                        .expired_reservations
                        .remove(reservation_id)
                        .map(|(r, _)| r)
                })
                .ok_or("virtual keys: unknown or already-settled reservation")?;
            let event = UsageEvent {
                ts: now, key_id: r.key_id.clone(), team: r.team.clone(),
                // Unknown actual cost charges the reserved estimate,
                // never 0: authorize already priced this request, and
                // a settle-time pricing gap must not erase the spend.
                cost_micros: actual_cost_micros.or(r.est_cost_micros),
                tokens: actual_tokens,
            };
            inner.events.push_back(event.clone());
            inner.pending_seq += 1;
            let my_seq = inner.pending_seq;
            inner.pending.push_back((my_seq, event));
            inner.prune(now);
            let mut warnings = Vec::new();
            let mut remaining: Option<u64> = None;
            let mut scopes: Vec<(Scope, String, Limits)> = Vec::new();
            if let Some(k) = inner.keys.get(&r.key_id) {
                scopes.push((Scope::Key, k.id.clone(), k.limits));
            }
            if let Some(team_id) = &r.team {
                if let Some(t) = inner.teams.get(team_id) {
                    scopes.push((Scope::Team, t.id.clone(), t.limits));
                }
            }
            for (scope, id, limits) in scopes {
                if let Some(budget) = limits.budget_micros {
                    let sums = inner.sums(scope, &id, limits.window_secs, now);
                    let rem = budget.saturating_sub(sums.budget_cost);
                    remaining = Some(remaining.map_or(rem, |x: u64| x.min(rem)));
                    if budget > 0 && sums.budget_cost.saturating_mul(100) >= budget.saturating_mul(80) {
                        warnings.push(BudgetWarning {
                            scope,
                            percent_used: sums.budget_cost as f64 * 100.0 / budget as f64,
                            remaining_micros: rem,
                        });
                    }
                }
            }
            self.ensure_flusher(&mut inner);
            let due = self.path.is_some()
                && !inner.settle_persist_in_progress
                && (inner.pending.len() >= SETTLE_BATCH
                    || inner
                        .last_settle_persist
                        .map(|t| t.elapsed() >= settle_sync_interval())
                        .unwrap_or(true));
            (r, warnings, remaining, my_seq, due)
        };
        let persisted = match &self.path {
            None => true,
            Some(path) if due => {
                persist_pending_shared(&self.inner, path).is_ok()
                    && self.lock().pending.iter().all(|(seq, _)| *seq > my_seq)
            }
            Some(_) => false,
        };
        Ok(SettleOutcome {
            key_id: r.key_id, team: r.team, warnings,
            budget_remaining_micros: remaining, persisted,
        })
    }

    /// Cancel a reservation without charging (pre-serve failure).
    /// Returns false for an unknown/already-settled id.
    pub fn release(&self, reservation_id: &str) -> bool {
        let mut inner = self.lock();
        inner.reservations.remove(reservation_id).is_some()
            || inner.expired_reservations.remove(reservation_id).is_some()
    }

    pub fn usage_snapshot(&self, scope: Scope, id: &str, now: u64) -> Option<UsageSnapshot> {
        let mut inner = self.lock();
        let _ = self.refresh_locked(&mut inner);
        inner.expire_reservations(now, self.reservation_ttl_secs);
        let limits = match scope {
            Scope::Key => inner.keys.get(id)?.limits,
            Scope::Team => inner.teams.get(id)?.limits,
        };
        let sums = inner.sums(scope, id, limits.window_secs, now);
        let (remaining, percent, reset) = match limits.budget_micros {
            Some(budget) => {
                let reset = if sums.budget_cost >= budget && budget > 0 {
                    reset_at(&sums.budget_entries, limits.window_secs, sums.budget_cost - budget + 1, now)
                } else { None };
                (
                    Some(budget.saturating_sub(sums.budget_cost)),
                    if budget > 0 { Some(sums.budget_cost as f64 * 100.0 / budget as f64) } else { None },
                    reset,
                )
            }
            None => (None, None, None),
        };
        Some(UsageSnapshot {
            scope, id: id.to_string(), budget_micros: limits.budget_micros,
            spent_micros: sums.budget_cost, remaining_micros: remaining,
            percent_used: percent, rpm_used: sums.minute_reqs,
            tpm_used: sums.minute_tokens, reset_at: reset,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_800_000_000;

    fn spec(models: Vec<&str>, limits: Limits) -> KeySpec {
        KeySpec {
            label: "agent-1".into(), team: None,
            models: models.into_iter().map(String::from).collect(),
            limits, expires_at: None, can_override: false,
        }
    }

    #[test]
    fn create_shows_raw_once_and_stores_only_hash() {
        let store = VirtualKeyStore::in_memory();
        let created = store.create_key(spec(vec![], Limits::default()), NOW).unwrap();
        assert!(created.raw_key.starts_with("sk-"));
        assert_eq!(created.raw_key.len(), 3 + 48);
        assert!(!format!("{created:?}").contains(&created.raw_key), "Debug must redact");
        let listed = serde_json::to_string(&store.list_keys()).unwrap();
        assert!(!listed.contains(&created.raw_key));
        assert!(listed.contains(&created.hint));
        // Hash at rest, and it is the SHA-256 of the raw key.
        let inner = store.lock();
        let record = &inner.keys[&created.id];
        assert_eq!(record.hash_hex, sha256_hex(created.raw_key.as_bytes()));
        assert!(!serde_json::to_string(&inner.file_data()).unwrap().contains(&created.raw_key));
        drop(inner);
        let id = store.authenticate(&created.raw_key, NOW).unwrap();
        assert_eq!(id.key_id, created.id);
        assert_eq!(store.authenticate("sk-deadbeefdeadbeefdeadbeef", NOW).unwrap_err().status, 401);
        assert_eq!(store.authenticate("not-a-key", NOW).unwrap_err().code, "invalid_api_key");
    }

    #[test]
    fn model_allowlist_exact_wildcard_and_empty() {
        assert!(model_allowed(&[], "anything"));
        assert!(model_allowed(&["*".into()], "anything"));
        assert!(model_allowed(&["gpt-*".into()], "gpt-5"));
        assert!(!model_allowed(&["gpt-*".into()], "claude-4"));
        assert!(!model_allowed(&["gpt-5".into()], "gpt-5-mini"));
        let store = VirtualKeyStore::in_memory();
        let k = store.create_key(spec(vec!["gpt-*"], Limits::default()), NOW).unwrap();
        let d = store.authorize(&k.raw_key, "claude-4", Some(0), 10, NOW).unwrap_err();
        assert_eq!((d.status, d.code), (403, "model_not_allowed"));
        assert!(store.authorize(&k.raw_key, "gpt-5", Some(0), 10, NOW).is_ok());
    }

    #[test]
    fn budget_reserve_settle_release_and_80pct_warning() {
        let store = VirtualKeyStore::in_memory();
        let limits = Limits { budget_micros: Some(1_000_000), window_secs: 3600, ..Default::default() };
        let k = store.create_key(spec(vec![], limits), NOW).unwrap();
        // Reserve 85% -> allowed with an 80% warning + headers.
        let a = store.authorize(&k.raw_key, "m", Some(850_000), 100, NOW).unwrap();
        assert_eq!(a.warnings.len(), 1);
        assert_eq!(a.warnings[0].scope, Scope::Key);
        assert_eq!(a.budget_remaining_micros, Some(150_000));
        assert!(a.headers().iter().any(|(n, v)| n == "x-unified-budget-warning" && v == "80%"));
        assert!(a.headers().iter().any(|(n, _)| n == "x-unified-budget-remaining"));
        // A second reservation that would exceed is denied while the
        // first is still reserved (reserve counts, not just settle).
        let d = store.authorize(&k.raw_key, "m", Some(200_000), 100, NOW).unwrap_err();
        assert_eq!((d.status, d.code, d.scope), (429, "quota_exceeded", Some(Scope::Key)));
        assert_eq!(d.reset_at, Some(NOW + 3600));
        assert_eq!(d.retry_after_secs, Some(3600));
        // Release frees the budget again.
        assert!(store.release(&a.reservation_id));
        assert!(!store.release(&a.reservation_id));
        let b = store.authorize(&k.raw_key, "m", Some(200_000), 100, NOW).unwrap();
        assert!(b.warnings.is_empty());
        // Settle with a higher actual: recorded as-is, warning fires.
        let out = store.settle(&b.reservation_id, Some(900_000), 120, NOW).unwrap();
        assert_eq!(out.budget_remaining_micros, Some(100_000));
        assert_eq!(out.warnings.len(), 1);
        assert!(store.settle(&b.reservation_id, Some(0), 0, NOW).is_err(), "double settle");
        // Window rolls off: after 3601s the spend no longer counts.
        assert!(store.authorize(&k.raw_key, "m", Some(900_000), 100, NOW + 3601).is_ok());
    }

    #[test]
    fn team_budget_caps_key_with_higher_own_budget() {
        let store = VirtualKeyStore::in_memory();
        store.create_team("alpha", "Alpha", Limits::monthly_budget(500_000)).unwrap();
        let mut s = spec(vec![], Limits::monthly_budget(10_000_000));
        s.team = Some("alpha".into());
        let k1 = store.create_key(s.clone(), NOW).unwrap();
        let k2 = store.create_key(s, NOW).unwrap();
        let a = store.authorize(&k1.raw_key, "m", Some(400_000), 10, NOW).unwrap();
        store.settle(&a.reservation_id, Some(400_000), 10, NOW).unwrap();
        // k2's own budget is ample, but the team cap blocks it.
        let d = store.authorize(&k2.raw_key, "m", Some(200_000), 10, NOW).unwrap_err();
        assert_eq!((d.status, d.code, d.scope), (429, "quota_exceeded", Some(Scope::Team)));
        let snap = store.usage_snapshot(Scope::Team, "alpha", NOW).unwrap();
        assert_eq!(snap.spent_micros, 400_000);
        assert_eq!(snap.remaining_micros, Some(100_000));
        assert_eq!(snap.percent_used, Some(80.0));
        // Unknown team on create is rejected; disabled team denies.
        let mut bad = spec(vec![], Limits::default());
        bad.team = Some("ghost".into());
        assert!(store.create_key(bad, NOW).is_err());
        store.set_team_disabled("alpha", true).unwrap();
        assert_eq!(store.authenticate(&k1.raw_key, NOW).unwrap_err().code, "team_disabled");
    }

    #[test]
    fn rpm_and_tpm_sliding_minute() {
        let store = VirtualKeyStore::in_memory();
        let limits = Limits { rpm: Some(2), tpm: Some(1000), ..Default::default() };
        let k = store.create_key(spec(vec![], limits), NOW).unwrap();
        let a = store.authorize(&k.raw_key, "m", Some(0), 600, NOW).unwrap();
        // TPM: 600 reserved + 500 > 1000.
        let d = store.authorize(&k.raw_key, "m", Some(0), 500, NOW).unwrap_err();
        assert_eq!((d.status, d.code), (429, "rate_limit_exceeded"));
        store.settle(&a.reservation_id, Some(0), 600, NOW).unwrap();
        let b = store.authorize(&k.raw_key, "m", Some(0), 400, NOW).unwrap();
        store.settle(&b.reservation_id, Some(0), 400, NOW).unwrap();
        // RPM: two settled requests this minute.
        let d = store.authorize(&k.raw_key, "m", Some(0), 1, NOW).unwrap_err();
        assert_eq!(d.code, "rate_limit_exceeded");
        assert_eq!(d.retry_after_secs, Some(60));
        // A minute later both windows have rolled off.
        assert!(store.authorize(&k.raw_key, "m", Some(0), 900, NOW + 61).is_ok());
    }

    #[test]
    fn expiry_revoke_disable_and_rotate_grace() {
        let store = VirtualKeyStore::in_memory();
        let mut s = spec(vec![], Limits::default());
        s.expires_at = Some(NOW + 100);
        let k = store.create_key(s, NOW).unwrap();
        assert!(store.authenticate(&k.raw_key, NOW + 99).is_ok());
        assert_eq!(store.authenticate(&k.raw_key, NOW + 100).unwrap_err().code, "key_expired");

        let k2 = store.create_key(spec(vec![], Limits::default()), NOW).unwrap();
        store.set_key_disabled(&k2.id, true).unwrap();
        assert_eq!(store.authenticate(&k2.raw_key, NOW).unwrap_err().code, "key_disabled");
        store.set_key_disabled(&k2.id, false).unwrap();
        // Rotate with 60s grace: both work, then only the new one.
        let k3 = store.rotate_key(&k2.id, 60, NOW).unwrap();
        assert_ne!(k3.raw_key, k2.raw_key);
        assert!(store.authenticate(&k2.raw_key, NOW + 59).is_ok());
        assert_eq!(store.authenticate(&k2.raw_key, NOW + 60).unwrap_err().code, "key_expired");
        assert!(store.authenticate(&k3.raw_key, NOW + 60).is_ok());
        store.revoke_key(&k3.id, NOW).unwrap();
        assert_eq!(store.authenticate(&k3.raw_key, NOW).unwrap_err().code, "key_revoked");
        assert!(store.rotate_key(&k3.id, 0, NOW).is_err());
    }

    #[test]
    fn unpriced_fails_closed_unless_allowed() {
        let store = VirtualKeyStore::in_memory();
        let limits = Limits::monthly_budget(1_000_000);
        let k = store.create_key(spec(vec![], limits), NOW).unwrap();
        let d = store.authorize(&k.raw_key, "m", None, 10, NOW).unwrap_err();
        assert_eq!((d.status, d.code), (400, "cost_estimate_required"));
        let limits2 = Limits { allow_unpriced: true, ..Limits::monthly_budget(1_000_000) };
        let k2 = store.create_key(spec(vec![], limits2), NOW).unwrap();
        let a = store.authorize(&k2.raw_key, "m", None, 10, NOW).unwrap();
        let out = store.settle(&a.reservation_id, None, 10, NOW).unwrap();
        assert_eq!(out.budget_remaining_micros, Some(1_000_000));
    }

    #[test]
    fn persistence_roundtrip_0600_no_raw_key() {
        let dir = std::env::temp_dir().join(format!("vk-test-{}-{}", std::process::id(), NOW));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("keys.json");
        let raw;
        let key_id;
        {
            let store = VirtualKeyStore::load(&path).unwrap();
            store.create_team("alpha", "Alpha", Limits::monthly_budget(500_000)).unwrap();
            let mut s = spec(vec!["gpt-*"], Limits::monthly_budget(1_000_000));
            s.team = Some("alpha".into());
            let k = store.create_key(s, NOW).unwrap();
            raw = k.raw_key.clone();
            key_id = k.id.clone();
            let a = store.authorize(&raw, "gpt-5", Some(100_000), 50, NOW).unwrap();
            // Group commit may defer this settle (the create just
            // wrote the file); flush is the durability barrier.
            store.settle(&a.reservation_id, Some(90_000), 50, NOW).unwrap();
            store.flush_settled().unwrap();
        }
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains(&raw), "raw key must never be on disk");
        assert!(text.contains(&sha256_hex(raw.as_bytes())));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        // Reload: auth + settled spend survive; revoke persists too.
        let store = VirtualKeyStore::load(&path).unwrap();
        assert_eq!(store.authenticate(&raw, NOW).unwrap().key_id, key_id);
        assert_eq!(store.usage_snapshot(Scope::Key, &key_id, NOW).unwrap().spent_micros, 90_000);
        store.revoke_key(&key_id, NOW).unwrap();
        let store = VirtualKeyStore::load(&path).unwrap();
        assert_eq!(store.authenticate(&raw, NOW).unwrap_err().code, "key_revoked");
        // Corrupt file fails closed instead of resetting.
        std::fs::write(&path, "{not json").unwrap();
        assert!(VirtualKeyStore::load(&path).is_err());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn validation_rejects_bad_specs() {
        let store = VirtualKeyStore::in_memory();
        assert!(store.create_team("bad id!", "x", Limits::default()).is_err());
        assert!(store.create_key(spec(vec!["has space"], Limits::default()), NOW).is_err());
        let mut s = spec(vec![], Limits::default());
        s.label = "  ".into();
        assert!(store.create_key(s, NOW).is_err());
        let mut s = spec(vec![], Limits { rpm: Some(0), ..Default::default() });
        assert!(store.create_key(s.clone(), NOW).is_err());
        s.limits = Limits::default();
        s.expires_at = Some(NOW - 1);
        assert!(store.create_key(s, NOW).is_err());
    }

    fn temp_keys_path(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "vk-xproc-{}-{}-{}",
            std::process::id(),
            tag,
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("keys.json")
    }

    #[test]
    fn cross_process_revoke_create_disable_propagate() {
        // Two store instances on one file = two gateway processes.
        let path = temp_keys_path("revoke");
        let a = VirtualKeyStore::load(&path).unwrap();
        let b = VirtualKeyStore::load(&path).unwrap();
        let created = a.create_key(spec(vec![], Limits::default()), NOW).unwrap();
        // Creation propagates to B without restart.
        assert!(b.authenticate(&created.raw_key, NOW).is_ok());
        assert!(b.authorize(&created.raw_key, "m", Some(0), 1, NOW).is_ok());
        // Revoke in A: B's very next decision rejects.
        a.revoke_key(&created.id, NOW).unwrap();
        let d = b.authenticate(&created.raw_key, NOW).unwrap_err();
        assert_eq!((d.status, d.code), (401, "key_revoked"));
        assert_eq!(
            b.authorize(&created.raw_key, "m", Some(0), 1, NOW).unwrap_err().code,
            "key_revoked"
        );
        // Disable + team-disable propagate the same way.
        a.create_team("alpha", "Alpha", Limits::default()).unwrap();
        let mut s = spec(vec![], Limits::default());
        s.team = Some("alpha".into());
        let k2 = a.create_key(s, NOW).unwrap();
        assert!(b.authenticate(&k2.raw_key, NOW).is_ok());
        a.set_key_disabled(&k2.id, true).unwrap();
        assert_eq!(b.authenticate(&k2.raw_key, NOW).unwrap_err().code, "key_disabled");
        a.set_key_disabled(&k2.id, false).unwrap();
        assert!(b.authenticate(&k2.raw_key, NOW).is_ok());
        a.set_team_disabled("alpha", true).unwrap();
        assert_eq!(b.authenticate(&k2.raw_key, NOW).unwrap_err().code, "team_disabled");
        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    #[test]
    fn cross_process_settle_never_resurrects_revoked_key() {
        let path = temp_keys_path("settle");
        let a = VirtualKeyStore::load(&path).unwrap();
        let b = VirtualKeyStore::load(&path).unwrap();
        let created = a.create_key(spec(vec![], Limits::default()), NOW).unwrap();
        // B authorises (in-flight), then A revokes, then B settles:
        // the settle must preserve the revocation in the file.
        let auth = b.authorize(&created.raw_key, "m", Some(100), 10, NOW).unwrap();
        a.revoke_key(&created.id, NOW).unwrap();
        let out = b.settle(&auth.reservation_id, Some(90), 10, NOW).unwrap();
        assert!(out.persisted);
        let c = VirtualKeyStore::load(&path).unwrap();
        assert_eq!(
            c.authenticate(&created.raw_key, NOW).unwrap_err().code,
            "key_revoked",
            "settle in B must not resurrect the key A revoked"
        );
        assert_eq!(
            c.usage_snapshot(Scope::Key, &created.id, NOW).unwrap().spent_micros,
            90,
            "settled usage is still recorded"
        );
        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    #[test]
    fn cross_process_corrupt_or_deleted_file_fails_closed() {
        let path = temp_keys_path("corrupt");
        let a = VirtualKeyStore::load(&path).unwrap();
        let b = VirtualKeyStore::load(&path).unwrap();
        let created = a.create_key(spec(vec![], Limits::default()), NOW).unwrap();
        assert!(b.authenticate(&created.raw_key, NOW).is_ok());
        let good = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, "{corrupt").unwrap();
        let d = b.authenticate(&created.raw_key, NOW).unwrap_err();
        assert_eq!((d.status, d.code), (503, "key_store_unavailable"));
        assert!(!d.message.contains("keys.json"), "no path leak: {}", d.message);
        // Restoring the file recovers auth.
        std::fs::write(&path, &good).unwrap();
        assert!(b.authenticate(&created.raw_key, NOW).is_ok());
        // Deleting a file that existed also fails closed.
        std::fs::remove_file(&path).unwrap();
        assert_eq!(
            b.authenticate(&created.raw_key, NOW).unwrap_err().code,
            "key_store_unavailable"
        );
        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    #[test]
    fn cross_process_concurrent_creates_lose_nothing() {
        let path = temp_keys_path("concurrent");
        let a = std::sync::Arc::new(VirtualKeyStore::load(&path).unwrap());
        let b = std::sync::Arc::new(VirtualKeyStore::load(&path).unwrap());
        let mut handles = Vec::new();
        for store in [a.clone(), b.clone()] {
            handles.push(std::thread::spawn(move || {
                let mut raws = Vec::new();
                for i in 0..10 {
                    let mut s = spec(vec![], Limits::default());
                    s.label = format!("agent-{i}");
                    raws.push(store.create_key(s, NOW).unwrap().raw_key);
                }
                raws
            }));
        }
        let mut raws = Vec::new();
        for h in handles {
            raws.extend(h.join().unwrap());
        }
        assert_eq!(raws.len(), 20);
        let c = VirtualKeyStore::load(&path).unwrap();
        assert_eq!(c.list_keys().len(), 20, "no create lost to a stale overwrite");
        for raw in &raws {
            assert!(c.authenticate(raw, NOW).is_ok());
        }
        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    #[test]
    fn settle_group_commit_coalesces_and_flush_persists_all() {
        let path = temp_keys_path("groupcommit");
        let store = VirtualKeyStore::load(&path).unwrap();
        let created = store.create_key(spec(vec![], Limits::default()), NOW).unwrap();
        let writes_before = store.persist_write_count();
        let mut deferred = 0;
        for _ in 0..50 {
            let a = store.authorize(&created.raw_key, "m", Some(10), 1, NOW).unwrap();
            let out = store.settle(&a.reservation_id, Some(10), 1, NOW).unwrap();
            if !out.persisted {
                deferred += 1;
            }
        }
        let writes = store.persist_write_count() - writes_before;
        assert!(writes <= 6, "50 settles coalesced, got {writes} file writes");
        assert!(deferred >= 40, "most settles deferred, got {deferred}");
        // Budgets see deferred usage immediately.
        assert_eq!(
            store.usage_snapshot(Scope::Key, &created.id, NOW).unwrap().spent_micros,
            500
        );
        store.flush_settled().unwrap();
        assert_eq!(store.pending_settled_count(), 0);
        let reloaded = VirtualKeyStore::load(&path).unwrap();
        assert_eq!(
            reloaded.usage_snapshot(Scope::Key, &created.id, NOW).unwrap().spent_micros,
            500,
            "all group-committed usage persisted after flush"
        );
        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    #[test]
    fn deferred_settle_survives_cross_process_revoke() {
        let path = temp_keys_path("deferred-revoke");
        let a = VirtualKeyStore::load(&path).unwrap();
        let b = VirtualKeyStore::load(&path).unwrap();
        let created = a.create_key(spec(vec![], Limits::default()), NOW).unwrap();
        // Prime B's group-commit clock so the next settle defers.
        let prime = b.authorize(&created.raw_key, "m", Some(1), 1, NOW).unwrap();
        assert!(b.settle(&prime.reservation_id, Some(1), 1, NOW).unwrap().persisted);
        let inflight = b.authorize(&created.raw_key, "m", Some(90), 10, NOW).unwrap();
        a.revoke_key(&created.id, NOW).unwrap();
        let out = b.settle(&inflight.reservation_id, Some(90), 10, NOW).unwrap();
        assert!(!out.persisted, "settle inside the interval defers");
        assert_eq!(b.pending_settled_count(), 1);
        // B's next auth reloads (revoke honoured) without losing the
        // pending usage; flushing then preserves both on disk.
        assert_eq!(
            b.authenticate(&created.raw_key, NOW).unwrap_err().code,
            "key_revoked"
        );
        assert_eq!(b.pending_settled_count(), 1, "pending survives reload");
        b.flush_settled().unwrap();
        let c = VirtualKeyStore::load(&path).unwrap();
        assert_eq!(
            c.authenticate(&created.raw_key, NOW).unwrap_err().code,
            "key_revoked",
            "deferred settle flush must not resurrect the revoked key"
        );
        assert_eq!(
            c.usage_snapshot(Scope::Key, &created.id, NOW).unwrap().spent_micros,
            91
        );
        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }
    #[test]
    fn wave12_prune_compacts_instead_of_dropping_lifetime_spend() {
        // Over the event cap, settled spend must be compacted, not
        // dropped: dropping oldest events silently reset budgets.
        let mut inner = Inner::default();
        inner.keys.insert(
            "vk_1".into(),
            VirtualKeyRecord {
                id: "vk_1".into(),
                hash_hex: "00".into(),
                hint: "sk-...0000".into(),
                label: "a".into(),
                team: None,
                models: vec![],
                limits: Limits { budget_micros: Some(u64::MAX), window_secs: 0, ..Default::default() },
                created_at: 0,
                expires_at: None,
                revoked_at: None,
                disabled: false,
                can_override: false,
            },
        );
        for i in 0..(MAX_EVENTS + 5) {
            inner.events.push_back(UsageEvent {
                ts: 1_000 + (i as u64 % 100),
                key_id: "vk_1".into(),
                team: None,
                cost_micros: Some(3),
                tokens: 2,
            });
        }
        inner.prune(1_000_000);
        let sums = inner.sums(Scope::Key, "vk_1", 0, 1_000_000);
        assert_eq!(sums.budget_cost, 3 * (MAX_EVENTS as u64 + 5));
        assert!(inner.events.len() < 10, "compacted: {}", inner.events.len());
    }
}
