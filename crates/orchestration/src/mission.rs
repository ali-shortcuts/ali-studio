//! Mission runner (wave 16): one natural-language request, end to
//! end, with every orchestration guarantee composed instead of
//! re-wired by each caller.
//!
//! `run_mission` chains the existing native pieces:
//!
//! 1. **Plan** — [`plan_request`] turns the request into a DAG
//!    (sub-workflows expanded; quoted text stays literal).
//! 2. **Recall** — when provenance memory is configured, current
//!    facts relevant to the request are recalled (superseded facts
//!    never surface, secrets are redacted) and injected as context.
//!    The mission's own earlier record is excluded, so a repeat run
//!    cannot confirm itself.
//! 3. **Execute** — [`run_dag_pattern`] with the caller's budget,
//!    checkpoint directory, human answers, and cancellation token:
//!    bounded parallelism, node retries, HITL interrupts, shared
//!    token/cost budget, exactly-once tool dispatch, and resume
//!    from per-node checkpoints all apply unchanged.
//! 4. **Verify** — caller `final_criteria` are appended to the
//!    final sink node's verifier gate (so a miss is *repaired*
//!    inside the loop, under budget), then the completed final
//!    text is re-checked with the full assurance layers (criteria
//!    + secret scan) as an independent gate before anything is
//!    remembered.
//! 5. **Remember** — a completed, verified mission upserts its
//!    final text into provenance memory keyed by the request
//!    fingerprint: a repeat run is a no-op, a changed result
//!    supersedes with history kept. The reload/upsert/save is one
//!    locked critical section, so concurrent missions sharing a
//!    memory file do not lose each other's records. A memory
//!    failure never hides: it lands in
//!    [`MissionOutcome::memory_error`] and the monitor, while the
//!    verified work itself still reports `Completed`.
//!
//! One monitor sink drives planner, DAG, verifier, memory, and the
//! `mission-run` operation, so the timeline is a single auditable
//! story (see [`crate::monitor::audit_timeline_file`]). Request,
//! result, recalled-fact, and error text are never recorded —
//! counts, ids, cause codes, and fingerprints only.
//!
//! `Err` is reserved for caller/configuration faults that prevent
//! a run at all (invalid final criteria, unplannable request,
//! corrupt memory/checkpoint, invalid DAG policy) — all detected
//! before or without spending model calls on a doomed graph.
//! Run outcomes (failed, cancelled, budget exhausted, interrupted,
//! verification failed) are reported in [`MissionOutcome`].

use crate::agent_loop::{
    run_dag_pattern, AgentFactory, CancellationToken, DagPatternConfig, DagRunOutcome,
    LoopStatus, ModelProvider, NodeStatus, ToolRegistry,
};
use crate::assurance::{
    layer_faults, redact_secrets, validate_criteria, verify_with, AssuranceConfig,
    AssuranceReport,
};
use crate::checkpoint::{MemoryUpsert, ProvenanceMemory, RankedMemoryRecord};
use crate::hitl::{BudgetHeadroom, BudgetLimits};
use crate::monitor::{point, MonitorOp, MonitorSink};
use crate::planner::{plan_request, PlannerConfig, RequestPlan};
use std::path::PathBuf;
use unified_core::bug_monitor::{Cause, EventKind, Outcome};

/// Provenance-memory wiring for a mission.
#[derive(Debug, Clone)]
pub struct MissionMemoryConfig {
    /// Standalone provenance-memory JSON file (created on the
    /// first completed mission; a missing file means empty memory,
    /// a corrupt file fails the mission before any model call).
    pub path: PathBuf,
    /// Category stamped on mission records and used for recall
    /// keying together with the request-fingerprint source.
    pub category: String,
    /// Maximum recalled facts injected as context.
    pub recall_limit: usize,
    /// Confidence stamped on the mission record (0.0..=1.0).
    pub confidence: f32,
}

impl MissionMemoryConfig {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            category: "mission".to_string(),
            recall_limit: 5,
            confidence: 0.9,
        }
    }
}

/// Everything a mission run needs. The DAG config carries budget,
/// checkpoints, parallelism, and human answers; its monitor sink
/// is overridden by `bug_monitor` so the whole mission lands in
/// one timeline.
#[derive(Debug, Clone, Default)]
pub struct MissionConfig {
    pub planner: PlannerConfig,
    pub dag: DagPatternConfig,
    /// Acceptance criteria for the final text (assurance grammar,
    /// e.g. `contains_ci:total`, `min_words:5`, `no_secrets`).
    /// Validated before planning; enforced at the sink node's
    /// verifier gate (with repair) and re-checked afterwards.
    pub final_criteria: Vec<String>,
    pub memory: Option<MissionMemoryConfig>,
    pub bug_monitor: MonitorSink,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MissionStatus {
    Completed,
    /// The DAG completed but the final text failed the independent
    /// assurance re-check; nothing was remembered.
    VerificationFailed,
    Failed,
    Cancelled,
    Paused,
    BudgetExhausted,
    Interrupted,
}

impl MissionStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            MissionStatus::Completed => "completed",
            MissionStatus::VerificationFailed => "verification_failed",
            MissionStatus::Failed => "failed",
            MissionStatus::Cancelled => "cancelled",
            MissionStatus::Paused => "paused",
            MissionStatus::BudgetExhausted => "budget_exhausted",
            MissionStatus::Interrupted => "interrupted",
        }
    }
}

/// One mission run's full outcome: plan, DAG outcome, final
/// verification, recalled facts, memory upsert, and budget
/// headroom (the binding constraint for a resume decision).
#[derive(Debug, Clone)]
pub struct MissionOutcome {
    pub status: MissionStatus,
    pub plan: RequestPlan,
    pub run: DagRunOutcome,
    /// Independent assurance re-check of the final text; present
    /// only when the DAG completed.
    pub final_verification: Option<AssuranceReport>,
    /// Facts recalled before execution (own record excluded).
    pub recalled: Vec<RankedMemoryRecord>,
    /// Memory upsert result when a verified mission was recorded.
    pub memory_upsert: Option<MemoryUpsert>,
    /// Memory load/record failure, surfaced instead of hidden.
    pub memory_error: Option<String>,
    /// Headroom per budget dimension; the calls cap is the DAG
    /// pattern's `max_model_calls` when no explicit call budget
    /// was set, matching what actually bound the run.
    pub budget_headroom: Vec<BudgetHeadroom>,
}

impl MissionOutcome {
    /// One-line, text-free summary: counts and labels only, safe
    /// to log or show as evidence.
    pub fn summary(&self) -> String {
        let completed = self
            .run
            .nodes
            .values()
            .filter(|n| n.status == NodeStatus::Completed)
            .count();
        let binding = self
            .budget_headroom
            .iter()
            .filter(|h| h.cap.is_some())
            .max_by(|a, b| a.utilization.total_cmp(&b.utilization))
            .map(|h| {
                format!(
                    "{} {}/{}",
                    h.dimension,
                    h.used,
                    h.cap.unwrap_or(0)
                )
            })
            .unwrap_or_else(|| "uncapped".to_string());
        format!(
            "mission status={} nodes={}/{} model_calls={} tool_dispatches={} \
             cache_hits={} node_retries={} peak_parallel={} tokens={} \
             cost_micro_usd={} binding_budget={} recalled={} memory={} \
             verified={}",
            self.status.as_str(),
            completed,
            self.run.nodes.len(),
            self.run.model_calls,
            self.run.tool_dispatches,
            self.run.tool_cache_hits,
            self.run.node_retries,
            self.run.peak_parallel,
            self.run.budget.total_tokens,
            self.run.budget.cost_micro_usd,
            binding,
            self.recalled.len(),
            self.memory_upsert
                .as_ref()
                .map(|u| u.as_str())
                .unwrap_or("none"),
            self.final_verification
                .as_ref()
                .map(|r| r.passed.to_string())
                .unwrap_or_else(|| "n/a".to_string()),
        )
    }
}

/// Cap on stored mission-result text (chars); longer finals are
/// truncated with a marker rather than bloating provenance memory.
const MAX_MEMORY_TEXT_CHARS: usize = 4_000;
/// Cap on one recalled fact injected as context (chars).
const MAX_RECALLED_FACT_CHARS: usize = 500;

fn truncate_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        text.to_string()
    } else {
        let mut out: String = text.chars().take(max).collect();
        out.push_str(" [truncated]");
        out
    }
}

/// Run one natural-language mission end to end. See the module
/// docs for the composed guarantees and the `Err` contract.
pub fn run_mission(
    request: &str,
    provider: &dyn ModelProvider,
    tools: &dyn ToolRegistry,
    factory: Option<&AgentFactory>,
    config: &MissionConfig,
    cancel: &CancellationToken,
) -> Result<MissionOutcome, String> {
    let sink = config.bug_monitor.clone();
    let op = MonitorOp::begin(&sink, EventKind::Orchestration, "mission-run", None, |e| {
        e.detail_int("request_chars", request.chars().count() as i64)
            .detail_fingerprint("request_fingerprint", request)
            .detail_int("final_criteria_count", config.final_criteria.len() as i64)
            .detail_bool("memory_enabled", config.memory.is_some())
            .detail_text("provider", provider.name())
    });
    let corr = op.correlation_id().to_string();

    // Final criteria are validated before planning or any model
    // call: a typo'd criterion must not surface as a mysterious
    // verifier failure after the budget is spent.
    if let Err(msg) = validate_criteria(&config.final_criteria) {
        op.fail(
            Cause::new("MISSION_FINAL_CRITERIA_INVALID_CONFIG"),
            Outcome::Failed,
            |e| e.detail_fingerprint("error_fingerprint", &msg),
        );
        return Err(format!("mission: {msg}"));
    }

    let planner_config = PlannerConfig {
        bug_monitor: sink.clone(),
        ..config.planner.clone()
    };
    let plan = match plan_request(request, &planner_config) {
        Ok(plan) => plan,
        Err(msg) => {
            op.fail(
                Cause::new("MISSION_PLAN_INVALID_CONFIG"),
                Outcome::Failed,
                |e| e.detail_fingerprint("error_fingerprint", &msg),
            );
            return Err(msg);
        }
    };
    let mission_source = format!("mission:{}", plan.request_fingerprint);

    // Recall relevant current facts. A corrupt memory file fails
    // closed before execution: running without the memory the
    // caller configured would silently change the mission.
    let mut recalled: Vec<RankedMemoryRecord> = Vec::new();
    if let Some(memory) = &config.memory {
        if memory.path.exists() {
            match ProvenanceMemory::load_from_with_monitor(&memory.path, &sink) {
                Ok(store) => {
                    recalled = store
                        .recall_current(
                            request,
                            unified_core::now_ms() as u64,
                            memory.recall_limit.saturating_add(1),
                        )
                        .into_iter()
                        .filter(|hit| hit.record.source != mission_source)
                        .take(memory.recall_limit)
                        .collect();
                }
                Err(msg) => {
                    op.fail(
                        Cause::new("MISSION_MEMORY_LOAD_INTERNAL"),
                        Outcome::Failed,
                        |e| e.detail_fingerprint("error_fingerprint", &msg),
                    );
                    return Err(format!("mission: {msg}"));
                }
            }
        }
    }

    // Expand once here so final criteria can be stamped on the
    // sink node that produces the final text (last sink in plan
    // order, matching DagRunOutcome::final_text selection).
    let mut nodes = match plan.expanded() {
        Ok(nodes) => nodes,
        Err(msg) => {
            op.fail(
                Cause::new("MISSION_PLAN_INVALID_CONFIG"),
                Outcome::Failed,
                |e| e.detail_fingerprint("error_fingerprint", &msg),
            );
            return Err(msg);
        }
    };
    if !config.final_criteria.is_empty() {
        let has_dependents: std::collections::HashSet<String> = nodes
            .iter()
            .flat_map(|n| n.step.depends_on.iter().cloned())
            .collect();
        if let Some(sink_node) = nodes
            .iter_mut()
            .rev()
            .find(|n| !has_dependents.contains(n.id()))
        {
            for criterion in &config.final_criteria {
                if !sink_node.step.criteria.contains(criterion) {
                    sink_node.step.criteria.push(criterion.clone());
                }
            }
        }
    }

    let mut dag_config = config.dag.clone();
    dag_config.bug_monitor = Some(sink.clone());
    dag_config.base.bug_monitor = sink.clone();
    if !recalled.is_empty() {
        let mut context = String::from(
            "\n\nRelevant remembered facts from earlier verified missions \
             (context only; verify before relying on them):",
        );
        for hit in &recalled {
            context.push_str(&format!(
                "\n- [{}] {}",
                hit.record.source,
                truncate_chars(&redact_secrets(&hit.record.text), MAX_RECALLED_FACT_CHARS)
            ));
        }
        dag_config.base.system_prompt.push_str(&context);
    }
    point(
        &sink,
        EventKind::Orchestration,
        "mission-planned",
        Outcome::Observed,
        None,
        Some(&corr),
        |e| {
            e.detail_int("clauses_count", plan.clause_count as i64)
                .detail_int("expanded_nodes_count", nodes.len() as i64)
                .detail_int("recalled_count", recalled.len() as i64)
        },
    );

    let run = match run_dag_pattern(&nodes, provider, tools, factory, &dag_config, cancel) {
        Ok(run) => run,
        Err(msg) => {
            // The dag-run close already carries the exact root
            // cause; the mission close names the composition layer.
            op.fail(
                Cause::new("MISSION_RUN_FAILED_INTERNAL"),
                Outcome::Failed,
                |e| e.detail_fingerprint("error_fingerprint", &msg),
            );
            return Err(msg);
        }
    };

    let mut headroom_limits: BudgetLimits = dag_config.budget.clone();
    if headroom_limits.max_calls.is_none() {
        headroom_limits.max_calls = Some(dag_config.max_model_calls);
    }
    let budget_headroom = run.budget.headroom(&headroom_limits);

    let mut final_verification: Option<AssuranceReport> = None;
    let mut memory_upsert: Option<MemoryUpsert> = None;
    let mut memory_error: Option<String> = None;
    let status = match run.status {
        LoopStatus::Completed => {
            let report = verify_with(
                run.final_text.as_deref().unwrap_or(""),
                &AssuranceConfig {
                    criteria: config.final_criteria.clone(),
                    bug_monitor: sink.clone(),
                    ..Default::default()
                },
            );
            let passed = report.passed && run.final_text.is_some();
            final_verification = Some(report);
            if !passed {
                MissionStatus::VerificationFailed
            } else {
                if let (Some(memory), Some(final_text)) = (&config.memory, &run.final_text) {
                    // Reload + upsert + save under the per-path
                    // lock: a concurrent mission's record written
                    // since our recall snapshot must not be lost.
                    let lock = crate::checkpoint::path_lock(&memory.path);
                    let _guard = lock.lock().unwrap_or_else(|p| p.into_inner());
                    let recorded = (|| -> Result<MemoryUpsert, String> {
                        let mut store = if memory.path.exists() {
                            ProvenanceMemory::load_from_with_monitor(&memory.path, &sink)?
                        } else {
                            ProvenanceMemory::new()
                        };
                        let upsert = store.upsert_current(
                            &memory.category,
                            &truncate_chars(final_text, MAX_MEMORY_TEXT_CHARS),
                            &mission_source,
                            memory.confidence,
                        )?;
                        if !matches!(upsert, MemoryUpsert::Unchanged(_)) {
                            store.save_to_with_monitor(&memory.path, &sink)?;
                        }
                        Ok(upsert)
                    })();
                    match recorded {
                        Ok(upsert) => {
                            point(
                                &sink,
                                EventKind::Storage,
                                "mission-memory",
                                Outcome::Ok,
                                None,
                                Some(&corr),
                                |e| e.detail_text("upsert", upsert.as_str()),
                            );
                            memory_upsert = Some(upsert);
                        }
                        Err(msg) => {
                            point(
                                &sink,
                                EventKind::Storage,
                                "mission-memory",
                                Outcome::Failed,
                                Some(Cause::new("MEMORY_SAVE_FILE_IO")),
                                Some(&corr),
                                |e| e.detail_fingerprint("error_fingerprint", &msg),
                            );
                            memory_error = Some(msg);
                        }
                    }
                }
                MissionStatus::Completed
            }
        }
        LoopStatus::Failed => MissionStatus::Failed,
        LoopStatus::Cancelled => MissionStatus::Cancelled,
        LoopStatus::Paused => MissionStatus::Paused,
        LoopStatus::BudgetExhausted => MissionStatus::BudgetExhausted,
        LoopStatus::Interrupted => MissionStatus::Interrupted,
    };

    let counts = |e: unified_core::bug_monitor::BugEvent| {
        e.detail_text("status", status.as_str())
            .detail_int("model_calls", run.model_calls as i64)
            .detail_int("tool_dispatches", run.tool_dispatches as i64)
            .detail_int("node_retries", run.node_retries as i64)
            .detail_int("recalled_count", recalled.len() as i64)
            .detail_bool("memory_error", memory_error.is_some())
    };
    match status {
        MissionStatus::Completed => op.finish(Outcome::Ok, None, counts),
        MissionStatus::Paused | MissionStatus::Interrupted => {
            op.finish(Outcome::Observed, None, counts)
        }
        MissionStatus::BudgetExhausted => op.finish(
            Outcome::Observed,
            Some(crate::monitor::budget_cause()),
            counts,
        ),
        MissionStatus::Cancelled => {
            op.fail(crate::monitor::cancelled_cause(), Outcome::Abandoned, counts)
        }
        MissionStatus::VerificationFailed => {
            let cause = final_verification
                .as_ref()
                .and_then(|report| layer_faults(report).into_iter().next())
                .map(|fault| Cause::new(fault.cause_code))
                .unwrap_or_else(|| Cause::new("MISSION_FINAL_TEXT_MISSING_INTERNAL"));
            op.fail(cause, Outcome::Failed, counts);
        }
        MissionStatus::Failed => {
            let cause = run
                .nodes
                .values()
                .find(|n| n.status == NodeStatus::Failed)
                .and_then(|n| n.cause_code.clone())
                .map(Cause::new)
                .unwrap_or_else(|| Cause::new("MISSION_RUN_FAILED_INTERNAL"));
            op.fail(cause, Outcome::Failed, counts);
        }
    }

    Ok(MissionOutcome {
        status,
        plan,
        run,
        final_verification,
        recalled,
        memory_upsert,
        memory_error,
        budget_headroom,
    })
}
