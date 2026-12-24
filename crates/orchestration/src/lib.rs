//! Orchestration section (Matrix role), native Rust.
//! Task DAG with dependency scheduling, bounded agent pool, verifier,
//! provenance memory. Lean core: deterministic, no external services.
pub mod agent_core;
pub mod agent_loop;
pub mod assurance;
pub mod behavior;
pub mod checkpoint;
pub mod control_plane;
pub mod episodic;
pub mod eval;
pub mod hitl;
pub mod mission;
pub mod monitor;
pub mod planner;
pub mod specialists;
pub mod templates;
pub mod vector_memory;

pub use monitor::MonitorSink;
pub use specialists::{
    allocate_budgets, authorize, authorize_action, form_team, goal_templates, roster,
    specialist, validate_handoff, validate_roster, verify_specialist_output, Access,
    AccessDecision, Specialist, SpecialistId, TeamPlan, TeamTimeline, ToolKind,
};
pub use hitl::{
    BudgetDimension, BudgetEntry, BudgetHeadroom, BudgetLedger, BudgetLimits, BudgetReport,
    CostTable,
    HumanAnswer, HumanDecision, InterruptKind, ModelRate, PendingInterrupt, SharedBudget,
    SharedBudgetReservation,
    SideEffectClass, TimeoutPolicy, Usage,
};

use monitor::{classify_failure_text, dependency_blocked_cause, outcome_for_cause, point, MonitorOp};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use unified_core::bug_monitor::{Cause, EventKind, Outcome};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum TaskStatus { Pending, Running, Done, Failed, Blocked }

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Task {
    pub id: String,
    pub title: String,
    pub depends_on: Vec<String>,
    pub status: TaskStatus,
    pub result: Option<String>,
    /// Stable bug-monitor cause code when `Failed`/`Blocked`
    /// (exact root cause, no message text). Absent in legacy files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cause_code: Option<String>,
}

#[derive(Default, Debug)]
pub struct Dag {
    pub tasks: HashMap<String, Task>,
    pub order: Vec<String>,
    /// Bug-monitor sink for task start/finish/fail events.
    /// Default: the one shared bug file.
    pub bug_monitor: MonitorSink,
}

impl Dag {
    pub fn add(&mut self, id: &str, title: &str, depends_on: Vec<String>) -> Result<(), String> {
        if id.trim().is_empty() {
            point(&self.bug_monitor, EventKind::Orchestration, "dag-add",
                Outcome::Failed, Some(Cause::new("DAG_EMPTY_TASK_ID_CONFIG")), None,
                |e| e);
            return Err("empty task id".into());
        }
        if self.tasks.contains_key(id) {
            point(&self.bug_monitor, EventKind::Orchestration, "dag-add",
                Outcome::Failed, Some(Cause::new("DAG_DUPLICATE_TASK_ID_CONFIG")), None,
                |e| e.detail_text("task_id", id));
            return Err(format!("duplicate task id: {id}"));
        }
        {
            let mut deps = HashSet::new();
            if depends_on.iter().any(|d| !deps.insert(d.as_str())) {
                point(&self.bug_monitor, EventKind::Orchestration, "dag-add",
                    Outcome::Failed, Some(Cause::new("DAG_DUPLICATE_DEPENDENCY_CONFIG")), None,
                    |e| e.detail_text("task_id", id));
                return Err(format!("duplicate dependency for task {id}"));
            }
        }
        // Cycle check: new task must not (transitively) depend on itself.
        let mut stack = depends_on.clone();
        let mut seen = HashSet::new();
        while let Some(d) = stack.pop() {
            if d == id {
                point(&self.bug_monitor, EventKind::Orchestration, "dag-add",
                    Outcome::Failed, Some(Cause::new("DAG_DEPENDENCY_CYCLE_CONFIG")), None,
                    |e| e.detail_text("task_id", id));
                return Err("dependency cycle".into());
            }
            if seen.insert(d.clone()) {
                if let Some(t) = self.tasks.get(&d) {
                    stack.extend(t.depends_on.iter().cloned());
                }
            }
        }
        self.order.push(id.to_string());
        self.tasks.insert(id.to_string(), Task {
            id: id.into(), title: title.into(), depends_on,
            status: TaskStatus::Pending, result: None, cause_code: None,
        });
        Ok(())
    }

    /// Tasks whose dependencies are all Done.
    pub fn ready(&self) -> Vec<String> {
        // `order` may be hand-built / checkpoint-restored with ids
        // absent from `tasks` (or repeated): skip ghosts instead of
        // panicking, and never yield an id twice.
        let mut seen = HashSet::new();
        self.order.iter().filter(|id| {
            if !seen.insert(id.as_str()) {
                return false;
            }
            match self.tasks.get(id.as_str()) {
                Some(t) => t.status == TaskStatus::Pending
                    && t.depends_on.iter().all(|d| {
                        self.tasks.get(d).map(|x| x.status == TaskStatus::Done).unwrap_or(false)
                    }),
                None => false,
            }
        }).cloned().collect()
    }

    pub fn complete(&mut self, id: &str, result: &str) {
        if let Some(t) = self.tasks.get_mut(id) {
            // Terminal states are exactly-once: a late completion
            // must not resurrect a Failed/Blocked task whose
            // dependents were already blocked on the failure.
            if matches!(t.status, TaskStatus::Done | TaskStatus::Failed | TaskStatus::Blocked) {
                return;
            }
            t.status = TaskStatus::Done;
            t.result = Some(result.to_string());
            t.cause_code = None;
        }
    }
    pub fn fail(&mut self, id: &str, why: &str) {
        // Exactly-once, as in `complete`: a Done task stays Done.
        if self.tasks.get(id).map(|t| t.status == TaskStatus::Done).unwrap_or(false) {
            return;
        }
        if let Some(t) = self.tasks.get_mut(id) {
            t.status = TaskStatus::Failed;
            t.result = Some(why.to_string());
            t.cause_code = Some(classify_failure_text(why).code);
        }
        // Dependents of a failed task become Blocked (fail-closed),
        // transitively: a grandchild whose parent was just blocked can
        // never run either. (Direct-only blocking left grandchildren
        // Pending forever, and `run_dag` then misreported the graph
        // as stuck on a missing dependency.)
        loop {
            let dead: HashSet<String> = self.tasks.values()
                .filter(|t| matches!(t.status, TaskStatus::Failed | TaskStatus::Blocked))
                .map(|t| t.id.clone()).collect();
            let mut changed = false;
            for t in self.tasks.values_mut() {
                if t.status == TaskStatus::Pending
                    && t.depends_on.iter().any(|d| dead.contains(d)) {
                    t.status = TaskStatus::Blocked;
                    t.cause_code = Some(dependency_blocked_cause().code);
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
    }
    pub fn all_done(&self) -> bool {
        self.tasks.values().all(|t| t.status == TaskStatus::Done)
    }
}

/// Bounded agent pool: runs ready tasks on at most `workers` threads,
/// each task executed by the supplied handler (gateway chat in the binary).
///
/// Bug monitor: `dag-run` start/finish/fail plus one `dag-task`
/// start/finish/fail pair per dispatched task (parent-linked to the
/// run), a point event per newly blocked dependent, and an
/// exactly-once ledger for this run — a task id is never dispatched
/// twice, even if `order` was hand-built with duplicates. Titles and
/// handler result/error text are never recorded (fingerprints only).
pub fn run_dag<F>(dag: &mut Dag, workers: usize, handler: F) -> Result<(), String>
where
    F: Fn(&Task) -> Result<String, String> + Send + Sync,
{
    let sink = dag.bug_monitor.clone();
    let run_op = MonitorOp::begin(&sink, EventKind::Orchestration, "dag-run", None, |e| {
        e.detail_int("tasks_count", dag.tasks.len() as i64)
            .detail_int("workers", workers.max(1) as i64)
    });
    let run_corr = run_op.correlation_id().to_string();
    let handler = Arc::new(handler);
    let mut dispatched: HashSet<String> = HashSet::new();
    loop {
        let ready = dag.ready();
        if ready.is_empty() {
            if dag.all_done() {
                run_op.finish(Outcome::Ok, None, |e| {
                    e.detail_int("dispatched_count", dispatched.len() as i64)
                });
                return Ok(());
            }
            let pending: Vec<_> = dag.tasks.values()
                .filter(|t| t.status == TaskStatus::Pending).map(|t| t.id.clone()).collect();
            if pending.is_empty() {
                // Root cause: first failed task's recorded cause, else blocked.
                let cause = dag.order.iter()
                    .filter_map(|id| dag.tasks.get(id))
                    .find(|t| t.status == TaskStatus::Failed)
                    .and_then(|t| t.cause_code.clone())
                    .map(Cause::new)
                    .unwrap_or_else(|| Cause::new("DAG_RUN_NOT_COMPLETED_INTERNAL"));
                let failed = dag.tasks.values()
                    .filter(|t| t.status == TaskStatus::Failed).count();
                let blocked = dag.tasks.values()
                    .filter(|t| t.status == TaskStatus::Blocked).count();
                let outcome = outcome_for_cause(&cause);
                run_op.fail(cause, outcome, |e| {
                    e.detail_int("failed_count", failed as i64)
                        .detail_int("blocked_count", blocked as i64)
                        .detail_int("dispatched_count", dispatched.len() as i64)
                });
                return Err("dag finished with failed/blocked tasks".into());
            }
            let missing_deps = dag.tasks.values()
                .filter(|t| t.status == TaskStatus::Pending)
                .flat_map(|t| t.depends_on.iter())
                .filter(|d| !dag.tasks.contains_key(*d))
                .count();
            run_op.fail(
                Cause::new("DAG_STUCK_MISSING_DEPENDENCY_CONFIG"),
                Outcome::Failed,
                |e| e.detail_int("pending_count", pending.len() as i64)
                    .detail_int("missing_dependency_count", missing_deps as i64),
            );
            // Name the real blocker: a missing dependency is a config
            // error; pending tasks whose deps all exist but never
            // became ready are a cycle (hand-built graph bypassing
            // `add`'s cycle check, e.g. loaded from a checkpoint).
            return Err(if missing_deps > 0 {
                format!("dag stuck, pending: {pending:?} (missing dependency)")
            } else {
                format!("dag stuck, pending: {pending:?} (dependency cycle)")
            });
        }
        for chunk in ready.chunks(workers.max(1)) {
            // Exactly-once: claim ids before dispatch; a repeat id in
            // the same run is recorded and never re-dispatched.
            let mut task_ops: HashMap<String, MonitorOp> = HashMap::new();
            let mut to_run: Vec<String> = Vec::new();
            for id in chunk {
                if !dispatched.insert(id.clone()) {
                    point(&sink, EventKind::Dispatch, "dag-task", Outcome::Failed,
                        Some(Cause::new("DAG_REPEATED_DISPATCH_INVARIANT")),
                        Some(&run_corr),
                        |e| e.detail_text("task_id", id).detail_bool("redispatched", false));
                    continue;
                }
                let deps = dag.tasks[id].depends_on.len();
                task_ops.insert(id.clone(), MonitorOp::begin(
                    &sink, EventKind::Orchestration, "dag-task", Some(&run_corr),
                    |e| e.detail_text("task_id", id)
                        .detail_int("dependency_count", deps as i64),
                ));
                to_run.push(id.clone());
            }
            let blocked_before: HashSet<String> = dag.tasks.values()
                .filter(|t| t.status == TaskStatus::Blocked).map(|t| t.id.clone()).collect();
            let results: Arc<Mutex<Vec<(String, Result<String, String>)>>> =
                Arc::new(Mutex::new(Vec::new()));
            std::thread::scope(|s| {
                for id in &to_run {
                    let task = dag.tasks[id].clone();
                    let h = Arc::clone(&handler);
                    let r = Arc::clone(&results);
                    s.spawn(move || {
                        // Panic containment: a panicking handler fails
                        // its own task (dependents Blocked, independent
                        // branches still run) instead of unwinding the
                        // whole run and losing every other result.
                        let out = std::panic::catch_unwind(
                            std::panic::AssertUnwindSafe(|| h(&task)),
                        )
                        .unwrap_or_else(|_| {
                            Err("handler panicked (DAG_TASK_HANDLER_PANIC_INTERNAL)".into())
                        });
                        r.lock()
                            .unwrap_or_else(|p| p.into_inner())
                            .push((task.id.clone(), out));
                    });
                }
            });
            for (id, out) in results.lock().unwrap_or_else(|p| p.into_inner()).drain(..) {
                let op = task_ops.remove(&id);
                match out {
                    Ok(text) => {
                        dag.complete(&id, &text);
                        if let Some(op) = op {
                            op.finish(Outcome::Ok, None, |e| {
                                e.detail_text("task_id", &id)
                                    .detail_fingerprint("result_fingerprint", &text)
                            });
                        }
                    }
                    Err(err) => {
                        let cause = classify_failure_text(&err);
                        let outcome = outcome_for_cause(&cause);
                        dag.fail(&id, &err);
                        if let Some(op) = op {
                            op.fail(cause, outcome, |e| {
                                e.detail_text("task_id", &id)
                                    .detail_fingerprint("error_fingerprint", &err)
                            });
                        }
                    }
                }
            }
            // Dependents newly blocked by a failure in this chunk.
            for id in &dag.order {
                let Some(t) = dag.tasks.get(id) else { continue };
                if t.status == TaskStatus::Blocked && !blocked_before.contains(id) {
                    let blocked_by = t.depends_on.iter()
                        .find(|d| dag.tasks.get(*d)
                            .map(|x| x.status == TaskStatus::Failed).unwrap_or(false))
                        .cloned().unwrap_or_default();
                    point(&sink, EventKind::Orchestration, "dag-task", Outcome::Failed,
                        Some(dependency_blocked_cause()), Some(&run_corr),
                        |e| e.detail_text("task_id", id)
                            .detail_text("blocked_by_task_id", &blocked_by));
                }
            }
        }
    }
}

/// Verifier: acceptance criteria as simple checks over a result text.
/// Records a `verifier-criteria` start/finish/fail pair in the one
/// bug file; criteria needles and result text are never recorded.
///
/// Fail-closed (wave 10): an unknown or malformed criterion is a
/// failure, never silently ignored — previously `not_contains:TODO`
/// or a typo'd `contain:x` passed vacuously on any non-empty result.
/// Supported: `contains:`, `not_contains:`, `contains_ci:` /
/// `not_contains_ci:` (case-insensitive, wave 16), `starts_with:`,
/// `ends_with:`, `equals:`, `min_len:` / `max_len:` (chars, not
/// bytes), `min_words:` / `max_words:` (wave 16), `non_empty`,
/// `json`, `no_secrets`. Empty needles are
/// malformed. For the full
/// multi-layer gate (JSON validity, secret scan) use
/// [`assurance::verify_layers`].
pub fn verify(result: &str, criteria: &[String]) -> (bool, Vec<String>) {
    verify_with_monitor(result, criteria, &MonitorSink::default())
}

/// [`verify`] with an explicit bug-monitor sink.
pub fn verify_with_monitor(
    result: &str,
    criteria: &[String],
    sink: &MonitorSink,
) -> (bool, Vec<String>) {
    let op = MonitorOp::begin(sink, EventKind::Orchestration, "verifier-criteria", None, |e| {
        e.detail_int("criteria_count", criteria.len() as i64)
            .detail_fingerprint("result_fingerprint", result)
    });
    let mut failures = Vec::new();
    let mut failure_kinds: Vec<&'static str> = Vec::new();
    let mut fail = |msg: String, kind: &'static str| {
        failures.push(msg);
        failure_kinds.push(kind);
    };
    for c in criteria {
        let c = c.trim();
        if c.is_empty() {
            fail("invalid criterion: (empty)".into(), "invalid_criterion");
        } else if let Some(needle) = c.strip_prefix("contains_ci:") {
            let needle = needle.trim();
            if needle.is_empty() {
                fail(format!("invalid criterion: {c}"), "invalid_criterion");
            } else if !result.to_lowercase().contains(&needle.to_lowercase()) {
                fail(format!("missing (case-insensitive): {needle}"), "missing_ci");
            }
        } else if let Some(needle) = c.strip_prefix("not_contains_ci:") {
            let needle = needle.trim();
            if needle.is_empty() {
                fail(format!("invalid criterion: {c}"), "invalid_criterion");
            } else if result.to_lowercase().contains(&needle.to_lowercase()) {
                fail(
                    format!("forbidden text present (case-insensitive): {needle}"),
                    "forbidden_present_ci",
                );
            }
        } else if let Some(needle) = c.strip_prefix("contains:") {
            let needle = needle.trim();
            if needle.is_empty() {
                fail(format!("invalid criterion: {c}"), "invalid_criterion");
            } else if !result.contains(needle) {
                fail(format!("missing: {needle}"), "missing");
            }
        } else if let Some(needle) = c.strip_prefix("not_contains:") {
            let needle = needle.trim();
            if needle.is_empty() {
                fail(format!("invalid criterion: {c}"), "invalid_criterion");
            } else if result.contains(needle) {
                fail(format!("forbidden text present: {needle}"), "forbidden_present");
            }
        } else if let Some(prefix) = c.strip_prefix("starts_with:") {
            let prefix = prefix.trim();
            if prefix.is_empty() {
                fail(format!("invalid criterion: {c}"), "invalid_criterion");
            } else if !result.trim_start().starts_with(prefix) {
                fail(format!("does not start with: {prefix}"), "starts_with_mismatch");
            }
        } else if let Some(suffix) = c.strip_prefix("ends_with:") {
            let suffix = suffix.trim();
            if suffix.is_empty() {
                fail(format!("invalid criterion: {c}"), "invalid_criterion");
            } else if !result.trim_end().ends_with(suffix) {
                fail(format!("does not end with: {suffix}"), "ends_with_mismatch");
            }
        } else if let Some(expected) = c.strip_prefix("equals:") {
            if result.trim() != expected.trim() {
                fail("result does not equal expected text".into(), "equals_mismatch");
            }
        } else if let Some(n) = c.strip_prefix("min_len:") {
            match n.trim().parse::<usize>() {
                Ok(n) if result.chars().count() < n => fail(
                    format!("too short: {} chars < {n}", result.chars().count()),
                    "too_short",
                ),
                Ok(_) => {}
                Err(_) => fail(format!("invalid criterion: {c}"), "invalid_criterion"),
            }
        } else if let Some(n) = c.strip_prefix("max_len:") {
            match n.trim().parse::<usize>() {
                Ok(n) if result.chars().count() > n => fail(
                    format!("too long: {} chars > {n}", result.chars().count()),
                    "too_long",
                ),
                Ok(_) => {}
                Err(_) => fail(format!("invalid criterion: {c}"), "invalid_criterion"),
            }
        } else if let Some(n) = c.strip_prefix("min_words:") {
            match n.trim().parse::<usize>() {
                Ok(n) if result.split_whitespace().count() < n => fail(
                    format!(
                        "too few words: {} words < {n}",
                        result.split_whitespace().count()
                    ),
                    "too_few_words",
                ),
                Ok(_) => {}
                Err(_) => fail(format!("invalid criterion: {c}"), "invalid_criterion"),
            }
        } else if let Some(n) = c.strip_prefix("max_words:") {
            match n.trim().parse::<usize>() {
                Ok(n) if result.split_whitespace().count() > n => fail(
                    format!(
                        "too many words: {} words > {n}",
                        result.split_whitespace().count()
                    ),
                    "too_many_words",
                ),
                Ok(_) => {}
                Err(_) => fail(format!("invalid criterion: {c}"), "invalid_criterion"),
            }
        } else if c == "non_empty" {
            if result.trim().is_empty() {
                fail("empty result".into(), "empty_result");
            }
        } else if c == "json" || c == "json:true" {
            if serde_json::from_str::<serde_json::Value>(result.trim()).is_err() {
                fail("expected JSON, result is not JSON".into(), "invalid_json");
            }
        } else if c == "no_secrets" {
            if !crate::assurance::scan_secrets(result).is_empty() {
                fail("possible leaked secret in result".into(), "secret_leak");
            }
        } else {
            fail(format!("unknown criterion: {c}"), "unknown_criterion");
        }
    }
    if failures.is_empty() {
        op.finish(Outcome::Ok, None, |e| e.detail_int("failures_count", 0));
    } else {
        let kinds = failure_kinds.join(",");
        op.fail(Cause::new("VERIFIER_CRITERION_NOT_MET_INTERNAL"), Outcome::Failed, |e| {
            e.detail_int("failures_count", failures.len() as i64)
                .detail_text("failure_kinds", &kinds)
        });
    }
    (failures.is_empty(), failures)
}

/// Provenance memory: append-only JSONL with source + timestamp.
///
/// Location: the discovered config's `data_dir` (explicit/`$UNIFIED_CONFIG`
/// > `./unified.json` > installed config exe-relative; see
/// `unified_core::resolve_data_paths`), else `$UNIFIED_HOME`, else the
/// installed `data/` sibling, else `.unified` (dev fallback only).
/// Construction and `recall` create nothing — the directory is created
/// lazily by the first `remember`, so a bare run from a random CWD
/// leaves no residue outside the install tree.
pub struct Memory {
    pub path: std::path::PathBuf,
    /// Bug-monitor sink for storage failures (never the text itself).
    pub bug_monitor: MonitorSink,
}
impl Memory {
    pub fn new() -> Self {
        let paths = unified_core::resolve_data_paths(None);
        // Align the global bug-monitor sink with the configured
        // bug_monitor_path (no-op when no config was discovered; the
        // binary also primes this at startup). Creates nothing.
        #[cfg(not(test))]
        unified_core::apply_data_path_env(&paths);
        Self::with_data_dir(paths.data_dir)
    }
    /// Memory inside a caller-resolved data dir (the binary passes the
    /// layered config's `data_dir`). Creates nothing until `remember`.
    pub fn with_data_dir(dir: impl Into<std::path::PathBuf>) -> Self {
        Self {
            path: dir.into().join("memory.jsonl"),
            bug_monitor: MonitorSink::default(),
        }
    }
    /// Memory at an explicit file path. Creates nothing until `remember`.
    pub fn with_path(path: impl Into<std::path::PathBuf>) -> Self {
        Self { path: path.into(), bug_monitor: MonitorSink::default() }
    }
    pub fn with_monitor(mut self, sink: MonitorSink) -> Self {
        self.bug_monitor = sink;
        self
    }
    pub fn remember(&self, category: &str, text: &str, source: &str) {
        let _ = self.remember_checked(category, text, source);
    }
    /// [`Self::remember`] with the write result surfaced. Appends are
    /// serialized per path in-process, written as one line and
    /// fsynced, so concurrent remember calls cannot interleave or
    /// lose an acknowledged record to a crash.
    pub fn remember_checked(
        &self,
        category: &str,
        text: &str,
        source: &str,
    ) -> Result<(), String> {
        use std::io::Write;
        if category.trim().is_empty() || text.trim().is_empty() || source.trim().is_empty() {
            return Err("memory record needs non-empty category, text and source".into());
        }
        let line = serde_json::json!({
            "ts_ms": unified_core::now_ms(), "category": category,
            "text": text, "source": source
        });
        let lock = crate::checkpoint::path_lock(&self.path);
        let _guard = lock.lock().unwrap_or_else(|p| p.into_inner());
        // Lazy creation: only an actual write creates the data dir.
        if let Some(parent) = self.path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("create memory dir {}: {e}", parent.display()))?;
        }
        let written = std::fs::OpenOptions::new().create(true).append(true).open(&self.path)
            .and_then(|mut f| {
                f.write_all(format!("{line}\n").as_bytes())
                    .and_then(|()| f.sync_data())
            });
        match written {
            Ok(()) => Ok(()),
            Err(e) => {
                point(&self.bug_monitor, EventKind::Storage, "memory-remember",
                    Outcome::Failed, Some(Cause::new("MEMORY_SAVE_FILE_IO")), None,
                    |e| e.detail_text("category", category)
                        .detail_fingerprint("record_fingerprint", text));
                Err(format!("append memory {}: {e}", self.path.display()))
            }
        }
    }
    pub fn recall(&self, needle: &str) -> Vec<serde_json::Value> {
        self.recall_report(needle).0
    }
    /// Recall plus the count of malformed lines skipped. Corruption
    /// in the memory file is reported (and recorded in the bug
    /// monitor), never silently swallowed line by line.
    pub fn recall_report(&self, needle: &str) -> (Vec<serde_json::Value>, usize) {
        let text = match std::fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(_) => {
                point(&self.bug_monitor, EventKind::Storage, "memory-recall",
                    Outcome::Failed, Some(Cause::new("MEMORY_READ_FILE_IO")), None,
                    |e| e);
                String::new()
            }
        };
        let needle = needle.to_lowercase();
        let mut malformed = 0usize;
        let mut out = Vec::new();
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            match serde_json::from_str::<serde_json::Value>(line) {
                Ok(value) => {
                    if line.to_lowercase().contains(&needle) {
                        out.push(value);
                    }
                }
                Err(_) => malformed += 1,
            }
        }
        if malformed > 0 {
            point(&self.bug_monitor, EventKind::Storage, "memory-recall",
                Outcome::Failed, Some(Cause::new("MEMORY_PARSE_MALFORMED")), None,
                |e| e.detail_int("malformed_lines_count", malformed as i64));
        }
        (out, malformed)
    }
}
impl Default for Memory {
    fn default() -> Self { Self::new() }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dag_runs_in_dependency_order() {
        let mut dag = Dag::default();
        dag.add("a", "first", vec![]).unwrap();
        dag.add("b", "second", vec!["a".into()]).unwrap();
        dag.add("c", "parallel", vec![]).unwrap();
        run_dag(&mut dag, 2, |t| Ok(format!("did {}", t.id))).unwrap();
        assert!(dag.all_done());
        assert_eq!(dag.tasks["b"].result.as_deref(), Some("did b"));
    }
    #[test]
    fn failure_blocks_dependents() {
        let mut dag = Dag::default();
        dag.add("a", "boom", vec![]).unwrap();
        dag.add("b", "after", vec!["a".into()]).unwrap();
        let r = run_dag(&mut dag, 1, |_| Err("nope".into()));
        assert!(r.is_err());
        assert_eq!(dag.tasks["b"].status, TaskStatus::Blocked);
    }
    #[test]
    fn memory_creates_dir_lazily_on_remember_only() {
        let dir = std::env::temp_dir().join(format!(
            "unified-memory-lazy-{}-{}", std::process::id(), unified_core::now_ms()));
        let _ = std::fs::remove_dir_all(&dir);
        let mem = Memory::with_data_dir(&dir);
        assert_eq!(mem.path, dir.join("memory.jsonl"));
        assert!(!dir.exists(), "construction must not create the data dir");
        assert!(mem.recall("anything").is_empty());
        assert!(!dir.exists(), "recall must not create the data dir");
        mem.remember("fact", "lazy creation works", "test");
        assert!(dir.join("memory.jsonl").is_file());
        assert_eq!(mem.recall("LAZY").len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn verifier_checks() {
        let (ok, _) = verify("hello world", &["contains:world".into(), "min_len:5".into()]);
        assert!(ok);
        let (ok, f) = verify("hi", &["contains:world".into()]);
        assert!(!ok && f.len() == 1);
    }

    #[test]
    fn failure_blocks_transitive_dependents() {
        let mut dag = Dag::default();
        dag.add("a", "boom", vec![]).unwrap();
        dag.add("b", "mid", vec!["a".into()]).unwrap();
        dag.add("c", "leaf", vec!["b".into()]).unwrap();
        dag.add("d", "independent", vec![]).unwrap();
        let r = run_dag(&mut dag, 2, |t| {
            if t.id == "a" { Err("nope".into()) } else { Ok(format!("did {}", t.id)) }
        });
        assert!(r.is_err());
        assert_eq!(dag.tasks["b"].status, TaskStatus::Blocked);
        assert_eq!(dag.tasks["c"].status, TaskStatus::Blocked, "grandchild blocked too");
        assert_eq!(dag.tasks["d"].status, TaskStatus::Done);
    }

    #[test]
    fn verifier_fails_closed_on_unknown_and_malformed_criteria() {
        // Previously these passed vacuously on any non-empty result.
        for criteria in [
            vec!["not_contains:TODO".to_string()],
            vec!["contain:world".to_string()],
            vec!["contains:".to_string()],
            vec!["min_len:abc".to_string()],
            vec!["".to_string()],
        ] {
            let (ok, failures) = verify("hello TODO world", &criteria);
            assert!(!ok, "{criteria:?} must fail");
            assert_eq!(failures.len(), 1, "{criteria:?}: {failures:?}");
        }
        let (ok, _) = verify(
            "hello world",
            &[
                "contains:world".into(),
                "not_contains:TODO".into(),
                "starts_with:hello".into(),
                "ends_with:world".into(),
                "max_len:20".into(),
                "non_empty".into(),
            ],
        );
        assert!(ok);
        // min_len counts chars, not bytes.
        let (ok, _) = verify("\u{00e9}\u{00e9}", &["min_len:3".to_string()]);
        assert!(!ok, "2 chars must not satisfy min_len:3 via 4 bytes");
    }

    #[test]
    fn handler_panic_fails_only_its_task() {
        // Partial failure: the panicking task fails, its dependent is
        // Blocked, the independent branch still completes, and the
        // run reports Err instead of unwinding.
        let mut dag = Dag::default();
        dag.add("boom", "panics", vec![]).unwrap();
        dag.add("after", "dependent", vec!["boom".into()]).unwrap();
        dag.add("free", "independent", vec![]).unwrap();
        let r = run_dag(&mut dag, 2, |t| {
            if t.id == "boom" {
                panic!("handler exploded");
            }
            Ok(format!("did {}", t.id))
        });
        assert!(r.is_err());
        assert_eq!(dag.tasks["boom"].status, TaskStatus::Failed);
        assert_eq!(dag.tasks["after"].status, TaskStatus::Blocked);
        assert_eq!(dag.tasks["free"].status, TaskStatus::Done);
    }

    #[test]
    fn ghost_and_duplicate_order_ids_do_not_panic_or_redispatch() {
        let mut dag = Dag::default();
        dag.add("a", "first", vec![]).unwrap();
        // Hand-built corruption: ghost id + duplicate entry.
        dag.order.push("ghost".into());
        dag.order.push("a".into());
        assert_eq!(dag.ready(), vec!["a".to_string()]);
        let calls = std::sync::atomic::AtomicUsize::new(0);
        run_dag(&mut dag, 2, |t| {
            calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(format!("did {}", t.id))
        })
        .unwrap();
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert!(dag.add("  ", "blank", vec![]).is_err(), "empty id rejected");
    }

    // ---- Wave 11 adversarial tests ----

    #[test]
    fn wave11_dag_duplicate_dependency_and_verify_parity() {
        let mut dag = Dag { bug_monitor: MonitorSink::Disabled, ..Default::default() };
        dag.add("a", "first", vec![]).unwrap();
        assert!(dag.add("b", "second", vec!["a".into(), "a".into()]).is_err());
        assert!(verify("{\"ok\":true}", &["json".to_string()]).0);
        assert!(!verify("plain prose", &["json".to_string()]).0);
        assert!(verify("clean result", &["no_secrets".to_string()]).0);
    }

    #[test]
    fn wave11_memory_checked_write_and_malformed_recall_count() {
        let dir = std::env::temp_dir().join(format!("unified-wave11-memory-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("memory.jsonl");
        let memory = Memory { path: path.clone(), bug_monitor: MonitorSink::Disabled };
        assert!(memory.remember_checked("", "text", "src").is_err());
        memory.remember_checked("fact", "depot opens at dawn", "ops").unwrap();
        {
            use std::io::Write;
            let mut f = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
            writeln!(f, "not json").unwrap();
        }
        let (hits, malformed) = memory.recall_report("depot");
        assert_eq!(hits.len(), 1);
        assert_eq!(malformed, 1, "corruption counted, not silently skipped");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn wave16_verify_ci_and_word_criteria_parity() {
        // crate::verify and assurance::verify_layers share the
        // wave-16 grammar; neither may drift.
        let criteria: Vec<String> = [
            "contains_ci:closing total",
            "not_contains_ci:todo",
            "min_words:4",
            "max_words:8",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert!(verify("Closing Total 1000 verified", &criteria).0);
        assert!(crate::assurance::verify_layers("Closing Total 1000 verified", &criteria).passed);
        assert!(!verify("closing total", &criteria).0, "too few words");
        assert!(!verify("Closing Total 1000 TODO now", &criteria).0);
        assert!(!verify("x", &["contains_ci:".to_string()]).0, "empty needle fails closed");
        assert!(!verify("x", &["min_words:many".to_string()]).0);
    }
}
