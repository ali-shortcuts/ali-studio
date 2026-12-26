//! Bug-monitor wiring for the orchestration section.
//!
//! Every orchestration path (agent loop, task DAG, DAG patterns,
//! checkpoint load/save/resume, verifier gates and claim/evidence
//! verification) writes into the ONE unified bug file through
//! [`unified_core::bug_monitor`], section `orchestration`, kinds only
//! from that section's expected taxonomy (`orchestration`, `dispatch`,
//! `reply`, `tool`, `storage`, …) so the monitor audit reports no
//! taxonomy violations for this section.
//!
//! # Sink selection
//! [`MonitorSink::Global`] (the production default everywhere)
//! resolves to `bug_monitor::global()` — the single shared file.
//! Callers may inject a specific [`BugMonitor`] handle (e.g. a temp
//! file) or disable recording explicitly. There is no silent "off"
//! default in production: paths are wired unless a caller opts out.
//! The one exception is this crate's own unit tests, where the
//! default sink is disabled so tests neither write the real bug
//! file nor serialize on its per-event fsync (which broke the
//! bounded-parallelism proof); wiring is proven there with injected
//! temp-file sinks instead.
//!
//! # Privacy (hard rule)
//! Events carry only structured facts: ids, counts, enum labels,
//! attempt numbers, stable cause codes, and length+hash fingerprints.
//! Task titles/prompts, model/tool/verifier text, criteria needles,
//! claim/evidence text, handler/provider/tool error strings, file
//! paths and secrets are **never** recorded — error/result text is
//! attached only as [`BugEvent::detail_fingerprint`].
//!
//! # Cause classification
//! Cause codes are chosen so core's token classifier
//! (`classify_cause_code`) names the right category at medium/high
//! confidence; a code that classified `low` would be a vocabulary
//! blind spot in the audit. Known core gaps (API used as-is):
//! - no category for integrity/dependency/budget/verifier-mismatch
//!   roots, so those codes carry an `_INTERNAL`/`_CONFIG` token and
//!   the exact root lives in the code itself + structured details;
//! - `OperationGuard::begin` cannot attach details to the start
//!   event and `error_with` forces `outcome=failed`, so this module
//!   emits start/close pairs directly via `record_event_lossy`
//!   (same file, same correlation/duration/parent semantics, plus
//!   task ids on the start event and exact outcomes on close);
//! - point events have no correlation id in core, so causality for
//!   points is `parent_correlation_id` only and the parent operation
//!   close repeats the exact cause code for root-cause attribution.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;
use unified_core::bug_monitor::{
    global, BugEvent, BugMonitor, Cause, CauseCategory, EventKind, Outcome, Phase, Section,
};

/// Where orchestration bug-monitor events go.
#[derive(Debug, Clone)]
pub enum MonitorSink {
    /// The one shared bug file (`bug_monitor::global()`).
    /// Production default (see [`Default`]).
    Global,
    /// A specific monitor handle (tests, or a caller-owned path).
    Handle(BugMonitor),
    /// Explicitly record nothing.
    Disabled,
}

impl Default for MonitorSink {
    /// Production: the one shared bug file. This crate's unit tests:
    /// disabled, so tests do not write/fsync the real file (injected
    /// sinks prove the wiring there).
    fn default() -> Self {
        if cfg!(test) {
            MonitorSink::Disabled
        } else {
            MonitorSink::Global
        }
    }
}

impl MonitorSink {
    pub fn handle(monitor: BugMonitor) -> Self {
        MonitorSink::Handle(monitor)
    }
    /// A sink writing to one explicit bug-monitor file (live
    /// proofs and callers that own the timeline location).
    pub fn to_file(path: impl Into<std::path::PathBuf>) -> Self {
        MonitorSink::Handle(BugMonitor::with_path(path))
    }
    pub fn disabled() -> Self {
        MonitorSink::Disabled
    }
    pub fn is_enabled(&self) -> bool {
        !matches!(self, MonitorSink::Disabled)
    }
    pub(crate) fn resolve(&self) -> Option<BugMonitor> {
        match self {
            MonitorSink::Global => Some(global()),
            MonitorSink::Handle(m) => Some(m.clone()),
            MonitorSink::Disabled => None,
        }
    }
}

fn new_correlation_id() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed) + 1;
    format!("orch-{}-{}-{n}", std::process::id(), unified_core::now_ms())
}

/// One in-flight orchestration operation: emits `phase=start` on
/// creation and exactly one `finish`/`error` close (drop without a
/// close records `abandoned`, mirroring core's `OperationGuard`).
pub(crate) struct MonitorOp {
    monitor: Option<BugMonitor>,
    kind: EventKind,
    operation: String,
    correlation_id: String,
    parent: Option<String>,
    started: Instant,
    closed: bool,
}

impl MonitorOp {
    pub(crate) fn begin(
        sink: &MonitorSink,
        kind: EventKind,
        operation: &str,
        parent: Option<&str>,
        details: impl FnOnce(BugEvent) -> BugEvent,
    ) -> MonitorOp {
        let monitor = sink.resolve();
        let correlation_id = new_correlation_id();
        if let Some(m) = &monitor {
            let mut event = BugEvent::new(Section::Orchestration, kind, operation, Phase::Start)
                .correlation(correlation_id.clone());
            if let Some(parent) = parent {
                event = event.parent_correlation(parent);
            }
            m.record_event_lossy(details(event));
        }
        MonitorOp {
            monitor,
            kind,
            operation: operation.to_string(),
            correlation_id,
            parent: parent.map(str::to_string),
            started: Instant::now(),
            closed: false,
        }
    }

    pub(crate) fn correlation_id(&self) -> &str {
        &self.correlation_id
    }

    fn close(
        mut self,
        phase: Phase,
        outcome: Outcome,
        cause: Option<Cause>,
        details: impl FnOnce(BugEvent) -> BugEvent,
    ) {
        self.closed = true;
        if let Some(m) = &self.monitor {
            let mut event =
                BugEvent::new(Section::Orchestration, self.kind, self.operation.clone(), phase)
                    .correlation(self.correlation_id.clone())
                    .duration_ms(self.started.elapsed().as_millis() as u64)
                    .outcome(outcome);
            if let Some(parent) = &self.parent {
                event = event.parent_correlation(parent.clone());
            }
            if let Some(cause) = cause {
                event = event.cause(cause);
            }
            m.record_event_lossy(details(event));
        }
    }

    /// Close as finished (ok / skipped / observed-paused …). A cause
    /// may still be attached for resumable stops (budget exhausted).
    pub(crate) fn finish(
        self,
        outcome: Outcome,
        cause: Option<Cause>,
        details: impl FnOnce(BugEvent) -> BugEvent,
    ) {
        self.close(Phase::Finish, outcome, cause, details);
    }

    /// Close as failed with the exact structured root cause.
    pub(crate) fn fail(
        self,
        cause: Cause,
        outcome: Outcome,
        details: impl FnOnce(BugEvent) -> BugEvent,
    ) {
        self.close(Phase::Error, outcome, Some(cause), details);
    }
}

impl Drop for MonitorOp {
    fn drop(&mut self) {
        if !self.closed {
            if let Some(m) = &self.monitor {
                let mut event = BugEvent::new(
                    Section::Orchestration,
                    self.kind,
                    self.operation.clone(),
                    Phase::Error,
                )
                .correlation(self.correlation_id.clone())
                .duration_ms(self.started.elapsed().as_millis() as u64)
                .outcome(Outcome::Abandoned)
                .cause(Cause::new("ORCHESTRATION_OPERATION_ABANDONED"));
                if let Some(parent) = &self.parent {
                    event = event.parent_correlation(parent.clone());
                }
                m.record_event_lossy(event);
            }
        }
    }
}

/// One point event (cache hit, blocked/skipped node, retry, mismatch…).
/// No correlation id (core point semantics); `parent` links it to the
/// enclosing operation. Phase is `error` only for a caused failure.
#[allow(clippy::too_many_arguments)]
pub(crate) fn point(
    sink: &MonitorSink,
    kind: EventKind,
    operation: &str,
    outcome: Outcome,
    cause: Option<Cause>,
    parent: Option<&str>,
    details: impl FnOnce(BugEvent) -> BugEvent,
) {
    let Some(m) = sink.resolve() else { return };
    let phase = if cause.is_some()
        && matches!(
            outcome,
            Outcome::Failed | Outcome::Refused | Outcome::Timeout | Outcome::Abandoned
        ) {
        Phase::Error
    } else {
        Phase::Finish
    };
    let mut event =
        BugEvent::new(Section::Orchestration, kind, operation, phase).outcome(outcome);
    if let Some(parent) = parent {
        event = event.parent_correlation(parent);
    }
    if let Some(cause) = cause {
        event = event.cause(cause);
    }
    m.record_event_lossy(details(event));
}

/// Outcome a failure close should carry for a cause (mirrors core's
/// `OperationGuard::error` mapping).
pub(crate) fn outcome_for_cause(cause: &Cause) -> Outcome {
    match cause.category {
        CauseCategory::Timeout => Outcome::Timeout,
        CauseCategory::SiteRefused
        | CauseCategory::Mapping
        | CauseCategory::RateLimited
        | CauseCategory::Auth
        | CauseCategory::Verification => Outcome::Refused,
        CauseCategory::Cancelled => Outcome::Abandoned,
        CauseCategory::Busy => Outcome::Busy,
        _ => Outcome::Failed,
    }
}

/// Budget exhaustion is a resumable stop, not a dead end: retryable.
pub(crate) fn budget_cause() -> Cause {
    Cause::new("TASK_BUDGET_EXHAUSTED_CONFIG").retryable(true)
}

pub(crate) fn cancelled_cause() -> Cause {
    Cause::new("TASK_CANCELLED")
}

pub(crate) fn dependency_blocked_cause() -> Cause {
    Cause::new("TASK_DEPENDENCY_NOT_COMPLETED_INTERNAL")
}

/// Classify a failure *string* produced by our own orchestration code
/// (step results, handler errors) by its structured prefix only. The
/// text itself is never recorded. Unknown handler errors are honestly
/// `DAG_TASK_HANDLER_INTERNAL`: the handler surface returns `String`,
/// so no deeper root cause exists to record (core/API gap).
pub(crate) fn classify_failure_text(text: &str) -> Cause {
    if text.starts_with("refusal:") {
        Cause::new("TASK_PROVIDER_REFUSED")
    } else if text.starts_with("provider_error:") {
        if let Some(status) = extract_http_status(text) {
            Cause::new(format!("TASK_PROVIDER_HTTP_{status}"))
        } else if text.contains("transient") {
            Cause::new("TASK_PROVIDER_TRANSIENT_NETWORK")
        } else {
            Cause::new("TASK_PROVIDER_FATAL_CONFIG")
        }
    } else if text.starts_with("verifier_rejected") {
        Cause::new("VERIFIER_REJECTED_INTERNAL")
    } else if text.starts_with("tool_round_budget_exhausted") {
        Cause::new("TOOL_ROUND_BUDGET_EXHAUSTED_CONFIG")
    } else if text.starts_with("blocked:") {
        dependency_blocked_cause()
    } else if text.starts_with("dispatch_outcome_unknown") {
        Cause::new("TOOL_DISPATCH_OUTCOME_UNKNOWN")
    } else if text.starts_with("unknown tool:") {
        Cause::new("UNKNOWN_TOOL_CONFIG")
    } else if text.starts_with("tool_forbidden_for_agent:") {
        Cause::new("TOOL_NOT_ALLOWED_FOR_AGENT_CONFIG")
    } else if text.contains("pattern_budget_exhausted") {
        budget_cause()
    } else {
        Cause::new("DAG_TASK_HANDLER_INTERNAL")
    }
}

fn extract_http_status(text: &str) -> Option<u16> {
    let idx = text.find("HTTP ")? + 5;
    let digits: String = text[idx..].chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.len() == 3 {
        digits.parse().ok()
    } else {
        None
    }
}

// ---------------------------------------------------------------------------
// Timeline audit (wave 16): prove a monitor file tells the whole
// story and leaked nothing, without eyeballing JSONL.
// ---------------------------------------------------------------------------

/// Structured audit of an orchestration monitor timeline.
///
/// Checks, over the parsed events: sequence numbers strictly
/// increase by one (no gaps, duplicates, or reordering — restart
/// continuity included), every started operation closes exactly
/// once, no orphan closes or parents, cause codes agree between
/// the top-level `code` and `cause.code`, and none of the caller's
/// `forbidden` strings (request text, secrets, tool/error text)
/// appears anywhere in the raw file. Problems name line/sequence/
/// correlation facts only — a forbidden string is reported by its
/// index, never echoed, so the audit itself cannot leak it.
///
/// Events from other sections of the shared bug file are counted
/// (`other_section_events`) and sequence-checked, but pairing and
/// operation/cause tallies cover the orchestration section only.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize, PartialEq)]
pub struct TimelineAudit {
    pub events: usize,
    pub other_section_events: usize,
    pub first_seq: Option<u64>,
    pub last_seq: Option<u64>,
    pub operations_started: usize,
    pub operations_closed: usize,
    pub operations: std::collections::BTreeMap<String, usize>,
    pub causes: std::collections::BTreeMap<String, usize>,
    pub problems: Vec<String>,
}

impl TimelineAudit {
    pub fn is_clean(&self) -> bool {
        self.problems.is_empty() && self.events > 0
    }
    /// `Ok` when clean; otherwise one error naming every problem.
    pub fn require_clean(&self) -> Result<(), String> {
        if self.events == 0 {
            return Err("monitor timeline is empty".into());
        }
        if self.problems.is_empty() {
            Ok(())
        } else {
            Err(format!(
                "monitor timeline audit failed ({} problem(s)): {}",
                self.problems.len(),
                self.problems.join("; ")
            ))
        }
    }
}

/// Audit monitor JSONL text. `forbidden` strings must not appear
/// anywhere in `text` — raw or JSON-escaped (empty strings are
/// ignored). Starts must carry a correlation id and close after
/// they start, under the same operation; the top-level `code`
/// must agree with the cause code (or the operation when there
/// is no cause); an event may not be its own parent.
pub fn audit_timeline_text(text: &str, forbidden: &[&str]) -> TimelineAudit {
    let mut audit = TimelineAudit::default();
    let mut events: Vec<serde_json::Value> = Vec::new();
    for (line_no, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        match serde_json::from_str::<serde_json::Value>(line) {
            Ok(value) => events.push(value),
            Err(_) => audit
                .problems
                .push(format!("malformed JSON at line {}", line_no + 1)),
        }
    }
    // A leaked string must not hide behind JSON escapes
    // (`SECRET\u005fTEXT` parses back to the secret but a raw
    // `contains` misses it), so check the parsed string values
    // and keys as well as the raw text.
    fn value_contains(value: &serde_json::Value, needle: &str) -> bool {
        match value {
            serde_json::Value::String(s) => s.contains(needle),
            serde_json::Value::Array(items) => {
                items.iter().any(|item| value_contains(item, needle))
            }
            serde_json::Value::Object(map) => map
                .iter()
                .any(|(k, v)| k.contains(needle) || value_contains(v, needle)),
            _ => false,
        }
    }
    for (index, needle) in forbidden.iter().enumerate() {
        if !needle.is_empty()
            && (text.contains(needle)
                || events.iter().any(|event| value_contains(event, needle)))
        {
            audit
                .problems
                .push(format!("forbidden text #{index} present in timeline"));
        }
    }
    audit.events = events.len();
    let mut prev_seq: Option<u64> = None;
    // correlation id -> (event order, operation) of its start.
    let mut starts: std::collections::BTreeMap<String, (usize, String)> = Default::default();
    // correlation id -> (count, first event order, operation).
    let mut closes: std::collections::BTreeMap<String, (usize, usize, String)> =
        Default::default();
    let mut parents: Vec<(u64, String, Option<String>)> = Vec::new();
    for (order, event) in events.iter().enumerate() {
        let seq = event["seq"].as_u64();
        match seq {
            Some(seq) => {
                if audit.first_seq.is_none() {
                    audit.first_seq = Some(seq);
                }
                audit.last_seq = Some(seq);
                if let Some(prev) = prev_seq {
                    // checked: a crafted seq at u64::MAX must be a
                    // reported break, not an overflow panic.
                    if prev.checked_add(1) != Some(seq) {
                        audit.problems.push(format!(
                            "sequence break: {prev} followed by {seq}"
                        ));
                    }
                }
                prev_seq = Some(seq);
            }
            None => audit.problems.push("event without numeric seq".into()),
        }
        if event["section"].as_str() != Some("orchestration") {
            audit.other_section_events += 1;
            continue;
        }
        let operation = event["operation"].as_str().unwrap_or("");
        if operation.is_empty() {
            audit
                .problems
                .push(format!("event seq {:?} without operation", seq));
        } else {
            *audit.operations.entry(operation.to_string()).or_default() += 1;
        }
        // The top-level `code` duplicates the cause code, or the
        // operation when there is no cause (core's on-disk shape).
        // Agreement must hold both ways: a cause with no top code,
        // or a top code naming neither, is a malformed event the
        // old both-present-only check let through.
        let cause_code = event["cause"]["code"].as_str();
        let top_code = event["code"].as_str();
        if event.get("cause").is_some_and(|c| !c.is_null()) && cause_code.is_none() {
            audit.problems.push(format!(
                "event seq {:?} has cause without a string code",
                seq
            ));
        }
        if event.get("code").is_some_and(|c| !c.is_null()) && top_code.is_none() {
            audit.problems.push(format!(
                "event seq {:?} has non-string top-level code",
                seq
            ));
        }
        match (cause_code, top_code) {
            (Some(code), Some(top)) => {
                *audit.causes.entry(code.to_string()).or_default() += 1;
                if top != code {
                    audit.problems.push(format!(
                        "cause code mismatch at seq {:?}: {top} != {code}",
                        seq
                    ));
                }
            }
            (Some(code), None) => {
                *audit.causes.entry(code.to_string()).or_default() += 1;
                audit.problems.push(format!(
                    "cause code {code} at seq {:?} without top-level code",
                    seq
                ));
            }
            (None, Some(top)) if top != operation => {
                audit.problems.push(format!(
                    "top-level code {top} at seq {:?} matches neither cause nor operation",
                    seq
                ));
            }
            _ => {}
        }
        let corr = event["correlation_id"].as_str();
        if let Some(parent) = event["parent_correlation_id"].as_str() {
            parents.push((seq.unwrap_or(0), parent.to_string(), corr.map(str::to_string)));
        }
        let phase = event["phase"].as_str().unwrap_or("");
        match phase {
            "start" => match corr {
                Some(corr) => {
                    audit.operations_started += 1;
                    if starts
                        .insert(corr.to_string(), (order, operation.to_string()))
                        .is_some()
                    {
                        audit
                            .problems
                            .push(format!("duplicate operation start {corr}"));
                    }
                }
                // A start without a correlation id can never be
                // paired; it used to be silently ignored.
                None => audit.problems.push(format!(
                    "operation start at seq {:?} without correlation_id",
                    seq
                )),
            },
            "finish" | "error" => {
                // No correlation id: a legitimate point event.
                if let Some(corr) = corr {
                    audit.operations_closed += 1;
                    let entry = closes
                        .entry(corr.to_string())
                        .or_insert((0, order, operation.to_string()));
                    entry.0 += 1;
                }
            }
            _ => audit.problems.push(format!(
                "event seq {:?} has unknown phase {phase:?}",
                seq
            )),
        }
    }
    for (corr, (start_order, start_operation)) in &starts {
        match closes.get(corr) {
            None => audit
                .problems
                .push(format!("operation {corr} started but never closed")),
            Some((1, close_order, close_operation)) => {
                if close_order < start_order {
                    audit.problems.push(format!(
                        "operation {corr} closed before it started"
                    ));
                }
                if close_operation != start_operation {
                    audit.problems.push(format!(
                        "operation {corr} closed as {close_operation} but started as {start_operation}"
                    ));
                }
            }
            Some((n, _, _)) => audit
                .problems
                .push(format!("operation {corr} closed {n} times")),
        }
    }
    for corr in closes.keys() {
        if !starts.contains_key(corr) {
            audit
                .problems
                .push(format!("orphan operation close {corr}"));
        }
    }
    for (seq, parent, own) in parents {
        if own.as_deref() == Some(parent.as_str()) {
            audit.problems.push(format!(
                "event seq {seq} is its own parent {parent}"
            ));
        } else if !starts.contains_key(&parent) {
            audit
                .problems
                .push(format!("event seq {seq} has orphan parent {parent}"));
        }
    }
    audit
}

/// Audit a monitor file on disk (see [`audit_timeline_text`]).
pub fn audit_timeline_file(
    path: &std::path::Path,
    forbidden: &[&str],
) -> Result<TimelineAudit, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("read monitor timeline {}: {e}", path.display()))?;
    Ok(audit_timeline_text(&text, forbidden))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_loop::{
        plan_fingerprint, run_agent_loop, run_dag_pattern, AgentLoopConfig, BranchCondition,
        CancellationToken, DagNode, DagPatternConfig, DispatchRecord, LoopCheckpoint,
        LoopStatus, MockProvider, ModelResponse, NoTools, PlanStep, ProviderError,
        SimpleToolRegistry, ToolCall, ToolSpec,
    };
    use crate::assurance::{verify_claims, Claim, DeepConfig, Evidence, Verdict};
    use crate::checkpoint::{
        load_checkpoint_with_monitor, save_checkpoint_with_monitor, CheckpointStore,
    };
    use crate::{run_dag, Dag, TaskStatus};
    use serde_json::json;
    use std::collections::BTreeMap;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};
    use std::sync::{Arc, Mutex};
    use unified_core::bug_monitor::{summarize_events, SummaryFilter};

    fn temp_sink(tag: &str) -> (MonitorSink, PathBuf) {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let n = COUNTER.fetch_add(1, AtomicOrdering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "unified-orch-monitor-{tag}-{}-{n}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("bugs.jsonl");
        (MonitorSink::handle(BugMonitor::with_path(&path)), path)
    }

    fn temp_dir(tag: &str) -> PathBuf {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let n = COUNTER.fetch_add(1, AtomicOrdering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "unified-orch-monitor-{tag}-{}-{n}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn events(path: &PathBuf) -> Vec<serde_json::Value> {
        std::fs::read_to_string(path)
            .unwrap_or_default()
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    fn find<'a>(
        events: &'a [serde_json::Value],
        operation: &str,
        phase: &str,
    ) -> Vec<&'a serde_json::Value> {
        events.iter()
            .filter(|e| e["operation"] == operation && e["phase"] == phase)
            .collect()
    }

    fn assert_cause(
        event: &serde_json::Value,
        code: &str,
        category: &str,
        retryable: bool,
        confidence: &str,
    ) {
        assert_eq!(event["section"], "orchestration", "{event}");
        assert_eq!(event["code"], code, "{event}");
        assert_eq!(event["cause"]["code"], code, "{event}");
        assert_eq!(event["cause"]["category"], category, "{event}");
        assert_eq!(event["cause"]["retryable"], retryable, "{event}");
        assert_eq!(event["cause"]["confidence"], confidence, "{event}");
    }

    fn assert_no_text(path: &PathBuf, needles: &[&str]) {
        let text = std::fs::read_to_string(path).unwrap_or_default();
        for needle in needles {
            assert!(!text.contains(needle), "bug file leaked {needle:?}:\n{text}");
        }
    }

    /// The monitor audit must find no blind spots in what we wrote:
    /// no orphan/duplicate/mismatched closes, no taxonomy violations,
    /// no low-confidence causes, no open operations, no seq gaps.
    fn assert_audit_clean(path: &PathBuf) {
        let text = std::fs::read_to_string(path).unwrap_or_default();
        let summary = summarize_events(&text, &SummaryFilter::default());
        assert_eq!(summary.malformed_lines, 0, "{summary:?}");
        assert!(summary.orphan_closes.is_empty(), "{summary:?}");
        assert!(summary.duplicate_closes.is_empty(), "{summary:?}");
        assert!(summary.mismatched_closes.is_empty(), "{summary:?}");
        assert!(summary.missing_duration_closes.is_empty(), "{summary:?}");
        assert!(summary.duplicate_starts.is_empty(), "{summary:?}");
        assert!(summary.orphan_parents.is_empty(), "{summary:?}");
        assert!(summary.taxonomy_violations.is_empty(), "{summary:?}");
        assert!(summary.low_confidence_causes.is_empty(), "{summary:?}");
        assert!(summary.open_operations.is_empty(), "{summary:?}");
        assert_eq!(summary.seq_gap_count, 0, "{summary:?}");
    }

    #[test]
    fn dag_task_start_finish_fail_blocked_exact_cause_no_text() {
        let (sink, path) = temp_sink("dag");
        let mut dag = Dag { bug_monitor: sink, ..Default::default() };
        dag.add("a", "TITLE_A_MARKER", vec![]).unwrap();
        dag.add("b", "TITLE_B_MARKER", vec![]).unwrap();
        dag.add("c", "TITLE_C_MARKER", vec!["b".into()]).unwrap();
        let calls = Arc::new(Mutex::new(Vec::new()));
        let calls2 = Arc::clone(&calls);
        let handler = move |t: &crate::Task| {
            calls2.lock().unwrap().push(t.id.clone());
            match t.id.as_str() {
                "a" => Ok("A_RESULT_MARKER".to_string()),
                _ => Err("handler exploded SECRET_MARKER".to_string()),
            }
        };
        assert!(run_dag(&mut dag, 2, &handler).is_err());
        assert_eq!(dag.tasks["c"].status, TaskStatus::Blocked);
        assert_eq!(
            dag.tasks["b"].cause_code.as_deref(),
            Some("DAG_TASK_HANDLER_INTERNAL")
        );
        // Exactly-once: a second run dispatches nothing again.
        assert!(run_dag(&mut dag, 2, &handler).is_err());
        assert_eq!(calls.lock().unwrap().len(), 2);

        let ev = events(&path);
        assert_eq!(find(&ev, "dag-task", "start").len(), 2);
        assert_eq!(find(&ev, "dag-task", "finish").len(), 1);
        let errors = find(&ev, "dag-task", "error");
        assert_eq!(errors.len(), 2, "task b fail + blocked point c: {ev:?}");
        let b_fail = errors.iter()
            .find(|e| e["details"]["task_id"] == "b").unwrap();
        assert_cause(b_fail, "DAG_TASK_HANDLER_INTERNAL", "internal", false, "medium");
        let c_blocked = errors.iter()
            .find(|e| e["details"]["task_id"] == "c").unwrap();
        assert_cause(c_blocked, "TASK_DEPENDENCY_NOT_COMPLETED_INTERNAL", "internal", false, "medium");
        assert_eq!(c_blocked["details"]["blocked_by_task_id"], "b");
        assert_eq!(find(&ev, "dag-run", "start").len(), 2);
        let run_errors = find(&ev, "dag-run", "error");
        assert_eq!(run_errors.len(), 2);
        assert_cause(run_errors[0], "DAG_TASK_HANDLER_INTERNAL", "internal", false, "medium");
        assert_no_text(&path, &[
            "TITLE_A_MARKER", "TITLE_B_MARKER", "TITLE_C_MARKER",
            "A_RESULT_MARKER", "SECRET_MARKER", "handler exploded",
        ]);
        assert_audit_clean(&path);
    }

    fn add_tool(counter: Arc<AtomicUsize>) -> SimpleToolRegistry {
        let mut tools = SimpleToolRegistry::new();
        tools.register(
            ToolSpec::new("add", "Add", json!({"type": "object"})),
            move |args| {
                counter.fetch_add(1, AtomicOrdering::SeqCst);
                let a = args["a"].as_i64().unwrap_or(0);
                let b = args["b"].as_i64().unwrap_or(0);
                Ok(format!("{} SECRET_TOOL_MARKER", a + b))
            },
        );
        tools
    }

    #[test]
    fn agent_dispatch_exactly_once_cache_hit_recorded() {
        let (sink, path) = temp_sink("dispatch");
        let counter = Arc::new(AtomicUsize::new(0));
        let tools = add_tool(Arc::clone(&counter));
        let provider = MockProvider::scripted(vec![
            Ok(ModelResponse::calls(vec![ToolCall::new("c1", "add", json!({"a": 1, "b": 2}))])),
            Ok(ModelResponse::text("done FINAL_MARKER")),
            // Repair attempt repeats the same call id: cache hit.
            Ok(ModelResponse::calls(vec![ToolCall::new("c1", "add", json!({"a": 1, "b": 2}))])),
            Ok(ModelResponse::text("answer 3")),
        ]);
        let plan = vec![
            PlanStep::new("s", "TITLE_MARKER", "PROMPT_MARKER add").criteria(&["contains:3"]),
        ];
        let config = AgentLoopConfig { bug_monitor: sink, ..Default::default() };
        let outcome = run_agent_loop(&plan, &provider, &tools, &config, &CancellationToken::new())
            .unwrap();
        assert_eq!(outcome.status, LoopStatus::Completed);
        assert_eq!(counter.load(AtomicOrdering::SeqCst), 1, "exactly-once dispatch");

        let ev = events(&path);
        assert_eq!(find(&ev, "tool-dispatch", "start").len(), 1);
        let dispatch_finish = find(&ev, "tool-dispatch", "finish");
        assert_eq!(dispatch_finish.len(), 2, "one dispatch + one cache hit: {ev:?}");
        let cache_hit = dispatch_finish.iter()
            .find(|e| e["details"]["cache_hit"] == true).unwrap();
        assert_eq!(cache_hit["outcome"], "observed");
        assert_eq!(cache_hit["details"]["redispatched"], false);
        assert_eq!(cache_hit["details"]["call_id"], "c1");
        assert_eq!(find(&ev, "agent-task", "start").len(), 1);
        assert_eq!(find(&ev, "agent-task", "finish").len(), 1);
        assert_eq!(find(&ev, "model-call", "start").len(), 4);
        let gate_errors = find(&ev, "verifier-gate", "error");
        assert_eq!(gate_errors.len(), 1);
        assert_cause(gate_errors[0], "VERIFIER_CRITERION_NOT_MET_INTERNAL",
            "internal", false, "medium");
        assert_eq!(gate_errors[0]["details"]["will_repair"], true);
        assert_no_text(&path, &[
            "TITLE_MARKER", "PROMPT_MARKER", "FINAL_MARKER", "SECRET_TOOL_MARKER",
        ]);
        assert_audit_clean(&path);
    }

    #[test]
    fn agent_provider_http_429_exact_root_cause() {
        let (sink, path) = temp_sink("http429");
        let provider = MockProvider::scripted(vec![Err(ProviderError::Http {
            status: 429,
            message: "slow down SECRET_MARKER".into(),
        })]);
        let plan = vec![PlanStep::new("s", "TITLE_MARKER", "PROMPT_MARKER")];
        let config = AgentLoopConfig {
            max_provider_retries: 0,
            bug_monitor: sink,
            ..Default::default()
        };
        let outcome = run_agent_loop(&plan, &provider, &NoTools, &config, &CancellationToken::new())
            .unwrap();
        assert_eq!(outcome.status, LoopStatus::Failed);
        assert_eq!(outcome.steps["s"].cause_code.as_deref(), Some("TASK_PROVIDER_HTTP_429"));

        let ev = events(&path);
        for operation in ["model-call", "agent-task", "agent-run"] {
            let errors = find(&ev, operation, "error");
            assert_eq!(errors.len(), 1, "{operation}: {ev:?}");
            assert_cause(errors[0], "TASK_PROVIDER_HTTP_429", "rate-limited", true, "high");
        }
        assert_eq!(find(&ev, "model-call", "error")[0]["cause"]["http_status"], 429);
        assert_no_text(&path, &["SECRET_MARKER", "TITLE_MARKER", "PROMPT_MARKER", "slow down"]);
        assert_audit_clean(&path);
    }

    #[test]
    fn agent_dispatch_outcome_unknown_never_redispatched() {
        let (sink, path) = temp_sink("unknown-dispatch");
        let dir = temp_dir("unknown-cp");
        let checkpoint_path = dir.join("checkpoint.json");
        let plan = vec![
            PlanStep::new("s", "TITLE_MARKER", "PROMPT_MARKER").criteria(&["contains:answer"]),
        ];
        // Injected fault: intent recorded, process died before result.
        let mut dispatched = BTreeMap::new();
        dispatched.insert("s\u{1f}c1".to_string(), DispatchRecord {
            step_id: "s".into(),
            call_id: "c1".into(),
            tool: "add".into(),
            arguments: json!({"a": 1, "b": 2}),
            state: "intent".into(),
            ok: None,
            result: None,
            fingerprint: None,
        });
        LoopCheckpoint {
            version: LoopCheckpoint::VERSION,
            saved_at_ms: 0,
            plan_fingerprint: plan_fingerprint(&plan),
            outcomes: BTreeMap::new(),
            dispatched,
            evidence: Vec::new(),
            model_calls: 0,
            tool_dispatches: 0,
            tool_cache_hits: 0,
            repairs: 0,
            pending_interrupt: None,
            resume_state: None,
            budget: Default::default(),
            human_approved_steps: Default::default(),
            human_inputs: Default::default(),
            generation: 0,
            checksum: None,
            recovered_from_backup: false,
        }
        .save_to_with_monitor(&checkpoint_path, &MonitorSink::Disabled)
        .unwrap();

        let counter = Arc::new(AtomicUsize::new(0));
        let tools = add_tool(Arc::clone(&counter));
        let provider = MockProvider::scripted(vec![
            Ok(ModelResponse::calls(vec![ToolCall::new("c1", "add", json!({"a": 1, "b": 2}))])),
            Ok(ModelResponse::text("answer handled")),
        ]);
        let config = AgentLoopConfig {
            checkpoint_path: Some(checkpoint_path),
            bug_monitor: sink,
            ..Default::default()
        };
        let outcome = run_agent_loop(&plan, &provider, &tools, &config, &CancellationToken::new())
            .unwrap();
        assert_eq!(outcome.status, LoopStatus::Completed);
        assert_eq!(counter.load(AtomicOrdering::SeqCst), 0, "never re-dispatched");

        let ev = events(&path);
        assert_eq!(find(&ev, "tool-dispatch", "start").len(), 0);
        let errors = find(&ev, "tool-dispatch", "error");
        assert_eq!(errors.len(), 1);
        assert_cause(errors[0], "TOOL_DISPATCH_OUTCOME_UNKNOWN", "tool", false, "medium");
        assert_eq!(errors[0]["details"]["dispatch_state"], "intent_without_result");
        assert_eq!(errors[0]["details"]["redispatched"], false);
        assert_eq!(find(&ev, "checkpoint-load", "finish").len(), 1);
        assert_eq!(find(&ev, "checkpoint-resume", "finish").len(), 1);
        assert_no_text(&path, &["TITLE_MARKER", "PROMPT_MARKER", "SECRET_TOOL_MARKER"]);
        assert_audit_clean(&path);
    }

    #[test]
    fn agent_verifier_rejection_exact_layer_cause() {
        let (sink, path) = temp_sink("verifier-gate");
        let provider = MockProvider::scripted(vec![
            Ok(ModelResponse::text("wrong SECRET_MARKER")),
        ]);
        let plan = vec![
            PlanStep::new("s", "TITLE_MARKER", "PROMPT_MARKER")
                .criteria(&["contains:required-marker"]),
        ];
        let config = AgentLoopConfig {
            max_repairs_per_step: 0,
            bug_monitor: sink,
            ..Default::default()
        };
        let outcome = run_agent_loop(&plan, &provider, &NoTools, &config, &CancellationToken::new())
            .unwrap();
        assert_eq!(outcome.status, LoopStatus::Failed);
        assert_eq!(
            outcome.steps["s"].cause_code.as_deref(),
            Some("VERIFIER_CRITERION_NOT_MET_INTERNAL")
        );
        let ev = events(&path);
        let layer = find(&ev, "verifier-layer", "error");
        assert_eq!(layer.len(), 1);
        assert_cause(layer[0], "VERIFIER_CRITERION_NOT_MET_INTERNAL", "internal", false, "medium");
        assert_eq!(layer[0]["details"]["layer"], "criteria");
        assert_eq!(layer[0]["details"]["failure_kinds"], "missing");
        for operation in ["verifier-gate", "agent-task", "agent-run"] {
            let errors = find(&ev, operation, "error");
            assert_eq!(errors.len(), 1, "{operation}");
            assert_cause(errors[0], "VERIFIER_CRITERION_NOT_MET_INTERNAL",
                "internal", false, "medium");
        }
        // Criteria needle and result text never reach the bug file.
        assert_no_text(&path, &["required-marker", "SECRET_MARKER", "TITLE_MARKER", "PROMPT_MARKER"]);
        assert_audit_clean(&path);
    }

    #[test]
    fn checkpoint_checksum_mismatch_exact_and_store_recovers() {
        let (sink, path) = temp_sink("checksum");
        let dir = temp_dir("checksum-store");
        let store = CheckpointStore::new(&dir).with_monitor(sink.clone());
        let mut dag = Dag { bug_monitor: MonitorSink::Disabled, ..Default::default() };
        dag.add("a", "TITLE_MARKER", vec![]).unwrap();
        store.save(&dag).unwrap(); // generation 1
        store.save(&dag).unwrap(); // generation 2, gen-1 backup

        // Injected fault: tamper with the primary payload.
        let primary = dir.join("checkpoint.json");
        let mut value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&primary).unwrap()).unwrap();
        value["tasks"][0]["title"] = json!("TAMPERED_TITLE_MARKER");
        std::fs::write(&primary, value.to_string()).unwrap();

        let err = load_checkpoint_with_monitor(&primary, &sink).unwrap_err();
        assert!(err.contains("checksum mismatch"), "{err}");
        let ev = events(&path);
        let checksum_errors: Vec<_> = ev.iter()
            .filter(|e| e["code"] == "CHECKPOINT_CHECKSUM_MISMATCH_INTERNAL")
            .collect();
        assert_eq!(checksum_errors.len(), 1, "{ev:?}");
        assert_cause(checksum_errors[0], "CHECKPOINT_CHECKSUM_MISMATCH_INTERNAL",
            "internal", false, "medium");
        assert_eq!(checksum_errors[0]["kind"], "storage");
        assert_eq!(checksum_errors[0]["operation"], "checkpoint-load");

        // Store resume falls back to the backup and says so.
        let (_dag, report) = store.resume().unwrap();
        assert!(report.recovered_from_backup);
        assert_eq!(report.generation, 1);
        let ev = events(&path);
        assert_eq!(
            ev.iter().filter(|e| e["code"] == "CHECKPOINT_CHECKSUM_MISMATCH_INTERNAL").count(),
            2,
            "one per primary load attempt"
        );
        let resume = find(&ev, "checkpoint-resume", "finish");
        assert_eq!(resume.len(), 1);
        assert_eq!(resume[0]["details"]["recovered_from_backup"], true);
        assert_no_text(&path, &["TITLE_MARKER", "TAMPERED_TITLE_MARKER"]);
        assert_audit_clean(&path);
    }

    #[test]
    fn checkpoint_absent_checksum_exact_cause() {
        let (sink, path) = temp_sink("checksum-absent");
        let dir = temp_dir("checksum-absent-cp");
        let cp_path = dir.join("checkpoint.json");
        let mut dag = Dag { bug_monitor: MonitorSink::Disabled, ..Default::default() };
        dag.add("a", "TITLE_MARKER", vec![]).unwrap();
        save_checkpoint_with_monitor(&dag, &cp_path, &sink).unwrap();
        let mut value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&cp_path).unwrap()).unwrap();
        value.as_object_mut().unwrap().remove("checksum");
        std::fs::write(&cp_path, value.to_string()).unwrap();

        let err = load_checkpoint_with_monitor(&cp_path, &sink).unwrap_err();
        assert!(err.contains("without checksum"), "{err}");
        let ev = events(&path);
        let errors = find(&ev, "checkpoint-load", "error");
        assert_eq!(errors.len(), 1);
        assert_cause(errors[0], "CHECKPOINT_CHECKSUM_ABSENT_INTERNAL",
            "internal", false, "medium");
        assert_no_text(&path, &["TITLE_MARKER"]);
        assert_audit_clean(&path);
    }

    #[test]
    fn verifier_claim_evidence_mismatch_exact_causes() {
        let (sink, path) = temp_sink("claims");
        let result = "The total is 42 units. RESULT_MARKER";
        let claims = vec![
            Claim::new("c1", "total is 99 units CLAIM_MARKER").with_key("total"),
            Claim::new("c2", "unsupported thing"),
        ];
        let mut tampered = Evidence::new("e2", "c1", "tool", "total is 42 units");
        tampered.excerpt = "total is 42 units EVIDENCE_MARKER".to_string();
        let evidence = vec![
            Evidence::new("e1", "c1", "tool", "total is 42 units"),
            tampered,
        ];
        let config = DeepConfig::default().with_monitor(sink);
        let report = verify_claims(result, &claims, &evidence, &config);
        assert_eq!(report.verdict, Verdict::Fail);

        let ev = events(&path);
        let mismatches = find(&ev, "verifier-mismatch", "error");
        let by_code = |code: &str| mismatches.iter()
            .find(|e| e["code"] == code)
            .unwrap_or_else(|| panic!("missing {code}: {ev:?}"));
        let numeric = by_code("VERIFIER_NUMERIC_MISMATCH_INTERNAL");
        assert_cause(numeric, "VERIFIER_NUMERIC_MISMATCH_INTERNAL", "internal", false, "medium");
        assert_eq!(numeric["details"]["claim_id"], "c1");
        assert_eq!(numeric["details"]["reason_code"], "numeric_mismatch");
        let fingerprint = by_code("VERIFIER_FINGERPRINT_MISMATCH_INTERNAL");
        assert_eq!(fingerprint["details"]["claim_id"], "c1");
        assert_eq!(fingerprint["details"]["evidence_id"], "e2");
        by_code("VERIFIER_EXCERPT_NOT_IN_RESULT_INTERNAL");
        // Unsupported claim is Uncertain: observed point, reason code only.
        let observed: Vec<_> = ev.iter()
            .filter(|e| e["operation"] == "verifier-mismatch" && e["phase"] == "finish")
            .collect();
        let unsupported = observed.iter()
            .find(|e| e["details"]["reason_code"] == "unsupported_claim").unwrap();
        assert_eq!(unsupported["outcome"], "observed");
        assert_eq!(unsupported["details"]["claim_id"], "c2");
        assert!(unsupported.get("cause").is_none(), "{unsupported}");
        // Close repeats the first exact fail cause.
        let close = find(&ev, "verifier-claims", "error");
        assert_eq!(close.len(), 1);
        assert_cause(close[0], "VERIFIER_FINGERPRINT_MISMATCH_INTERNAL",
            "internal", false, "medium");
        assert_no_text(&path, &["CLAIM_MARKER", "EVIDENCE_MARKER", "RESULT_MARKER"]);
        assert_audit_clean(&path);
    }

    #[test]
    fn dag_pattern_node_fail_blocked_skipped_exact_causes() {
        let (sink, path) = temp_sink("pattern");
        let provider = MockProvider::from_fn(|req, _| match req.step_id.as_str() {
            "a" => Ok(ModelResponse::text("alpha")),
            "b" => Err(ProviderError::Fatal("fatal SECRET_MARKER".into())),
            other => Err(ProviderError::Fatal(format!("unexpected node {other}"))),
        });
        let nodes = vec![
            DagNode::new(PlanStep::new("a", "TITLE_A_MARKER", "PROMPT_A_MARKER")),
            DagNode::new(PlanStep::new("b", "TITLE_B_MARKER", "PROMPT_B_MARKER")),
            DagNode::new(PlanStep::new("c", "TITLE_C_MARKER", "PROMPT_C_MARKER")
                .depends_on(&["b"])),
            DagNode::new(PlanStep::new("d", "TITLE_D_MARKER", "PROMPT_D_MARKER")
                .depends_on(&["a"]))
                .when(BranchCondition::contains("a", "beta")),
        ];
        let config = DagPatternConfig {
            max_parallel: 2,
            sleep_backoff: false,
            base: AgentLoopConfig { max_provider_retries: 0, ..Default::default() },
            bug_monitor: Some(sink),
            ..Default::default()
        };
        let outcome = run_dag_pattern(
            &nodes, &provider, &NoTools, None, &config, &CancellationToken::new(),
        ).unwrap();
        assert_eq!(outcome.status, LoopStatus::Failed);
        assert_eq!(
            outcome.nodes["b"].cause_code.as_deref(),
            Some("TASK_PROVIDER_FATAL_CONFIG")
        );
        assert_eq!(
            outcome.nodes["c"].cause_code.as_deref(),
            Some("DAG_JOIN_DEPENDENCY_NOT_COMPLETED_INTERNAL")
        );

        let ev = events(&path);
        assert_eq!(find(&ev, "dag-node", "start").len(), 2, "only a and b dispatched");
        let node_errors = find(&ev, "dag-node", "error");
        let b_fail = node_errors.iter()
            .find(|e| e["details"]["task_id"] == "b").unwrap();
        assert_cause(b_fail, "TASK_PROVIDER_FATAL_CONFIG", "config", false, "medium");
        let c_blocked = node_errors.iter()
            .find(|e| e["details"]["task_id"] == "c").unwrap();
        assert_cause(c_blocked, "DAG_JOIN_DEPENDENCY_NOT_COMPLETED_INTERNAL",
            "internal", false, "medium");
        assert_eq!(c_blocked["details"]["dispatched"], false);
        let d_skipped = ev.iter()
            .find(|e| e["operation"] == "dag-node"
                && e["details"]["task_id"] == "d"
                && e["outcome"] == "skipped")
            .unwrap();
        assert_eq!(d_skipped["details"]["skip_reason"], "branch_condition_false");
        let dag_errors = find(&ev, "dag-run", "error");
        assert_eq!(dag_errors.len(), 1);
        assert_cause(dag_errors[0], "TASK_PROVIDER_FATAL_CONFIG", "config", false, "medium");

        // Causality chain: dag-run -> dag-node(b) -> agent-run -> agent-task.
        let dag_corr = find(&ev, "dag-run", "start")[0]["correlation_id"].clone();
        let node_b_start = find(&ev, "dag-node", "start").into_iter()
            .find(|e| e["details"]["task_id"] == "b").unwrap();
        assert_eq!(node_b_start["parent_correlation_id"], dag_corr);
        let agent_run_b = find(&ev, "agent-run", "start").into_iter()
            .find(|e| e["parent_correlation_id"] == node_b_start["correlation_id"])
            .unwrap();
        let agent_task_b = find(&ev, "agent-task", "start").into_iter()
            .find(|e| e["details"]["task_id"] == "b").unwrap();
        assert_eq!(agent_task_b["parent_correlation_id"], agent_run_b["correlation_id"]);

        assert_no_text(&path, &[
            "SECRET_MARKER", "TITLE_A_MARKER", "PROMPT_B_MARKER", "beta",
        ]);
        assert_audit_clean(&path);
    }

    #[test]
    fn wave15_dag_checkpoint_corruption_exact_cause_at_dag_close() {
        // Both primary and backup corrupt: the dag-run close must
        // repeat the exact checksum root, not mask it as generic io.
        let (sink, path) = temp_sink("dag-checksum");
        let dir = temp_dir("dag-checksum-cp");
        let provider = MockProvider::from_fn(|req, _| {
            Ok(ModelResponse::text(format!("done {}", req.step_id)))
        });
        let nodes = vec![
            DagNode::new(PlanStep::new("a", "A", "x")),
            DagNode::new(PlanStep::new("b", "B", "x").depends_on(&["a"])),
        ];
        let config = crate::agent_loop::DagPatternConfig {
            max_parallel: 1,
            max_model_calls: 1,
            sleep_backoff: false,
            checkpoint_dir: Some(dir.clone()),
            base: AgentLoopConfig { bug_monitor: sink.clone(), ..Default::default() },
            bug_monitor: Some(sink.clone()),
            ..Default::default()
        };
        let out = run_dag_pattern(&nodes, &provider, &NoTools, None, &config,
            &CancellationToken::new()).unwrap();
        assert_eq!(out.status, LoopStatus::BudgetExhausted);
        for entry in std::fs::read_dir(&dir).unwrap().flatten() {
            let mut value: serde_json::Value =
                serde_json::from_str(&std::fs::read_to_string(entry.path()).unwrap()).unwrap();
            value["model_calls"] = json!(999);
            std::fs::write(entry.path(), value.to_string()).unwrap();
        }
        let config2 = crate::agent_loop::DagPatternConfig {
            max_model_calls: 10,
            ..config.clone()
        };
        assert!(run_dag_pattern(&nodes, &provider, &NoTools, None, &config2,
            &CancellationToken::new()).is_err());
        assert_eq!(provider.call_count(), 1, "no dispatch on corrupt resume");
        let ev = events(&path);
        let dag_errors = find(&ev, "dag-run", "error");
        assert_eq!(dag_errors.len(), 1, "{ev:?}");
        assert_cause(dag_errors[0], "CHECKPOINT_CHECKSUM_MISMATCH_INTERNAL",
            "internal", false, "medium");
        assert_audit_clean(&path);
    }

    #[test]
    fn sink_defaults_and_failure_text_classification() {
        // Unit-test default is disabled (see MonitorSink::default);
        // production default is Global.
        assert!(matches!(MonitorSink::default(), MonitorSink::Disabled));
        assert!(MonitorSink::Global.is_enabled());
        assert!(!MonitorSink::Disabled.is_enabled());
        let cases = [
            ("refusal: nope", "TASK_PROVIDER_REFUSED"),
            ("provider_error: provider HTTP 503: x", "TASK_PROVIDER_HTTP_503"),
            ("provider_error: provider transient error: x", "TASK_PROVIDER_TRANSIENT_NETWORK"),
            ("provider_error: provider fatal error: x", "TASK_PROVIDER_FATAL_CONFIG"),
            ("verifier_rejected after 1 attempt(s): x", "VERIFIER_REJECTED_INTERNAL"),
            ("tool_round_budget_exhausted: 8 rounds", "TOOL_ROUND_BUDGET_EXHAUSTED_CONFIG"),
            ("blocked: dependency did not complete", "TASK_DEPENDENCY_NOT_COMPLETED_INTERNAL"),
            ("unknown tool: nope", "UNKNOWN_TOOL_CONFIG"),
            ("tool_forbidden_for_agent: x", "TOOL_NOT_ALLOWED_FOR_AGENT_CONFIG"),
            ("anything else", "DAG_TASK_HANDLER_INTERNAL"),
        ];
        for (text, code) in cases {
            let cause = classify_failure_text(text);
            assert_eq!(cause.code, code, "{text}");
            assert_ne!(
                cause.classification().confidence,
                unified_core::bug_monitor::ClassificationConfidence::Low,
                "{code} must not be a low-confidence blind spot"
            );
        }
    }

    #[test]
    fn wave16_timeline_audit_clean_and_faults() {
        let clean = concat!(
            "{\"seq\":1,\"section\":\"orchestration\",\"operation\":\"dag-run\",\"phase\":\"start\",\"correlation_id\":\"a\"}\n",
            "{\"seq\":2,\"section\":\"orchestration\",\"operation\":\"dag-node\",\"phase\":\"start\",\"correlation_id\":\"b\",\"parent_correlation_id\":\"a\"}\n",
            "{\"seq\":3,\"section\":\"orchestration\",\"operation\":\"dag-node\",\"phase\":\"finish\",\"correlation_id\":\"b\",\"parent_correlation_id\":\"a\"}\n",
            "{\"seq\":4,\"section\":\"orchestration\",\"operation\":\"dag-run\",\"phase\":\"error\",\"correlation_id\":\"a\",\"code\":\"TASK_BUDGET_EXHAUSTED_CONFIG\",\"cause\":{\"code\":\"TASK_BUDGET_EXHAUSTED_CONFIG\"}}\n",
        );
        let audit = audit_timeline_text(clean, &["SECRET_TEXT"]);
        assert!(audit.is_clean(), "{:?}", audit.problems);
        audit.require_clean().unwrap();
        assert_eq!(audit.events, 4);
        assert_eq!(audit.operations_started, 2);
        assert_eq!(audit.operations_closed, 2);
        assert_eq!(audit.causes["TASK_BUDGET_EXHAUSTED_CONFIG"], 1);
        assert_eq!(audit.first_seq, Some(1));
        assert_eq!(audit.last_seq, Some(4));

        // Leak: reported by index, the secret itself never echoed.
        let leaked = format!("{clean}{{\"seq\":5,\"section\":\"orchestration\",\"operation\":\"x\",\"phase\":\"finish\",\"details\":{{\"note\":\"SECRET_TEXT\"}}}}\n");
        let audit = audit_timeline_text(&leaked, &["SECRET_TEXT"]);
        assert!(!audit.is_clean());
        assert!(audit.problems.iter().any(|p| p.contains("forbidden text #0")));
        assert!(
            !audit.require_clean().unwrap_err().contains("SECRET_TEXT"),
            "audit error must not echo the leaked text"
        );

        // Sequence gap, open operation, orphan close/parent, malformed.
        let broken = concat!(
            "{\"seq\":1,\"section\":\"orchestration\",\"operation\":\"dag-run\",\"phase\":\"start\",\"correlation_id\":\"a\"}\n",
            "{\"seq\":3,\"section\":\"orchestration\",\"operation\":\"dag-node\",\"phase\":\"finish\",\"correlation_id\":\"ghost\",\"parent_correlation_id\":\"nobody\"}\n",
            "not json\n",
        );
        let audit = audit_timeline_text(broken, &[]);
        let joined = audit.problems.join("; ");
        assert!(joined.contains("sequence break"), "{joined}");
        assert!(joined.contains("never closed"), "{joined}");
        assert!(joined.contains("orphan operation close"), "{joined}");
        assert!(joined.contains("orphan parent"), "{joined}");
        assert!(joined.contains("malformed JSON"), "{joined}");
        assert!(audit_timeline_text("", &[]).require_clean().is_err());
    }
}
