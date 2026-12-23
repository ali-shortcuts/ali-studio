//! Human-in-the-loop interrupts + token/cost/time budget ledger.
//!
//! Native implementation of research patterns 4.1 + 4.3
//! (`docs/research/orchestration-patterns.md`): LangGraph-style
//! interrupt/resume, OpenAI-style tool approval, MCP-elicitation-style
//! structured input, and a budget ledger priced from a local rate
//! table. Patterns only; no framework code copied.
//!
//! # Interrupts
//! A run that needs a human decision stops as
//! [`crate::agent_loop::LoopStatus::Interrupted`] with a
//! [`PendingInterrupt`] persisted in the loop checkpoint together with
//! the exact conversation state needed to continue (see
//! `agent_loop::ResumeState`). Nothing is dispatched while waiting.
//! [`HumanAnswer`] resumes it: approve, reject (the model is told),
//! edit the tool arguments, or supply structured input. The decision
//! is recorded in the checkpoint *before* it is applied, so a crash
//! between answer and dispatch never re-asks the human and never
//! re-dispatches an already-approved call (the dispatch ledger in
//! `agent_loop` still guards exactly-once).
//!
//! Triggers: a tool whose [`SideEffectClass`] is `Destructive` (or
//! whose spec sets `needs_approval`), optionally `Write` tools, a
//! step flagged `interrupt_before`, and the opt-in synthetic
//! `ask_human` tool (elicitation). A [`TimeoutPolicy`] bounds the
//! wait; it is evaluated when the run is next resumed/polled — there
//! is no background thread, so a parked run consumes nothing.
//! Auto-approve is never honoured for a destructive action: it is
//! downgraded to auto-reject (fail-closed).
//!
//! # Budget ledger
//! Every model call is charged to a [`BudgetLedger`] persisted in the
//! checkpoint: calls, input/output tokens, cost (micro-USD, from the
//! caller's [`CostTable`]) and accumulated wall time. Gateway models
//! report real usage; website models report none, so tokens are
//! estimated locally (chars/4) and marked `estimated: true` — never
//! presented as measured. Crossing the soft fraction (default 80%)
//! of any dimension warns once per dimension; reaching a hard limit
//! stops the run as resumable `BudgetExhausted` (resume with larger
//! limits; the ledger carries over). A call already in flight when a
//! limit is crossed is charged in full, so a hard limit can be
//! overshot by at most that one call — stated, not hidden.
//! [`SharedBudget`] is the same ledger behind a mutex so parallel DAG
//! nodes share one token/cost/time cap. Admission there is an atomic
//! check-and-reserve ([`SharedBudget::try_reserve`]): parallel nodes
//! cannot all pass the hard-cap check before any of them charges.
//! The call cap is then exact; token/cost caps reserve the estimated
//! input side, so overshoot is bounded by the *output* of calls
//! already admitted (unknowable before the provider answers).

use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

// ---------------------------------------------------------------------------
// Side-effect classes
// ---------------------------------------------------------------------------

/// What a tool does to the world. Declared by the tool author in
/// [`crate::agent_loop::ToolSpec`]; treated as a claim about our own
/// tools, not as a trusted hint from a remote server.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum SideEffectClass {
    /// No state change (search, read, compute).
    Read,
    /// Creates/updates state, reversible in principle. Default for a
    /// spec that does not declare a class: unknown is not "read".
    #[default]
    Write,
    /// Deletes or irreversibly changes state. Always gated to a
    /// human approval interrupt before dispatch.
    Destructive,
}

impl SideEffectClass {
    pub fn as_str(&self) -> &'static str {
        match self {
            SideEffectClass::Read => "read",
            SideEffectClass::Write => "write",
            SideEffectClass::Destructive => "destructive",
        }
    }
    /// Whether dispatch must pause for a human, given the run's
    /// policy. Destructive always; write only when opted in; an
    /// explicit per-tool `needs_approval` always.
    pub fn needs_interrupt(&self, explicit_needs_approval: bool, gate_write: bool) -> bool {
        explicit_needs_approval
            || *self == SideEffectClass::Destructive
            || (gate_write && *self == SideEffectClass::Write)
    }
}

// ---------------------------------------------------------------------------
// Usage + cost table
// ---------------------------------------------------------------------------

/// Token usage of one model call. `estimated: true` means counted
/// locally (website models report no usage), not provider-measured.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Usage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    #[serde(default)]
    pub estimated: bool,
    /// Model id the provider reported / the caller labelled, for
    /// cost-table lookup. `None` = unpriced unless a default rate set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

impl Usage {
    pub fn reported(input_tokens: u64, output_tokens: u64) -> Self {
        Self { input_tokens, output_tokens, estimated: false, model: None }
    }
    pub fn total(&self) -> u64 {
        self.input_tokens.saturating_add(self.output_tokens)
    }
}

/// Local token estimate: ~4 chars/token, at least 1 for non-empty
/// text. Deliberately crude and always flagged `estimated`.
pub fn estimate_tokens(text: &str) -> u64 {
    if text.is_empty() {
        0
    } else {
        ((text.chars().count() as u64) + 3) / 4
    }
}

pub fn estimate_usage(input_text: &str, output_text: &str, model: Option<String>) -> Usage {
    Usage {
        input_tokens: estimate_tokens(input_text),
        output_tokens: estimate_tokens(output_text),
        estimated: true,
        model,
    }
}

/// Price of one model, micro-USD per 1k tokens (integer money; no
/// float drift in the ledger).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ModelRate {
    pub model: String,
    pub input_micro_usd_per_1k: u64,
    pub output_micro_usd_per_1k: u64,
}

impl ModelRate {
    pub fn new(model: &str, input_micro_usd_per_1k: u64, output_micro_usd_per_1k: u64) -> Self {
        Self {
            model: model.to_string(),
            input_micro_usd_per_1k,
            output_micro_usd_per_1k,
        }
    }
    pub fn cost_micro_usd(&self, usage: &Usage) -> u64 {
        // Round up per side so a priced call never costs 0 by truncation.
        let side = |tokens: u64, rate: u64| -> u64 {
            if tokens == 0 || rate == 0 {
                0
            } else {
                tokens.saturating_mul(rate).saturating_add(999) / 1000
            }
        };
        side(usage.input_tokens, self.input_micro_usd_per_1k)
            .saturating_add(side(usage.output_tokens, self.output_micro_usd_per_1k))
    }
}

/// Caller-supplied local rate table. No prices are invented here:
/// a model with no matching rate and no default is recorded as
/// unpriced (`priced: false`, cost 0) so a cost budget over unpriced
/// models is visibly meaningless instead of silently wrong. Website
/// models are priced by giving them an explicit zero rate.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct CostTable {
    pub rates: Vec<ModelRate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_rate: Option<ModelRate>,
}

impl CostTable {
    pub fn new(rates: Vec<ModelRate>) -> Self {
        Self { rates, default_rate: None }
    }
    pub fn with_default(mut self, rate: ModelRate) -> Self {
        self.default_rate = Some(rate);
        self
    }
    /// Exact model match, else longest rate name that is a prefix of
    /// the model id (so `gpt-x` prices `gpt-x-2026-01`), else default.
    pub fn rate_for(&self, model: Option<&str>) -> Option<&ModelRate> {
        if let Some(model) = model.filter(|m| !m.trim().is_empty()) {
            if let Some(r) = self.rates.iter().find(|r| r.model == model) {
                return Some(r);
            }
            // Prefix pricing only at a version boundary: rate `gpt-x`
            // prices `gpt-x-2026-01`, never an unrelated `gpt-xyz`
            // that merely shares the characters. Pricing the wrong
            // model silently corrupts every cost-budget decision.
            if let Some(r) = self
                .rates
                .iter()
                .filter(|r| {
                    !r.model.is_empty()
                        && model.strip_prefix(r.model.as_str()).is_some_and(|rest| {
                            rest.starts_with(['-', '_', '.', ':', '/'])
                        })
                })
                .max_by_key(|r| r.model.len())
            {
                return Some(r);
            }
        }
        self.default_rate.as_ref()
    }
    /// `(cost_micro_usd, priced)`.
    pub fn price(&self, usage: &Usage) -> (u64, bool) {
        match self.rate_for(usage.model.as_deref()) {
            Some(rate) => (rate.cost_micro_usd(usage), true),
            None => (0, false),
        }
    }
}

// ---------------------------------------------------------------------------
// Budget limits + ledger
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum BudgetDimension {
    Calls,
    Tokens,
    Cost,
    WallTime,
}

impl BudgetDimension {
    pub fn as_str(&self) -> &'static str {
        match self {
            BudgetDimension::Calls => "calls",
            BudgetDimension::Tokens => "tokens",
            BudgetDimension::Cost => "cost_micro_usd",
            BudgetDimension::WallTime => "wall_ms",
        }
    }
}

/// Hard caps; `None` = uncapped on that dimension. The legacy
/// `max_model_calls` in the loop config still applies as the call cap
/// when `max_calls` is `None`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BudgetLimits {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_calls: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_cost_micro_usd: Option<u64>,
    /// Accumulated run wall time across resumes (parked HITL wait is
    /// not counted: the clock runs only while the loop executes).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_wall_ms: Option<u64>,
    /// Soft-warning threshold as a fraction of each hard cap.
    #[serde(default = "default_soft_fraction")]
    pub soft_fraction: f64,
}

fn default_soft_fraction() -> f64 {
    0.8
}

impl Default for BudgetLimits {
    fn default() -> Self {
        Self {
            max_calls: None,
            max_tokens: None,
            max_cost_micro_usd: None,
            max_wall_ms: None,
            soft_fraction: default_soft_fraction(),
        }
    }
}

impl BudgetLimits {
    pub fn validate(&self) -> Result<(), String> {
        if !(self.soft_fraction > 0.0 && self.soft_fraction <= 1.0) {
            return Err(format!(
                "budget: soft_fraction {} outside (0, 1]",
                self.soft_fraction
            ));
        }
        for (name, v) in [
            ("max_calls", self.max_calls.map(|n| n as u64)),
            ("max_tokens", self.max_tokens),
            ("max_cost_micro_usd", self.max_cost_micro_usd),
            ("max_wall_ms", self.max_wall_ms),
        ] {
            if v == Some(0) {
                return Err(format!("budget: {name} must be at least 1 when set"));
            }
        }
        Ok(())
    }
    /// The tighter of two limit sets, dimension by dimension. Used
    /// when a template/agent suggestion meets a caller budget: the
    /// result never widens either side. Soft fraction keeps the
    /// earlier warning of the two.
    pub fn intersect(&self, other: &BudgetLimits) -> BudgetLimits {
        fn tighter<T: Ord + Copy>(a: Option<T>, b: Option<T>) -> Option<T> {
            match (a, b) {
                (Some(x), Some(y)) => Some(x.min(y)),
                (Some(x), None) => Some(x),
                (None, Some(y)) => Some(y),
                (None, None) => None,
            }
        }
        BudgetLimits {
            max_calls: tighter(self.max_calls, other.max_calls),
            max_tokens: tighter(self.max_tokens, other.max_tokens),
            max_cost_micro_usd: tighter(self.max_cost_micro_usd, other.max_cost_micro_usd),
            max_wall_ms: tighter(self.max_wall_ms, other.max_wall_ms),
            soft_fraction: self.soft_fraction.min(other.soft_fraction),
        }
    }
    fn cap(&self, dim: BudgetDimension) -> Option<u64> {
        match dim {
            BudgetDimension::Calls => self.max_calls.map(|n| n as u64),
            BudgetDimension::Tokens => self.max_tokens,
            BudgetDimension::Cost => self.max_cost_micro_usd,
            BudgetDimension::WallTime => self.max_wall_ms,
        }
    }
}

/// One charged model call.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BudgetEntry {
    pub seq: u64,
    pub ts_ms: u64,
    pub step_id: String,
    pub provider: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub estimated: bool,
    pub cost_micro_usd: u64,
    /// False when no rate matched: cost is unknown, recorded as 0.
    pub priced: bool,
    pub elapsed_ms: u64,
}

/// Persisted ledger: entries + totals + which soft warnings already
/// fired (so a resume does not re-warn) + accumulated wall time.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct BudgetLedger {
    #[serde(default)]
    pub entries: Vec<BudgetEntry>,
    #[serde(default)]
    pub calls: u64,
    #[serde(default)]
    pub input_tokens: u64,
    #[serde(default)]
    pub output_tokens: u64,
    #[serde(default)]
    pub estimated_tokens: u64,
    #[serde(default)]
    pub cost_micro_usd: u64,
    #[serde(default)]
    pub unpriced_calls: u64,
    #[serde(default)]
    pub accumulated_wall_ms: u64,
    #[serde(default)]
    pub soft_warned: BTreeSet<String>,
}

impl BudgetLedger {
    pub fn total_tokens(&self) -> u64 {
        self.input_tokens.saturating_add(self.output_tokens)
    }
    fn spent(&self, dim: BudgetDimension, wall_ms: u64) -> u64 {
        match dim {
            BudgetDimension::Calls => self.calls,
            BudgetDimension::Tokens => self.total_tokens(),
            BudgetDimension::Cost => self.cost_micro_usd,
            BudgetDimension::WallTime => wall_ms,
        }
    }
    /// First hard cap already reached (spent >= cap), if any.
    /// `wall_ms` is accumulated + current-run elapsed.
    pub fn hard_exceeded(&self, limits: &BudgetLimits, wall_ms: u64) -> Option<BudgetDimension> {
        [
            BudgetDimension::Calls,
            BudgetDimension::Tokens,
            BudgetDimension::Cost,
            BudgetDimension::WallTime,
        ]
        .into_iter()
        .find(|dim| limits.cap(*dim).map(|cap| self.spent(*dim, wall_ms) >= cap).unwrap_or(false))
    }
    /// Charge one call; returns dimensions whose soft threshold this
    /// charge crossed for the first time.
    pub fn charge(&mut self, entry: BudgetEntry, limits: &BudgetLimits, wall_ms: u64) -> Vec<BudgetDimension> {
        self.calls = self.calls.saturating_add(1);
        self.input_tokens = self.input_tokens.saturating_add(entry.input_tokens);
        self.output_tokens = self.output_tokens.saturating_add(entry.output_tokens);
        if entry.estimated {
            self.estimated_tokens = self
                .estimated_tokens
                .saturating_add(entry.input_tokens.saturating_add(entry.output_tokens));
        }
        self.cost_micro_usd = self.cost_micro_usd.saturating_add(entry.cost_micro_usd);
        if !entry.priced {
            self.unpriced_calls = self.unpriced_calls.saturating_add(1);
        }
        self.entries.push(entry);
        self.new_soft_warnings(limits, wall_ms)
    }
    pub fn new_soft_warnings(&mut self, limits: &BudgetLimits, wall_ms: u64) -> Vec<BudgetDimension> {
        let mut out = Vec::new();
        for dim in [
            BudgetDimension::Calls,
            BudgetDimension::Tokens,
            BudgetDimension::Cost,
            BudgetDimension::WallTime,
        ] {
            if let Some(cap) = limits.cap(dim) {
                let spent = self.spent(dim, wall_ms);
                if (spent as f64) >= cap as f64 * limits.soft_fraction
                    && self.soft_warned.insert(dim.as_str().to_string())
                {
                    out.push(dim);
                }
            }
        }
        out
    }
    pub fn report(&self, limits: &BudgetLimits, wall_ms: u64) -> BudgetReport {
        BudgetReport {
            calls: self.calls,
            input_tokens: self.input_tokens,
            output_tokens: self.output_tokens,
            total_tokens: self.total_tokens(),
            estimated_tokens: self.estimated_tokens,
            cost_micro_usd: self.cost_micro_usd,
            unpriced_calls: self.unpriced_calls,
            wall_ms,
            soft_warned: self.soft_warned.iter().cloned().collect(),
            hard_exceeded: self.hard_exceeded(limits, wall_ms).map(|d| d.as_str().to_string()),
        }
    }
}

/// Outcome-facing budget summary (totals only, no entry text).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct BudgetReport {
    pub calls: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub total_tokens: u64,
    pub estimated_tokens: u64,
    pub cost_micro_usd: u64,
    pub unpriced_calls: u64,
    pub wall_ms: u64,
    pub soft_warned: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hard_exceeded: Option<String>,
}

/// Remaining headroom on one budget dimension (wave 16): what a
/// caller needs to decide whether to grant more budget, shrink the
/// plan, or stop — without re-deriving it from totals and caps.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BudgetHeadroom {
    pub dimension: String,
    pub used: u64,
    /// `None` = uncapped on this dimension.
    pub cap: Option<u64>,
    /// `None` = uncapped; `Some(0)` = exhausted or over cap.
    pub remaining: Option<u64>,
    /// Used fraction of the cap (0.0 when uncapped; may exceed 1.0
    /// when a charged call crossed the cap before the hard stop).
    pub utilization: f64,
}

impl BudgetReport {
    fn used(&self, dim: BudgetDimension) -> u64 {
        match dim {
            BudgetDimension::Calls => self.calls,
            BudgetDimension::Tokens => self.total_tokens,
            BudgetDimension::Cost => self.cost_micro_usd,
            BudgetDimension::WallTime => self.wall_ms,
        }
    }

    /// Headroom on every dimension against `limits`, in dimension
    /// order (calls, tokens, cost, wall time).
    pub fn headroom(&self, limits: &BudgetLimits) -> Vec<BudgetHeadroom> {
        [
            BudgetDimension::Calls,
            BudgetDimension::Tokens,
            BudgetDimension::Cost,
            BudgetDimension::WallTime,
        ]
        .into_iter()
        .map(|dim| {
            let used = self.used(dim);
            let cap = limits.cap(dim);
            BudgetHeadroom {
                dimension: dim.as_str().to_string(),
                used,
                cap,
                remaining: cap.map(|c| c.saturating_sub(used)),
                utilization: cap
                    .filter(|c| *c > 0)
                    .map(|c| used as f64 / c as f64)
                    .unwrap_or(0.0),
            }
        })
        .collect()
    }

    /// The capped dimension closest to exhaustion (highest
    /// utilization), or `None` when nothing is capped. This is the
    /// binding constraint a resume decision should name.
    pub fn binding_dimension(&self, limits: &BudgetLimits) -> Option<BudgetHeadroom> {
        self.headroom(limits)
            .into_iter()
            .filter(|h| h.cap.is_some())
            .max_by(|a, b| a.utilization.total_cmp(&b.utilization))
    }
}

/// One ledger shared by parallel DAG nodes: token/cost/time caps are
/// enforced across the whole graph, not per node. Call-count
/// reservation stays with the pattern's atomic counter.
struct SharedState {
    ledger: BudgetLedger,
    reserved_calls: u64,
    reserved_tokens: u64,
    reserved_cost_micro_usd: u64,
}

pub struct SharedBudget {
    pub limits: BudgetLimits,
    pub cost_table: CostTable,
    state: Mutex<SharedState>,
    started: Instant,
    seeded_wall_ms: u64,
}

impl std::fmt::Debug for SharedBudget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SharedBudget").field("limits", &self.limits).finish_non_exhaustive()
    }
}

impl SharedBudget {
    pub fn new(limits: BudgetLimits, cost_table: CostTable) -> Self {
        Self {
            limits,
            cost_table,
            state: Mutex::new(SharedState {
                ledger: BudgetLedger::default(),
                reserved_calls: 0,
                reserved_tokens: 0,
                reserved_cost_micro_usd: 0,
            }),
            started: Instant::now(),
            seeded_wall_ms: 0,
        }
    }
    /// Seed totals from a previous run's ledger (DAG resume), so the
    /// shared cap does not reset just because the process restarted.
    pub fn seeded(limits: BudgetLimits, cost_table: CostTable, prior: &BudgetLedger) -> Self {
        let mut ledger = prior.clone();
        ledger.entries.clear(); // totals carry over; entries live in node checkpoints
        Self {
            seeded_wall_ms: prior.accumulated_wall_ms,
            limits,
            cost_table,
            state: Mutex::new(SharedState {
                ledger,
                reserved_calls: 0,
                reserved_tokens: 0,
                reserved_cost_micro_usd: 0,
            }),
            started: Instant::now(),
        }
    }
    pub fn wall_ms(&self) -> u64 {
        self.seeded_wall_ms
            .saturating_add(self.started.elapsed().as_millis() as u64)
    }
    /// Lock, recovering from poisoning: a panicked node thread must
    /// not wedge every other node's budget check behind `unwrap`.
    fn lock(&self) -> MutexGuard<'_, SharedState> {
        self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }
    pub fn hard_exceeded(&self) -> Option<BudgetDimension> {
        self.lock().ledger.hard_exceeded(&self.limits, self.wall_ms())
    }
    /// Hard cap reached counting admitted-but-uncharged reservations.
    /// Parallel callers use this to stop before spending on a call
    /// whose admission would be refused anyway.
    pub fn hard_exceeded_with_reserved(&self) -> Option<BudgetDimension> {
        let state = self.lock();
        let wall = self.wall_ms();
        [
            (BudgetDimension::Calls, state.ledger.calls.saturating_add(state.reserved_calls)),
            (
                BudgetDimension::Tokens,
                state.ledger.total_tokens().saturating_add(state.reserved_tokens),
            ),
            (
                BudgetDimension::Cost,
                state.ledger.cost_micro_usd.saturating_add(state.reserved_cost_micro_usd),
            ),
            (BudgetDimension::WallTime, wall),
        ]
        .into_iter()
        .find(|(dim, spent)| {
            self.limits.cap(*dim).map(|cap| *spent >= cap).unwrap_or(false)
        })
        .map(|(dim, _)| dim)
    }
    /// Remaining headroom per capped dimension (spent + reserved
    /// subtracted, saturating at zero). `None` = uncapped.
    pub fn remaining(&self, dim: BudgetDimension) -> Option<u64> {
        let cap = self.limits.cap(dim)?;
        let state = self.lock();
        let spent = match dim {
            BudgetDimension::Calls => state.ledger.calls.saturating_add(state.reserved_calls),
            BudgetDimension::Tokens => {
                state.ledger.total_tokens().saturating_add(state.reserved_tokens)
            }
            BudgetDimension::Cost => {
                state.ledger.cost_micro_usd.saturating_add(state.reserved_cost_micro_usd)
            }
            BudgetDimension::WallTime => self.wall_ms(),
        };
        Some(cap.saturating_sub(spent))
    }
    /// Calls currently admitted but not yet charged.
    pub fn reserved_calls(&self) -> u64 {
        self.lock().reserved_calls
    }
    /// Atomically check the hard caps (spent + already-reserved) and
    /// reserve one call plus its estimated input tokens/cost.
    /// `Err(dim)` = admitting this call would cross that cap; the
    /// caller must not call the provider. The returned guard settles
    /// on [`SharedBudgetReservation::charge`] or releases on drop
    /// (provider panic / abandonment), so a reservation never leaks.
    pub fn try_reserve(
        self: &Arc<Self>,
        estimated_input_tokens: u64,
        model: Option<&str>,
    ) -> Result<SharedBudgetReservation, BudgetDimension> {
        let usage = Usage {
            input_tokens: estimated_input_tokens,
            output_tokens: 0,
            estimated: true,
            model: model.map(str::to_string),
        };
        let (est_cost, priced) = self.cost_table.price(&usage);
        if !priced && self.limits.max_cost_micro_usd.is_some() {
            // A cost cap over an unpriced model is meaningless at
            // cost 0: fail closed at admission (explicit zero rate
            // is the way to price a free/website model).
            return Err(BudgetDimension::Cost);
        }
        let est_cost = if priced { est_cost } else { 0 };
        let mut state = self.lock();
        let wall = self.wall_ms();
        let checks = [
            (BudgetDimension::Calls, state.ledger.calls.saturating_add(state.reserved_calls).saturating_add(1)),
            (BudgetDimension::Tokens, state.ledger.total_tokens().saturating_add(state.reserved_tokens).saturating_add(estimated_input_tokens)),
            (BudgetDimension::Cost, state.ledger.cost_micro_usd.saturating_add(state.reserved_cost_micro_usd).saturating_add(est_cost)),
            (BudgetDimension::WallTime, wall),
        ];
        for (dim, projected) in checks {
            if let Some(cap) = self.limits.cap(dim) {
                // A call that exactly reaches a spend cap is admitted;
                // the next is refused. Wall time is already spent, so
                // reaching it refuses admission. The spent-so-far check
                // matters for zero-estimate calls (unpriced cost, empty
                // input): projected == cap with spent already == cap
                // is the *next* call past the cap, not the one that
                // reaches it, and was previously admitted.
                let spent = match dim {
                    BudgetDimension::Calls => state.ledger.calls.saturating_add(state.reserved_calls),
                    BudgetDimension::Tokens => {
                        state.ledger.total_tokens().saturating_add(state.reserved_tokens)
                    }
                    BudgetDimension::Cost => state
                        .ledger
                        .cost_micro_usd
                        .saturating_add(state.reserved_cost_micro_usd),
                    BudgetDimension::WallTime => wall,
                };
                let crosses = if dim == BudgetDimension::WallTime {
                    projected >= cap
                } else {
                    projected > cap || spent >= cap
                };
                if crosses {
                    return Err(dim);
                }
            }
        }
        state.reserved_calls = state.reserved_calls.saturating_add(1);
        state.reserved_tokens = state.reserved_tokens.saturating_add(estimated_input_tokens);
        state.reserved_cost_micro_usd =
            state.reserved_cost_micro_usd.saturating_add(est_cost);
        Ok(SharedBudgetReservation {
            budget: Arc::clone(self),
            tokens: estimated_input_tokens,
            cost_micro_usd: est_cost,
            settled: false,
        })
    }
    fn release(&self, tokens: u64, cost_micro_usd: u64) {
        let mut state = self.lock();
        state.reserved_calls = state.reserved_calls.saturating_sub(1);
        state.reserved_tokens = state.reserved_tokens.saturating_sub(tokens);
        state.reserved_cost_micro_usd =
            state.reserved_cost_micro_usd.saturating_sub(cost_micro_usd);
    }
    /// Settle a reservation in ONE lock hold: release the estimate
    /// and charge the real entry atomically. Releasing first and
    /// charging under a second lock left a window where another
    /// thread's admission saw neither the reservation nor the charge
    /// and could push spent past the cap (call cap included).
    fn settle(
        &self,
        tokens: u64,
        cost_micro_usd: u64,
        entry: BudgetEntry,
    ) -> Vec<BudgetDimension> {
        let wall = self.wall_ms();
        let mut state = self.lock();
        state.reserved_calls = state.reserved_calls.saturating_sub(1);
        state.reserved_tokens = state.reserved_tokens.saturating_sub(tokens);
        state.reserved_cost_micro_usd =
            state.reserved_cost_micro_usd.saturating_sub(cost_micro_usd);
        state.ledger.charge(entry, &self.limits, wall)
    }
    pub fn charge(&self, entry: BudgetEntry) -> Vec<BudgetDimension> {
        let wall = self.wall_ms();
        self.lock().ledger.charge(entry, &self.limits, wall)
    }
    pub fn report(&self) -> BudgetReport {
        self.lock().ledger.report(&self.limits, self.wall_ms())
    }
}

/// One admitted-but-uncharged call against a [`SharedBudget`].
/// Charge it with the real usage once the provider answers; dropping
/// it uncharged (panic, abandonment) releases the reservation.
pub struct SharedBudgetReservation {
    budget: Arc<SharedBudget>,
    tokens: u64,
    cost_micro_usd: u64,
    settled: bool,
}

impl std::fmt::Debug for SharedBudgetReservation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SharedBudgetReservation")
            .field("tokens", &self.tokens)
            .field("settled", &self.settled)
            .finish_non_exhaustive()
    }
}

impl SharedBudgetReservation {
    /// Settle: release the estimate and charge the real entry.
    pub fn charge(mut self, entry: BudgetEntry) -> Vec<BudgetDimension> {
        self.settled = true;
        self.budget.settle(self.tokens, self.cost_micro_usd, entry)
    }
}

impl Drop for SharedBudgetReservation {
    fn drop(&mut self) {
        if !self.settled {
            self.budget.release(self.tokens, self.cost_micro_usd);
        }
    }
}

// ---------------------------------------------------------------------------
// Interrupts
// ---------------------------------------------------------------------------

/// What the human is being asked. `Approval` = a gated tool call;
/// `Input` = elicitation (the `ask_human` tool); `StepReview` =
/// static interrupt before a plan step runs.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum InterruptKind {
    Approval { action: String, detail: serde_json::Value },
    Input { prompt: String, schema: serde_json::Value },
    StepReview { title: String },
}

impl InterruptKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            InterruptKind::Approval { .. } => "approval",
            InterruptKind::Input { .. } => "input",
            InterruptKind::StepReview { .. } => "step_review",
        }
    }
}

/// What happens when no answer arrives before the deadline. Evaluated
/// on the next resume/poll; `WaitForever` is the default.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum TimeoutPolicy {
    #[default]
    WaitForever,
    /// Proceed as if rejected (tool not dispatched; step review
    /// fails the step). The safe default when a deadline is set.
    AutoReject,
    /// Proceed as if approved. Never honoured for a destructive
    /// action — downgraded to `AutoReject` there.
    AutoApprove,
    /// Fail the step outright (no tool result fed back).
    FailStep,
}

impl TimeoutPolicy {
    pub fn as_str(&self) -> &'static str {
        match self {
            TimeoutPolicy::WaitForever => "wait_forever",
            TimeoutPolicy::AutoReject => "auto_reject",
            TimeoutPolicy::AutoApprove => "auto_approve",
            TimeoutPolicy::FailStep => "fail_step",
        }
    }
}

/// The human's decision. `Edited` replaces a gated tool call's
/// arguments; `Input` answers an elicitation.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum HumanDecision {
    Approved,
    Rejected(String),
    Edited(serde_json::Value),
    Input(serde_json::Value),
}

impl HumanDecision {
    pub fn as_str(&self) -> &'static str {
        match self {
            HumanDecision::Approved => "approved",
            HumanDecision::Rejected(_) => "rejected",
            HumanDecision::Edited(_) => "edited",
            HumanDecision::Input(_) => "input",
        }
    }
}

/// An answer addressed to one pending interrupt. A mismatched id or a
/// decision kind that does not fit the question fails closed: the
/// interrupt stays pending and nothing is dispatched.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct HumanAnswer {
    pub interrupt_id: String,
    pub decision: HumanDecision,
}

impl HumanAnswer {
    pub fn approve(interrupt_id: &str) -> Self {
        Self { interrupt_id: interrupt_id.into(), decision: HumanDecision::Approved }
    }
    pub fn reject(interrupt_id: &str, reason: &str) -> Self {
        Self {
            interrupt_id: interrupt_id.into(),
            decision: HumanDecision::Rejected(reason.into()),
        }
    }
    pub fn edited(interrupt_id: &str, arguments: serde_json::Value) -> Self {
        Self { interrupt_id: interrupt_id.into(), decision: HumanDecision::Edited(arguments) }
    }
    pub fn input(interrupt_id: &str, value: serde_json::Value) -> Self {
        Self { interrupt_id: interrupt_id.into(), decision: HumanDecision::Input(value) }
    }
}

/// A persisted question waiting for a human. Lives in the loop
/// checkpoint next to the resume state; `decision` is filled in (and
/// saved) before the decision is applied, so re-entry after a crash
/// applies it instead of re-asking.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PendingInterrupt {
    pub id: String,
    pub step_id: String,
    pub kind: InterruptKind,
    pub created_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deadline_ms: Option<u64>,
    #[serde(default)]
    pub timeout_policy: TimeoutPolicy,
    /// Exactly-once dispatch key of the gated call, when tool-gated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dispatch_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side_effect: Option<SideEffectClass>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision: Option<HumanDecision>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_at_ms: Option<u64>,
    /// True when `decision` came from the timeout policy, not a human.
    #[serde(default)]
    pub decided_by_timeout: bool,
}

impl PendingInterrupt {
    /// Human-readable question (for CLI/console display; never put in
    /// the bug monitor, which records ids/classes only).
    pub fn question(&self) -> String {
        match &self.kind {
            InterruptKind::Approval { action, detail } => {
                format!("Approve {action}? detail={detail}")
            }
            InterruptKind::Input { prompt, .. } => prompt.clone(),
            InterruptKind::StepReview { title } => {
                format!("Run step {} ({title})?", self.step_id)
            }
        }
    }
    pub fn is_destructive(&self) -> bool {
        self.side_effect == Some(SideEffectClass::Destructive)
    }
}

/// Decision-kind fit: approval questions take approve/reject/edit,
/// input questions take input/reject, step reviews take
/// approve/reject/input (input is injected into the step prompt).
pub fn validate_decision(kind: &InterruptKind, decision: &HumanDecision) -> Result<(), String> {
    let ok = match (kind, decision) {
        (InterruptKind::Approval { .. }, HumanDecision::Approved)
        | (InterruptKind::Approval { .. }, HumanDecision::Rejected(_))
        | (InterruptKind::Approval { .. }, HumanDecision::Edited(_))
        | (InterruptKind::Input { .. }, HumanDecision::Input(_))
        | (InterruptKind::Input { .. }, HumanDecision::Rejected(_))
        | (InterruptKind::StepReview { .. }, HumanDecision::Approved)
        | (InterruptKind::StepReview { .. }, HumanDecision::Rejected(_))
        | (InterruptKind::StepReview { .. }, HumanDecision::Input(_)) => true,
        _ => false,
    };
    if ok {
        Ok(())
    } else {
        Err(format!(
            "human answer: decision '{}' does not fit a '{}' interrupt",
            decision.as_str(),
            kind.as_str()
        ))
    }
}

/// The decision a timeout policy produces at `now_ms`, or `None` if
/// the interrupt is still within its deadline / waits forever.
/// `FailStep` is signalled as a rejection with the reserved reason
/// prefix `interrupt_timeout_fail_step:` so the loop can tell it
/// apart from an ordinary auto-reject.
pub fn timeout_decision(pending: &PendingInterrupt, now_ms: u64) -> Option<HumanDecision> {
    if pending.decision.is_some() {
        return None; // already decided; never decide twice
    }
    let deadline = pending.deadline_ms?;
    if now_ms < deadline {
        return None;
    }
    match pending.timeout_policy {
        TimeoutPolicy::WaitForever => None,
        TimeoutPolicy::AutoReject => Some(HumanDecision::Rejected(
            "interrupt_timeout: no human answer before the deadline".into(),
        )),
        TimeoutPolicy::AutoApprove => {
            if pending.is_destructive()
                || (matches!(pending.kind, InterruptKind::Approval { .. })
                    && pending.side_effect.is_none())
            {
                // Unknown side-effect class (legacy/hand-written
                // checkpoint) is not "safe": a timer must not
                // auto-approve an unclassified action.
                // Fail-closed: a timer never approves destruction.
                Some(HumanDecision::Rejected(
                    "interrupt_timeout: auto-approve is never honoured for a destructive or unclassified action"
                        .into(),
                ))
            } else if matches!(pending.kind, InterruptKind::Input { .. }) {
                Some(HumanDecision::Rejected(
                    "interrupt_timeout: an input question cannot be auto-approved".into(),
                ))
            } else {
                Some(HumanDecision::Approved)
            }
        }
        TimeoutPolicy::FailStep => Some(HumanDecision::Rejected(
            "interrupt_timeout_fail_step: no human answer before the deadline".into(),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn estimate_is_flagged_and_bounded() {
        assert_eq!(estimate_tokens(""), 0);
        assert_eq!(estimate_tokens("abcd"), 1);
        assert_eq!(estimate_tokens("abcde"), 2);
        let u = estimate_usage("hello world!", "hi", None);
        assert!(u.estimated && u.input_tokens == 3 && u.output_tokens == 1);
    }

    #[test]
    fn cost_table_exact_prefix_default_unpriced() {
        let table = CostTable::new(vec![
            ModelRate::new("gpt-x", 1000, 2000),
            ModelRate::new("site:duck", 0, 0),
        ]);
        let mut u = Usage::reported(1000, 500);
        u.model = Some("gpt-x-2026-01".into());
        assert_eq!(table.price(&u), (2000, true)); // 1000*1 + 500*2 micro
        u.model = Some("site:duck".into());
        assert_eq!(table.price(&u), (0, true)); // explicit zero rate = priced free
        u.model = Some("unknown".into());
        assert_eq!(table.price(&u), (0, false)); // unpriced, honestly flagged
        let table = table.with_default(ModelRate::new("*", 500, 500));
        assert_eq!(table.price(&u), (750, true));
    }

    #[test]
    fn ledger_soft_warns_once_and_hard_stops() {
        let limits = BudgetLimits {
            max_tokens: Some(100),
            max_cost_micro_usd: Some(1000),
            ..Default::default()
        };
        let mut ledger = BudgetLedger::default();
        let entry = |seq: u64, tokens: u64, cost: u64| BudgetEntry {
            seq,
            ts_ms: 0,
            step_id: "s".into(),
            provider: "mock".into(),
            model: None,
            input_tokens: tokens,
            output_tokens: 0,
            estimated: true,
            cost_micro_usd: cost,
            priced: true,
            elapsed_ms: 1,
        };
        assert!(ledger.charge(entry(1, 79, 0), &limits, 0).is_empty());
        assert_eq!(ledger.charge(entry(2, 1, 0), &limits, 0), vec![BudgetDimension::Tokens]);
        assert!(ledger.charge(entry(3, 1, 0), &limits, 0).is_empty(), "warn once");
        assert_eq!(ledger.hard_exceeded(&limits, 0), None);
        ledger.charge(entry(4, 19, 0), &limits, 0);
        assert_eq!(ledger.hard_exceeded(&limits, 0), Some(BudgetDimension::Tokens));
        let report = ledger.report(&limits, 5);
        assert_eq!(report.estimated_tokens, 100);
        assert_eq!(report.hard_exceeded.as_deref(), Some("tokens"));
        assert!(BudgetLimits { soft_fraction: 1.5, ..Default::default() }.validate().is_err());
        assert!(BudgetLimits { max_tokens: Some(0), ..Default::default() }.validate().is_err());
    }

    fn pending(policy: TimeoutPolicy, class: SideEffectClass) -> PendingInterrupt {
        PendingInterrupt {
            id: "hitl-1".into(),
            step_id: "s".into(),
            kind: InterruptKind::Approval { action: "delete_file".into(), detail: json!({}) },
            created_at_ms: 0,
            deadline_ms: Some(1000),
            timeout_policy: policy,
            dispatch_key: None,
            tool_name: Some("delete_file".into()),
            side_effect: Some(class),
            decision: None,
            decided_at_ms: None,
            decided_by_timeout: false,
        }
    }

    #[test]
    fn timeout_policies_fail_closed() {
        assert_eq!(timeout_decision(&pending(TimeoutPolicy::WaitForever, SideEffectClass::Write), 5000), None);
        assert_eq!(timeout_decision(&pending(TimeoutPolicy::AutoReject, SideEffectClass::Write), 999), None);
        assert!(matches!(
            timeout_decision(&pending(TimeoutPolicy::AutoReject, SideEffectClass::Write), 1000),
            Some(HumanDecision::Rejected(_))
        ));
        assert_eq!(
            timeout_decision(&pending(TimeoutPolicy::AutoApprove, SideEffectClass::Write), 1000),
            Some(HumanDecision::Approved)
        );
        // A timer never approves destruction.
        assert!(matches!(
            timeout_decision(&pending(TimeoutPolicy::AutoApprove, SideEffectClass::Destructive), 1000),
            Some(HumanDecision::Rejected(_))
        ));
    }

    #[test]
    fn decision_kind_validation() {
        let approval = InterruptKind::Approval { action: "x".into(), detail: json!({}) };
        assert!(validate_decision(&approval, &HumanDecision::Edited(json!({}))).is_ok());
        assert!(validate_decision(&approval, &HumanDecision::Input(json!(1))).is_err());
        let input = InterruptKind::Input { prompt: "?".into(), schema: json!({}) };
        assert!(validate_decision(&input, &HumanDecision::Input(json!("a"))).is_ok());
        assert!(validate_decision(&input, &HumanDecision::Approved).is_err());
    }

    #[test]
    fn side_effect_gating() {
        assert!(SideEffectClass::Destructive.needs_interrupt(false, false));
        assert!(!SideEffectClass::Write.needs_interrupt(false, false));
        assert!(SideEffectClass::Write.needs_interrupt(false, true));
        assert!(!SideEffectClass::Read.needs_interrupt(false, true));
        assert!(SideEffectClass::Read.needs_interrupt(true, false));
        assert_eq!(SideEffectClass::default(), SideEffectClass::Write);
    }

    fn entry(input: u64, output: u64, cost: u64) -> BudgetEntry {
        BudgetEntry {
            seq: 0,
            ts_ms: 0,
            step_id: "s".into(),
            provider: "mock".into(),
            model: None,
            input_tokens: input,
            output_tokens: output,
            estimated: false,
            cost_micro_usd: cost,
            priced: true,
            elapsed_ms: 0,
        }
    }

    #[test]
    fn shared_budget_reservation_is_atomic_and_releases() {
        let limits = BudgetLimits { max_calls: Some(2), ..Default::default() };
        let shared = Arc::new(SharedBudget::new(limits, CostTable::default()));
        let r1 = shared.try_reserve(10, None).unwrap();
        let r2 = shared.try_reserve(10, None).unwrap();
        // Third admission refused before any charge happens.
        assert_eq!(
            shared.try_reserve(10, None).unwrap_err(),
            BudgetDimension::Calls
        );
        assert_eq!(shared.reserved_calls(), 2);
        // Dropping uncharged releases the slot (panic/abandon path).
        drop(r1);
        assert_eq!(shared.reserved_calls(), 1);
        let r3 = shared.try_reserve(10, None).unwrap();
        // Settling charges the real entry exactly once.
        r2.charge(entry(5, 5, 0));
        r3.charge(entry(5, 5, 0));
        assert_eq!(shared.reserved_calls(), 0);
        assert_eq!(shared.report().calls, 2);
        assert_eq!(
            shared.try_reserve(10, None).unwrap_err(),
            BudgetDimension::Calls
        );
    }

    #[test]
    fn shared_budget_reservation_holds_token_estimate() {
        let limits = BudgetLimits { max_tokens: Some(100), ..Default::default() };
        let shared = Arc::new(SharedBudget::new(limits, CostTable::default()));
        let _r1 = shared.try_reserve(80, None).unwrap();
        // 80 reserved + 30 more would cross 100 before either charges.
        assert_eq!(
            shared.try_reserve(30, None).unwrap_err(),
            BudgetDimension::Tokens
        );
        assert!(shared.try_reserve(20, None).is_ok());
    }

    #[test]
    fn budget_arithmetic_saturates_instead_of_overflowing() {
        let rate = ModelRate::new("m", u64::MAX, u64::MAX);
        let usage = Usage::reported(u64::MAX, u64::MAX);
        // Saturates per side then divides: no panic, no wrap.
        assert_eq!(rate.cost_micro_usd(&usage), (u64::MAX / 1000) * 2);
        let mut ledger = BudgetLedger {
            calls: u64::MAX,
            unpriced_calls: u64::MAX,
            ..Default::default()
        };
        let mut e = entry(u64::MAX, u64::MAX, u64::MAX);
        e.estimated = true;
        e.priced = false;
        ledger.charge(e, &BudgetLimits::default(), 0);
        assert_eq!(ledger.calls, u64::MAX);
        assert_eq!(ledger.total_tokens(), u64::MAX);
        assert_eq!(ledger.cost_micro_usd, u64::MAX);
    }

    #[test]
    fn shared_budget_cap_exact_under_reserve_settle_churn() {
        // Adversarial: many threads reserve+settle in a tight loop.
        // Settling must be atomic with releasing the reservation, or
        // an admission in the gap overshoots the call/token caps.
        let limits = BudgetLimits {
            max_calls: Some(64),
            max_tokens: Some(640),
            ..Default::default()
        };
        let shared = Arc::new(SharedBudget::new(limits, CostTable::default()));
        let admitted = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        std::thread::scope(|scope| {
            for _ in 0..8 {
                let shared = Arc::clone(&shared);
                let admitted = Arc::clone(&admitted);
                scope.spawn(move || {
                    for _ in 0..10_000 {
                        match shared.try_reserve(10, None) {
                            Ok(r) => {
                                admitted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                                r.charge(entry(10, 0, 0));
                            }
                            Err(_) => {
                                if shared.report().calls >= 64
                                    && shared.reserved_calls() == 0
                                {
                                    break;
                                }
                                std::thread::yield_now();
                            }
                        }
                    }
                });
            }
        });
        assert_eq!(admitted.load(std::sync::atomic::Ordering::SeqCst), 64);
        assert_eq!(shared.report().calls, 64, "call cap exact, never overshot");
        assert_eq!(shared.report().total_tokens, 640);
        assert_eq!(shared.reserved_calls(), 0, "no reservation leaked");
    }

    // ---- Wave 11 adversarial tests ----

    #[test]
    fn wave11_zero_estimate_call_refused_at_cap_and_prefix_boundary() {
        // Token cap exactly reached: a zero-estimate call is the
        // *next* call past the cap, not the one that reaches it.
        let limits = BudgetLimits { max_tokens: Some(100), ..Default::default() };
        let shared = Arc::new(SharedBudget::new(limits, CostTable::default()));
        let reservation = shared.try_reserve(100, None).unwrap();
        drop(reservation);
        let reservation = shared.try_reserve(100, None).unwrap();
        reservation.charge(BudgetEntry {
            seq: 1, ts_ms: 0, step_id: "s".into(), provider: "test".into(),
            model: None, input_tokens: 100, output_tokens: 0,
            estimated: false, cost_micro_usd: 0, priced: false, elapsed_ms: 0,
        });
        assert_eq!(shared.remaining(BudgetDimension::Tokens), Some(0));
        assert!(shared.try_reserve(0, None).is_err(), "zero-estimate call at cap admitted");
        assert_eq!(shared.hard_exceeded_with_reserved(), Some(BudgetDimension::Tokens));

        let table = CostTable::new(vec![ModelRate::new("gpt-x", 100, 200)]);
        assert!(table.rate_for(Some("gpt-x-2026-01")).is_some(), "version suffix priced");
        assert!(table.rate_for(Some("gpt-xyz")).is_none(), "unrelated model must not inherit rate");
        assert!(table.rate_for(Some("")).is_none());
        assert!(table.rate_for(None).is_none());

        let a = BudgetLimits { max_calls: Some(10), max_tokens: Some(100), ..Default::default() };
        let b = BudgetLimits { max_calls: Some(5), max_cost_micro_usd: Some(50), ..Default::default() };
        let both = a.intersect(&b);
        assert_eq!(both.max_calls, Some(5));
        assert_eq!(both.max_tokens, Some(100));
        assert_eq!(both.max_cost_micro_usd, Some(50));
    }

    #[test]
    fn wave16_budget_headroom_and_binding_dimension() {
        let report = BudgetReport {
            calls: 8,
            total_tokens: 900,
            cost_micro_usd: 10,
            wall_ms: 5_000,
            ..Default::default()
        };
        let limits = BudgetLimits {
            max_calls: Some(10),
            max_tokens: Some(1_000),
            max_wall_ms: Some(4_000),
            ..Default::default()
        };
        let headroom = report.headroom(&limits);
        assert_eq!(headroom.len(), 4);
        assert_eq!(headroom[0].dimension, "calls");
        assert_eq!(headroom[0].remaining, Some(2));
        assert!((headroom[0].utilization - 0.8).abs() < 1e-9);
        assert_eq!(headroom[2].cap, None, "cost uncapped");
        assert_eq!(headroom[2].remaining, None);
        // Wall time crossed its cap: remaining saturates at zero,
        // utilization honestly reports > 1, and it binds.
        assert_eq!(headroom[3].remaining, Some(0));
        assert!(headroom[3].utilization > 1.0);
        let binding = report.binding_dimension(&limits).unwrap();
        assert_eq!(binding.dimension, "wall_ms");
        assert!(report.binding_dimension(&BudgetLimits::default()).is_none());
    }
}
