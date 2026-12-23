//! Provider routing intelligence for the gateway (NexaRoute role).
//!
//! This module is deliberately pure and dependency-light (std only, plus the
//! shared [`ProviderConfig`]): it does not call providers, sleep, or own any
//! locks. The gateway records outcomes into a [`HealthRegistry`] and asks it
//! to order candidates; the actual failover loop stays in `lib.rs`.
//!
//! What it provides:
//! * **Health scoring** — per-provider latency EMA, lifetime failure rate,
//!   recent-failure EMA, and consecutive-failure penalty, folded into one
//!   `0.0..=1.0` score (1.0 = perfectly healthy). Recent failures decay with
//!   a half-life so a provider that was down minutes ago can earn its way
//!   back without a restart.
//! * **Weighted / priority ordering** — effective score combines health,
//!   configured `priority` (lower is better, as in `Gateway::candidates`),
//!   an explicit per-candidate `weight`, session affinity, and pressure
//!   penalties. Ties break deterministically (priority, then provider id),
//!   so the same inputs always produce the same failover order.
//! * **Session affinity** — rendezvous (highest-random-weight) hashing of
//!   `session -> provider`: stable across restarts (FNV-1a, not the std
//!   hasher's random seed), and removing a non-winning provider never
//!   remaps a session. Affinity is a bonus, not a pin: it never applies to
//!   a disabled, quota-exhausted, rate-limited, or near-dead provider.
//! * **Quota / cost pressure flags** — quota-low/exhausted, cost-budget
//!   low/exhausted, per-request cost-high, and rate-limited flags. Blocking
//!   flags (exhausted / rate-limited) make a candidate ineligible; soft
//!   flags only demote it. If every candidate is ineligible, ordering still
//!   returns them (marked ineligible, for diagnostics) and `pick` returns
//!   `None` — fail closed, matching the rest of the gateway.
//!
//! Time is injectable: every `*_at` method takes `now_ms`, and the plain
//! wrappers use [`unified_core::now_ms`]. Tests use the `*_at` forms so they
//! never depend on the wall clock.
//!
//! Depth added for NexaRoute parity (behavior reference:
//! `internal/providers/http_adapter.go`, `internal/health/manager.go`):
//! * **Credential pools** ([`CredentialPool`]) — per-credential priority
//!   tiers, weighted least-loaded tournament rotation, session pins
//!   (hash only, TTL + cap), per-credential health/quota, status-driven
//!   cooldowns (401/403, 402, bounded `Retry-After` on 429), and explicit
//!   exhaustion reporting with the earliest retry time. Pool entries carry
//!   an id/name only — never key material — so snapshots are safe to log.
//! * **Circuit breakers** ([`CircuitBreaker`]) — closed / degraded / open /
//!   half-open / retired, consecutive-failure and windowed failure-rate
//!   thresholds, a bounded number of concurrent half-open probes, a
//!   configurable probe-success threshold before closing, exponential
//!   re-open cooldown (capped), stale in-flight outcomes that must not
//!   re-admit a cooling provider, shared-cooldown extension (never
//!   shortening), per-scope breakers, and provider-incident evidence
//!   (N distinct deployments failing inside a window opens the provider).
//! * **Failover plans** ([`HealthRegistry::failover_plan_at`]) — the ordered
//!   provider×credential attempt list for one request, plus
//!   [`classify_upstream_status`] deciding rotate-credential vs
//!   fail-over-provider vs return-immediately, and deterministic-jitter
//!   backoff ([`backoff_ms`]).
//!
//! Breakers/pools only affect ordering once explicitly registered on the
//! registry, so plain health ordering is unchanged for existing callers.
//!
//! * **Same-priority rotation** (opt-in, default OFF —
//!   [`RoutingConfig::same_priority_rotation`], `unified.json`:
//!   `"same_priority_rotation": true`) —
//!   [`HealthRegistry::rotate_same_priority_at`] round-robins the first
//!   pick among *healthy* providers that share one priority value,
//!   while strict priority across different values is always kept.
//!   With the flag off (the default) the strict-priority order is
//!   returned byte-for-byte unchanged and no cursor advances.
//! * **Declarative routing strategies** (wave 8, research
//!   `docs/research/gateway-patterns.md` §9.5) — named
//!   [`RoutingStrategy`] values (`strict_priority` **default**,
//!   `weighted`, `p2c_peak_ewma`, `least_busy`, `cost_aware`) parsed
//!   from config-as-data ([`DeclarativeRoutingConfig`], unknown fields
//!   rejected). Non-default strategies choose only among *healthy*
//!   candidates (eligible, health at/above
//!   [`RoutingConfig::strategy_min_health`], circuit not half-open) in
//!   the lowest priority tier that has one — priority stays a tier
//!   boundary, exactly like `order` tiers in mature gateways; give
//!   providers the same `priority` to let a strategy spread across
//!   them. If no candidate is healthy but some are eligible, selection
//!   degrades to the eligible tier and says so
//!   ([`StrategySelection::degraded_fallback`]) instead of failing
//!   closed on a merely-degraded fleet. Randomness is a seeded
//!   SplitMix64 ([`SeededRng`]): same seed + same inputs = same pick,
//!   so distributions are testable and replays reproducible.
//!   [`ProviderHealth`] tracks a PeakEWMA latency (fast jump on
//!   spikes, slow decay on recovery, idle decay toward the plain EMA)
//!   and the registry counts in-flight requests
//!   ([`HealthRegistry::begin_request`]/[`HealthRegistry::end_request`])
//!   for P2C (`peak_ewma × (in_flight+1)`) and least-busy.
//! * **Fallback taxonomy** — [`classify_fallback_reason`] splits an
//!   upstream outcome into [`FallbackReason::General`],
//!   [`FallbackReason::ContextWindow`] (long prompt → long-context
//!   target), and [`FallbackReason::ContentPolicy`] (refusal →
//!   permissive target), or `None` when retrying elsewhere cannot fix
//!   the request (malformed 400/422 with no context/policy signal).
//!   [`FallbackPolicy`] holds the declarative target lists per reason.
//!
//! The default strategy is strict priority and
//! [`HealthRegistry::order_strategy_at`] then returns exactly the
//! pre-strategy order (stable priority, declaration order inside a
//! tier, same-priority rotation only if separately enabled): opting
//! into a strategy is the only way selection behaviour changes.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use unified_core::ProviderConfig;

/// Named declarative routing strategy. `StrictPriority` is the
/// default and preserves the historical gateway behaviour exactly;
/// the others spread the first pick among healthy candidates in the
/// lowest healthy priority tier (see module docs).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoutingStrategy {
    /// Lowest priority first, declaration order inside a tier.
    #[default]
    #[serde(alias = "priority")]
    StrictPriority,
    /// Weighted-random by configured candidate weight (health is a
    /// gate, not a multiplier, so a 3:1 weight split really is ~3:1).
    #[serde(alias = "weighted_shuffle", alias = "simple_shuffle")]
    Weighted,
    /// Power-of-two-choices: sample two healthy candidates, take the
    /// lower `peak_ewma_ms × (in_flight + 1)` load.
    #[serde(alias = "p2c")]
    P2cPeakEwma,
    /// Fewest in-flight requests; exact ties break by seeded draw so
    /// sequential traffic does not herd onto the first provider.
    LeastBusy,
    /// Cheapest known per-request cost wins; unknown cost is never
    /// treated as free (it ranks after every known cost, and an
    /// all-unknown tier falls back to strict priority).
    #[serde(alias = "lowest_cost", alias = "cost")]
    CostAware,
}

impl RoutingStrategy {
    /// Stable machine-readable name (config, logs, monitor).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::StrictPriority => "strict_priority",
            Self::Weighted => "weighted",
            Self::P2cPeakEwma => "p2c_peak_ewma",
            Self::LeastBusy => "least_busy",
            Self::CostAware => "cost_aware",
        }
    }

    /// Parse a config name, accepting `-`/`_` and the common aliases
    /// other gateways use. `None` = unknown name (config error, never
    /// silently defaulted by this function).
    pub fn parse(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().replace('-', "_").as_str() {
            "strict_priority" | "priority" => Some(Self::StrictPriority),
            "weighted" | "weighted_shuffle" | "simple_shuffle" => Some(Self::Weighted),
            "p2c_peak_ewma" | "p2c" => Some(Self::P2cPeakEwma),
            "least_busy" => Some(Self::LeastBusy),
            "cost_aware" | "lowest_cost" | "cost" | "cost_based" => Some(Self::CostAware),
            _ => None,
        }
    }
}

impl std::str::FromStr for RoutingStrategy {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse(s).ok_or_else(|| format!("unknown routing strategy: {s}"))
    }
}

/// Why a request may fall back to another target. The three classes
/// route to different target lists ([`FallbackPolicy`]): a context
/// overflow needs a longer-context model, a refusal needs a more
/// permissive one, everything else is a general deployment failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FallbackReason {
    General,
    ContextWindow,
    ContentPolicy,
}

impl FallbackReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::General => "general",
            Self::ContextWindow => "context_window",
            Self::ContentPolicy => "content_policy",
        }
    }
}

/// Declarative fallback target lists, one per [`FallbackReason`].
/// Targets are opaque ids (model-group or provider ids) resolved by
/// the caller; this module only classifies and orders them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FallbackPolicy {
    #[serde(default)]
    pub general: Vec<String>,
    #[serde(default)]
    pub context_window: Vec<String>,
    #[serde(default)]
    pub content_policy: Vec<String>,
    /// Cap on fallback attempts per request. `0` disables fallback.
    #[serde(default = "default_max_fallbacks")]
    pub max_fallbacks: usize,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_max_fallbacks() -> usize {
    5
}
fn default_true() -> bool {
    true
}

impl Default for FallbackPolicy {
    fn default() -> Self {
        Self {
            general: Vec::new(),
            context_window: Vec::new(),
            content_policy: Vec::new(),
            max_fallbacks: default_max_fallbacks(),
            enabled: true,
        }
    }
}

impl FallbackPolicy {
    /// Trim, drop empties, de-duplicate (first occurrence wins) in
    /// every list. Applied whenever a policy enters a registry, so a
    /// sloppy config degrades to a clean list instead of double
    /// attempts on one target.
    pub fn sanitized(mut self) -> Self {
        for list in [
            &mut self.general,
            &mut self.context_window,
            &mut self.content_policy,
        ] {
            let mut seen: Vec<String> = Vec::new();
            for item in list.drain(..) {
                let item = item.trim().to_string();
                if !item.is_empty() && !seen.contains(&item) {
                    seen.push(item);
                }
            }
            *list = seen;
        }
        self
    }

    /// Targets for `reason`, capped at `max_fallbacks`; empty when
    /// fallback is disabled. A reason-specific list is used as-is —
    /// it never silently merges the general list (a long-context
    /// target is not interchangeable with a general one).
    pub fn targets_for(&self, reason: FallbackReason) -> Vec<&str> {
        if !self.enabled || self.max_fallbacks == 0 {
            return Vec::new();
        }
        let list = match reason {
            FallbackReason::General => &self.general,
            FallbackReason::ContextWindow => &self.context_window,
            FallbackReason::ContentPolicy => &self.content_policy,
        };
        list.iter().take(self.max_fallbacks).map(String::as_str).collect()
    }
}

/// Signals describing one upstream outcome, for
/// [`classify_fallback_signal`]. All fields optional: a transport
/// failure is `status: None`, a refusal may arrive as HTTP 200 with
/// `refusal: true` / `finish_reason: "content_filter"`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FallbackSignal {
    pub status: Option<u16>,
    /// Machine error code, e.g. `context_length_exceeded`.
    pub code: Option<String>,
    /// Human/upstream detail text (matched case-insensitively).
    pub detail: Option<String>,
    pub finish_reason: Option<String>,
    pub refusal: bool,
}

/// Classify an upstream outcome into the fallback taxonomy, or
/// `None` when no fallback can help (malformed request class).
/// Context-window and content-policy signals win over the generic
/// status classes — that is the point of the taxonomy: a 400 that
/// says "prompt is too long" must reach a long-context target, not
/// be returned immediately like other 400s.
pub fn classify_fallback_signal(signal: &FallbackSignal) -> Option<FallbackReason> {
    let code = signal.code.as_deref().unwrap_or("").to_ascii_lowercase();
    let detail = signal.detail.as_deref().unwrap_or("").to_ascii_lowercase();
    let finish = signal
        .finish_reason
        .as_deref()
        .unwrap_or("")
        .to_ascii_lowercase();
    let text = format!("{code} {detail}");

    let content_policy = signal.refusal
        || finish.contains("content_filter")
        || finish.contains("content_policy")
        || finish.contains("refusal")
        || [
            "content_policy",
            "content_filter",
            "content policy",
            "policy_violation",
            "policy violation",
            "moderation",
            "safety_filter",
            "safety policy",
            "blocked by policy",
            "refusal",
            // Not bare "refused": "connection refused" is a transport
            // failure (general), not a content refusal.
            "refused to",
        ]
        .iter()
        .any(|needle| text.contains(needle));
    if content_policy {
        return Some(FallbackReason::ContentPolicy);
    }

    let context_window = signal.status == Some(413)
        || [
            "context_length_exceeded",
            "context_length",
            "context window",
            "maximum context",
            "prompt is too long",
            "prompt too long",
            "input too long",
            "too many tokens",
            "request_too_large",
        ]
        .iter()
        .any(|needle| text.contains(needle))
        || (text.contains("exceeds") && text.contains("context"));
    if context_window {
        return Some(FallbackReason::ContextWindow);
    }

    match signal.status {
        // Transport failure / timeout with no HTTP status: another
        // deployment may well answer.
        None => Some(FallbackReason::General),
        Some(401 | 402 | 403 | 404 | 408 | 409 | 425 | 429 | 501) => {
            Some(FallbackReason::General)
        }
        Some(500..=599) => Some(FallbackReason::General),
        // 400/422 and other client errors without a context/policy
        // signal: the request itself is at fault.
        Some(_) => None,
    }
}

/// [`classify_fallback_signal`] for callers holding raw parts.
pub fn classify_fallback_reason(
    status: Option<u16>,
    code: Option<&str>,
    detail: Option<&str>,
) -> Option<FallbackReason> {
    classify_fallback_signal(&FallbackSignal {
        status,
        code: code.map(str::to_string),
        detail: detail.map(str::to_string),
        finish_reason: None,
        refusal: false,
    })
}

/// Config-as-data form of the declarative routing knobs, e.g.
/// `{"strategy":"p2c_peak_ewma","fallback":{"context_window":["long-ctx"],
/// "content_policy":["permissive"],"max_fallbacks":3}}`.
/// Unknown fields are rejected, never ignored (a typo'd strategy
/// must fail loudly, not silently run strict priority).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeclarativeRoutingConfig {
    #[serde(default)]
    pub strategy: RoutingStrategy,
    #[serde(default)]
    pub fallback: FallbackPolicy,
    /// Health floor for strategy selection (see
    /// [`RoutingConfig::strategy_min_health`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strategy_min_health: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peak_ewma_up_alpha: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peak_ewma_down_alpha: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peak_ewma_half_life_ms: Option<u64>,
}

impl DeclarativeRoutingConfig {
    /// Apply onto a [`RoutingConfig`] (sanitization happens there).
    pub fn apply_to(&self, config: &mut RoutingConfig) {
        config.strategy = self.strategy;
        config.fallback = self.fallback.clone();
        if let Some(v) = self.strategy_min_health {
            config.strategy_min_health = v;
        }
        if let Some(v) = self.peak_ewma_up_alpha {
            config.peak_ewma_up_alpha = v;
        }
        if let Some(v) = self.peak_ewma_down_alpha {
            config.peak_ewma_down_alpha = v;
        }
        if let Some(v) = self.peak_ewma_half_life_ms {
            config.peak_ewma_half_life_ms = v;
        }
    }
}

/// Deterministic seeded RNG (SplitMix64, implemented natively — no
/// RNG dependency). Same seed ⇒ same sequence on every platform and
/// restart, which is what makes strategy distributions testable.
#[derive(Debug, Clone)]
pub struct SeededRng {
    state: u64,
}

impl SeededRng {
    pub fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// Uniform in `[0.0, 1.0)`.
    pub fn next_unit(&mut self) -> f64 {
        hash_to_unit(self.next_u64())
    }

    /// Uniform in `0..n` (`0` when `n == 0`), via multiply-shift.
    pub fn next_below(&mut self, n: usize) -> usize {
        if n == 0 {
            return 0;
        }
        ((self.next_u64() as u128 * n as u128) >> 64) as usize
    }
}

/// Tunables for health scoring and candidate ordering. All fields are
/// sanitized (clamped to sane ranges) when a registry/health record is
/// built, so a misconfigured value degrades gracefully instead of producing
/// NaN scores.
#[derive(Debug, Clone, PartialEq)]
pub struct RoutingConfig {
    /// EMA weight for a new latency sample (`0.0..=1.0`).
    pub latency_alpha: f64,
    /// EMA weight for a new success/failure outcome (`0.0..=1.0`).
    pub failure_alpha: f64,
    /// Latency at or below this costs no health.
    pub latency_target_ms: f64,
    /// Latency at or above this gets the maximum latency penalty.
    pub latency_ceiling_ms: f64,
    /// Score for a provider with no recorded outcomes yet. Neutral-high:
    /// an unexplored provider should not beat a proven-healthy one, nor be
    /// buried below a known-bad one.
    pub unknown_score: f64,
    /// Multiplicative bonus for the session-affinity winner
    /// (`0.35` = +35% effective score).
    pub affinity_bonus: f64,
    /// Affinity never applies below this health score.
    pub affinity_min_health: f64,
    /// Quota utilization (`used / limit`) at which `QUOTA_LOW` is raised.
    pub quota_low_threshold: f64,
    /// Budget utilization (`spent / budget`) at which `COST_BUDGET_LOW`
    /// is raised.
    pub budget_low_threshold: f64,
    /// Per-request cost (micro-units of currency; 100_000 = 0.10) at or
    /// above which `COST_HIGH` is raised for a candidate.
    pub expensive_cost_micros: u64,
    /// Half-life after which the recent-failure EMA (and the
    /// consecutive-failure penalty) decays toward zero while a provider is
    /// idle. `0` disables decay.
    pub failure_half_life_ms: u64,
    /// Opt-in round-robin among healthy providers that share the same
    /// `priority` (see [`HealthRegistry::rotate_same_priority_at`]).
    /// **Default `false`**: strict priority, declaration order inside a
    /// priority tier, exactly as before. Set from `unified.json` with
    /// `"same_priority_rotation": true`; providers that should share
    /// traffic must be given the *same* `priority` value — different
    /// priorities are never rotated across.
    pub same_priority_rotation: bool,
    /// Declarative selection strategy. **Default
    /// [`RoutingStrategy::StrictPriority`]** = historical behaviour,
    /// unchanged. A non-default strategy supersedes
    /// `same_priority_rotation` for the first pick.
    pub strategy: RoutingStrategy,
    /// Health-score floor for a candidate to count as healthy for
    /// strategy selection. Unknown providers score
    /// [`RoutingConfig::unknown_score`] (0.8) and pass; a failing
    /// provider near 0 does not.
    pub strategy_min_health: f64,
    /// PeakEWMA weight when a sample is *above* the current peak
    /// (spike: jump fast so P2C stops herding onto it).
    pub peak_ewma_up_alpha: f64,
    /// PeakEWMA weight when a sample is *below* the current peak
    /// (recovery: decay slowly so one fast reply does not erase a
    /// spike). Keep well below `peak_ewma_up_alpha`.
    pub peak_ewma_down_alpha: f64,
    /// Idle half-life for PeakEWMA decay toward the plain latency
    /// EMA. `0` disables idle decay.
    pub peak_ewma_half_life_ms: u64,
    /// Declarative fallback target lists per [`FallbackReason`].
    pub fallback: FallbackPolicy,
}

impl Default for RoutingConfig {
    fn default() -> Self {
        Self {
            latency_alpha: 0.2,
            failure_alpha: 0.3,
            latency_target_ms: 500.0,
            latency_ceiling_ms: 5_000.0,
            unknown_score: 0.8,
            affinity_bonus: 0.35,
            affinity_min_health: 0.2,
            quota_low_threshold: 0.85,
            budget_low_threshold: 0.85,
            expensive_cost_micros: 100_000,
            failure_half_life_ms: 60_000,
            same_priority_rotation: false,
            strategy: RoutingStrategy::StrictPriority,
            strategy_min_health: 0.2,
            peak_ewma_up_alpha: 0.5,
            peak_ewma_down_alpha: 0.05,
            peak_ewma_half_life_ms: 10_000,
            fallback: FallbackPolicy::default(),
        }
    }
}

impl RoutingConfig {
    fn sanitized(mut self) -> Self {
        self.latency_alpha = clamp01(self.latency_alpha, 0.2).max(0.01);
        self.failure_alpha = clamp01(self.failure_alpha, 0.3).max(0.01);
        if !self.latency_target_ms.is_finite() || self.latency_target_ms < 0.0 {
            self.latency_target_ms = 500.0;
        }
        if !self.latency_ceiling_ms.is_finite()
            || self.latency_ceiling_ms <= self.latency_target_ms
        {
            self.latency_ceiling_ms = self.latency_target_ms + 1.0;
        }
        self.unknown_score = clamp01(self.unknown_score, 0.8);
        if !self.affinity_bonus.is_finite() || self.affinity_bonus < 0.0 {
            self.affinity_bonus = 0.0;
        }
        self.affinity_min_health = clamp01(self.affinity_min_health, 0.2);
        self.quota_low_threshold = clamp01(self.quota_low_threshold, 0.85);
        self.budget_low_threshold = clamp01(self.budget_low_threshold, 0.85);
        self.strategy_min_health = clamp01(self.strategy_min_health, 0.2);
        self.peak_ewma_up_alpha = clamp01(self.peak_ewma_up_alpha, 0.5).max(0.01);
        self.peak_ewma_down_alpha = clamp01(self.peak_ewma_down_alpha, 0.05).max(0.001);
        self.fallback = self.fallback.sanitized();
        self
    }

    /// Multiplicative demotion for soft pressure flags; blocking flags
    /// return `0.0` (the candidate is also marked ineligible).
    fn pressure_factor(&self, flags: PressureFlags) -> f64 {
        if flags.is_blocking() {
            return 0.0;
        }
        let mut factor = 1.0;
        if flags.contains(PressureFlags::QUOTA_LOW) {
            factor *= 0.6;
        }
        if flags.contains(PressureFlags::COST_BUDGET_LOW) {
            factor *= 0.7;
        }
        if flags.contains(PressureFlags::COST_HIGH) {
            factor *= 0.85;
        }
        factor
    }
}

fn clamp01(v: f64, fallback: f64) -> f64 {
    if v.is_finite() {
        v.clamp(0.0, 1.0)
    } else {
        fallback
    }
}

/// Quota / cost / rate-limit pressure on a provider, as a small bitset.
///
/// Blocking flags ([`PressureFlags::is_blocking`]) exclude a candidate from
/// selection; the rest only demote it in ordering.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct PressureFlags(u32);

impl PressureFlags {
    pub const EMPTY: Self = Self(0);
    /// Quota utilization at/above the low threshold.
    pub const QUOTA_LOW: Self = Self(1 << 0);
    /// Quota fully used (blocking).
    pub const QUOTA_EXHAUSTED: Self = Self(1 << 1);
    /// Cost-budget utilization at/above the low threshold.
    pub const COST_BUDGET_LOW: Self = Self(1 << 2);
    /// Cost budget fully spent (blocking).
    pub const COST_BUDGET_EXHAUSTED: Self = Self(1 << 3);
    /// This candidate's per-request cost is at/above the expensive
    /// threshold (soft demotion only).
    pub const COST_HIGH: Self = Self(1 << 4);
    /// Provider told us to back off until a future time (blocking).
    pub const RATE_LIMITED: Self = Self(1 << 5);

    const KNOWN: u32 = (1 << 6) - 1;

    pub fn bits(self) -> u32 {
        self.0
    }

    /// Rebuild from raw bits; unknown bits are dropped.
    pub fn from_bits(bits: u32) -> Self {
        Self(bits & Self::KNOWN)
    }

    pub fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    pub fn insert(&mut self, other: Self) {
        self.0 |= other.0;
    }

    pub fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// True when selection must skip this provider entirely.
    pub fn is_blocking(self) -> bool {
        self.contains(Self::QUOTA_EXHAUSTED)
            || self.contains(Self::COST_BUDGET_EXHAUSTED)
            || self.contains(Self::RATE_LIMITED)
    }

    /// Stable machine-readable names, for logs / bug-monitor records / UI.
    pub fn names(self) -> Vec<&'static str> {
        let mut out = Vec::new();
        if self.contains(Self::QUOTA_LOW) {
            out.push("quota_low");
        }
        if self.contains(Self::QUOTA_EXHAUSTED) {
            out.push("quota_exhausted");
        }
        if self.contains(Self::COST_BUDGET_LOW) {
            out.push("cost_budget_low");
        }
        if self.contains(Self::COST_BUDGET_EXHAUSTED) {
            out.push("cost_budget_exhausted");
        }
        if self.contains(Self::COST_HIGH) {
            out.push("cost_high");
        }
        if self.contains(Self::RATE_LIMITED) {
            out.push("rate_limited");
        }
        out
    }
}

impl std::ops::BitOr for PressureFlags {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self {
        self.union(rhs)
    }
}

/// Quota and cost-budget consumption for one provider. Limits are optional:
/// `None` means "unmetered on this axis" and never raises pressure.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct QuotaState {
    pub limit_units: Option<u64>,
    pub used_units: u64,
    pub budget_micros: Option<u64>,
    pub spent_micros: u64,
    pub rate_limited_until_ms: Option<u64>,
}

impl QuotaState {
    pub fn new(limit_units: Option<u64>, budget_micros: Option<u64>) -> Self {
        Self {
            limit_units,
            budget_micros,
            ..Self::default()
        }
    }

    pub fn record_usage(&mut self, units: u64, cost_micros: u64) {
        self.used_units = self.used_units.saturating_add(units);
        self.spent_micros = self.spent_micros.saturating_add(cost_micros);
    }

    pub fn remaining_units(&self) -> Option<u64> {
        self.limit_units
            .map(|limit| limit.saturating_sub(self.used_units))
    }

    /// `used / limit`; `None` when unmetered, `> 1.0` when over quota.
    pub fn quota_utilization(&self) -> Option<f64> {
        self.limit_units.map(|limit| {
            if limit == 0 {
                if self.used_units == 0 {
                    1.0
                } else {
                    f64::INFINITY
                }
            } else {
                self.used_units as f64 / limit as f64
            }
        })
    }

    /// `spent / budget`; `None` when unmetered, `> 1.0` when over budget.
    pub fn budget_utilization(&self) -> Option<f64> {
        self.budget_micros.map(|budget| {
            if budget == 0 {
                if self.spent_micros == 0 {
                    1.0
                } else {
                    f64::INFINITY
                }
            } else {
                self.spent_micros as f64 / budget as f64
            }
        })
    }

    pub fn is_rate_limited_at(&self, now_ms: u64) -> bool {
        self.rate_limited_until_ms
            .map(|until| now_ms < until)
            .unwrap_or(false)
    }

    /// Pressure flags from quota, budget, and rate-limit state at `now_ms`.
    /// (`COST_HIGH` is per-candidate and added during ordering.)
    pub fn pressure_at(&self, now_ms: u64, config: &RoutingConfig) -> PressureFlags {
        let mut flags = PressureFlags::EMPTY;
        if let Some(util) = self.quota_utilization() {
            if util >= 1.0 {
                flags.insert(PressureFlags::QUOTA_EXHAUSTED);
            } else if util >= config.quota_low_threshold {
                flags.insert(PressureFlags::QUOTA_LOW);
            }
        }
        if let Some(util) = self.budget_utilization() {
            if util >= 1.0 {
                flags.insert(PressureFlags::COST_BUDGET_EXHAUSTED);
            } else if util >= config.budget_low_threshold {
                flags.insert(PressureFlags::COST_BUDGET_LOW);
            }
        }
        if self.is_rate_limited_at(now_ms) {
            flags.insert(PressureFlags::RATE_LIMITED);
        }
        flags
    }
}

/// Observed health of one provider: latency EMA, failure rates, streaks.
#[derive(Debug, Clone)]
pub struct ProviderHealth {
    pub provider_id: String,
    pub requests: u64,
    pub successes: u64,
    pub failures: u64,
    pub consecutive_failures: u32,
    pub last_latency_ms: Option<f64>,
    pub last_seen_ms: Option<u64>,
    latency_ema_ms: Option<f64>,
    /// PeakEWMA latency: asymmetric EWMA that jumps toward spikes
    /// fast and recovers slowly (see
    /// [`RoutingConfig::peak_ewma_up_alpha`]).
    peak_ewma_ms: Option<f64>,
    peak_last_ms: Option<u64>,
    /// EMA of the failure indicator (1.0 = failing, 0.0 = succeeding).
    failure_ema: Option<f64>,
    config: RoutingConfig,
}

impl ProviderHealth {
    pub fn new(provider_id: impl Into<String>) -> Self {
        Self::with_config(provider_id, RoutingConfig::default())
    }

    pub fn with_config(provider_id: impl Into<String>, config: RoutingConfig) -> Self {
        Self {
            provider_id: provider_id.into(),
            requests: 0,
            successes: 0,
            failures: 0,
            consecutive_failures: 0,
            last_latency_ms: None,
            last_seen_ms: None,
            latency_ema_ms: None,
            peak_ewma_ms: None,
            peak_last_ms: None,
            failure_ema: None,
            config: config.sanitized(),
        }
    }

    pub fn record_success(&mut self, latency_ms: f64) {
        self.record_outcome_at(true, Some(latency_ms), unified_core::now_ms() as u64);
    }

    pub fn record_success_at(&mut self, latency_ms: f64, now_ms: u64) {
        self.record_outcome_at(true, Some(latency_ms), now_ms);
    }

    /// A failure may or may not have a meaningful latency (a timeout does,
    /// a connection refusal barely does); pass `None` to leave the latency
    /// EMA untouched.
    pub fn record_failure(&mut self, latency_ms: Option<f64>) {
        self.record_outcome_at(false, latency_ms, unified_core::now_ms() as u64);
    }

    pub fn record_failure_at(&mut self, latency_ms: Option<f64>, now_ms: u64) {
        self.record_outcome_at(false, latency_ms, now_ms);
    }

    pub fn record_outcome_at(&mut self, success: bool, latency_ms: Option<f64>, now_ms: u64) {
        self.requests = self.requests.saturating_add(1);
        if success {
            self.successes = self.successes.saturating_add(1);
            self.consecutive_failures = 0;
        } else {
            self.failures = self.failures.saturating_add(1);
            self.consecutive_failures = self.consecutive_failures.saturating_add(1);
        }
        let indicator = if success { 0.0 } else { 1.0 };
        self.failure_ema = Some(match self.failure_ema {
            None => indicator,
            Some(prev) => prev + self.config.failure_alpha * (indicator - prev),
        });
        if let Some(latency) = latency_ms.filter(|l| l.is_finite() && *l >= 0.0) {
            // PeakEWMA first: its idle decay is anchored on the plain
            // EMA *before* this sample moves it.
            let prev_peak = self.peak_ewma_ms_at(now_ms);
            self.peak_ewma_ms = Some(match prev_peak {
                None => latency,
                Some(prev) if latency > prev => {
                    prev + self.config.peak_ewma_up_alpha * (latency - prev)
                }
                Some(prev) => {
                    prev + self.config.peak_ewma_down_alpha * (latency - prev)
                }
            });
            self.peak_last_ms = Some(now_ms);
            self.last_latency_ms = Some(latency);
            self.latency_ema_ms = Some(match self.latency_ema_ms {
                None => latency,
                Some(prev) => prev + self.config.latency_alpha * (latency - prev),
            });
        }
        self.last_seen_ms = Some(now_ms);
    }

    pub fn latency_ema_ms(&self) -> Option<f64> {
        self.latency_ema_ms
    }

    /// PeakEWMA latency at `now_ms`: the stored peak decayed toward
    /// the plain latency EMA over idle time (half-life
    /// [`RoutingConfig::peak_ewma_half_life_ms`]), so a spike from
    /// minutes ago stops penalising a provider that has been idle,
    /// without ever dropping below its proven average. `None` until
    /// the first latency sample.
    pub fn peak_ewma_ms_at(&self, now_ms: u64) -> Option<f64> {
        let peak = self.peak_ewma_ms?;
        let half_life = self.config.peak_ewma_half_life_ms;
        match self.peak_last_ms {
            Some(last) if half_life > 0 && now_ms > last => {
                let base = self.latency_ema_ms.unwrap_or(peak);
                let decay = 0.5_f64.powf((now_ms - last) as f64 / half_life as f64);
                Some(base + (peak - base) * decay)
            }
            _ => Some(peak),
        }
    }

    /// [`ProviderHealth::peak_ewma_ms_at`] at the wall clock.
    pub fn peak_ewma_ms(&self) -> Option<f64> {
        self.peak_ewma_ms_at(unified_core::now_ms() as u64)
    }

    /// Lifetime failure rate (`failures / requests`); `0.0` with no data.
    pub fn failure_rate(&self) -> f64 {
        if self.requests == 0 {
            0.0
        } else {
            self.failures as f64 / self.requests as f64
        }
    }

    /// Recent failure rate (EMA of outcomes); `0.0` with no data. This is
    /// what scoring uses — a provider's ancient history should not haunt it.
    pub fn recent_failure_rate(&self) -> f64 {
        self.failure_ema.unwrap_or(0.0)
    }

    pub fn score(&self) -> f64 {
        self.score_at(unified_core::now_ms() as u64)
    }

    /// Health in `0.0..=1.0` at `now_ms`:
    /// `(1 - recent_failure_rate) * latency_factor * streak_factor`, with
    /// the failure terms decayed by idle time (see
    /// [`RoutingConfig::failure_half_life_ms`]). No data yet yields
    /// [`RoutingConfig::unknown_score`].
    pub fn score_at(&self, now_ms: u64) -> f64 {
        if self.requests == 0 {
            return self.config.unknown_score;
        }
        let decay = self.idle_decay(now_ms);
        let failure_factor = 1.0 - (self.recent_failure_rate() * decay).clamp(0.0, 1.0);
        // Each consecutive failure costs another ~10%, capped so a long
        // outage bottoms out instead of underflowing; decays while idle.
        let streak = (self.consecutive_failures.min(10) as f64) * decay;
        let streak_factor = 0.9_f64.powf(streak);
        (failure_factor * self.latency_factor() * streak_factor).clamp(0.0, 1.0)
    }

    pub fn is_degraded_at(&self, now_ms: u64, threshold: f64) -> bool {
        self.requests > 0 && self.score_at(now_ms) < threshold
    }

    fn idle_decay(&self, now_ms: u64) -> f64 {
        let half_life = self.config.failure_half_life_ms;
        if half_life == 0 {
            return 1.0;
        }
        match self.last_seen_ms {
            Some(last) if now_ms > last => {
                0.5_f64.powf((now_ms - last) as f64 / half_life as f64)
            }
            _ => 1.0,
        }
    }

    fn latency_factor(&self) -> f64 {
        let Some(ema) = self.latency_ema_ms else {
            return 1.0; // no latency sample yet: neutral
        };
        let target = self.config.latency_target_ms;
        let ceiling = self.config.latency_ceiling_ms;
        if ema <= target {
            1.0
        } else if ema >= ceiling {
            0.2
        } else {
            // Linear from 1.0 at target down to 0.2 at ceiling.
            1.0 - 0.8 * (ema - target) / (ceiling - target)
        }
    }
}

/// One provider offered to the router, with optional explicit weight and
/// per-request cost. Weight `1.0` is neutral; `2.0` doubles the effective
/// score; `0.0` (or negative / non-finite) excludes the candidate.
#[derive(Debug, Clone)]
pub struct CandidateInput {
    pub provider: ProviderConfig,
    pub weight: f64,
    pub cost_per_request_micros: Option<u64>,
    /// Caller-known in-flight load *outside* the registry's own
    /// counter (e.g. another process sharing the provider). The
    /// registry adds its tracked in-flight count on top; leave `0`
    /// when the registry is the only counter.
    pub in_flight: u32,
}

impl CandidateInput {
    pub fn new(provider: ProviderConfig) -> Self {
        Self {
            provider,
            weight: 1.0,
            cost_per_request_micros: None,
            in_flight: 0,
        }
    }

    pub fn with_weight(mut self, weight: f64) -> Self {
        self.weight = weight;
        self
    }

    pub fn with_cost_micros(mut self, cost_per_request_micros: u64) -> Self {
        self.cost_per_request_micros = Some(cost_per_request_micros);
        self
    }

    pub fn with_in_flight(mut self, in_flight: u32) -> Self {
        self.in_flight = in_flight;
        self
    }
}

impl From<ProviderConfig> for CandidateInput {
    fn from(provider: ProviderConfig) -> Self {
        Self::new(provider)
    }
}

/// A candidate after scoring, in failover order. `eligible == false`
/// candidates sort last and must be skipped by the caller; `reasons`
/// explains the scoring in stable machine-readable strings.
#[derive(Debug, Clone)]
pub struct ScoredCandidate {
    pub provider: ProviderConfig,
    pub weight: f64,
    pub health_score: f64,
    pub effective_score: f64,
    /// True when this candidate won session affinity for the request.
    pub affinity: bool,
    pub pressure: PressureFlags,
    pub eligible: bool,
    pub reasons: Vec<&'static str>,
    /// Position in the caller's input slice (declaration order).
    pub input_index: usize,
    /// Total in-flight load: candidate-supplied plus registry-tracked.
    pub in_flight: u32,
    /// PeakEWMA latency at scoring time; `None` = no sample yet.
    pub peak_ewma_ms: Option<f64>,
    pub cost_per_request_micros: Option<u64>,
}

impl ScoredCandidate {
    pub fn provider_id(&self) -> &str {
        &self.provider.id
    }
}

/// Serializable point-in-time view of one provider, for diagnostics/UI.
#[derive(Debug, Clone, Serialize)]
pub struct HealthSnapshot {
    pub provider_id: String,
    pub requests: u64,
    pub successes: u64,
    pub failures: u64,
    pub consecutive_failures: u32,
    pub failure_rate: f64,
    pub recent_failure_rate: f64,
    pub latency_ema_ms: Option<f64>,
    pub peak_ewma_ms: Option<f64>,
    pub in_flight: u32,
    pub health_score: f64,
    pub pressure: Vec<String>,
    pub quota_utilization: Option<f64>,
    pub budget_utilization: Option<f64>,
}

/// Priority contribution to the effective score. Lower `priority` is
/// better (matching `Gateway::candidates`); the log scale keeps the wide
/// priority range in use (1 … 1000 for the built-in echo) from completely
/// swamping health: priority 1 ≈ 0.94, 100 ≈ 0.68, 1000 ≈ 0.59.
pub fn priority_factor(priority: i32) -> f64 {
    let p = priority.max(0) as f64;
    1.0 / (1.0 + (1.0 + p).ln() / 10.0)
}

/// FNV-1a 64-bit hash. Chosen over `std`'s SipHash because it is stable
/// across processes and restarts — session affinity must not reshuffle
/// every time the gateway restarts. Not cryptographic; it only spreads
/// sessions across providers.
pub fn session_hash(session_id: &str) -> u64 {
    fnv1a(session_id.as_bytes(), FNV_OFFSET)
}

const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

fn fnv1a(bytes: &[u8], mut hash: u64) -> u64 {
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    hash
}

fn hash_to_unit(hash: u64) -> f64 {
    // Top 53 bits -> [0.0, 1.0), exactly representable in f64.
    (hash >> 11) as f64 / (1u64 << 53) as f64
}

/// Rendezvous-hashing score of `provider_id` for `session_id`, in
/// `[0.0, 1.0)`. The highest-scoring provider owns the session; because
/// each provider's score is independent of the others, adding/removing a
/// provider only remaps sessions that provider wins/won.
pub fn rendezvous_score(session_id: &str, provider_id: &str) -> f64 {
    let mut hash = fnv1a(session_id.as_bytes(), FNV_OFFSET);
    hash = fnv1a(&[0xff], hash); // unambiguous session/provider boundary
    hash = fnv1a(provider_id.as_bytes(), hash);
    hash_to_unit(hash)
}

/// The affinity owner of `session_id` among `provider_ids`, ignoring
/// health/quota (pure hashing). `None` for an empty session or no ids.
/// Ties (astronomically unlikely) break toward the smaller id.
pub fn affinity_provider<'a>(session_id: &str, provider_ids: &[&'a str]) -> Option<&'a str> {
    if session_id.is_empty() {
        return None;
    }
    provider_ids
        .iter()
        .copied()
        .max_by(|a, b| {
            rendezvous_score(session_id, a)
                .partial_cmp(&rendezvous_score(session_id, b))
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| b.cmp(a)) // smaller id wins a tie
        })
}

/// Registry of per-provider health and quota state, plus candidate
/// ordering. Not internally synchronized — wrap in a `Mutex` like the
/// gateway's circuit breakers if shared across threads.
#[derive(Debug, Clone)]
pub struct HealthRegistry {
    config: RoutingConfig,
    health: HashMap<String, ProviderHealth>,
    quotas: HashMap<String, QuotaState>,
    /// Explicitly registered per-provider credential pools / breakers.
    /// Absent = not consulted, preserving plain health ordering.
    pools: HashMap<String, CredentialPool>,
    breakers: HashMap<String, CircuitBreaker>,
    /// Same-priority rotation cursors, one per (priority, healthy-set)
    /// pair. Keying by the healthy set itself — not one global counter —
    /// keeps distribution even when different models/tiers interleave
    /// (a global counter modulo different tier sizes can pin a tier)
    /// and when a breaker opening shrinks the set (the smaller set gets
    /// its own cursor; the original resumes when the provider recovers).
    rotation_cursors: HashMap<(i32, Vec<String>), u64>,
    /// Registry-tracked in-flight requests per provider (least-busy /
    /// P2C load). Entries are removed at zero.
    in_flight: HashMap<String, u32>,
}

/// Token for one in-flight request counted by
/// [`HealthRegistry::begin_request`]; hand it back to
/// [`HealthRegistry::end_request`] exactly once when the attempt
/// finishes (success, failure, or disconnect — the counter must not
/// leak, or least-busy/P2C will starve the provider forever).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InFlightLease {
    pub provider_id: String,
}

/// One strategy selection: the chosen candidate plus how it was
/// chosen, for logs/monitor/ledger.
#[derive(Debug, Clone)]
pub struct StrategySelection {
    pub candidate: ScoredCandidate,
    pub strategy: RoutingStrategy,
    /// Stable machine-readable reason, e.g. `weighted`,
    /// `p2c_peak_ewma`, `cost_unknown_priority_fallback`.
    pub reason: &'static str,
    /// The sampled provider ids for P2C (two, or one when the tier
    /// has a single candidate); empty for other strategies.
    pub sampled_provider_ids: Vec<String>,
    /// Strategy metric of the winner: weighted = configured weight,
    /// P2C = `peak_ewma × (in_flight+1)`, least-busy = in-flight,
    /// cost = cost micros (`-1` = unknown-cost priority fallback),
    /// strict = priority.
    pub metric: f64,
    /// True when no candidate was healthy and selection degraded to
    /// the merely-eligible tier.
    pub degraded_fallback: bool,
}

impl Default for HealthRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl HealthRegistry {
    pub fn new() -> Self {
        Self::with_config(RoutingConfig::default())
    }

    pub fn with_config(config: RoutingConfig) -> Self {
        Self {
            config: config.sanitized(),
            health: HashMap::new(),
            quotas: HashMap::new(),
            pools: HashMap::new(),
            breakers: HashMap::new(),
            rotation_cursors: HashMap::new(),
            in_flight: HashMap::new(),
        }
    }

    pub fn config(&self) -> &RoutingConfig {
        &self.config
    }

    /// Turn same-priority rotation on/off (config pass-through from
    /// `unified.json`'s `same_priority_rotation`; default off = strict
    /// priority). Cursors are kept, so toggling back on resumes the
    /// rotation instead of restarting it at the first provider.
    pub fn set_same_priority_rotation(&mut self, enabled: bool) {
        self.config.same_priority_rotation = enabled;
    }

    pub fn same_priority_rotation(&self) -> bool {
        self.config.same_priority_rotation
    }

    pub fn strategy(&self) -> RoutingStrategy {
        self.config.strategy
    }

    pub fn set_strategy(&mut self, strategy: RoutingStrategy) {
        self.config.strategy = strategy;
    }

    pub fn fallback_policy(&self) -> &FallbackPolicy {
        &self.config.fallback
    }

    /// Apply config-as-data declarative routing (strategy, fallback
    /// lists, PeakEWMA/health tunables). Existing health records
    /// adopt the new tunables too, so a config reload does not leave
    /// old alphas running on known providers.
    pub fn apply_declarative_config(&mut self, declarative: &DeclarativeRoutingConfig) {
        declarative.apply_to(&mut self.config);
        self.config = self.config.clone().sanitized();
        for health in self.health.values_mut() {
            health.config = self.config.clone();
        }
    }

    /// Registry-tracked in-flight requests for one provider.
    pub fn in_flight(&self, provider_id: &str) -> u32 {
        self.in_flight.get(provider_id).copied().unwrap_or(0)
    }

    /// Count one attempt as in-flight. Pair with
    /// [`HealthRegistry::end_request`] on every outcome path.
    pub fn begin_request(&mut self, provider_id: &str) -> InFlightLease {
        let count = self.in_flight.entry(provider_id.to_string()).or_insert(0);
        *count = count.saturating_add(1);
        InFlightLease { provider_id: provider_id.to_string() }
    }

    /// Release one in-flight count (saturating: a double-release
    /// floors at zero instead of wrapping or panicking).
    pub fn end_request(&mut self, lease: &InFlightLease) {
        self.finish_request(&lease.provider_id);
    }

    pub fn finish_request(&mut self, provider_id: &str) {
        if let Some(count) = self.in_flight.get_mut(provider_id) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                self.in_flight.remove(provider_id);
            }
        }
    }

    /// PeakEWMA latency for one provider at `now_ms`.
    pub fn peak_ewma_ms_at(&self, provider_id: &str, now_ms: u64) -> Option<f64> {
        self.health.get(provider_id).and_then(|h| h.peak_ewma_ms_at(now_ms))
    }

    pub fn provider_count(&self) -> usize {
        self.health.len()
    }

    /// Forget health and quota state for one provider (e.g. it was
    /// reconfigured); it returns to the unknown/neutral score.
    pub fn reset_provider(&mut self, provider_id: &str) {
        self.health.remove(provider_id);
        self.quotas.remove(provider_id);
        self.pools.remove(provider_id);
        self.breakers.remove(provider_id);
        self.in_flight.remove(provider_id);
        self.rotation_cursors
            .retain(|(_, ids), _| !ids.iter().any(|id| id == provider_id));
    }

    /// Register (or replace) a provider's credential pool. Once
    /// registered, an exhausted pool makes the provider ineligible in
    /// ordering (`credential_pool_exhausted`) and failover plans expand
    /// the provider into one attempt per available credential.
    pub fn register_pool(&mut self, provider_id: &str, pool: CredentialPool) {
        self.pools.insert(provider_id.to_string(), pool);
    }

    pub fn pool(&self, provider_id: &str) -> Option<&CredentialPool> {
        self.pools.get(provider_id)
    }

    pub fn pool_mut(&mut self, provider_id: &str) -> Option<&mut CredentialPool> {
        self.pools.get_mut(provider_id)
    }

    /// Register (or replace) a provider's circuit breaker. Once
    /// registered, open/retired makes the provider ineligible in
    /// ordering, half-open demotes it, and registry-recorded outcomes
    /// feed the breaker.
    pub fn register_breaker(&mut self, provider_id: &str, breaker: CircuitBreaker) {
        self.breakers.insert(provider_id.to_string(), breaker);
    }

    pub fn breaker(&self, provider_id: &str) -> Option<&CircuitBreaker> {
        self.breakers.get(provider_id)
    }

    pub fn breaker_mut(&mut self, provider_id: &str) -> Option<&mut CircuitBreaker> {
        self.breakers.get_mut(provider_id)
    }

    fn health_entry(&mut self, provider_id: &str) -> &mut ProviderHealth {
        let config = self.config.clone();
        self.health
            .entry(provider_id.to_string())
            .or_insert_with(|| ProviderHealth::with_config(provider_id, config))
    }

    pub fn record_success(&mut self, provider_id: &str, latency_ms: f64) {
        self.record_success_at(provider_id, latency_ms, unified_core::now_ms() as u64);
    }

    pub fn record_success_at(&mut self, provider_id: &str, latency_ms: f64, now_ms: u64) {
        self.health_entry(provider_id)
            .record_success_at(latency_ms, now_ms);
        if let Some(breaker) = self.breakers.get_mut(provider_id) {
            breaker.record_success_at(now_ms);
        }
    }

    pub fn record_failure(&mut self, provider_id: &str, latency_ms: Option<f64>) {
        self.record_failure_at(provider_id, latency_ms, unified_core::now_ms() as u64);
    }

    pub fn record_failure_at(
        &mut self,
        provider_id: &str,
        latency_ms: Option<f64>,
        now_ms: u64,
    ) {
        self.record_failure_code_at(provider_id, latency_ms, None, now_ms);
    }

    /// Like [`HealthRegistry::record_failure_at`] but stamps a stable,
    /// secret-free error code (e.g. `upstream_500`, `timeout`) onto the
    /// breaker snapshot for diagnostics.
    pub fn record_failure_code_at(
        &mut self,
        provider_id: &str,
        latency_ms: Option<f64>,
        error_code: Option<&str>,
        now_ms: u64,
    ) {
        self.health_entry(provider_id)
            .record_failure_at(latency_ms, now_ms);
        if let Some(breaker) = self.breakers.get_mut(provider_id) {
            breaker.record_failure_at(error_code, now_ms);
        }
    }

    pub fn health(&self, provider_id: &str) -> Option<&ProviderHealth> {
        self.health.get(provider_id)
    }

    /// Health score, or the neutral unknown score with no data.
    pub fn health_score_at(&self, provider_id: &str, now_ms: u64) -> f64 {
        self.health
            .get(provider_id)
            .map(|h| h.score_at(now_ms))
            .unwrap_or(self.config.unknown_score)
    }

    pub fn set_quota(&mut self, provider_id: &str, quota: QuotaState) {
        self.quotas.insert(provider_id.to_string(), quota);
    }

    pub fn quota(&self, provider_id: &str) -> Option<&QuotaState> {
        self.quotas.get(provider_id)
    }

    pub fn quota_mut(&mut self, provider_id: &str) -> &mut QuotaState {
        self.quotas.entry(provider_id.to_string()).or_default()
    }

    pub fn record_usage(&mut self, provider_id: &str, units: u64, cost_micros: u64) {
        self.quota_mut(provider_id)
            .record_usage(units, cost_micros);
    }

    pub fn set_rate_limited_until(&mut self, provider_id: &str, until_ms: Option<u64>) {
        self.quota_mut(provider_id).rate_limited_until_ms = until_ms;
    }

    /// Quota/budget/rate-limit pressure for a provider (no per-candidate
    /// `COST_HIGH`; that is added during ordering).
    pub fn pressure_at(&self, provider_id: &str, now_ms: u64) -> PressureFlags {
        self.quotas
            .get(provider_id)
            .map(|q| q.pressure_at(now_ms, &self.config))
            .unwrap_or_default()
    }

    pub fn snapshot_at(&self, provider_id: &str, now_ms: u64) -> Option<HealthSnapshot> {
        let h = self.health.get(provider_id)?;
        let quota = self.quotas.get(provider_id);
        Some(HealthSnapshot {
            provider_id: h.provider_id.clone(),
            requests: h.requests,
            successes: h.successes,
            failures: h.failures,
            consecutive_failures: h.consecutive_failures,
            failure_rate: h.failure_rate(),
            recent_failure_rate: h.recent_failure_rate(),
            latency_ema_ms: h.latency_ema_ms(),
            peak_ewma_ms: h.peak_ewma_ms_at(now_ms),
            in_flight: self.in_flight(provider_id),
            health_score: h.score_at(now_ms),
            pressure: self
                .pressure_at(provider_id, now_ms)
                .names()
                .into_iter()
                .map(str::to_string)
                .collect(),
            quota_utilization: quota.and_then(|q| q.quota_utilization()),
            budget_utilization: quota.and_then(|q| q.budget_utilization()),
        })
    }

    /// Order plain providers (weight 1.0, no cost) for a session.
    pub fn order_providers(
        &self,
        providers: &[ProviderConfig],
        session_id: Option<&str>,
    ) -> Vec<ScoredCandidate> {
        self.order_providers_at(providers, session_id, unified_core::now_ms() as u64)
    }

    pub fn order_providers_at(
        &self,
        providers: &[ProviderConfig],
        session_id: Option<&str>,
        now_ms: u64,
    ) -> Vec<ScoredCandidate> {
        let inputs: Vec<CandidateInput> =
            providers.iter().cloned().map(CandidateInput::new).collect();
        self.order_candidates_at(&inputs, session_id, now_ms)
    }

    /// Score and order candidates for one request. Eligible candidates come
    /// first, best effective score first — this is the failover order.
    /// Ineligible candidates (disabled, zero weight, blocking pressure)
    /// follow, marked, so callers can log *why* nothing was selectable.
    pub fn order_candidates(
        &self,
        inputs: &[CandidateInput],
        session_id: Option<&str>,
    ) -> Vec<ScoredCandidate> {
        self.order_candidates_at(inputs, session_id, unified_core::now_ms() as u64)
    }

    pub fn order_candidates_at(
        &self,
        inputs: &[CandidateInput],
        session_id: Option<&str>,
        now_ms: u64,
    ) -> Vec<ScoredCandidate> {
        let session = session_id.filter(|s| !s.is_empty());

        // First pass: health, pressure, eligibility (affinity needs the
        // eligible set before it can pick a winner).
        struct Partial {
            input: CandidateInput,
            input_index: usize,
            in_flight: u32,
            peak_ewma_ms: Option<f64>,
            health_score: f64,
            pressure: PressureFlags,
            eligible: bool,
            reasons: Vec<&'static str>,
            /// Extra demotion from breaker/pool state (half-open, pool
            /// nearly exhausted); 1.0 = none.
            state_factor: f64,
        }
        let mut partials: Vec<Partial> = inputs
            .iter()
            .enumerate()
            .map(|(input_index, input)| {
                let id = &input.provider.id;
                let health_score = self.health_score_at(id, now_ms);
                let mut pressure = self.pressure_at(id, now_ms);
                if input
                    .cost_per_request_micros
                    .map(|c| c >= self.config.expensive_cost_micros)
                    .unwrap_or(false)
                {
                    pressure.insert(PressureFlags::COST_HIGH);
                }
                let mut reasons = Vec::new();
                let mut eligible = true;
                if !input.provider.enabled {
                    eligible = false;
                    reasons.push("disabled");
                }
                if !input.weight.is_finite() || input.weight <= 0.0 {
                    eligible = false;
                    reasons.push("zero_weight");
                }
                if pressure.is_blocking() {
                    eligible = false;
                    reasons.extend(pressure.names());
                } else if !pressure.is_empty() {
                    reasons.extend(pressure.names());
                }
                match self.health.get(id) {
                    None => reasons.push("unknown_health"),
                    Some(h) if h.is_degraded_at(now_ms, 0.5) => reasons.push("degraded"),
                    _ => {}
                }
                // Registered breaker / credential pool gate eligibility:
                // open or retired circuit and an exhausted pool are
                // blocking; half-open and a pool down to its last key
                // only demote (probe traffic / scarce capacity).
                let mut state_factor = 1.0;
                if let Some(breaker) = self.breakers.get(id) {
                    match breaker.state_at(now_ms) {
                        BreakerState::Open => {
                            eligible = false;
                            reasons.push("circuit_open");
                        }
                        BreakerState::Retired => {
                            eligible = false;
                            reasons.push("circuit_retired");
                        }
                        BreakerState::HalfOpen => {
                            state_factor *= 0.5;
                            reasons.push("circuit_half_open");
                        }
                        BreakerState::Degraded => reasons.push("circuit_degraded"),
                        BreakerState::Closed => {}
                    }
                }
                if let Some(pool) = self.pools.get(id) {
                    let exhaustion = pool.exhaustion_at(now_ms);
                    if exhaustion.is_exhausted() {
                        eligible = false;
                        reasons.push("credential_pool_exhausted");
                    } else if exhaustion.available == 1 && exhaustion.total > 1 {
                        state_factor *= 0.8;
                        reasons.push("credential_pool_low");
                    }
                }
                Partial {
                    input_index,
                    in_flight: input
                        .in_flight
                        .saturating_add(self.in_flight(id)),
                    peak_ewma_ms: self.peak_ewma_ms_at(id, now_ms),
                    input: input.clone(),
                    health_score,
                    pressure,
                    eligible,
                    reasons,
                    state_factor,
                }
            })
            .collect();

        // Session affinity winner: rendezvous hash among candidates that
        // are eligible and not near-dead. Affinity must never pin a
        // session to a provider that is down or out of quota.
        let affinity_winner: Option<String> = session.and_then(|s| {
            partials
                .iter()
                .filter(|p| p.eligible && p.health_score >= self.config.affinity_min_health)
                .max_by(|a, b| {
                    rendezvous_score(s, &a.input.provider.id)
                        .partial_cmp(&rendezvous_score(s, &b.input.provider.id))
                        .unwrap_or(std::cmp::Ordering::Equal)
                        .then_with(|| b.input.provider.id.cmp(&a.input.provider.id))
                })
                .map(|p| p.input.provider.id.clone())
        });

        let mut scored: Vec<ScoredCandidate> = partials
            .drain(..)
            .map(|mut p| {
                let affinity = affinity_winner.as_deref() == Some(p.input.provider.id.as_str());
                if affinity {
                    p.reasons.push("session_affinity");
                }
                let effective_score = if p.eligible {
                    let weight = p.input.weight.min(100.0);
                    let affinity_factor = if affinity {
                        1.0 + self.config.affinity_bonus
                    } else {
                        1.0
                    };
                    p.health_score
                        * priority_factor(p.input.provider.priority)
                        * weight
                        * affinity_factor
                        * p.state_factor
                        * self.config.pressure_factor(p.pressure)
                } else {
                    0.0
                };
                ScoredCandidate {
                    provider: p.input.provider,
                    weight: p.input.weight,
                    health_score: p.health_score,
                    effective_score,
                    affinity,
                    pressure: p.pressure,
                    eligible: p.eligible,
                    reasons: p.reasons,
                    input_index: p.input_index,
                    in_flight: p.in_flight,
                    peak_ewma_ms: p.peak_ewma_ms,
                    cost_per_request_micros: p.input.cost_per_request_micros,
                }
            })
            .collect();

        // Eligible first, then effective score desc, then priority asc,
        // then id asc — fully deterministic for identical inputs.
        scored.sort_by(|a, b| {
            b.eligible
                .cmp(&a.eligible)
                .then_with(|| {
                    b.effective_score
                        .partial_cmp(&a.effective_score)
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .then_with(|| a.provider.priority.cmp(&b.provider.priority))
                .then_with(|| a.provider.id.cmp(&b.provider.id))
        });
        scored
    }

    /// Best eligible candidate, or `None` when nothing is selectable
    /// (fail closed — the caller reports the honest error).
    pub fn pick(
        &self,
        inputs: &[CandidateInput],
        session_id: Option<&str>,
    ) -> Option<ScoredCandidate> {
        self.pick_at(inputs, session_id, unified_core::now_ms() as u64)
    }

    pub fn pick_at(
        &self,
        inputs: &[CandidateInput],
        session_id: Option<&str>,
        now_ms: u64,
    ) -> Option<ScoredCandidate> {
        self.order_candidates_at(inputs, session_id, now_ms)
            .into_iter()
            .find(|c| c.eligible)
    }

    /// Ordered provider×credential attempt plan for one request: the
    /// failover order of [`HealthRegistry::order_candidates_at`], with
    /// each pooled provider expanded into one attempt per available
    /// credential (pool failover order, each key at most once) and
    /// half-open providers contributing a single probe attempt.
    /// Ineligible providers contribute nothing. `max_attempts = 0`
    /// means unbounded. The plan is a snapshot: the loop must still
    /// reserve credentials / acquire breaker permits per attempt, as
    /// concurrent requests may change state between plan and use.
    pub fn failover_plan_at(
        &self,
        inputs: &[CandidateInput],
        session_id: Option<&str>,
        now_ms: u64,
        max_attempts: usize,
    ) -> Vec<FailoverAttempt> {
        let mut plan: Vec<FailoverAttempt> = Vec::new();
        for cand in self.order_candidates_at(inputs, session_id, now_ms) {
            if !cand.eligible {
                continue;
            }
            let provider_id = cand.provider.id.clone();
            let probe = self
                .breakers
                .get(&provider_id)
                .map(|b| b.state_at(now_ms) == BreakerState::HalfOpen)
                .unwrap_or(false);
            match self.pools.get(&provider_id) {
                Some(pool) => {
                    let snapshot = pool.snapshot_at(now_ms);
                    for index in pool.order_at(&[], now_ms) {
                        let entry = &snapshot[index];
                        if !entry.enabled || entry.cooling {
                            continue;
                        }
                        // Quota-blocked credentials are unavailable too;
                        // exhaustion already gated the provider, this
                        // filters the individual key.
                        if pool.creds[index]
                            .quota_blocked_at(now_ms, &self.config)
                        {
                            continue;
                        }
                        plan.push(FailoverAttempt {
                            provider_id: provider_id.clone(),
                            credential_id: Some(entry.id.clone()),
                            credential_index: Some(index),
                            probe,
                            reasons: cand.reasons.clone(),
                        });
                        if probe {
                            break; // one probe attempt per provider
                        }
                    }
                }
                None => plan.push(FailoverAttempt {
                    provider_id,
                    credential_id: None,
                    credential_index: None,
                    probe,
                    reasons: cand.reasons.clone(),
                }),
            }
            if max_attempts > 0 && plan.len() >= max_attempts {
                plan.truncate(max_attempts);
                break;
            }
        }
        plan
    }

    /// Weighted selection across sessions: the session hash picks a point
    /// in the total effective-score weight, so over many sessions traffic
    /// splits roughly in proportion to health × priority × weight, while
    /// any single session always lands on the same provider (given the
    /// same candidate set and scores). Without a session this is just
    /// [`HealthRegistry::pick_at`]. Use `order_candidates_at` for the
    /// failover list behind the pick.
    pub fn weighted_pick_at(
        &self,
        inputs: &[CandidateInput],
        session_id: Option<&str>,
        now_ms: u64,
    ) -> Option<ScoredCandidate> {
        let ordered = self.order_candidates_at(inputs, session_id, now_ms);
        let eligible: Vec<ScoredCandidate> =
            ordered.into_iter().filter(|c| c.eligible).collect();
        let session = match session_id.filter(|s| !s.is_empty()) {
            Some(s) => s,
            None => return eligible.into_iter().next(),
        };
        let total: f64 = eligible.iter().map(|c| c.effective_score).sum();
        if !(total > 0.0) || !total.is_finite() {
            return eligible.into_iter().next();
        }
        // Walk in provider-id order so the mapping depends only on the
        // scores, not on the failover sort.
        let mut by_id = eligible;
        by_id.sort_by(|a, b| a.provider.id.cmp(&b.provider.id));
        let mut threshold = hash_to_unit(session_hash(session)) * total;
        let last = by_id.len() - 1;
        for (i, cand) in by_id.into_iter().enumerate() {
            if threshold < cand.effective_score || i == last {
                return Some(cand);
            }
            threshold -= cand.effective_score;
        }
        None // unreachable: the loop returns at `last`
    }

    pub fn weighted_pick(
        &self,
        inputs: &[CandidateInput],
        session_id: Option<&str>,
    ) -> Option<ScoredCandidate> {
        self.weighted_pick_at(inputs, session_id, unified_core::now_ms() as u64)
    }

    /// True when `provider` may take a rotated first pick at `now_ms`:
    /// enabled, no blocking quota/rate-limit pressure (cooldowns
    /// included), circuit breaker not open/retired/half-open
    /// (half-open is probe-only traffic, never a rotated first pick;
    /// a merely degraded breaker — failures below the open threshold —
    /// still rotates, the breaker itself decides when to stop), and
    /// credential pool not exhausted. Health *scores* deliberately do
    /// not gate rotation: the operator asked for an even split among
    /// equal-priority providers, and a latency-based exclusion would
    /// silently un-even it and could starve a slow provider forever.
    fn rotation_healthy_at(&self, provider: &ProviderConfig, now_ms: u64) -> bool {
        if !provider.enabled || self.pressure_at(&provider.id, now_ms).is_blocking() {
            return false;
        }
        if let Some(breaker) = self.breakers.get(&provider.id) {
            if matches!(
                breaker.state_at(now_ms),
                BreakerState::Open | BreakerState::Retired | BreakerState::HalfOpen
            ) {
                return false;
            }
        }
        if let Some(pool) = self.pools.get(&provider.id) {
            if pool.exhaustion_at(now_ms).is_exhausted() {
                return false;
            }
        }
        true
    }

    /// Strict-priority candidate order with opt-in same-priority
    /// round-robin rotation — the order the gateway's failover loop
    /// walks. Input is the enabled providers serving one model (any
    /// order; a stable priority sort is applied here so strict
    /// priority across tiers holds regardless of the caller).
    ///
    /// Flag OFF (default): returns the strict-priority order unchanged
    /// (declaration order inside a tier) and advances no cursor — the
    /// pre-rotation behaviour, byte for byte.
    ///
    /// Flag ON: inside each priority tier, the *healthy* providers
    /// (see [`HealthRegistry::rotation_healthy_at`]) are rotated left
    /// by that tier-set's cursor, so consecutive requests start at
    /// consecutive healthy providers and first picks distribute evenly
    /// (counts differ by at most one over any run). Unhealthy tier
    /// members (open breaker / cooldown / exhausted pool)
    /// never receive a rotated first pick; they keep their relative
    /// order after the healthy block, still inside their tier, so
    /// failover reaches them before any lower-priority tier and the
    /// loop's own breaker/cooldown skips still apply. Rotation never
    /// crosses a priority boundary and never drops a provider.
    pub fn rotate_same_priority_at(
        &mut self,
        providers: Vec<ProviderConfig>,
        now_ms: u64,
    ) -> Vec<ProviderConfig> {
        let mut providers = providers;
        // Stable: declaration order survives inside a tier.
        providers.sort_by_key(|p| p.priority);
        if !self.config.same_priority_rotation {
            return providers;
        }
        let mut out: Vec<ProviderConfig> = Vec::with_capacity(providers.len());
        let mut tier_start = 0;
        while tier_start < providers.len() {
            let priority = providers[tier_start].priority;
            let mut tier_end = tier_start + 1;
            while tier_end < providers.len() && providers[tier_end].priority == priority {
                tier_end += 1;
            }
            let (mut healthy, rest): (Vec<ProviderConfig>, Vec<ProviderConfig>) = providers
                [tier_start..tier_end]
                .iter()
                .cloned()
                .partition(|p| self.rotation_healthy_at(p, now_ms));
            if healthy.len() >= 2 {
                let key = (
                    priority,
                    healthy.iter().map(|p| p.id.clone()).collect::<Vec<_>>(),
                );
                let cursor = self.rotation_cursors.entry(key).or_insert(0);
                let offset = (*cursor % healthy.len() as u64) as usize;
                *cursor = cursor.wrapping_add(1);
                healthy.rotate_left(offset);
            }
            out.extend(healthy);
            out.extend(rest);
            tier_start = tier_end;
        }
        out
    }

    /// [`HealthRegistry::rotate_same_priority_at`] at the wall clock.
    pub fn rotate_same_priority(
        &mut self,
        providers: Vec<ProviderConfig>,
    ) -> Vec<ProviderConfig> {
        self.rotate_same_priority_at(providers, unified_core::now_ms() as u64)
    }

    /// Healthy for strategy selection: eligible (enabled, weight > 0,
    /// no blocking pressure, circuit not open/retired, pool not
    /// exhausted), health at/above the strategy floor, and circuit
    /// not half-open (probe traffic is never a strategy first pick).
    fn strategy_healthy_at(&self, cand: &ScoredCandidate, now_ms: u64) -> bool {
        if !cand.eligible || cand.health_score < self.config.strategy_min_health {
            return false;
        }
        !matches!(
            self.breakers.get(cand.provider_id()).map(|b| b.state_at(now_ms)),
            Some(BreakerState::HalfOpen | BreakerState::Open | BreakerState::Retired)
        )
    }

    /// P2C load metric: `peak_ewma × (in_flight + 1)`. No latency
    /// sample yet counts as the latency target (neutral prior: an
    /// unexplored provider neither wins nor loses by default).
    fn p2c_load(&self, cand: &ScoredCandidate) -> f64 {
        let peak = cand
            .peak_ewma_ms
            .filter(|v| v.is_finite() && *v >= 0.0)
            .unwrap_or_else(|| self.config.latency_target_ms.max(1.0));
        peak * (cand.in_flight as f64 + 1.0)
    }

    /// Core strategy ordering (pure: no cursor/counter mutation).
    /// Returns every candidate exactly once — strategy tier first
    /// (winner at the head), then remaining eligible in strict
    /// priority order, then ineligible in strict priority order —
    /// plus the selection metadata for the head, when one exists.
    fn strategy_order_at(
        &self,
        inputs: &[CandidateInput],
        seed: u64,
        now_ms: u64,
    ) -> (Vec<ScoredCandidate>, Option<StrategySelection>) {
        let scored = self.order_candidates_at(inputs, None, now_ms);
        let strategy = self.config.strategy;
        // Strict order = priority asc, declaration order inside a tier.
        let strict_key = |c: &ScoredCandidate| (c.provider.priority, c.input_index);

        if strategy == RoutingStrategy::StrictPriority {
            let mut ordered = scored;
            ordered.sort_by_key(strict_key);
            let selection = ordered.iter().find(|c| c.eligible).map(|c| StrategySelection {
                candidate: c.clone(),
                strategy,
                reason: "strict_priority",
                sampled_provider_ids: Vec::new(),
                metric: c.provider.priority as f64,
                degraded_fallback: false,
            });
            return (ordered, selection);
        }

        let eligible: Vec<ScoredCandidate> =
            scored.iter().filter(|c| c.eligible).cloned().collect();
        if eligible.is_empty() {
            let mut ordered = scored;
            ordered.sort_by_key(strict_key);
            return (ordered, None);
        }
        let healthy: Vec<ScoredCandidate> = eligible
            .iter()
            .filter(|c| self.strategy_healthy_at(c, now_ms))
            .cloned()
            .collect();
        let degraded_fallback = healthy.is_empty();
        let pool = if degraded_fallback { &eligible } else { &healthy };
        let tier_priority = pool.iter().map(|c| c.provider.priority).min().unwrap_or(0);
        // Canonical id order inside the tier: the seeded draw must
        // depend on the candidate set, not declaration order.
        let mut tier: Vec<ScoredCandidate> = pool
            .iter()
            .filter(|c| c.provider.priority == tier_priority)
            .cloned()
            .collect();
        tier.sort_by(|a, b| a.provider.id.cmp(&b.provider.id));

        let mut rng = SeededRng::new(seed);
        let (reason, sampled, metric, tier_ordered): (
            &'static str,
            Vec<String>,
            f64,
            Vec<ScoredCandidate>,
        ) = match strategy {
            RoutingStrategy::Weighted => {
                // Efraimidis–Spirakis A-ES keys u^(1/w), descending:
                // a weighted random permutation, so the head is a
                // weight-proportional pick and the tail is a sensible
                // failover order behind it.
                let mut keyed: Vec<(f64, ScoredCandidate)> = tier
                    .into_iter()
                    .map(|c| {
                        let u = 1.0 - rng.next_unit(); // (0, 1]
                        (u.powf(1.0 / c.weight.min(100.0)), c)
                    })
                    .collect();
                keyed.sort_by(|a, b| {
                    b.0.partial_cmp(&a.0)
                        .unwrap_or(std::cmp::Ordering::Equal)
                        .then_with(|| a.1.provider.id.cmp(&b.1.provider.id))
                });
                let ordered: Vec<ScoredCandidate> =
                    keyed.into_iter().map(|(_, c)| c).collect();
                let metric = ordered.first().map(|c| c.weight).unwrap_or(0.0);
                ("weighted", Vec::new(), metric, ordered)
            }
            RoutingStrategy::P2cPeakEwma => {
                let (winner_idx, sampled) = if tier.len() == 1 {
                    (0, vec![tier[0].provider.id.clone()])
                } else {
                    let first = rng.next_below(tier.len());
                    // Second draw from the remaining candidates.
                    let mut second = rng.next_below(tier.len() - 1);
                    if second >= first {
                        second += 1;
                    }
                    let sampled = vec![
                        tier[first].provider.id.clone(),
                        tier[second].provider.id.clone(),
                    ];
                    let winner = if self.p2c_load(&tier[second]) < self.p2c_load(&tier[first]) {
                        second
                    } else {
                        first
                    };
                    (winner, sampled)
                };
                let metric = self.p2c_load(&tier[winner_idx]);
                let winner = tier[winner_idx].clone();
                let mut rest: Vec<ScoredCandidate> = tier
                    .into_iter()
                    .enumerate()
                    .filter(|(i, _)| *i != winner_idx)
                    .map(|(_, c)| c)
                    .collect();
                rest.sort_by(|a, b| {
                    self.p2c_load(a)
                        .partial_cmp(&self.p2c_load(b))
                        .unwrap_or(std::cmp::Ordering::Equal)
                        .then_with(|| a.provider.id.cmp(&b.provider.id))
                });
                let mut ordered = vec![winner];
                ordered.extend(rest);
                ("p2c_peak_ewma", sampled, metric, ordered)
            }
            RoutingStrategy::LeastBusy => {
                let min_flight = tier.iter().map(|c| c.in_flight).min().unwrap_or(0);
                let ties: Vec<usize> = tier
                    .iter()
                    .enumerate()
                    .filter(|(_, c)| c.in_flight == min_flight)
                    .map(|(i, _)| i)
                    .collect();
                // Seeded tie-break: sequential requests (in-flight
                // back to zero between them) still spread instead of
                // herding onto the first provider.
                let winner_idx = ties[rng.next_below(ties.len())];
                let winner = tier[winner_idx].clone();
                let mut rest: Vec<ScoredCandidate> = tier
                    .into_iter()
                    .enumerate()
                    .filter(|(i, _)| *i != winner_idx)
                    .map(|(_, c)| c)
                    .collect();
                rest.sort_by(|a, b| {
                    a.in_flight
                        .cmp(&b.in_flight)
                        .then_with(|| {
                            self.p2c_load(a)
                                .partial_cmp(&self.p2c_load(b))
                                .unwrap_or(std::cmp::Ordering::Equal)
                        })
                        .then_with(|| a.provider.id.cmp(&b.provider.id))
                });
                let mut ordered = vec![winner];
                ordered.extend(rest);
                ("least_busy", Vec::new(), min_flight as f64, ordered)
            }
            RoutingStrategy::CostAware => {
                let known: Vec<u64> =
                    tier.iter().filter_map(|c| c.cost_per_request_micros).collect();
                if known.is_empty() {
                    // No price data anywhere in the tier: unknown is
                    // not free, so keep strict priority (declaration
                    // order inside the tier) and say so.
                    let mut ordered = tier;
                    ordered.sort_by_key(|c| c.input_index);
                    ("cost_unknown_priority_fallback", Vec::new(), -1.0, ordered)
                } else {
                    let cheapest = *known.iter().min().unwrap();
                    let ties: Vec<usize> = tier
                        .iter()
                        .enumerate()
                        .filter(|(_, c)| c.cost_per_request_micros == Some(cheapest))
                        .map(|(i, _)| i)
                        .collect();
                    let winner_idx = ties[rng.next_below(ties.len())];
                    let winner = tier[winner_idx].clone();
                    let mut rest: Vec<ScoredCandidate> = tier
                        .into_iter()
                        .enumerate()
                        .filter(|(i, _)| *i != winner_idx)
                        .map(|(_, c)| c)
                        .collect();
                    // Known costs ascending, unknown costs last.
                    rest.sort_by(|a, b| {
                        a.cost_per_request_micros
                            .unwrap_or(u64::MAX)
                            .cmp(&b.cost_per_request_micros.unwrap_or(u64::MAX))
                            .then_with(|| a.provider.id.cmp(&b.provider.id))
                    });
                    let mut ordered = vec![winner];
                    ordered.extend(rest);
                    ("cost_aware", Vec::new(), cheapest as f64, ordered)
                }
            }
            RoutingStrategy::StrictPriority => unreachable!("handled above"),
        };

        let selection = tier_ordered.first().map(|c| StrategySelection {
            candidate: c.clone(),
            strategy,
            reason,
            sampled_provider_ids: sampled,
            metric,
            degraded_fallback,
        });

        // Assemble: strategy tier, then other eligible (strict), then
        // ineligible (strict). Identity is input_index, so duplicate
        // provider ids cannot drop or duplicate a candidate.
        let tier_indices: Vec<usize> =
            tier_ordered.iter().map(|c| c.input_index).collect();
        let mut rest_eligible: Vec<ScoredCandidate> = scored
            .iter()
            .filter(|c| c.eligible && !tier_indices.contains(&c.input_index))
            .cloned()
            .collect();
        rest_eligible.sort_by_key(strict_key);
        let mut ineligible: Vec<ScoredCandidate> =
            scored.iter().filter(|c| !c.eligible).cloned().collect();
        ineligible.sort_by_key(strict_key);
        let mut ordered = tier_ordered;
        ordered.extend(rest_eligible);
        ordered.extend(ineligible);
        (ordered, selection)
    }

    /// Pick the first candidate under the configured strategy.
    /// Pure (no rotation cursor or counter moves); `seed` drives the
    /// seeded draw for weighted/P2C/least-busy-tie/cost-tie — pass a
    /// per-request seed (e.g. `session_hash(session) ^ counter`) so
    /// consecutive requests draw independently while any single
    /// request stays reproducible. `None` = nothing eligible.
    pub fn select_strategy_at(
        &self,
        inputs: &[CandidateInput],
        seed: u64,
        now_ms: u64,
    ) -> Option<StrategySelection> {
        self.strategy_order_at(inputs, seed, now_ms).1
    }

    pub fn select_strategy(
        &self,
        inputs: &[CandidateInput],
        seed: u64,
    ) -> Option<StrategySelection> {
        self.select_strategy_at(inputs, seed, unified_core::now_ms() as u64)
    }

    /// Full failover order under the configured strategy: strategy
    /// winner first, then the rest of its tier, then remaining
    /// eligible and ineligible candidates in strict priority order.
    /// Every input appears exactly once.
    ///
    /// Default strict priority returns the historical order
    /// byte-for-byte (stable priority, declaration order in tier);
    /// with `same_priority_rotation` also enabled it returns exactly
    /// [`HealthRegistry::rotate_same_priority_at`]'s order and
    /// advances that cursor once, as the gateway loop expects.
    pub fn order_strategy_at(
        &mut self,
        inputs: &[CandidateInput],
        seed: u64,
        now_ms: u64,
    ) -> Vec<ScoredCandidate> {
        if self.config.strategy == RoutingStrategy::StrictPriority
            && self.config.same_priority_rotation
        {
            let providers: Vec<ProviderConfig> =
                inputs.iter().map(|i| i.provider.clone()).collect();
            let rotated = self.rotate_same_priority_at(providers, now_ms);
            let scored = self.order_candidates_at(inputs, None, now_ms);
            // Map rotated providers back to scored candidates; queue
            // per id so duplicates keep their own rows.
            let mut queues: HashMap<String, Vec<ScoredCandidate>> = HashMap::new();
            for cand in scored {
                queues.entry(cand.provider.id.clone()).or_default().push(cand);
            }
            let mut ordered = Vec::with_capacity(inputs.len());
            for provider in rotated {
                if let Some(queue) = queues.get_mut(&provider.id) {
                    if !queue.is_empty() {
                        ordered.push(queue.remove(0));
                    }
                }
            }
            return ordered;
        }
        self.strategy_order_at(inputs, seed, now_ms).0
    }

    pub fn order_strategy(
        &mut self,
        inputs: &[CandidateInput],
        seed: u64,
    ) -> Vec<ScoredCandidate> {
        self.order_strategy_at(inputs, seed, unified_core::now_ms() as u64)
    }
}

// ---------------------------------------------------------------------------
// Credential pools (NexaRoute http_adapter credential discipline)
// ---------------------------------------------------------------------------

/// Tunables for a [`CredentialPool`]. Defaults mirror NexaRoute:
/// 401/403 cool 15 min, 402 cools 1 h, 429 honours a bounded
/// `Retry-After` (default/cap 60 s), other credential failures 10 min,
/// session pins live 1 h and are capped at 1024 entries.
#[derive(Debug, Clone, PartialEq)]
pub struct CredentialPoolConfig {
    pub auth_cooldown_ms: u64,
    pub payment_cooldown_ms: u64,
    pub rate_limit_default_ms: u64,
    pub rate_limit_cap_ms: u64,
    pub generic_cooldown_ms: u64,
    /// Consecutive non-status failures (network/timeout) before a
    /// credential cools down. `0` disables generic-failure cooldown.
    pub generic_failure_threshold: u32,
    pub session_pin_ttl_ms: u64,
    pub session_pin_max: usize,
}

impl Default for CredentialPoolConfig {
    fn default() -> Self {
        Self {
            auth_cooldown_ms: 15 * 60_000,
            payment_cooldown_ms: 60 * 60_000,
            rate_limit_default_ms: 60_000,
            rate_limit_cap_ms: 60_000,
            generic_cooldown_ms: 10 * 60_000,
            generic_failure_threshold: 3,
            session_pin_ttl_ms: 60 * 60_000,
            session_pin_max: 1024,
        }
    }
}

/// One credential in a pool. `id` is an operator label (e.g. `key-2`),
/// never the secret itself; the caller maps id → secret outside routing.
#[derive(Debug, Clone)]
pub struct CredentialEntry {
    pub id: String,
    /// Minimum tier wins: only credentials in the lowest priority tier
    /// among available ones compete (NexaRoute `Priority`).
    pub priority: i32,
    /// Scales effective load (`active / weight`); `<= 0`/non-finite → 1.
    pub weight: f64,
    pub enabled: bool,
    pub quota: QuotaState,
}

impl CredentialEntry {
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            priority: 0,
            weight: 1.0,
            enabled: true,
            quota: QuotaState::default(),
        }
    }
    pub fn with_priority(mut self, priority: i32) -> Self {
        self.priority = priority;
        self
    }
    pub fn with_weight(mut self, weight: f64) -> Self {
        self.weight = weight;
        self
    }
    pub fn disabled(mut self) -> Self {
        self.enabled = false;
        self
    }
    fn effective_weight(&self) -> f64 {
        if self.weight.is_finite() && self.weight > 0.0 {
            self.weight
        } else {
            1.0
        }
    }
}

#[derive(Debug, Clone)]
struct CredentialState {
    entry: CredentialEntry,
    health: ProviderHealth,
    active: u32,
    failures: u32,
    last_status: Option<u16>,
    cooldown_until_ms: Option<u64>,
    last_used_ms: Option<u64>,
}

impl CredentialState {
    fn cooling_at(&self, now_ms: u64) -> bool {
        self.cooldown_until_ms.map(|u| now_ms < u).unwrap_or(false)
    }
    fn quota_blocked_at(&self, now_ms: u64, cfg: &RoutingConfig) -> bool {
        self.entry.quota.pressure_at(now_ms, cfg).is_blocking()
    }
    fn available_at(&self, now_ms: u64, cfg: &RoutingConfig) -> bool {
        self.entry.enabled && !self.cooling_at(now_ms) && !self.quota_blocked_at(now_ms, cfg)
    }
    /// Tournament load: in-flight per weight, inflated as health drops so
    /// a proven-healthy credential beats an equally loaded failing one.
    fn load_at(&self, now_ms: u64) -> f64 {
        let health = self.health.score_at(now_ms).max(0.05);
        (self.active as f64 / self.entry.effective_weight()) / health
    }
}

/// Why a credential was chosen (redacted explain surface, NexaRoute
/// `CredentialSelection.Reason`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum CredentialChoiceReason {
    Affinity,
    OnlyAvailable,
    LeastLoaded,
}

/// A reserved credential. The caller must [`CredentialPool::release`] it
/// when the attempt finishes (success, failure, or body fully read), so
/// `active` reflects long-lived streams, not just time-to-first-byte.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CredentialLease {
    pub index: usize,
    pub id: String,
    pub tier: i32,
    pub reason: CredentialChoiceReason,
}

/// Pool exhaustion diagnosis: why nothing was selectable and when the
/// earliest credential returns. `retry_after_ms` follows NexaRoute and
/// only counts 429 cooldowns; `next_available_ms` counts every blocker
/// with a known deadline (cooldown / rate-limit).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PoolExhaustion {
    pub total: usize,
    pub available: usize,
    pub cooling: usize,
    pub disabled: usize,
    pub quota_blocked: usize,
    pub next_available_ms: Option<u64>,
    pub retry_after_ms: Option<u64>,
}

impl PoolExhaustion {
    pub fn is_exhausted(&self) -> bool {
        self.available == 0
    }
}

/// Redacted per-credential snapshot (no secret material exists here).
#[derive(Debug, Clone, Serialize)]
pub struct CredentialSnapshot {
    pub index: usize,
    pub id: String,
    pub priority: i32,
    pub weight: f64,
    pub enabled: bool,
    pub active: u32,
    pub failures: u32,
    pub requests: u64,
    pub health_score: f64,
    pub last_status: Option<u16>,
    pub cooling: bool,
    pub cooldown_until_ms: Option<u64>,
}

/// A provider's credential pool: rotation, per-credential cooldown /
/// health / quota, session affinity, and exhaustion. Not internally
/// synchronized — wrap in a `Mutex` if shared (as with the registry).
#[derive(Debug, Clone)]
pub struct CredentialPool {
    config: CredentialPoolConfig,
    routing: RoutingConfig,
    creds: Vec<CredentialState>,
    rr: u64,
    /// session-hash → (credential index, expiry). Hashes only, never raw
    /// session ids.
    pins: HashMap<u64, (usize, u64)>,
}

impl CredentialPool {
    /// Duplicate ids collapse to their first occurrence (NexaRoute
    /// collapses exact-duplicate keys the same way).
    pub fn new(entries: Vec<CredentialEntry>) -> Self {
        Self::with_config(entries, CredentialPoolConfig::default())
    }

    pub fn with_config(entries: Vec<CredentialEntry>, config: CredentialPoolConfig) -> Self {
        let mut seen: Vec<String> = Vec::new();
        let mut creds = Vec::new();
        for entry in entries {
            if entry.id.is_empty() || seen.contains(&entry.id) {
                continue;
            }
            seen.push(entry.id.clone());
            let health = ProviderHealth::new(entry.id.clone());
            creds.push(CredentialState {
                entry,
                health,
                active: 0,
                failures: 0,
                last_status: None,
                cooldown_until_ms: None,
                last_used_ms: None,
            });
        }
        Self {
            config,
            routing: RoutingConfig::default(),
            creds,
            rr: 0,
            pins: HashMap::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.creds.len()
    }
    pub fn is_empty(&self) -> bool {
        self.creds.is_empty()
    }

    /// Statuses that blame the credential and justify rotating to the
    /// next one (NexaRoute `credentialRetryStatus`).
    pub fn is_credential_retry_status(status: u16) -> bool {
        matches!(status, 401 | 402 | 403 | 429)
    }

    fn available_indices(&self, excluded: &[usize], now_ms: u64) -> Vec<usize> {
        self.creds
            .iter()
            .enumerate()
            .filter(|(i, c)| !excluded.contains(i) && c.available_at(now_ms, &self.routing))
            .map(|(i, _)| i)
            .collect()
    }

    pub fn available_count_at(&self, now_ms: u64) -> usize {
        self.available_indices(&[], now_ms).len()
    }

    pub fn exhaustion_at(&self, now_ms: u64) -> PoolExhaustion {
        let mut out = PoolExhaustion {
            total: self.creds.len(),
            available: 0,
            cooling: 0,
            disabled: 0,
            quota_blocked: 0,
            next_available_ms: None,
            retry_after_ms: None,
        };
        for c in &self.creds {
            if !c.entry.enabled {
                out.disabled += 1;
                continue;
            }
            if c.available_at(now_ms, &self.routing) {
                out.available += 1;
                continue;
            }
            if c.cooling_at(now_ms) {
                out.cooling += 1;
                let until = c.cooldown_until_ms.unwrap();
                out.next_available_ms = Some(out.next_available_ms.map_or(until, |n| n.min(until)));
                if c.last_status == Some(429) {
                    let wait = until.saturating_sub(now_ms);
                    out.retry_after_ms = Some(out.retry_after_ms.map_or(wait, |r| r.min(wait)));
                }
            } else if c.quota_blocked_at(now_ms, &self.routing) {
                out.quota_blocked += 1;
                if let Some(until) = c.entry.quota.rate_limited_until_ms {
                    if until > now_ms {
                        out.next_available_ms =
                            Some(out.next_available_ms.map_or(until, |n| n.min(until)));
                    }
                }
            }
        }
        out
    }

    /// Reserve one credential, NexaRoute Stage-C order: eligibility
    /// (enabled, not cooling, quota not blocking, not excluded) →
    /// minimum priority tier → live session pin inside that tier →
    /// two-candidate least-loaded tournament seeded by a round-robin
    /// cursor (`rr % n`, `(rr*7+1) % n`), tie-broken by fewer failures,
    /// then never-failed. `excluded` carries credentials already tried
    /// for this request, so failover never retries the same key.
    pub fn reserve_at(
        &mut self,
        excluded: &[usize],
        session_id: Option<&str>,
        now_ms: u64,
    ) -> Option<CredentialLease> {
        let available = self.available_indices(excluded, now_ms);
        if available.is_empty() {
            return None;
        }
        let min_tier = available
            .iter()
            .map(|&i| self.creds[i].entry.priority)
            .min()
            .unwrap();
        let tier: Vec<usize> = available
            .into_iter()
            .filter(|&i| self.creds[i].entry.priority == min_tier)
            .collect();

        let session_hash = session_id.filter(|s| !s.is_empty()).map(session_hash);
        let mut chosen: Option<usize> = None;
        let mut reason = CredentialChoiceReason::LeastLoaded;
        if let Some(hash) = session_hash {
            if let Some(&(idx, expires)) = self.pins.get(&hash) {
                if now_ms < expires && tier.contains(&idx) {
                    chosen = Some(idx);
                    reason = CredentialChoiceReason::Affinity;
                }
            }
        }
        let chosen = match chosen {
            Some(idx) => idx,
            None if tier.len() == 1 => {
                reason = CredentialChoiceReason::OnlyAvailable;
                tier[0]
            }
            None => {
                let n = tier.len() as u64;
                let a_pos = (self.rr % n) as usize;
                let mut b_pos = ((self.rr.wrapping_mul(7).wrapping_add(1)) % n) as usize;
                if b_pos == a_pos {
                    b_pos = (b_pos + 1) % tier.len();
                }
                let (first, second) = (tier[a_pos], tier[b_pos]);
                if self.less_loaded(second, first, now_ms) {
                    second
                } else {
                    first
                }
            }
        };
        self.rr = self.rr.wrapping_add(1);
        self.creds[chosen].active = self.creds[chosen].active.saturating_add(1);
        self.creds[chosen].last_used_ms = Some(now_ms);
        if let Some(hash) = session_hash {
            self.set_pin(hash, chosen, now_ms);
        }
        Some(CredentialLease {
            index: chosen,
            id: self.creds[chosen].entry.id.clone(),
            tier: min_tier,
            reason,
        })
    }

    fn less_loaded(&self, a: usize, b: usize, now_ms: u64) -> bool {
        let (ca, cb) = (&self.creds[a], &self.creds[b]);
        let (la, lb) = (ca.load_at(now_ms), cb.load_at(now_ms));
        if la != lb {
            return la < lb;
        }
        if ca.failures != cb.failures {
            return ca.failures < cb.failures;
        }
        ca.last_status.is_none() && cb.last_status.is_some()
    }

    fn set_pin(&mut self, hash: u64, idx: usize, now_ms: u64) {
        let max = self.config.session_pin_max.max(1);
        if self.pins.len() >= max && !self.pins.contains_key(&hash) {
            self.pins.retain(|_, &mut (_, expires)| now_ms < expires);
            // Still full: evict the pin expiring soonest (deterministic,
            // unlike NexaRoute's arbitrary map eviction).
            while self.pins.len() >= max {
                let victim = self
                    .pins
                    .iter()
                    .min_by_key(|(h, (_, expires))| (*expires, *h))
                    .map(|(h, _)| *h);
                match victim {
                    Some(h) => {
                        self.pins.remove(&h);
                    }
                    None => break,
                }
            }
        }
        let expires = now_ms.saturating_add(self.config.session_pin_ttl_ms);
        self.pins.insert(hash, (idx, expires));
    }

    /// Deterministic full failover order of credential indices: available
    /// first (tier, load, failures, health, index), then unavailable by
    /// earliest return. A caller walks this trying each key at most once.
    pub fn order_at(&self, excluded: &[usize], now_ms: u64) -> Vec<usize> {
        let mut idx: Vec<usize> = (0..self.creds.len())
            .filter(|i| !excluded.contains(i))
            .collect();
        idx.sort_by(|&a, &b| {
            let (ca, cb) = (&self.creds[a], &self.creds[b]);
            let (aa, ab) = (
                ca.available_at(now_ms, &self.routing),
                cb.available_at(now_ms, &self.routing),
            );
            ab.cmp(&aa)
                .then_with(|| ca.entry.priority.cmp(&cb.entry.priority))
                .then_with(|| {
                    if aa {
                        ca.load_at(now_ms)
                            .partial_cmp(&cb.load_at(now_ms))
                            .unwrap_or(std::cmp::Ordering::Equal)
                            .then_with(|| ca.failures.cmp(&cb.failures))
                    } else {
                        ca.cooldown_until_ms
                            .unwrap_or(u64::MAX)
                            .cmp(&cb.cooldown_until_ms.unwrap_or(u64::MAX))
                    }
                })
                .then_with(|| a.cmp(&b))
        });
        idx
    }

    pub fn release(&mut self, index: usize) {
        if let Some(c) = self.creds.get_mut(index) {
            c.active = c.active.saturating_sub(1);
        }
    }

    /// Success fully rehabilitates the credential: failures, cooldown,
    /// and last status clear (NexaRoute `markCredentialSuccess`).
    pub fn mark_success_at(&mut self, index: usize, latency_ms: f64, now_ms: u64) {
        if let Some(c) = self.creds.get_mut(index) {
            c.failures = 0;
            c.cooldown_until_ms = None;
            c.last_status = None;
            c.health.record_success_at(latency_ms, now_ms);
        }
    }

    /// Record an upstream status against a credential. Credential-retry
    /// statuses cool it down immediately (duration by status; 429 uses
    /// bounded `retry_after_ms`); other statuses only stain health.
    /// Returns the cooldown applied, if any.
    pub fn mark_status_at(
        &mut self,
        index: usize,
        status: u16,
        retry_after_ms: Option<u64>,
        now_ms: u64,
    ) -> Option<u64> {
        let cfg = self.config.clone();
        let c = self.creds.get_mut(index)?;
        c.last_status = Some(status);
        if (200..300).contains(&status) {
            c.failures = 0;
            c.cooldown_until_ms = None;
            c.last_status = None;
            c.health.record_success_at(0.0, now_ms);
            return None;
        }
        c.failures = c.failures.saturating_add(1);
        c.health.record_failure_at(None, now_ms);
        if !Self::is_credential_retry_status(status) {
            return None;
        }
        let cooldown = match status {
            402 => cfg.payment_cooldown_ms,
            429 => retry_after_ms
                .filter(|&ms| ms > 0)
                .unwrap_or(cfg.rate_limit_default_ms)
                .min(cfg.rate_limit_cap_ms.max(1)),
            401 | 403 => cfg.auth_cooldown_ms,
            _ => cfg.generic_cooldown_ms,
        };
        c.cooldown_until_ms = Some(now_ms.saturating_add(cooldown));
        Some(cooldown)
    }

    /// Non-status failure (network/timeout): cools only after
    /// `generic_failure_threshold` consecutive failures, with the
    /// cooldown doubling per extra failure (capped at 8×).
    pub fn mark_failure_at(&mut self, index: usize, now_ms: u64) -> Option<u64> {
        let cfg = self.config.clone();
        let c = self.creds.get_mut(index)?;
        c.failures = c.failures.saturating_add(1);
        c.health.record_failure_at(None, now_ms);
        let threshold = cfg.generic_failure_threshold;
        if threshold == 0 || c.failures < threshold {
            return None;
        }
        let extra = (c.failures - threshold).min(3);
        let cooldown = cfg.generic_cooldown_ms.saturating_mul(1u64 << extra);
        c.cooldown_until_ms = Some(now_ms.saturating_add(cooldown));
        Some(cooldown)
    }

    /// Record a status without failure/cooldown (model-entitlement 403:
    /// the key is fine, the model is restricted — rotating keys would be
    /// a bypass attempt and must not poison other models on this key).
    pub fn note_status_only(&mut self, index: usize, status: u16) {
        if let Some(c) = self.creds.get_mut(index) {
            c.last_status = Some(status);
        }
    }

    pub fn record_usage(&mut self, index: usize, units: u64, cost_micros: u64) {
        if let Some(c) = self.creds.get_mut(index) {
            c.entry.quota.record_usage(units, cost_micros);
        }
    }

    pub fn set_enabled(&mut self, index: usize, enabled: bool) {
        if let Some(c) = self.creds.get_mut(index) {
            c.entry.enabled = enabled;
        }
    }

    /// Manual rehabilitation (operator fixed the key): clears cooldown
    /// and failure stain without touching lifetime health counters.
    pub fn rehabilitate(&mut self, index: usize) {
        if let Some(c) = self.creds.get_mut(index) {
            c.failures = 0;
            c.cooldown_until_ms = None;
            c.last_status = None;
        }
    }

    pub fn snapshot_at(&self, now_ms: u64) -> Vec<CredentialSnapshot> {
        self.creds
            .iter()
            .enumerate()
            .map(|(index, c)| CredentialSnapshot {
                index,
                id: c.entry.id.clone(),
                priority: c.entry.priority,
                weight: c.entry.effective_weight(),
                enabled: c.entry.enabled,
                active: c.active,
                failures: c.failures,
                requests: c.health.requests,
                health_score: c.health.score_at(now_ms),
                last_status: c.last_status,
                cooling: c.cooling_at(now_ms),
                cooldown_until_ms: c.cooldown_until_ms.filter(|&u| now_ms < u),
            })
            .collect()
    }
}

/// Parse a `Retry-After` seconds value, bounded like NexaRoute
/// `parseRetryAfterBounded`: invalid/absent → fallback, over cap → cap.
pub fn parse_retry_after_ms(value: Option<&str>, fallback_ms: u64, cap_ms: u64) -> u64 {
    let cap = cap_ms.max(1);
    let fallback = if fallback_ms == 0 || fallback_ms > cap {
        cap
    } else {
        fallback_ms
    };
    match value.map(str::trim).filter(|v| !v.is_empty()) {
        Some(v) => match v.parse::<u64>() {
            Ok(secs) if secs > 0 => secs.saturating_mul(1000).min(cap),
            _ => fallback,
        },
        None => fallback,
    }
}

// ---------------------------------------------------------------------------
// Circuit breaker depth (NexaRoute internal/health)
// ---------------------------------------------------------------------------

/// Breaker state. `Open` = cooling down until a deadline; `HalfOpen` =
/// deadline passed, only a bounded number of probe permits are issued;
/// `Retired` = permanently out, no outcome re-admits it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum BreakerState {
    Closed,
    Degraded,
    Open,
    HalfOpen,
    Retired,
}

impl BreakerState {
    pub fn as_str(self) -> &'static str {
        match self {
            BreakerState::Closed => "closed",
            BreakerState::Degraded => "degraded",
            BreakerState::Open => "open",
            BreakerState::HalfOpen => "half-open",
            BreakerState::Retired => "retired",
        }
    }
}

/// Tunables for [`CircuitBreaker`]. Defaults: open after 3 consecutive
/// failures for 60 s (matching the gateway's current breaker), one
/// concurrent half-open probe, one probe success closes, re-open
/// cooldown doubles up to 16×. Windowed rate rule is off by default
/// (`window_min_requests = 0`); NexaRoute recovery uses threshold 3.
#[derive(Debug, Clone, PartialEq)]
pub struct BreakerConfig {
    pub failure_threshold: u32,
    pub cooldown_ms: u64,
    pub max_cooldown_ms: u64,
    pub cooldown_multiplier: f64,
    pub half_open_max_probes: u32,
    pub half_open_success_threshold: u32,
    /// Sliding outcome window for the failure-rate rule.
    pub window_size: usize,
    pub window_min_requests: usize,
    pub window_failure_rate: f64,
    /// Provider-incident rule: this many *distinct* deployments failing
    /// within `incident_window_ms` opens the provider breaker.
    pub incident_threshold: usize,
    pub incident_window_ms: u64,
    pub incident_cooldown_ms: u64,
}

impl Default for BreakerConfig {
    fn default() -> Self {
        Self {
            failure_threshold: 3,
            cooldown_ms: 60_000,
            max_cooldown_ms: 16 * 60_000,
            cooldown_multiplier: 2.0,
            half_open_max_probes: 1,
            half_open_success_threshold: 1,
            window_size: 20,
            window_min_requests: 0,
            window_failure_rate: 0.5,
            incident_threshold: 3,
            incident_window_ms: 20_000,
            incident_cooldown_ms: 30_000,
        }
    }
}

impl BreakerConfig {
    fn sanitized(mut self) -> Self {
        self.failure_threshold = self.failure_threshold.max(1);
        if self.cooldown_ms == 0 {
            self.cooldown_ms = 60_000;
        }
        self.max_cooldown_ms = self.max_cooldown_ms.max(self.cooldown_ms);
        if !self.cooldown_multiplier.is_finite() || self.cooldown_multiplier < 1.0 {
            self.cooldown_multiplier = 1.0;
        }
        self.half_open_max_probes = self.half_open_max_probes.max(1);
        self.half_open_success_threshold = self.half_open_success_threshold.max(1);
        self.window_size = self.window_size.clamp(1, 1024);
        self.window_failure_rate = clamp01(self.window_failure_rate, 0.5);
        self.incident_threshold = self.incident_threshold.max(2);
        if self.incident_window_ms == 0 {
            self.incident_window_ms = 20_000;
        }
        if self.incident_cooldown_ms == 0 {
            self.incident_cooldown_ms = 30_000;
        }
        self
    }
}

/// Permission to send one request through a breaker. A `Probe` permit
/// must be resolved with `record_success_at`/`record_failure_at`;
/// unresolved probes hold their slot (that is the stampede guard).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BreakerPermit {
    Normal,
    Probe,
}

/// Why a breaker refused a request, with when to retry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BreakerRejection {
    pub state: BreakerState,
    pub retry_after_ms: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct BreakerSnapshot {
    pub state: BreakerState,
    pub consecutive_failures: u32,
    pub successes: u64,
    pub failures: u64,
    pub opens: u64,
    pub probes_in_flight: u32,
    pub recovery_successes: u32,
    pub recovery_failures: u32,
    pub cooldown_until_ms: Option<u64>,
    pub next_retry_at_ms: Option<u64>,
    pub last_error_code: Option<String>,
}

/// One provider/deployment circuit breaker. Pure and clock-injectable
/// like the rest of routing; state transitions that depend only on time
/// (open → half-open) are computed in [`CircuitBreaker::state_at`]
/// without mutation, so `&self` ordering can consult it.
#[derive(Debug, Clone)]
pub struct CircuitBreaker {
    config: BreakerConfig,
    retired: bool,
    cooldown_until_ms: Option<u64>,
    current_cooldown_ms: u64,
    consecutive_failures: u32,
    successes: u64,
    failures: u64,
    opens: u64,
    probes_in_flight: u32,
    recovery_successes: u32,
    recovery_failures: u32,
    window: Vec<bool>, // true = failure, oldest first, capped
    incident_evidence: HashMap<String, u64>,
    last_error_code: Option<String>,
    next_retry_at_ms: Option<u64>,
}

impl Default for CircuitBreaker {
    fn default() -> Self {
        Self::new()
    }
}

impl CircuitBreaker {
    pub fn new() -> Self {
        Self::with_config(BreakerConfig::default())
    }

    pub fn with_config(config: BreakerConfig) -> Self {
        let config = config.sanitized();
        Self {
            current_cooldown_ms: config.cooldown_ms,
            config,
            retired: false,
            cooldown_until_ms: None,
            consecutive_failures: 0,
            successes: 0,
            failures: 0,
            opens: 0,
            probes_in_flight: 0,
            recovery_successes: 0,
            recovery_failures: 0,
            window: Vec::new(),
            incident_evidence: HashMap::new(),
            last_error_code: None,
            next_retry_at_ms: None,
        }
    }

    pub fn config(&self) -> &BreakerConfig {
        &self.config
    }

    pub fn state_at(&self, now_ms: u64) -> BreakerState {
        if self.retired {
            return BreakerState::Retired;
        }
        match self.cooldown_until_ms {
            Some(until) if now_ms < until => BreakerState::Open,
            Some(_) => BreakerState::HalfOpen,
            None if self.consecutive_failures > 0 => BreakerState::Degraded,
            None => BreakerState::Closed,
        }
    }

    /// True when ordering may include this provider (closed, degraded,
    /// or half-open). Open/retired must be skipped.
    pub fn allows_traffic_at(&self, now_ms: u64) -> bool {
        matches!(
            self.state_at(now_ms),
            BreakerState::Closed | BreakerState::Degraded | BreakerState::HalfOpen
        )
    }

    pub fn retry_after_ms_at(&self, now_ms: u64) -> Option<u64> {
        match self.state_at(now_ms) {
            BreakerState::Open => self
                .cooldown_until_ms
                .map(|until| until.saturating_sub(now_ms)),
            _ => None,
        }
    }

    /// Acquire permission for one request. Half-open admits at most
    /// `half_open_max_probes` concurrent probes — the rest are refused
    /// so a recovering provider is not stampeded.
    pub fn try_acquire_at(&mut self, now_ms: u64) -> Result<BreakerPermit, BreakerRejection> {
        match self.state_at(now_ms) {
            BreakerState::Closed | BreakerState::Degraded => Ok(BreakerPermit::Normal),
            BreakerState::HalfOpen => {
                if self.probes_in_flight >= self.config.half_open_max_probes {
                    Err(BreakerRejection {
                        state: BreakerState::HalfOpen,
                        retry_after_ms: None,
                    })
                } else {
                    self.probes_in_flight = self.probes_in_flight.saturating_add(1);
                    Ok(BreakerPermit::Probe)
                }
            }
            state => Err(BreakerRejection {
                state,
                retry_after_ms: self.retry_after_ms_at(now_ms),
            }),
        }
    }

    /// Release a half-open probe permit without recording an outcome
    /// (the attempt never reached the provider — e.g. a local rate
    /// limit or an exhausted credential pool rejected it first).
    /// Without this the probe slot would leak and the breaker could
    /// never half-open again. No-op outside half-open.
    pub fn cancel_probe_at(&mut self, now_ms: u64) {
        if self.state_at(now_ms) == BreakerState::HalfOpen {
            self.probes_in_flight = self.probes_in_flight.saturating_sub(1);
        }
    }

    fn push_window(&mut self, failed: bool) {
        self.window.push(failed);
        if self.window.len() > self.config.window_size {
            let excess = self.window.len() - self.config.window_size;
            self.window.drain(..excess);
        }
    }

    fn window_tripped(&self) -> bool {
        let min = self.config.window_min_requests;
        if min == 0 || self.window.len() < min {
            return false;
        }
        let fails = self.window.iter().filter(|&&f| f).count();
        fails as f64 / self.window.len() as f64 >= self.config.window_failure_rate
    }

    fn open_at(&mut self, now_ms: u64, cooldown_ms: u64) {
        self.cooldown_until_ms = Some(now_ms.saturating_add(cooldown_ms));
        self.opens = self.opens.saturating_add(1);
        self.probes_in_flight = 0;
        self.recovery_successes = 0;
    }

    /// Record a success. Stale successes (request started before the
    /// breaker opened, landing while still cooling) are counted but
    /// must not re-admit the provider early; retired never re-admits.
    /// In half-open, successes accumulate toward
    /// `half_open_success_threshold` before the breaker closes.
    pub fn record_success_at(&mut self, now_ms: u64) {
        self.successes = self.successes.saturating_add(1);
        self.push_window(false);
        if self.retired {
            return;
        }
        match self.state_at(now_ms) {
            BreakerState::Open => {} // stale in-flight success: keep deadline
            BreakerState::HalfOpen => {
                self.probes_in_flight = self.probes_in_flight.saturating_sub(1);
                self.recovery_successes = self.recovery_successes.saturating_add(1);
                if self.recovery_successes >= self.config.half_open_success_threshold {
                    self.close();
                }
            }
            _ => self.close(),
        }
    }

    fn close(&mut self) {
        self.cooldown_until_ms = None;
        self.consecutive_failures = 0;
        self.recovery_successes = 0;
        self.recovery_failures = 0;
        self.probes_in_flight = 0;
        self.current_cooldown_ms = self.config.cooldown_ms;
        self.incident_evidence.clear();
        self.last_error_code = None;
        self.next_retry_at_ms = None;
    }

    /// Record a failure. Half-open probe failure re-opens immediately
    /// with an escalated (multiplied, capped) cooldown; closed/degraded
    /// opens at the consecutive threshold or the windowed rate rule;
    /// failures landing during an active cooldown are counted but never
    /// shorten/downgrade it.
    pub fn record_failure_at(&mut self, error_code: Option<&str>, now_ms: u64) {
        if self.retired {
            return;
        }
        self.failures = self.failures.saturating_add(1);
        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
        self.push_window(true);
        if let Some(code) = error_code {
            self.last_error_code = Some(code.to_string());
        }
        match self.state_at(now_ms) {
            BreakerState::Open => {} // keep hard deadline intact
            BreakerState::HalfOpen => {
                self.recovery_failures = self.recovery_failures.saturating_add(1);
                let escalated = ((self.current_cooldown_ms as f64)
                    * self.config.cooldown_multiplier) as u64;
                self.current_cooldown_ms =
                    escalated.clamp(self.config.cooldown_ms, self.config.max_cooldown_ms);
                let cooldown = self.current_cooldown_ms;
                self.open_at(now_ms, cooldown);
            }
            _ => {
                if self.consecutive_failures >= self.config.failure_threshold
                    || self.window_tripped()
                {
                    let cooldown = self.current_cooldown_ms;
                    self.open_at(now_ms, cooldown);
                }
            }
        }
    }

    /// Recovery-probe success below the closing threshold (background
    /// prober): counts toward recovery without re-admitting traffic
    /// early — state stays half-open until the threshold closes it.
    pub fn record_probe_success_at(&mut self, now_ms: u64) {
        if self.retired || self.state_at(now_ms) == BreakerState::Closed {
            return;
        }
        self.successes = self.successes.saturating_add(1);
        self.push_window(false);
        self.recovery_successes = self.recovery_successes.saturating_add(1);
        self.last_error_code = None;
        self.next_retry_at_ms = None;
        if self.recovery_successes >= self.config.half_open_success_threshold
            && self.state_at(now_ms) != BreakerState::Open
        {
            self.close();
        }
    }

    /// Recovery-probe failure: preserves accumulated recovery successes
    /// (one transient failure must not reset a partially recovered
    /// cycle) and demotes to degraded rather than re-cooling, matching
    /// NexaRoute `RecordProbeFailure`.
    pub fn record_probe_failure_at(&mut self, error_code: Option<&str>, now_ms: u64) {
        if self.retired {
            return;
        }
        self.failures = self.failures.saturating_add(1);
        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
        self.recovery_failures = self.recovery_failures.saturating_add(1);
        self.push_window(true);
        if let Some(code) = error_code {
            self.last_error_code = Some(code.to_string());
        }
        if self.state_at(now_ms) != BreakerState::Open {
            self.cooldown_until_ms = None;
            self.probes_in_flight = 0;
        }
        self.next_retry_at_ms = None;
    }

    /// Provider-incident evidence: distinct deployments of one provider
    /// failing inside the window. Reaching the threshold opens the
    /// provider breaker for `incident_cooldown_ms`; a half-open incident
    /// failure re-opens at once. Returns true when this call opened it.
    pub fn record_incident_failure_at(&mut self, deployment_id: &str, now_ms: u64) -> bool {
        if self.retired || deployment_id.is_empty() {
            return false;
        }
        match self.state_at(now_ms) {
            BreakerState::Open => false, // never downgrade an active cooldown
            BreakerState::HalfOpen => {
                self.incident_evidence.clear();
                self.incident_evidence
                    .insert(deployment_id.to_string(), now_ms);
                let cooldown = self.config.incident_cooldown_ms;
                self.open_at(now_ms, cooldown);
                true
            }
            _ => {
                let window = self.config.incident_window_ms;
                self.incident_evidence
                    .retain(|_, &mut at| now_ms.saturating_sub(at) <= window);
                self.incident_evidence
                    .insert(deployment_id.to_string(), now_ms);
                if self.incident_evidence.len() >= self.config.incident_threshold {
                    let cooldown = self.config.incident_cooldown_ms;
                    self.open_at(now_ms, cooldown);
                    true
                } else {
                    false
                }
            }
        }
    }

    /// Explicit cooldown (e.g. 429 `Retry-After`): `0` uses the
    /// configured cooldown. Never applies to a retired breaker.
    pub fn enter_cooldown_at(&mut self, cooldown_ms: u64, error_code: Option<&str>, now_ms: u64) {
        if self.retired {
            return;
        }
        if let Some(code) = error_code {
            self.last_error_code = Some(code.to_string());
        }
        let cooldown = if cooldown_ms == 0 {
            self.config.cooldown_ms
        } else {
            cooldown_ms
        };
        // Never shorten an active cooldown: a second, shorter signal
        // must not re-admit traffic before the first deadline.
        if let Some(until) = self.cooldown_until_ms {
            if until > now_ms.saturating_add(cooldown) {
                return;
            }
        }
        self.open_at(now_ms, cooldown);
    }

    /// Cooldown learned from a peer replica: only ever extends an
    /// existing deadline, ignores expired ones and retired breakers,
    /// and touches no counters (routing evidence, not a local failure).
    pub fn apply_shared_cooldown_at(&mut self, until_ms: u64, now_ms: u64) -> bool {
        if self.retired || until_ms <= now_ms {
            return false;
        }
        if let Some(current) = self.cooldown_until_ms {
            if until_ms <= current {
                return false;
            }
        }
        self.cooldown_until_ms = Some(until_ms);
        self.probes_in_flight = 0;
        true
    }

    /// Permanently retire (model withdrawn): no outcome re-admits it.
    pub fn retire(&mut self, error_code: Option<&str>) {
        self.retired = true;
        self.cooldown_until_ms = None;
        self.probes_in_flight = 0;
        self.recovery_failures = 0;
        if let Some(code) = error_code {
            self.last_error_code = Some(code.to_string());
        }
    }

    pub fn set_next_retry_at(&mut self, at_ms: Option<u64>) {
        if !self.retired {
            self.next_retry_at_ms = at_ms;
        }
    }

    /// Forget everything (provider reconfigured): back to closed.
    pub fn reset(&mut self) {
        *self = Self::with_config(self.config.clone());
    }

    pub fn snapshot_at(&self, now_ms: u64) -> BreakerSnapshot {
        BreakerSnapshot {
            state: self.state_at(now_ms),
            consecutive_failures: self.consecutive_failures,
            successes: self.successes,
            failures: self.failures,
            opens: self.opens,
            probes_in_flight: self.probes_in_flight,
            recovery_successes: self.recovery_successes,
            recovery_failures: self.recovery_failures,
            cooldown_until_ms: self.cooldown_until_ms.filter(|&u| now_ms < u),
            next_retry_at_ms: self.next_retry_at_ms,
            last_error_code: self.last_error_code.clone(),
        }
    }
}

/// Per-scope breaker (e.g. one model/feature scope of a deployment):
/// threshold 2, cooldown 5 min by default; expiry returns to unknown
/// (fully eligible), unlike the global breaker's half-open.
#[derive(Debug, Clone)]
pub struct ScopeBreaker {
    pub threshold: u32,
    pub cooldown_ms: u64,
    scopes: HashMap<String, (u32, Option<u64>)>, // (consecutive failures, cooldown until)
    /// Insertion order of scopes, for bounded eviction under churn
    /// (scope names can be caller-influenced; the map must not grow
    /// without bound). Stale entries are skipped/compacted.
    order: std::collections::VecDeque<String>,
}

/// Hard cap on tracked scopes in a [`ScopeBreaker`].
pub const MAX_BREAKER_SCOPES: usize = 4096;

impl Default for ScopeBreaker {
    fn default() -> Self {
        Self {
            threshold: 2,
            cooldown_ms: 5 * 60_000,
            scopes: HashMap::new(),
            order: std::collections::VecDeque::new(),
        }
    }
}

impl ScopeBreaker {
    pub fn record_failure_at(&mut self, scope: &str, now_ms: u64) {
        if scope.is_empty() {
            return;
        }
        if !self.scopes.contains_key(scope) {
            self.order.push_back(scope.to_string());
            // Evict oldest scopes (expired cooldowns first is not
            // worth a full scan; oldest-inserted is deterministic
            // and bounds memory under arbitrary scope churn).
            while self.scopes.len() >= MAX_BREAKER_SCOPES {
                match self.order.pop_front() {
                    Some(old) => {
                        self.scopes.remove(&old);
                    }
                    None => break,
                }
            }
            if self.order.len() > 2 * MAX_BREAKER_SCOPES + 1024 {
                let scopes = &self.scopes;
                self.order.retain(|s| scopes.contains_key(s));
            }
        }
        let entry = self.scopes.entry(scope.to_string()).or_insert((0, None));
        // Expired cooldown resets the streak before counting anew.
        if entry.1.map(|u| now_ms >= u).unwrap_or(false) {
            *entry = (0, None);
        }
        entry.0 = entry.0.saturating_add(1);
        if entry.0 >= self.threshold.max(1) {
            entry.1 = Some(now_ms.saturating_add(self.cooldown_ms));
        }
    }

    pub fn record_success(&mut self, scope: &str) {
        self.scopes.remove(scope);
    }

    pub fn ready_at(&self, scope: &str, now_ms: u64) -> bool {
        match self.scopes.get(scope) {
            Some((_, Some(until))) => now_ms >= *until,
            _ => true,
        }
    }

    /// Number of scopes currently tracked (bounded by
    /// [`MAX_BREAKER_SCOPES`]).
    pub fn scope_count(&self) -> usize {
        self.scopes.len()
    }

    pub fn all_ready_at(&self, scopes: &[&str], now_ms: u64) -> bool {
        scopes.iter().all(|s| self.ready_at(s, now_ms))
    }
}

// ---------------------------------------------------------------------------
// Failover classification, backoff, and attempt plans
// ---------------------------------------------------------------------------

/// What the failover loop should do after an upstream outcome.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailoverAction {
    /// Blame the credential: cool it and try the next key, same provider.
    RotateCredential,
    /// Blame the provider/deployment: try the next provider.
    NextProvider,
    /// The request itself is at fault: return immediately, retrying
    /// elsewhere cannot fix it.
    ReturnImmediately,
    /// Model-entitlement denial: do not rotate keys (bypass attempt)
    /// and do not cool the credential; fail over provider or return.
    EntitlementDenied,
}

/// Classify an upstream HTTP status for the failover loop.
/// `entitlement_denied` marks the model-restricted 403 case.
pub fn classify_upstream_status(status: u16, entitlement_denied: bool) -> FailoverAction {
    if entitlement_denied && status == 403 {
        return FailoverAction::EntitlementDenied;
    }
    match status {
        401 | 402 | 403 | 429 => FailoverAction::RotateCredential,
        408 | 409 | 425 | 500..=599 => FailoverAction::NextProvider,
        // 400/404/422 etc.: malformed or unknown-model requests. (The
        // gateway may still try another provider for model-not-found;
        // that is a routing decision, not a status retry.)
        _ => FailoverAction::ReturnImmediately,
    }
}

/// Exponential backoff with deterministic jitter (hash of
/// seed+attempt, so tests and replays are reproducible; no RNG dep).
/// `attempt` starts at 0. Result is in `[base*2^attempt/2, base*2^attempt]`,
/// capped at `cap_ms`; a server `Retry-After` should override via
/// [`parse_retry_after_ms`] instead.
pub fn backoff_ms(attempt: u32, base_ms: u64, cap_ms: u64, seed: &str) -> u64 {
    if base_ms == 0 || cap_ms == 0 {
        return 0;
    }
    let shift = attempt.min(20);
    // The cap is a hard ceiling even when it is below the base.
    let ceiling = base_ms.saturating_mul(1u64 << shift).min(cap_ms);
    let half = ceiling / 2;
    let jitter_span = ceiling - half;
    if jitter_span == 0 {
        return ceiling;
    }
    let hash = fnv1a(&attempt.to_le_bytes(), session_hash(seed));
    half + (hash % (jitter_span + 1))
}

/// One planned attempt in a failover sequence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailoverAttempt {
    pub provider_id: String,
    /// Credential to use, when the provider has a registered pool.
    pub credential_id: Option<String>,
    pub credential_index: Option<usize>,
    /// True when this attempt is a half-open probe (only one per
    /// provider per plan; resolve it through the breaker).
    pub probe: bool,
    pub reasons: Vec<&'static str>,
}


// ---------------------------------------------------------------------------
// Hedged execution (wave 13)
//
// Tail-latency hedging: start the primary attempt; if it has not
// finished within `delay_ms`, start the next attempt concurrently
// and take the first success. Losers get a cancellation token and
// their results are discarded (exactly one winner reaches the
// caller). Hedging duplicates upstream work/cost, so it is opt-in
// and refused for non-idempotent work: a non-idempotent attempt is
// executed exactly once, never hedged.
// ---------------------------------------------------------------------------

/// Hedging configuration. Default: disabled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HedgePolicy {
    pub enabled: bool,
    /// Start the next attempt after this long without a success.
    pub delay_ms: u64,
    /// Maximum attempts (clamped to 1..=4). In
    /// [`execute_hedged`] this caps total attempts; in the gateway
    /// request path it caps *concurrent* attempts, with sequential
    /// failover to further candidates still allowed after failures
    /// (bounded by the failover attempt budget).
    pub max_attempts: usize,
}

impl Default for HedgePolicy {
    fn default() -> Self {
        Self { enabled: false, delay_ms: 250, max_attempts: 2 }
    }
}

impl HedgePolicy {
    pub fn enabled(delay_ms: u64, max_attempts: usize) -> Self {
        Self { enabled: true, delay_ms, max_attempts }.sanitized()
    }
    pub fn sanitized(mut self) -> Self {
        self.max_attempts = self.max_attempts.clamp(1, 4);
        self.delay_ms = self.delay_ms.min(60_000);
        self
    }
}

/// Cooperative cancellation handed to each hedged attempt: set when
/// another attempt wins (or all attempts are abandoned). Attempts
/// that can stop early should poll it; results arriving after a
/// winner are discarded either way.
#[derive(Debug, Clone)]
pub struct HedgeCancelToken(std::sync::Arc<std::sync::atomic::AtomicBool>);

impl HedgeCancelToken {
    pub fn is_cancelled(&self) -> bool {
        self.0.load(std::sync::atomic::Ordering::SeqCst)
    }
    fn cancel(&self) {
        self.0.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

/// One hedge lifecycle event, for the caller's monitor/evidence.
/// Carries indices and timing only, never payloads or secrets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HedgeEventKind {
    Started,
    Won,
    Failed,
    Panicked,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HedgeEvent {
    pub kind: HedgeEventKind,
    pub attempt: usize,
    pub elapsed_ms: u64,
}

/// The winning attempt's value plus hedge accounting.
#[derive(Debug)]
pub struct HedgeOutcome<T> {
    pub value: T,
    pub winner: usize,
    pub attempts_started: usize,
    /// True when more than one attempt was started.
    pub hedged: bool,
    pub elapsed_ms: u64,
    pub events: Vec<HedgeEvent>,
}

/// Why one attempt did not produce the winner.
#[derive(Debug)]
pub enum HedgeFailure<E> {
    Attempt(E),
    Panicked,
}

/// All attempts failed (or panicked). Failures are in completion
/// order; the caller decides precedence (e.g. last error wins).
#[derive(Debug)]
pub struct HedgeError<E> {
    pub failures: Vec<(usize, HedgeFailure<E>)>,
    pub attempts_started: usize,
    pub elapsed_ms: u64,
    pub events: Vec<HedgeEvent>,
}

/// Execute `attempt(index, cancel)` with hedging per `policy`.
///
/// * A success before the delay starts no extra attempt.
/// * A failure starts the next attempt immediately (failover).
/// * After `delay_ms` with attempts still running, the next attempt
///   starts concurrently, up to `max_attempts`.
/// * First success wins exactly once; losers are cancelled via
///   their token and detached (their late results are discarded).
/// * `idempotent == false` (or a disabled policy) runs exactly one
///   attempt: side-effecting work is never duplicated.
pub fn execute_hedged<T, E, F>(
    policy: &HedgePolicy,
    idempotent: bool,
    attempt: F,
) -> Result<HedgeOutcome<T>, HedgeError<E>>
where
    T: Send + 'static,
    E: Send + 'static,
    F: Fn(usize, &HedgeCancelToken) -> Result<T, E> + Send + Sync + 'static,
{
    let policy = policy.sanitized();
    let max_attempts = if policy.enabled && idempotent {
        policy.max_attempts
    } else {
        1
    };
    let attempt = std::sync::Arc::new(attempt);
    let cancel = HedgeCancelToken(std::sync::Arc::new(
        std::sync::atomic::AtomicBool::new(false),
    ));
    let (tx, rx) = std::sync::mpsc::channel::<(usize, Result<T, HedgeFailure<E>>)>();
    let started = std::time::Instant::now();
    let elapsed = |started: std::time::Instant| started.elapsed().as_millis() as u64;
    let mut events: Vec<HedgeEvent> = Vec::new();
    let mut failures: Vec<(usize, HedgeFailure<E>)> = Vec::new();
    let mut next = 0usize;
    let mut running = 0usize;
    let mut running_ids: Vec<usize> = Vec::new();

    let spawn = |next: &mut usize,
                     running: &mut usize,
                     running_ids: &mut Vec<usize>,
                     events: &mut Vec<HedgeEvent>| {
        let index = *next;
        *next += 1;
        *running += 1;
        running_ids.push(index);
        events.push(HedgeEvent {
            kind: HedgeEventKind::Started,
            attempt: index,
            elapsed_ms: elapsed(started),
        });
        let attempt = std::sync::Arc::clone(&attempt);
        let cancel = cancel.clone();
        let tx = tx.clone();
        std::thread::spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                attempt(index, &cancel)
            }));
            let mapped = match result {
                Ok(Ok(value)) => Ok(value),
                Ok(Err(e)) => Err(HedgeFailure::Attempt(e)),
                Err(_) => Err(HedgeFailure::Panicked),
            };
            // Receiver may be gone (another attempt won): discard.
            let _ = tx.send((index, mapped));
        });
    };

    spawn(&mut next, &mut running, &mut running_ids, &mut events);
    loop {
        let can_start_more = next < max_attempts;
        let received = if can_start_more && running > 0 {
            match rx.recv_timeout(std::time::Duration::from_millis(policy.delay_ms)) {
                Ok(v) => Some(v),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => None,
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    // All senders vanished without a result; treat
                    // running attempts as panicked and fail over.
                    running = 0;
                    running_ids.clear();
                    None
                }
            }
        } else {
            match rx.recv() {
                Ok(v) => Some(v),
                Err(_) => {
                    running = 0;
                    running_ids.clear();
                    None
                }
            }
        };
        match received {
            Some((index, Ok(value))) => {
                running = running.saturating_sub(1);
                running_ids.retain(|id| *id != index);
                events.push(HedgeEvent {
                    kind: HedgeEventKind::Won,
                    attempt: index,
                    elapsed_ms: elapsed(started),
                });
                if running > 0 {
                    cancel.cancel();
                    // One Cancelled event per losing attempt, naming
                    // the loser (wave 14 monitor exactness: this
                    // previously named the winner, so the monitor
                    // could not say which attempt was cancelled).
                    for loser in &running_ids {
                        events.push(HedgeEvent {
                            kind: HedgeEventKind::Cancelled,
                            attempt: *loser,
                            elapsed_ms: elapsed(started),
                        });
                    }
                }
                return Ok(HedgeOutcome {
                    value,
                    winner: index,
                    attempts_started: next,
                    hedged: next > 1,
                    elapsed_ms: elapsed(started),
                    events,
                });
            }
            Some((index, Err(failure))) => {
                running = running.saturating_sub(1);
                running_ids.retain(|id| *id != index);
                events.push(HedgeEvent {
                    kind: match failure {
                        HedgeFailure::Panicked => HedgeEventKind::Panicked,
                        HedgeFailure::Attempt(_) => HedgeEventKind::Failed,
                    },
                    attempt: index,
                    elapsed_ms: elapsed(started),
                });
                failures.push((index, failure));
                if next < max_attempts {
                    spawn(&mut next, &mut running, &mut running_ids, &mut events);
                } else if running == 0 {
                    return Err(HedgeError {
                        failures,
                        attempts_started: next,
                        elapsed_ms: elapsed(started),
                        events,
                    });
                }
            }
            None => {
                if next < max_attempts {
                    // Hedge delay elapsed with attempts still running
                    // (or all vanished): start the next attempt.
                    spawn(&mut next, &mut running, &mut running_ids, &mut events);
                } else if running == 0 {
                    return Err(HedgeError {
                        failures,
                        attempts_started: next,
                        elapsed_ms: elapsed(started),
                        events,
                    });
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn provider(id: &str, priority: i32) -> ProviderConfig {
        ProviderConfig {
            id: id.into(),
            kind: "openai".into(),
            base_url: String::new(),
            api_key_env: None,
            models: vec!["m1".into()],
            priority,
            enabled: true,
        }
    }

    fn inputs(specs: &[(&str, i32)]) -> Vec<CandidateInput> {
        specs
            .iter()
            .map(|(id, prio)| CandidateInput::new(provider(id, *prio)))
            .collect()
    }

    fn ids(scored: &[ScoredCandidate]) -> Vec<&str> {
        scored.iter().map(|c| c.provider_id()).collect()
    }

    #[test]
    fn latency_ema_moves_toward_samples() {
        let mut h = ProviderHealth::new("p");
        h.record_success_at(100.0, 0);
        assert_eq!(h.latency_ema_ms(), Some(100.0)); // first sample seeds EMA
        h.record_success_at(600.0, 1);
        // alpha 0.2: 100 + 0.2 * (600 - 100) = 200
        assert!((h.latency_ema_ms().unwrap() - 200.0).abs() < 1e-9);
        assert_eq!(h.last_latency_ms, Some(600.0));
    }

    #[test]
    fn failure_rate_lifetime_and_recent() {
        let mut h = ProviderHealth::new("p");
        for t in 0..3 {
            h.record_success_at(100.0, t);
        }
        h.record_failure_at(None, 3);
        assert_eq!(h.requests, 4);
        assert!((h.failure_rate() - 0.25).abs() < 1e-9);
        // Recent EMA: 0 -> 0 -> 0 -> 0 + 0.3 * (1 - 0) = 0.3
        assert!((h.recent_failure_rate() - 0.3).abs() < 1e-9);
        assert_eq!(h.consecutive_failures, 1);
        h.record_success_at(100.0, 4);
        assert_eq!(h.consecutive_failures, 0);
        assert!(h.recent_failure_rate() < 0.3);
    }

    #[test]
    fn healthy_beats_slow_beats_failing() {
        let mut reg = HealthRegistry::new();
        for t in 0..5 {
            reg.record_success_at("fast", 100.0, t);
            reg.record_success_at("slow", 5_000.0, t);
            reg.record_failure_at("down", Some(100.0), t);
        }
        let fast = reg.health_score_at("fast", 10);
        let slow = reg.health_score_at("slow", 10);
        let down = reg.health_score_at("down", 10);
        assert!(fast > 0.99, "fast={fast}");
        assert!(slow < fast && slow > down, "slow={slow}");
        assert!(down < 0.05, "down={down}");
        // Unexplored provider sits between proven-good and known-bad.
        let unknown = reg.health_score_at("never-seen", 10);
        assert!(unknown < fast && unknown > down, "unknown={unknown}");
    }

    #[test]
    fn failures_decay_while_idle() {
        let mut reg = HealthRegistry::new();
        for t in 0..4 {
            reg.record_failure_at("flaky", None, t);
        }
        let fresh = reg.health_score_at("flaky", 4);
        // One half-life (60s) later the failure penalty is halved.
        let later = reg.health_score_at("flaky", 4 + 60_000);
        let much_later = reg.health_score_at("flaky", 4 + 600_000);
        assert!(later > fresh, "fresh={fresh} later={later}");
        assert!(much_later > later && much_later <= 1.0);
    }

    #[test]
    fn priority_orders_equal_health() {
        let reg = HealthRegistry::new();
        let ordered = reg.order_candidates_at(&inputs(&[("b", 100), ("a", 1), ("c", 1000)]), None, 0);
        assert_eq!(ids(&ordered), vec!["a", "b", "c"]);
        assert!(ordered.iter().all(|c| c.eligible));
    }

    #[test]
    fn weight_can_override_priority() {
        let reg = HealthRegistry::new();
        let cands = vec![
            CandidateInput::new(provider("preferred", 1)),
            CandidateInput::new(provider("heavy", 100)).with_weight(3.0),
        ];
        let ordered = reg.order_candidates_at(&cands, None, 0);
        assert_eq!(ids(&ordered), vec!["heavy", "preferred"]);
    }

    #[test]
    fn unhealthy_preferred_provider_is_demoted() {
        let mut reg = HealthRegistry::new();
        for t in 0..5 {
            reg.record_failure_at("preferred", None, t);
            reg.record_success_at("backup", 200.0, t);
        }
        let ordered = reg.order_candidates_at(&inputs(&[("preferred", 1), ("backup", 100)]), None, 10);
        assert_eq!(ids(&ordered), vec!["backup", "preferred"]);
        assert!(ordered[1].reasons.contains(&"degraded"));
    }

    #[test]
    fn session_affinity_is_stable_and_wins() {
        let reg = HealthRegistry::new();
        let cands = inputs(&[("a", 100), ("b", 100), ("c", 100)]);
        let first = reg.order_candidates_at(&cands, Some("session-42"), 0);
        let second = reg.order_candidates_at(&cands, Some("session-42"), 0);
        assert_eq!(ids(&first), ids(&second));
        assert!(first[0].affinity);
        assert!(first[0].reasons.contains(&"session_affinity"));
        // Matches the pure-hash helper.
        let winner = affinity_provider("session-42", &["a", "b", "c"]).unwrap();
        assert_eq!(first[0].provider_id(), winner);
        // Empty/absent session: no affinity anywhere.
        let none = reg.order_candidates_at(&cands, Some(""), 0);
        assert!(none.iter().all(|c| !c.affinity));
    }

    #[test]
    fn rendezvous_removing_loser_keeps_winner() {
        // The defining rendezvous property: dropping a provider that did
        // not own the session must not remap the session.
        for n in 0..50 {
            let session = format!("session-{n}");
            let all = ["a", "b", "c", "d"];
            let winner = affinity_provider(&session, &all).unwrap();
            let reduced: Vec<&str> = all.iter().copied().filter(|id| *id != "d" || winner == "d").collect();
            if winner != "d" {
                assert_eq!(affinity_provider(&session, &reduced), Some(winner));
            }
        }
    }

    #[test]
    fn affinity_never_pins_dead_or_exhausted() {
        let mut reg = HealthRegistry::new();
        let cands = inputs(&[("a", 100), ("b", 100)]);
        let winner = affinity_provider("s1", &["a", "b"]).unwrap().to_string();
        let other = if winner == "a" { "b" } else { "a" };
        // Kill the affinity winner: the session must move, not pin.
        for t in 0..6 {
            reg.record_failure_at(&winner, None, t);
            reg.record_success_at(other, 100.0, t);
        }
        let ordered = reg.order_candidates_at(&cands, Some("s1"), 10);
        assert_eq!(ordered[0].provider_id(), other);
        assert!(!ordered.iter().any(|c| c.affinity && c.provider_id() == winner));

        // Exhaust its quota instead: ineligible, affinity goes elsewhere.
        let mut reg2 = HealthRegistry::new();
        let mut quota = QuotaState::new(Some(10), None);
        quota.record_usage(10, 0);
        reg2.set_quota(&winner, quota);
        let ordered = reg2.order_candidates_at(&cands, Some("s1"), 0);
        assert_eq!(ordered[0].provider_id(), other);
        let loser = ordered.iter().find(|c| c.provider_id() == winner).unwrap();
        assert!(!loser.eligible);
        assert!(loser.pressure.contains(PressureFlags::QUOTA_EXHAUSTED));
        assert!(loser.reasons.contains(&"quota_exhausted"));
    }

    #[test]
    fn quota_and_budget_pressure_thresholds() {
        let cfg = RoutingConfig::default();
        let mut q = QuotaState::new(Some(100), Some(1_000));
        q.record_usage(84, 849);
        assert!(q.pressure_at(0, &cfg).is_empty());
        q.record_usage(1, 1); // 85% quota, 85% budget
        let flags = q.pressure_at(0, &cfg);
        assert!(flags.contains(PressureFlags::QUOTA_LOW));
        assert!(flags.contains(PressureFlags::COST_BUDGET_LOW));
        assert!(!flags.is_blocking());
        q.record_usage(15, 150); // 100% both
        let flags = q.pressure_at(0, &cfg);
        assert!(flags.contains(PressureFlags::QUOTA_EXHAUSTED));
        assert!(flags.contains(PressureFlags::COST_BUDGET_EXHAUSTED));
        assert!(flags.is_blocking());
        assert_eq!(q.remaining_units(), Some(0));
        // Unmetered axes never raise pressure.
        let free = QuotaState::default();
        assert!(free.pressure_at(0, &cfg).is_empty());
        assert_eq!(free.quota_utilization(), None);
    }

    #[test]
    fn soft_pressure_demotes_but_keeps_eligible() {
        let mut reg = HealthRegistry::new();
        let mut quota = QuotaState::new(Some(100), None);
        quota.record_usage(90, 0); // quota_low
        reg.set_quota("cheap-but-low", quota);
        let cands = vec![
            CandidateInput::new(provider("cheap-but-low", 100)),
            CandidateInput::new(provider("roomy", 100)),
        ];
        let ordered = reg.order_candidates_at(&cands, None, 0);
        assert_eq!(ids(&ordered), vec!["roomy", "cheap-but-low"]);
        assert!(ordered[1].eligible);
        assert!(ordered[1].pressure.contains(PressureFlags::QUOTA_LOW));
    }

    #[test]
    fn cost_high_flag_demotes_expensive_candidate() {
        let reg = HealthRegistry::new();
        let cands = vec![
            CandidateInput::new(provider("pricey", 100)).with_cost_micros(500_000),
            CandidateInput::new(provider("cheap", 100)).with_cost_micros(1_000),
        ];
        let ordered = reg.order_candidates_at(&cands, None, 0);
        assert_eq!(ids(&ordered), vec!["cheap", "pricey"]);
        assert!(ordered[1].pressure.contains(PressureFlags::COST_HIGH));
        assert!(ordered[1].eligible);
    }

    #[test]
    fn rate_limit_blocks_until_it_expires() {
        let mut reg = HealthRegistry::new();
        reg.set_rate_limited_until("a", Some(1_000));
        let cands = inputs(&[("a", 1), ("b", 100)]);
        let during = reg.order_candidates_at(&cands, None, 500);
        assert_eq!(ids(&during), vec!["b", "a"]);
        assert!(!during[1].eligible);
        assert!(during[1].pressure.contains(PressureFlags::RATE_LIMITED));
        let after = reg.order_candidates_at(&cands, None, 1_000);
        assert_eq!(ids(&after), vec!["a", "b"]);
        assert!(after.iter().all(|c| c.eligible));
    }

    #[test]
    fn disabled_and_zero_weight_are_ineligible() {
        let reg = HealthRegistry::new();
        let mut off = provider("off", 1);
        off.enabled = false;
        let cands = vec![
            CandidateInput::new(off),
            CandidateInput::new(provider("zero", 1)).with_weight(0.0),
            CandidateInput::new(provider("on", 100)),
        ];
        let ordered = reg.order_candidates_at(&cands, None, 0);
        assert_eq!(ordered[0].provider_id(), "on");
        assert!(ordered[1..].iter().all(|c| !c.eligible));
        let off_c = ordered.iter().find(|c| c.provider_id() == "off").unwrap();
        assert!(off_c.reasons.contains(&"disabled"));
        let zero_c = ordered.iter().find(|c| c.provider_id() == "zero").unwrap();
        assert!(zero_c.reasons.contains(&"zero_weight"));
    }

    #[test]
    fn pick_fails_closed_when_nothing_eligible() {
        let mut reg = HealthRegistry::new();
        let mut quota = QuotaState::new(Some(1), None);
        quota.record_usage(1, 0);
        reg.set_quota("only", quota);
        let cands = inputs(&[("only", 1)]);
        assert!(reg.pick_at(&cands, None, 0).is_none());
        assert!(reg.weighted_pick_at(&cands, Some("s"), 0).is_none());
        // Ordering still returns the candidate, marked, for diagnostics.
        let ordered = reg.order_candidates_at(&cands, None, 0);
        assert_eq!(ordered.len(), 1);
        assert!(!ordered[0].eligible);
    }

    #[test]
    fn weighted_pick_is_deterministic_and_spreads() {
        let reg = HealthRegistry::new();
        let cands = inputs(&[("a", 100), ("b", 100)]);
        let mut counts = HashMap::new();
        for n in 0..200 {
            let session = format!("user-{n}");
            let pick = reg.weighted_pick_at(&cands, Some(&session), 0).unwrap();
            // Same session, same pick, every time.
            let again = reg.weighted_pick_at(&cands, Some(&session), 0).unwrap();
            assert_eq!(pick.provider_id(), again.provider_id());
            *counts.entry(pick.provider_id().to_string()).or_insert(0) += 1;
        }
        // Equal weights: both providers get a real share of sessions.
        assert!(counts["a"] > 50 && counts["b"] > 50, "{counts:?}");
        // No session: the top of the failover order.
        let top = reg.order_candidates_at(&cands, None, 0)[0].provider_id().to_string();
        assert_eq!(reg.weighted_pick_at(&cands, None, 0).unwrap().provider_id(), top);
    }

    #[test]
    fn deterministic_tie_break_by_id() {
        let reg = HealthRegistry::new();
        let ordered = reg.order_candidates_at(&inputs(&[("zeta", 100), ("alpha", 100)]), None, 0);
        assert_eq!(ids(&ordered), vec!["alpha", "zeta"]);
    }

    #[test]
    fn hash_is_stable_and_distinct() {
        assert_eq!(session_hash("abc"), session_hash("abc"));
        assert_ne!(session_hash("abc"), session_hash("abd"));
        assert_ne!(rendezvous_score("s", "a"), rendezvous_score("s", "b"));
        assert!((0.0..1.0).contains(&rendezvous_score("s", "a")));
        assert_eq!(affinity_provider("", &["a"]), None);
        assert_eq!(affinity_provider("s", &[]), None);
    }

    #[test]
    fn snapshot_reports_health_and_pressure() {
        let mut reg = HealthRegistry::new();
        reg.record_success_at("p", 120.0, 0);
        reg.record_failure_at("p", None, 1);
        let mut quota = QuotaState::new(Some(10), None);
        quota.record_usage(9, 0);
        reg.set_quota("p", quota);
        let snap = reg.snapshot_at("p", 2).unwrap();
        assert_eq!(snap.requests, 2);
        assert!((snap.failure_rate - 0.5).abs() < 1e-9);
        assert_eq!(snap.pressure, vec!["quota_low".to_string()]);
        assert!(reg.snapshot_at("missing", 2).is_none());
        reg.reset_provider("p");
        assert!(reg.snapshot_at("p", 2).is_none());
        assert_eq!(reg.health_score_at("p", 2), RoutingConfig::default().unknown_score);
    }

    // -- credential pools -------------------------------------------------

    fn pool_of(ids: &[&str]) -> CredentialPool {
        CredentialPool::new(ids.iter().map(|id| CredentialEntry::new(*id)).collect())
    }

    #[test]
    fn pool_dedupes_and_skips_disabled() {
        let mut pool = CredentialPool::new(vec![
            CredentialEntry::new("k1"),
            CredentialEntry::new("k1"),
            CredentialEntry::new("k2").disabled(),
            CredentialEntry::new(""),
        ]);
        assert_eq!(pool.len(), 2);
        let lease = pool.reserve_at(&[], None, 0).unwrap();
        assert_eq!(lease.id, "k1");
        assert_eq!(lease.reason, CredentialChoiceReason::OnlyAvailable);
        let ex = pool.exhaustion_at(0);
        assert_eq!((ex.available, ex.disabled), (1, 1));
    }

    #[test]
    fn pool_minimum_tier_wins_until_it_cools() {
        let mut pool = CredentialPool::new(vec![
            CredentialEntry::new("backup").with_priority(5),
            CredentialEntry::new("main").with_priority(0),
        ]);
        // Only the minimum tier competes, however loaded it is.
        for _ in 0..3 {
            assert_eq!(pool.reserve_at(&[], None, 0).unwrap().id, "main");
        }
        // Cool the main key: the backup tier takes over.
        pool.mark_status_at(1, 401, None, 0);
        assert_eq!(pool.reserve_at(&[], None, 1).unwrap().id, "backup");
        // After the auth cooldown the main tier returns on its own.
        let after = 15 * 60_000;
        assert_eq!(pool.reserve_at(&[], None, after).unwrap().id, "main");
    }

    #[test]
    fn pool_tournament_spreads_and_respects_weight() {
        let mut pool = pool_of(&["a", "b", "c", "d"]);
        let mut counts = HashMap::new();
        for _ in 0..40 {
            let lease = pool.reserve_at(&[], None, 0).unwrap();
            *counts.entry(lease.id).or_insert(0) += 1;
            // Leases stay held: load must spread, not pile on one key.
        }
        assert_eq!(counts.len(), 4, "{counts:?}");
        assert!(counts.values().all(|&n| n >= 4), "{counts:?}");

        // Weight 4 vs 1: the heavy key carries roughly 4x the load.
        let mut pool = CredentialPool::new(vec![
            CredentialEntry::new("heavy").with_weight(4.0),
            CredentialEntry::new("light").with_weight(1.0),
        ]);
        let mut heavy = 0;
        for _ in 0..50 {
            if pool.reserve_at(&[], None, 0).unwrap().id == "heavy" {
                heavy += 1;
            }
        }
        assert!(heavy >= 30, "heavy={heavy}");
    }

    #[test]
    fn pool_session_pin_sticks_then_repin_on_cooldown() {
        let mut pool = pool_of(&["a", "b", "c"]);
        let first = pool.reserve_at(&[], Some("sess-1"), 0).unwrap();
        pool.release(first.index);
        for t in 1..5 {
            let lease = pool.reserve_at(&[], Some("sess-1"), t).unwrap();
            assert_eq!(lease.index, first.index);
            assert_eq!(lease.reason, CredentialChoiceReason::Affinity);
            pool.release(lease.index);
        }
        // Pin target cools: session moves and re-pins to the new key.
        pool.mark_status_at(first.index, 429, Some(60_000), 10);
        let moved = pool.reserve_at(&[], Some("sess-1"), 11).unwrap();
        assert_ne!(moved.index, first.index);
        pool.release(moved.index);
        let again = pool.reserve_at(&[], Some("sess-1"), 12).unwrap();
        assert_eq!(again.index, moved.index);
        // Pin expires after the TTL: no affinity guarantee afterwards,
        // but selection still works.
        assert!(pool.reserve_at(&[], Some("sess-1"), 12 + 60 * 60_000 + 1).is_some());
    }

    #[test]
    fn pool_status_cooldowns_match_nexaroute() {
        let mut pool = pool_of(&["a", "b", "c", "d"]);
        assert_eq!(pool.mark_status_at(0, 401, None, 0), Some(15 * 60_000));
        assert_eq!(pool.mark_status_at(1, 402, None, 0), Some(60 * 60_000));
        // 429 honours Retry-After, bounded by the 60 s cap.
        assert_eq!(pool.mark_status_at(2, 429, Some(5_000), 0), Some(5_000));
        assert_eq!(pool.mark_status_at(3, 429, Some(3_600_000), 0), Some(60_000));
        // Non-credential statuses stain health but do not cool.
        let mut pool2 = pool_of(&["x"]);
        assert_eq!(pool2.mark_status_at(0, 500, None, 0), None);
        assert_eq!(pool2.available_count_at(0), 1);
        assert!(pool2.snapshot_at(0)[0].health_score < 0.8);
        // Entitlement note: last status only, no failure, no cooldown.
        pool2.note_status_only(0, 403);
        let snap = &pool2.snapshot_at(0)[0];
        assert_eq!(snap.last_status, Some(403));
        assert_eq!(snap.failures, 1); // only the 500 counted
        assert!(!snap.cooling);
    }

    #[test]
    fn pool_generic_failures_cool_after_threshold_with_backoff() {
        let mut pool = pool_of(&["a"]);
        assert_eq!(pool.mark_failure_at(0, 0), None);
        assert_eq!(pool.mark_failure_at(0, 1), None);
        assert_eq!(pool.mark_failure_at(0, 2), Some(10 * 60_000));
        assert_eq!(pool.available_count_at(3), 0);
        // Success rehabilitates fully.
        pool.mark_success_at(0, 100.0, 4);
        assert_eq!(pool.available_count_at(4), 1);
        assert_eq!(pool.snapshot_at(4)[0].failures, 0);
    }

    #[test]
    fn pool_exhaustion_reports_earliest_return() {
        let mut pool = pool_of(&["a", "b"]);
        pool.mark_status_at(0, 429, Some(30_000), 0);
        pool.mark_status_at(1, 401, None, 0);
        assert!(pool.reserve_at(&[], None, 1).is_none());
        let ex = pool.exhaustion_at(1);
        assert!(ex.is_exhausted());
        assert_eq!(ex.cooling, 2);
        assert_eq!(ex.next_available_ms, Some(30_000));
        // Retry-After counts only the 429 cooldown (NexaRoute rule).
        assert_eq!(ex.retry_after_ms, Some(29_999));
        // Excluded (already-tried) keys are never re-reserved.
        let mut pool2 = pool_of(&["a", "b"]);
        let first = pool2.reserve_at(&[], None, 0).unwrap();
        let second = pool2.reserve_at(&[first.index], None, 0).unwrap();
        assert_ne!(first.index, second.index);
        assert!(pool2.reserve_at(&[first.index, second.index], None, 0).is_none());
    }

    #[test]
    fn pool_quota_exhaustion_blocks_one_key() {
        let mut entry = CredentialEntry::new("metered");
        entry.quota = QuotaState::new(Some(2), None);
        let mut pool = CredentialPool::new(vec![entry, CredentialEntry::new("free")]);
        pool.record_usage(0, 2, 0);
        let ex = pool.exhaustion_at(0);
        assert_eq!((ex.available, ex.quota_blocked), (1, 1));
        assert_eq!(pool.reserve_at(&[], None, 0).unwrap().id, "free");
        assert_eq!(pool.order_at(&[], 0), vec![1, 0]);
    }

    #[test]
    fn retry_after_parsing_is_bounded() {
        assert_eq!(parse_retry_after_ms(Some("5"), 60_000, 60_000), 5_000);
        assert_eq!(parse_retry_after_ms(Some("3600"), 60_000, 60_000), 60_000);
        assert_eq!(parse_retry_after_ms(Some("junk"), 60_000, 60_000), 60_000);
        assert_eq!(parse_retry_after_ms(None, 30_000, 60_000), 30_000);
        assert_eq!(parse_retry_after_ms(Some("0"), 30_000, 60_000), 30_000);
    }

    // -- circuit breaker ----------------------------------------------------

    #[test]
    fn breaker_opens_at_threshold_and_half_opens_after_cooldown() {
        let mut b = CircuitBreaker::new();
        assert_eq!(b.state_at(0), BreakerState::Closed);
        b.record_failure_at(Some("UPSTREAM_500"), 0);
        assert_eq!(b.state_at(0), BreakerState::Degraded);
        b.record_failure_at(None, 1);
        assert!(b.allows_traffic_at(1));
        b.record_failure_at(None, 2);
        assert_eq!(b.state_at(2), BreakerState::Open);
        assert!(!b.allows_traffic_at(2));
        assert_eq!(b.retry_after_ms_at(2), Some(60_000));
        assert!(b.try_acquire_at(3).is_err());
        // Deadline passes: half-open, exactly one probe at a time.
        let t = 2 + 60_000;
        assert_eq!(b.state_at(t), BreakerState::HalfOpen);
        assert_eq!(b.try_acquire_at(t), Ok(BreakerPermit::Probe));
        let rejected = b.try_acquire_at(t).unwrap_err();
        assert_eq!(rejected.state, BreakerState::HalfOpen);
        // Probe success closes and resets the escalation.
        b.record_success_at(t + 1);
        assert_eq!(b.state_at(t + 1), BreakerState::Closed);
        assert_eq!(b.snapshot_at(t + 1).opens, 1);
    }

    #[test]
    fn breaker_half_open_failure_reopens_with_escalated_cooldown() {
        let mut b = CircuitBreaker::new();
        for t in 0..3 {
            b.record_failure_at(None, t);
        }
        let t = 2 + 60_000;
        assert_eq!(b.try_acquire_at(t), Ok(BreakerPermit::Probe));
        b.record_failure_at(None, t);
        assert_eq!(b.state_at(t), BreakerState::Open);
        assert_eq!(b.retry_after_ms_at(t), Some(120_000)); // doubled
        // Escalation caps at max_cooldown (16 min default).
        let mut now = t;
        for _ in 0..6 {
            now += b.retry_after_ms_at(now).unwrap();
            assert_eq!(b.try_acquire_at(now), Ok(BreakerPermit::Probe));
            b.record_failure_at(None, now);
        }
        assert_eq!(b.retry_after_ms_at(now), Some(16 * 60_000));
    }

    #[test]
    fn breaker_stale_outcomes_never_readmit_early() {
        let mut b = CircuitBreaker::new();
        b.enter_cooldown_at(60_000, Some("RATE_LIMIT"), 0);
        // In-flight success/failure landing during cooldown: counted,
        // deadline intact, still open.
        b.record_success_at(1_000);
        b.record_failure_at(None, 2_000);
        assert_eq!(b.state_at(2_000), BreakerState::Open);
        assert_eq!(b.retry_after_ms_at(2_000), Some(58_000));
        let snap = b.snapshot_at(2_000);
        assert_eq!((snap.successes, snap.failures), (1, 1));
    }

    #[test]
    fn breaker_probe_success_threshold_gates_closing() {
        let cfg = BreakerConfig {
            half_open_success_threshold: 3,
            half_open_max_probes: 2,
            ..BreakerConfig::default()
        };
        let mut b = CircuitBreaker::with_config(cfg);
        for t in 0..3 {
            b.record_failure_at(None, t);
        }
        let t = 2 + 60_000;
        // Two concurrent probes allowed, third refused.
        assert!(b.try_acquire_at(t).is_ok());
        assert!(b.try_acquire_at(t).is_ok());
        assert!(b.try_acquire_at(t).is_err());
        b.record_success_at(t);
        b.record_success_at(t);
        assert_eq!(b.state_at(t), BreakerState::HalfOpen); // 2 of 3
        assert!(b.try_acquire_at(t).is_ok());
        b.record_success_at(t);
        assert_eq!(b.state_at(t), BreakerState::Closed);
    }

    #[test]
    fn breaker_windowed_failure_rate_trips_without_streak() {
        let cfg = BreakerConfig {
            failure_threshold: 100, // streak rule effectively off
            window_size: 10,
            window_min_requests: 10,
            window_failure_rate: 0.5,
            ..BreakerConfig::default()
        };
        let mut b = CircuitBreaker::with_config(cfg);
        // Alternating outcomes: never a streak, but 50% failure rate.
        for t in 0..11 {
            if t % 2 == 0 {
                b.record_failure_at(None, t);
            } else {
                b.record_success_at(t);
            }
        }
        assert_eq!(b.state_at(11), BreakerState::Open);
    }

    #[test]
    fn breaker_incident_evidence_needs_distinct_deployments() {
        let mut b = CircuitBreaker::new();
        assert!(!b.record_incident_failure_at("dep-1", 0));
        assert!(!b.record_incident_failure_at("dep-1", 1_000)); // same dep
        assert!(!b.record_incident_failure_at("dep-2", 2_000));
        assert_eq!(b.state_at(2_000), BreakerState::Closed);
        assert!(b.record_incident_failure_at("dep-3", 3_000)); // 3rd distinct
        assert_eq!(b.state_at(3_000), BreakerState::Open);
        assert_eq!(b.retry_after_ms_at(3_000), Some(30_000));
        // Evidence outside the 20 s window does not accumulate.
        let mut b2 = CircuitBreaker::new();
        b2.record_incident_failure_at("dep-1", 0);
        b2.record_incident_failure_at("dep-2", 30_000);
        assert!(!b2.record_incident_failure_at("dep-3", 31_000));
        assert_eq!(b2.state_at(31_000), BreakerState::Closed);
    }

    #[test]
    fn breaker_shared_cooldown_only_extends_and_retired_is_final() {
        let mut b = CircuitBreaker::new();
        assert!(b.apply_shared_cooldown_at(60_000, 0));
        assert!(!b.apply_shared_cooldown_at(30_000, 1_000)); // never shorten
        assert!(b.apply_shared_cooldown_at(90_000, 1_000)); // extend
        assert_eq!(b.retry_after_ms_at(1_000), Some(89_000));
        assert!(!b.apply_shared_cooldown_at(500, 1_000)); // expired: ignore
        // Shared markers touch no counters.
        assert_eq!(b.snapshot_at(1_000).failures, 0);

        b.retire(Some("MODEL_WITHDRAWN"));
        assert_eq!(b.state_at(10_000_000), BreakerState::Retired);
        b.record_success_at(10_000_000);
        assert_eq!(b.state_at(10_000_000), BreakerState::Retired);
        assert!(!b.apply_shared_cooldown_at(20_000_000, 10_000_000));
        assert!(b.try_acquire_at(10_000_000).is_err());
    }

    #[test]
    fn breaker_recovery_probe_failure_preserves_successes() {
        let cfg = BreakerConfig {
            half_open_success_threshold: 3,
            ..BreakerConfig::default()
        };
        let mut b = CircuitBreaker::with_config(cfg);
        b.enter_cooldown_at(1_000, None, 0);
        b.record_probe_success_at(1_000);
        b.record_probe_success_at(1_001);
        b.record_probe_failure_at(Some("PROBE_500"), 1_002);
        let snap = b.snapshot_at(1_002);
        assert_eq!(snap.recovery_successes, 2); // preserved
        assert_eq!(snap.recovery_failures, 1);
        assert_eq!(snap.state, BreakerState::Degraded);
        b.record_probe_success_at(1_003);
        assert_eq!(b.state_at(1_003), BreakerState::Closed);
    }

    #[test]
    fn scope_breaker_cools_only_that_scope() {
        let mut s = ScopeBreaker::default();
        s.record_failure_at("vision", 0);
        assert!(s.ready_at("vision", 0));
        s.record_failure_at("vision", 1);
        assert!(!s.ready_at("vision", 2));
        assert!(s.ready_at("chat", 2));
        assert!(!s.all_ready_at(&["chat", "vision"], 2));
        // Expiry returns the scope to fully ready (no half-open).
        assert!(s.ready_at("vision", 1 + 5 * 60_000));
        s.record_failure_at("vision", 1 + 5 * 60_000);
        assert!(s.ready_at("vision", 2 + 5 * 60_000)); // streak reset
        s.record_success("vision");
        assert!(s.ready_at("vision", 0));
    }

    // -- failover classification / backoff / plans --------------------------

    #[test]
    fn classify_statuses_for_failover_loop() {
        use FailoverAction::*;
        assert_eq!(classify_upstream_status(401, false), RotateCredential);
        assert_eq!(classify_upstream_status(429, false), RotateCredential);
        assert_eq!(classify_upstream_status(403, true), EntitlementDenied);
        assert_eq!(classify_upstream_status(403, false), RotateCredential);
        assert_eq!(classify_upstream_status(503, false), NextProvider);
        assert_eq!(classify_upstream_status(408, false), NextProvider);
        assert_eq!(classify_upstream_status(400, false), ReturnImmediately);
        assert_eq!(classify_upstream_status(422, false), ReturnImmediately);
    }

    #[test]
    fn backoff_is_bounded_deterministic_and_grows() {
        for attempt in 0..8 {
            let v = backoff_ms(attempt, 100, 5_000, "sess");
            assert_eq!(v, backoff_ms(attempt, 100, 5_000, "sess"));
            let ceiling = (100u64 << attempt).min(5_000);
            assert!(v <= ceiling && v >= ceiling / 2, "attempt={attempt} v={v}");
        }
        assert_eq!(backoff_ms(0, 0, 5_000, "s"), 0);
        assert!(backoff_ms(30, 100, 5_000, "s") <= 5_000);
    }

    #[test]
    fn registry_breaker_and_pool_gate_ordering() {
        let mut reg = HealthRegistry::new();
        let mut breaker = CircuitBreaker::new();
        breaker.enter_cooldown_at(60_000, None, 0);
        reg.register_breaker("down", breaker);
        let mut pool = pool_of(&["only-key"]);
        pool.mark_status_at(0, 401, None, 0);
        reg.register_pool("nokeys", pool);
        let ordered = reg.order_candidates_at(
            &inputs(&[("down", 1), ("nokeys", 1), ("up", 100)]),
            None,
            1,
        );
        assert_eq!(ordered[0].provider_id(), "up");
        let down = ordered.iter().find(|c| c.provider_id() == "down").unwrap();
        assert!(!down.eligible && down.reasons.contains(&"circuit_open"));
        let nokeys = ordered.iter().find(|c| c.provider_id() == "nokeys").unwrap();
        assert!(!nokeys.eligible && nokeys.reasons.contains(&"credential_pool_exhausted"));
        // Registry outcomes feed a registered breaker.
        let mut reg2 = HealthRegistry::new();
        reg2.register_breaker("p", CircuitBreaker::new());
        for t in 0..3 {
            reg2.record_failure_at("p", None, t);
        }
        assert_eq!(reg2.breaker("p").unwrap().state_at(3), BreakerState::Open);
        // Half-open demotes but stays eligible.
        let ordered = reg2.order_candidates_at(&inputs(&[("p", 100), ("q", 100)]), None, 2 + 60_000);
        let p = ordered.iter().find(|c| c.provider_id() == "p").unwrap();
        assert!(p.eligible && p.reasons.contains(&"circuit_half_open"));
    }

    #[test]
    fn failover_plan_expands_credentials_and_caps_attempts() {
        let mut reg = HealthRegistry::new();
        reg.register_pool("a", pool_of(&["a1", "a2", "a3"]));
        reg.register_pool("b", pool_of(&["b1"]));
        let cands = inputs(&[("a", 1), ("b", 100), ("c", 200)]);
        let plan = reg.failover_plan_at(&cands, None, 0, 0);
        let shape: Vec<(&str, Option<&str>)> = plan
            .iter()
            .map(|x| (x.provider_id.as_str(), x.credential_id.as_deref()))
            .collect();
        assert_eq!(
            shape,
            vec![
                ("a", Some("a1")),
                ("a", Some("a2")),
                ("a", Some("a3")),
                ("b", Some("b1")),
                ("c", None),
            ]
        );
        assert_eq!(reg.failover_plan_at(&cands, None, 0, 2).len(), 2);
        // Cooling keys drop out of the plan; open circuits drop providers.
        reg.pool_mut("a").unwrap().mark_status_at(0, 429, Some(60_000), 0);
        let mut breaker = CircuitBreaker::new();
        breaker.enter_cooldown_at(60_000, None, 0);
        reg.register_breaker("b", breaker);
        let plan = reg.failover_plan_at(&cands, None, 1, 0);
        assert!(plan.iter().all(|x| x.provider_id != "b"));
        assert!(plan.iter().all(|x| x.credential_id.as_deref() != Some("a1")));
        // Half-open provider contributes exactly one probe attempt.
        let plan = reg.failover_plan_at(&cands, None, 60_001, 0);
        let b_attempts: Vec<_> = plan.iter().filter(|x| x.provider_id == "b").collect();
        assert_eq!(b_attempts.len(), 1);
        assert!(b_attempts[0].probe);
    }

    // -- Same-priority rotation (opt-in; strict priority is default) --

    fn rotated_ids(
        reg: &mut HealthRegistry,
        specs: &[(&str, i32)],
        now_ms: u64,
    ) -> Vec<String> {
        reg.rotate_same_priority_at(
            specs.iter().map(|(id, prio)| provider(id, *prio)).collect(),
            now_ms,
        )
        .iter()
        .map(|p| p.id.clone())
        .collect()
    }

    fn rotation_registry() -> HealthRegistry {
        let mut reg = HealthRegistry::new();
        reg.set_same_priority_rotation(true);
        reg
    }

    #[test]
    fn rotation_default_off_strict_priority_unchanged() {
        let mut reg = HealthRegistry::new();
        assert!(!reg.same_priority_rotation());
        assert!(!RoutingConfig::default().same_priority_rotation);
        // Declaration order inside the tier, strict priority across
        // tiers, identical on every request — and no cursor advances.
        for _ in 0..6 {
            assert_eq!(
                rotated_ids(&mut reg, &[("b", 100), ("a", 100), ("c", 10)], 0),
                vec!["c", "b", "a"]
            );
        }
        // Enabling afterwards starts at the head of the tier, proving
        // the off period consumed no rotation steps.
        reg.set_same_priority_rotation(true);
        assert_eq!(
            rotated_ids(&mut reg, &[("b", 100), ("a", 100), ("c", 10)], 0),
            vec!["c", "b", "a"]
        );
        assert_eq!(
            rotated_ids(&mut reg, &[("b", 100), ("a", 100), ("c", 10)], 0),
            vec!["c", "a", "b"]
        );
    }

    #[test]
    fn rotation_distributes_first_picks_evenly() {
        let mut reg = rotation_registry();
        let specs = [("a", 100), ("b", 100), ("c", 100)];
        let mut firsts: Vec<String> = Vec::new();
        for _ in 0..9 {
            firsts.push(rotated_ids(&mut reg, &specs, 0)[0].clone());
        }
        assert_eq!(firsts, vec!["a", "b", "c", "a", "b", "c", "a", "b", "c"]);
        for id in ["a", "b", "c"] {
            assert_eq!(firsts.iter().filter(|f| *f == id).count(), 3);
        }
        // The whole failover order rotates with the first pick.
        assert_eq!(rotated_ids(&mut reg, &specs, 0), vec!["a", "b", "c"]);
        assert_eq!(rotated_ids(&mut reg, &specs, 0), vec!["b", "c", "a"]);
        assert_eq!(rotated_ids(&mut reg, &specs, 0), vec!["c", "a", "b"]);
    }

    #[test]
    fn rotation_never_crosses_priority_boundary() {
        let mut reg = rotation_registry();
        let specs = [("a", 10), ("b", 10), ("c", 20), ("d", 20), ("e", 1000)];
        assert_eq!(rotated_ids(&mut reg, &specs, 0), vec!["a", "b", "c", "d", "e"]);
        assert_eq!(rotated_ids(&mut reg, &specs, 0), vec!["b", "a", "d", "c", "e"]);
        assert_eq!(rotated_ids(&mut reg, &specs, 0), vec!["a", "b", "c", "d", "e"]);
    }

    #[test]
    fn rotation_skips_open_breaker_cooldown_and_half_open() {
        let mut reg = rotation_registry();
        let specs = [("a", 100), ("b", 100), ("c", 100)];
        let mut breaker = CircuitBreaker::new();
        breaker.enter_cooldown_at(60_000, Some("upstream_500"), 0);
        reg.register_breaker("b", breaker);
        // b is cooling down: first picks alternate a/c evenly, b stays
        // last in its tier (failover can still reach it), never first.
        let mut firsts = Vec::new();
        for _ in 0..4 {
            let order = rotated_ids(&mut reg, &specs, 1);
            assert_eq!(order[2], "b", "{order:?}");
            firsts.push(order[0].clone());
        }
        assert_eq!(firsts, vec!["a", "c", "a", "c"]);
        // Cooldown over => half-open probe-only: still no rotated
        // first pick for b.
        let order = rotated_ids(&mut reg, &specs, 60_001);
        assert_eq!(order[2], "b", "{order:?}");
        // Probe success closes the breaker: b rejoins the rotation and
        // takes a first pick within one full cycle.
        reg.breaker_mut("b").unwrap().record_success_at(60_002);
        let firsts: Vec<String> = (0..3)
            .map(|_| rotated_ids(&mut reg, &specs, 60_003)[0].clone())
            .collect();
        assert!(firsts.contains(&"b".to_string()), "{firsts:?}");

        // Rate-limit cooldown (blocking pressure) is respected the
        // same way, and expiry re-admits the provider.
        let mut reg = rotation_registry();
        reg.set_rate_limited_until("a", Some(1_000));
        assert_eq!(rotated_ids(&mut reg, &specs, 0), vec!["b", "c", "a"]);
        assert_eq!(rotated_ids(&mut reg, &specs, 0), vec!["c", "b", "a"]);
        let firsts: Vec<String> = (0..3)
            .map(|_| rotated_ids(&mut reg, &specs, 1_000)[0].clone())
            .collect();
        assert!(firsts.contains(&"a".to_string()), "{firsts:?}");
    }

    #[test]
    fn rotation_interleaved_sets_stay_even() {
        // Two models sharing one registry: a 2-provider tier and a
        // 3-provider tier at the same priority, alternating requests.
        // Per-set cursors keep both even (one global counter would pin
        // the 2-provider tier to its head).
        let mut reg = rotation_registry();
        let mut firsts2 = Vec::new();
        let mut firsts3 = Vec::new();
        for _ in 0..6 {
            firsts2.push(rotated_ids(&mut reg, &[("a", 10), ("b", 10)], 0)[0].clone());
            firsts3.push(
                rotated_ids(&mut reg, &[("x", 10), ("y", 10), ("z", 10)], 0)[0].clone(),
            );
        }
        assert_eq!(firsts2, vec!["a", "b", "a", "b", "a", "b"]);
        assert_eq!(firsts3, vec!["x", "y", "z", "x", "y", "z"]);
    }

    #[test]
    fn rotation_single_disabled_and_empty_are_stable() {
        let mut reg = rotation_registry();
        assert!(rotated_ids(&mut reg, &[], 0).is_empty());
        for _ in 0..3 {
            assert_eq!(rotated_ids(&mut reg, &[("only", 5)], 0), vec!["only"]);
        }
        // Disabled tier members never rotate to the front.
        let mut disabled = provider("off", 100);
        disabled.enabled = false;
        let providers = vec![disabled, provider("a", 100), provider("b", 100)];
        let order: Vec<String> = reg
            .rotate_same_priority_at(providers.clone(), 0)
            .iter()
            .map(|p| p.id.clone())
            .collect();
        assert_eq!(order, vec!["a", "b", "off"]);
        let order: Vec<String> = reg
            .rotate_same_priority_at(providers, 0)
            .iter()
            .map(|p| p.id.clone())
            .collect();
        assert_eq!(order, vec!["b", "a", "off"]);
    }

    // -- Declarative routing strategies (wave 8) ----------------------------

    fn strategy_registry(strategy: RoutingStrategy) -> HealthRegistry {
        let mut reg = HealthRegistry::new();
        reg.set_strategy(strategy);
        reg
    }

    fn pick_id(reg: &HealthRegistry, cands: &[CandidateInput], seed: u64) -> String {
        reg.select_strategy_at(cands, seed, 0)
            .expect("a selection")
            .candidate
            .provider_id()
            .to_string()
    }

    #[test]
    fn strategy_default_is_strict_priority_unchanged() {
        assert_eq!(RoutingConfig::default().strategy, RoutingStrategy::StrictPriority);
        let mut reg = HealthRegistry::new();
        assert_eq!(reg.strategy(), RoutingStrategy::StrictPriority);
        // Health/weight must not reorder strict priority: declaration
        // order inside the tier, strict tiers across, every seed.
        for t in 0..5 {
            reg.record_failure_at("b", None, t);
            reg.record_success_at("a", 50.0, t);
        }
        let cands = vec![
            CandidateInput::new(provider("b", 100)).with_weight(50.0),
            CandidateInput::new(provider("a", 100)),
            CandidateInput::new(provider("c", 10)),
        ];
        for seed in 0..20u64 {
            let ordered = reg.order_strategy_at(&cands, seed, 10);
            assert_eq!(ids(&ordered), vec!["c", "b", "a"], "seed={seed}");
        }
        let sel = reg.select_strategy_at(&cands, 7, 10).unwrap();
        assert_eq!(sel.candidate.provider_id(), "c");
        assert_eq!(sel.reason, "strict_priority");
        assert!(!sel.degraded_fallback);
        // Strict + rotation = exactly the rotation order.
        reg.set_same_priority_rotation(true);
        let same_tier = inputs(&[("a", 100), ("b", 100), ("c", 100)]);
        let firsts: Vec<String> = (0..3)
            .map(|_| {
                reg.order_strategy_at(&same_tier, 0, 10)[0]
                    .provider_id()
                    .to_string()
            })
            .collect();
        assert_eq!(firsts, vec!["a", "b", "c"]);
    }

    #[test]
    fn strategy_names_parse_and_declarative_config_is_strict() {
        for (name, want) in [
            ("strict_priority", RoutingStrategy::StrictPriority),
            ("priority", RoutingStrategy::StrictPriority),
            ("weighted", RoutingStrategy::Weighted),
            ("simple-shuffle", RoutingStrategy::Weighted),
            ("p2c_peak_ewma", RoutingStrategy::P2cPeakEwma),
            ("p2c", RoutingStrategy::P2cPeakEwma),
            ("least-busy", RoutingStrategy::LeastBusy),
            ("cost_aware", RoutingStrategy::CostAware),
            ("lowest_cost", RoutingStrategy::CostAware),
        ] {
            assert_eq!(RoutingStrategy::parse(name), Some(want), "{name}");
            assert_eq!(want.as_str().parse::<RoutingStrategy>().unwrap(), want);
        }
        assert_eq!(RoutingStrategy::parse("round_robin_magic"), None);

        let cfg: DeclarativeRoutingConfig = serde_json::from_str(
            r#"{"strategy":"p2c_peak_ewma",
                "fallback":{"general":["g1","g1"," "],
                            "context_window":["long-ctx"],
                            "content_policy":["permissive"],
                            "max_fallbacks":3}}"#,
        )
        .unwrap();
        let mut reg = HealthRegistry::new();
        reg.apply_declarative_config(&cfg);
        assert_eq!(reg.strategy(), RoutingStrategy::P2cPeakEwma);
        // Duplicates/empties sanitized on entry.
        assert_eq!(reg.fallback_policy().targets_for(FallbackReason::General), vec!["g1"]);
        assert_eq!(
            reg.fallback_policy().targets_for(FallbackReason::ContextWindow),
            vec!["long-ctx"]
        );
        assert_eq!(
            reg.fallback_policy().targets_for(FallbackReason::ContentPolicy),
            vec!["permissive"]
        );
        // Typo'd fields / strategy names are rejected, never ignored.
        assert!(serde_json::from_str::<DeclarativeRoutingConfig>(
            r#"{"stratgy":"weighted"}"#
        )
        .is_err());
        assert!(serde_json::from_str::<DeclarativeRoutingConfig>(
            r#"{"strategy":"magic"}"#
        )
        .is_err());
        // Empty config = strict-priority default.
        let empty: DeclarativeRoutingConfig = serde_json::from_str("{}").unwrap();
        assert_eq!(empty.strategy, RoutingStrategy::StrictPriority);
        // Disabled / zero-cap fallback yields no targets.
        let mut policy = FallbackPolicy {
            general: vec!["g".into()],
            ..FallbackPolicy::default()
        };
        assert_eq!(policy.targets_for(FallbackReason::General), vec!["g"]);
        policy.max_fallbacks = 0;
        assert!(policy.targets_for(FallbackReason::General).is_empty());
    }

    #[test]
    fn peak_ewma_jumps_on_spike_recovers_slowly_and_decays_idle() {
        let mut h = ProviderHealth::new("p");
        h.record_success_at(100.0, 0);
        assert_eq!(h.peak_ewma_ms_at(0), Some(100.0));
        // Spike: up-alpha 0.5 => 100 + 0.5 * 900 = 550 in one sample.
        h.record_success_at(1_000.0, 1);
        assert!((h.peak_ewma_ms_at(1).unwrap() - 550.0).abs() < 1e-9);
        // Recovery: down-alpha 0.05 => barely moves per fast sample
        // (550 -> ~527.5; the 1ms idle decay shaves a hair more).
        h.record_success_at(100.0, 2);
        let after_one = h.peak_ewma_ms_at(2).unwrap();
        assert!((after_one - 527.5).abs() < 0.1, "{after_one}");
        for t in 3..23 {
            h.record_success_at(100.0, t);
        }
        let after_many = h.peak_ewma_ms_at(22).unwrap();
        assert!(after_many < after_one && after_many > 200.0, "{after_many}");
        // Idle decay: one half-life (10s) later the peak is halfway
        // from its stored value toward the plain EMA, never below it.
        let ema = h.latency_ema_ms().unwrap();
        let idle = h.peak_ewma_ms_at(22 + 10_000).unwrap();
        assert!(idle < after_many && idle > ema, "idle={idle} ema={ema}");
        let long_idle = h.peak_ewma_ms_at(22 + 10_000_000).unwrap();
        assert!((long_idle - ema).abs() < 1.0, "{long_idle} vs {ema}");
        // Failure latency samples feed the peak too; no sample = None.
        let mut fresh = ProviderHealth::new("q");
        assert_eq!(fresh.peak_ewma_ms_at(0), None);
        fresh.record_failure_at(Some(2_000.0), 0);
        assert_eq!(fresh.peak_ewma_ms_at(0), Some(2_000.0));
        fresh.record_failure_at(None, 1);
        assert_eq!(fresh.peak_ewma_ms_at(1), Some(2_000.0));
    }

    #[test]
    fn weighted_pick_is_seeded_weight_proportional_and_health_gated() {
        let reg = strategy_registry(RoutingStrategy::Weighted);
        let cands = vec![
            CandidateInput::new(provider("heavy", 100)).with_weight(3.0),
            CandidateInput::new(provider("light", 100)).with_weight(1.0),
        ];
        // Same seed, same pick (reproducible replay).
        assert_eq!(pick_id(&reg, &cands, 42), pick_id(&reg, &cands, 42));
        let n = 10_000u64;
        let heavy = (0..n).filter(|s| pick_id(&reg, &cands, *s) == "heavy").count();
        let share = heavy as f64 / n as f64;
        assert!((0.72..=0.78).contains(&share), "heavy share={share}");

        // A failing provider is gated out however heavy its weight,
        // and a lower priority tier never wins while the top tier
        // has a healthy candidate.
        let mut reg = strategy_registry(RoutingStrategy::Weighted);
        for t in 0..6 {
            reg.record_failure_at("down", None, t);
        }
        let cands = vec![
            CandidateInput::new(provider("down", 100)).with_weight(1_000.0),
            CandidateInput::new(provider("up", 100)).with_weight(1.0),
            CandidateInput::new(provider("backup", 200)).with_weight(1_000.0),
        ];
        for seed in 0..200u64 {
            assert_eq!(pick_id(&reg, &cands, seed), "up", "seed={seed}");
        }
        // Blocking pressure gates too; the tier then falls through.
        reg.set_rate_limited_until("up", Some(1_000));
        let sel = reg.select_strategy_at(&cands, 1, 0).unwrap();
        assert_eq!(sel.candidate.provider_id(), "backup");
        // Order contains every candidate exactly once, winner first.
        let mut reg2 = strategy_registry(RoutingStrategy::Weighted);
        let ordered = reg2.order_strategy_at(&cands, 9, 0);
        assert_eq!(ordered.len(), 3);
        let mut seen: Vec<&str> = ids(&ordered);
        seen.sort_unstable();
        assert_eq!(seen, vec!["backup", "down", "up"]);
    }

    #[test]
    fn p2c_picks_lower_peak_load_of_the_sampled_pair() {
        let mut reg = strategy_registry(RoutingStrategy::P2cPeakEwma);
        // Two candidates: both are always sampled, lower load wins.
        reg.record_success_at("fast", 100.0, 0);
        reg.record_success_at("slow", 900.0, 0);
        let cands = inputs(&[("fast", 100), ("slow", 100)]);
        for seed in 0..50u64 {
            let sel = reg.select_strategy_at(&cands, seed, 0).unwrap();
            assert_eq!(sel.candidate.provider_id(), "fast", "seed={seed}");
            assert_eq!(sel.sampled_provider_ids.len(), 2);
            assert!((sel.metric - 100.0).abs() < 1e-9);
        }
        // In-flight load flips it: fast × (20+1) > slow × 1.
        let loaded = vec![
            CandidateInput::new(provider("fast", 100)).with_in_flight(20),
            CandidateInput::new(provider("slow", 100)),
        ];
        assert_eq!(pick_id(&reg, &loaded, 3), "slow");
        // Registry-tracked in-flight counts the same way.
        let leases: Vec<InFlightLease> =
            (0..20).map(|_| reg.begin_request("fast")).collect();
        assert_eq!(reg.in_flight("fast"), 20);
        assert_eq!(pick_id(&reg, &cands, 3), "slow");
        for lease in &leases {
            reg.end_request(lease);
        }
        assert_eq!(reg.in_flight("fast"), 0);
        assert_eq!(pick_id(&reg, &cands, 3), "fast");
        // Double-release saturates at zero; reset clears the counter.
        reg.end_request(&leases[0]);
        assert_eq!(reg.in_flight("fast"), 0);
        let _lease = reg.begin_request("fast");
        reg.reset_provider("fast");
        assert_eq!(reg.in_flight("fast"), 0);
        assert_eq!(reg.peak_ewma_ms_at("fast", 0), None);
    }

    #[test]
    fn least_busy_picks_fewest_in_flight_and_spreads_ties() {
        let mut reg = strategy_registry(RoutingStrategy::LeastBusy);
        let cands = vec![
            CandidateInput::new(provider("busy", 100)).with_in_flight(5),
            CandidateInput::new(provider("idle", 100)).with_in_flight(1),
            CandidateInput::new(provider("mid", 100)).with_in_flight(3),
        ];
        for seed in 0..50u64 {
            let sel = reg.select_strategy_at(&cands, seed, 0).unwrap();
            assert_eq!(sel.candidate.provider_id(), "idle", "seed={seed}");
            assert_eq!(sel.metric, 1.0);
        }
        // All-zero ties spread by seed instead of herding.
        let tied = inputs(&[("a", 100), ("b", 100), ("c", 100)]);
        let n = 6_000u64;
        for id in ["a", "b", "c"] {
            let count = (0..n).filter(|s| pick_id(&reg, &tied, *s) == id).count();
            let share = count as f64 / n as f64;
            assert!((0.29..=0.38).contains(&share), "{id} share={share}");
        }
        // Concurrent mock: holding each lease makes the next pick
        // avoid the just-chosen provider — near-even distribution.
        let mut counts: HashMap<String, usize> = HashMap::new();
        let mut held = Vec::new();
        for seed in 0..300u64 {
            let id = pick_id(&reg, &tied, seed);
            *counts.entry(id.clone()).or_default() += 1;
            held.push(reg.begin_request(&id));
        }
        for id in ["a", "b", "c"] {
            assert_eq!(counts[id], 100, "{id}: {counts:?}");
        }
        for lease in &held {
            reg.end_request(lease);
        }
    }

    #[test]
    fn cost_aware_picks_cheapest_known_and_never_treats_unknown_as_free() {
        let mut reg = strategy_registry(RoutingStrategy::CostAware);
        let cands = vec![
            CandidateInput::new(provider("pricey", 100)).with_cost_micros(900),
            CandidateInput::new(provider("cheap", 100)).with_cost_micros(100),
            CandidateInput::new(provider("unknown", 100)),
        ];
        for seed in 0..50u64 {
            let sel = reg.select_strategy_at(&cands, seed, 0).unwrap();
            assert_eq!(sel.candidate.provider_id(), "cheap", "seed={seed}");
            assert_eq!(sel.metric, 100.0);
        }
        // Failover tail: known costs ascending, unknown last.
        let ordered = reg.order_strategy_at(&cands, 1, 0);
        assert_eq!(ids(&ordered), vec!["cheap", "pricey", "unknown"]);
        // An unhealthy cheapest is gated out.
        for t in 0..6 {
            reg.record_failure_at("cheap", None, t);
        }
        assert_eq!(pick_id(&reg, &cands, 1), "pricey");
        // All-unknown tier: strict priority, honestly labelled.
        let reg = strategy_registry(RoutingStrategy::CostAware);
        let no_costs = inputs(&[("first", 100), ("second", 100)]);
        let sel = reg.select_strategy_at(&no_costs, 5, 0).unwrap();
        assert_eq!(sel.candidate.provider_id(), "first");
        assert_eq!(sel.reason, "cost_unknown_priority_fallback");
        assert_eq!(sel.metric, -1.0);
    }

    #[test]
    fn strategy_degrades_to_eligible_tier_when_none_healthy() {
        // Every candidate failing: selection still returns the
        // eligible tier (flagged), it does not fail closed.
        let mut reg = strategy_registry(RoutingStrategy::LeastBusy);
        for t in 0..6 {
            reg.record_failure_at("a", None, t);
            reg.record_failure_at("b", None, t);
        }
        let sel = reg.select_strategy_at(&inputs(&[("a", 100), ("b", 100)]), 1, 10).unwrap();
        assert!(sel.degraded_fallback);
        // Nothing eligible at all: None.
        reg.set_rate_limited_until("a", Some(1_000));
        reg.set_rate_limited_until("b", Some(1_000));
        assert!(reg.select_strategy_at(&inputs(&[("a", 100), ("b", 100)]), 1, 10).is_none());
        assert!(reg.select_strategy_at(&[], 1, 10).is_none());
    }

    #[test]
    fn fallback_taxonomy_classifies_context_policy_and_general() {
        use FallbackReason::*;
        // Context window: code, text, and 413 — even on a 400 that
        // would otherwise return immediately.
        assert_eq!(
            classify_fallback_reason(Some(400), Some("context_length_exceeded"), None),
            Some(ContextWindow)
        );
        assert_eq!(
            classify_fallback_reason(Some(400), None, Some("prompt is too long: 250000 tokens")),
            Some(ContextWindow)
        );
        assert_eq!(classify_fallback_reason(Some(413), None, None), Some(ContextWindow));
        // Content policy: code, text, refusal flag, finish reason.
        assert_eq!(
            classify_fallback_reason(Some(400), Some("content_policy"), None),
            Some(ContentPolicy)
        );
        assert_eq!(
            classify_fallback_reason(Some(403), None, Some("blocked by policy")),
            Some(ContentPolicy)
        );
        assert_eq!(
            classify_fallback_signal(&FallbackSignal {
                status: Some(200),
                finish_reason: Some("content_filter".into()),
                ..FallbackSignal::default()
            }),
            Some(ContentPolicy)
        );
        assert_eq!(
            classify_fallback_signal(&FallbackSignal {
                status: Some(200),
                refusal: true,
                ..FallbackSignal::default()
            }),
            Some(ContentPolicy)
        );
        // General deployment failures.
        for status in [401, 402, 403, 404, 408, 409, 425, 429, 500, 502, 503, 529] {
            assert_eq!(
                classify_fallback_reason(Some(status), None, None),
                Some(General),
                "status={status}"
            );
        }
        assert_eq!(classify_fallback_reason(None, None, Some("timeout")), Some(General));
        assert_eq!(
            classify_fallback_reason(None, None, Some("connection refused")),
            Some(General)
        );
        // Malformed request class: no fallback can fix it.
        assert_eq!(
            classify_fallback_reason(Some(400), Some("invalid_request"), Some("bad role")),
            None
        );
        assert_eq!(classify_fallback_reason(Some(422), None, None), None);
        assert_eq!(FallbackReason::ContextWindow.as_str(), "context_window");
        assert_eq!(FallbackReason::ContentPolicy.as_str(), "content_policy");
        assert_eq!(FallbackReason::General.as_str(), "general");
    }

    #[test]
    fn seeded_rng_is_deterministic_and_uniform_enough() {
        let mut a = SeededRng::new(1234);
        let mut b = SeededRng::new(1234);
        for _ in 0..100 {
            assert_eq!(a.next_u64(), b.next_u64());
        }
        let mut rng = SeededRng::new(99);
        let mut buckets = [0usize; 4];
        for _ in 0..40_000 {
            buckets[rng.next_below(4)] += 1;
            let u = rng.next_unit();
            assert!((0.0..1.0).contains(&u));
        }
        for bucket in buckets {
            let share = bucket as f64 / 40_000.0;
            assert!((0.23..=0.27).contains(&share), "{buckets:?}");
        }
        assert_eq!(SeededRng::new(1).next_below(0), 0);
    }

    /// Live mock distribution proof: simulated providers under each
    /// strategy, counts printed for the wave report
    /// (`cargo test mock_distribution_proof -- --nocapture`).
    #[test]
    fn mock_distribution_proof() {
        let n = 6_000u64;
        // Weighted 3:1:1.
        let reg = strategy_registry(RoutingStrategy::Weighted);
        let cands = vec![
            CandidateInput::new(provider("w3", 100)).with_weight(3.0),
            CandidateInput::new(provider("w1a", 100)).with_weight(1.0),
            CandidateInput::new(provider("w1b", 100)).with_weight(1.0),
        ];
        let mut counts: HashMap<String, usize> = HashMap::new();
        for seed in 0..n {
            *counts.entry(pick_id(&reg, &cands, seed)).or_default() += 1;
        }
        println!("mock weighted 3:1:1 over {n}: {counts:?}");
        let share = counts["w3"] as f64 / n as f64;
        assert!((0.57..=0.63).contains(&share), "w3 share={share}");

        // P2C with peak latencies 100/300/900ms, no in-flight load:
        // fastest wins whenever sampled (2/3 of pairs), slowest only
        // when paired against itself — never, so ~0.
        let mut reg = strategy_registry(RoutingStrategy::P2cPeakEwma);
        reg.record_success_at("fast", 100.0, 0);
        reg.record_success_at("mid", 300.0, 0);
        reg.record_success_at("slow", 900.0, 0);
        let cands = inputs(&[("fast", 100), ("mid", 100), ("slow", 100)]);
        let mut counts: HashMap<String, usize> = HashMap::new();
        for seed in 0..n {
            *counts.entry(pick_id(&reg, &cands, seed)).or_default() += 1;
        }
        println!("mock p2c_peak_ewma 100/300/900ms over {n}: {counts:?}");
        assert!(counts["fast"] as f64 / n as f64 > 0.60, "{counts:?}");
        assert_eq!(counts.get("slow").copied().unwrap_or(0), 0, "{counts:?}");

        // Least-busy concurrent mock: leases held, exactly even.
        let mut reg = strategy_registry(RoutingStrategy::LeastBusy);
        let cands = inputs(&[("a", 100), ("b", 100), ("c", 100)]);
        let mut counts: HashMap<String, usize> = HashMap::new();
        let mut held = Vec::new();
        for seed in 0..300u64 {
            let id = pick_id(&reg, &cands, seed);
            *counts.entry(id.clone()).or_default() += 1;
            held.push(reg.begin_request(&id));
        }
        println!("mock least_busy concurrent over 300: {counts:?}");
        assert!(counts.values().all(|c| *c == 100), "{counts:?}");
        for lease in &held {
            reg.end_request(lease);
        }

        // Cost-aware: cheapest healthy takes all first picks.
        let reg = strategy_registry(RoutingStrategy::CostAware);
        let cands = vec![
            CandidateInput::new(provider("cheap", 100)).with_cost_micros(100),
            CandidateInput::new(provider("mid", 100)).with_cost_micros(300),
            CandidateInput::new(provider("pricey", 100)).with_cost_micros(900),
        ];
        let mut counts: HashMap<String, usize> = HashMap::new();
        for seed in 0..n {
            *counts.entry(pick_id(&reg, &cands, seed)).or_default() += 1;
        }
        println!("mock cost_aware 100/300/900 over {n}: {counts:?}");
        assert_eq!(counts["cheap"], n as usize);
    }
}
