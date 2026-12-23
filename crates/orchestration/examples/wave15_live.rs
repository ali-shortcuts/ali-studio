//! Wave-15 live end-to-end scenarios + adversarial monitor cycle,
//! in a real binary (scripted in-process model; real tools/files):
//!
//! A natural gold-shop closing request -> planner DAG -> unknown
//!   tool, tool error, dispatch-id conflict, HTTP 429 retry and
//!   verifier repair all recover; artifact verified on disk
//! B destructive tool gated by HITL in a DAG: parked, wrong-id
//!   answer stays parked (and is now visible in the monitor),
//!   rejection -> model archives instead; delete never dispatched
//! C user cancellation mid-run -> checkpoint resume finishes,
//!   completed steps/tools not re-run
//! D node deadline: a final answer arriving *after* the deadline
//!   is discarded as a timeout and retried (wave-15 fix; it used
//!   to complete silently with no timeout event)
//! E join-Any + branch skip; fail-fast abandons in-flight and
//!   queued nodes, both Pending with recorded reason (wave-15 fix)
//! F validation battery: cycle/unknown/duplicate/timeout/join/
//!   condition/budget/planner faults, zero provider calls, exact
//!   distinct monitor causes (planner codes split in wave 15)
//! G checkpoint primary+backup corruption: resume fails before
//!   any dispatch, dag-run close repeats the exact checksum root
//!   (wave-15 fix; it used to mask it as generic file io)
//! H monitor restart continuity: fresh sink handle on the same
//!   file continues seq, audit clean
//! I parallel cap: 12 nodes, max_parallel=4, peak bounded
//! J shared cost budget: admission refuses over-cap parallel
//!   calls, pending nodes carry the budget cause
//!
//! Every scenario compares reality (statuses, counters, files)
//! against the monitor timeline (seq continuity, start/close
//! pairing, parent linkage, core audit clean, exact causes, no
//! secret/request text leaked).
//!
//! Run: `cargo run -p unified-orchestration --example wave15_live`
//! Optional: `--work-dir=DIR`.
use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use unified_orchestration::agent_loop::*;
use unified_orchestration::hitl::{BudgetLimits, CostTable, HumanAnswer, ModelRate};
use unified_orchestration::planner::{plan_request, PlannerConfig};
use unified_orchestration::MonitorSink;

fn mk_sink(dir: &PathBuf, name: &str) -> (MonitorSink, PathBuf) {
    let d = dir.join(name);
    std::fs::create_dir_all(&d).unwrap();
    let p = d.join("bugs.jsonl");
    (MonitorSink::to_file(&p), p)
}
fn validate(label: &str, path: &PathBuf, secrets: &[&str]) -> Vec<serde_json::Value> {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    for secret in secrets {
        assert!(!text.contains(secret), "[{label}] monitor leaked {secret:?}");
    }
    let ev: Vec<serde_json::Value> = text.lines().filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).unwrap()).collect();
    assert!(!ev.is_empty(), "[{label}] empty monitor timeline");
    let mut prev: Option<u64> = None;
    let mut starts: BTreeSet<String> = BTreeSet::new();
    let mut closes: std::collections::BTreeMap<String, usize> = Default::default();
    let mut parents: BTreeSet<String> = BTreeSet::new();
    for e in &ev {
        let seq = e["seq"].as_u64().expect("seq present");
        if let Some(p) = prev { assert_eq!(seq, p + 1, "[{label}] seq gap at {seq}"); }
        prev = Some(seq);
        assert_eq!(e["section"], "orchestration", "[{label}] {e}");
        if let Some(corr) = e["correlation_id"].as_str() {
            if e["phase"] == "start" {
                assert!(starts.insert(corr.to_string()), "[{label}] duplicate start {corr}");
            } else {
                *closes.entry(corr.to_string()).or_default() += 1;
            }
        }
        if let Some(parent) = e["parent_correlation_id"].as_str() {
            parents.insert(parent.to_string());
        }
    }
    for corr in &starts {
        assert_eq!(closes.get(corr).copied().unwrap_or(0), 1,
            "[{label}] operation {corr} must close exactly once");
    }
    for corr in closes.keys() {
        assert!(starts.contains(corr), "[{label}] orphan close {corr}");
    }
    for parent in &parents {
        assert!(starts.contains(parent), "[{label}] orphan parent {parent}");
    }
    let summary = unified_core::bug_monitor::summarize_events(&text, &Default::default());
    assert_eq!(summary.malformed_lines, 0, "[{label}] {summary:?}");
    assert!(summary.orphan_closes.is_empty(), "[{label}] {summary:?}");
    assert!(summary.duplicate_closes.is_empty(), "[{label}] {summary:?}");
    assert!(summary.mismatched_closes.is_empty(), "[{label}] {summary:?}");
    assert!(summary.missing_duration_closes.is_empty(), "[{label}] {summary:?}");
    assert!(summary.duplicate_starts.is_empty(), "[{label}] {summary:?}");
    assert!(summary.orphan_parents.is_empty(), "[{label}] {summary:?}");
    assert!(summary.taxonomy_violations.is_empty(), "[{label}] {summary:?}");
    assert!(summary.low_confidence_causes.is_empty(), "[{label}] {summary:?}");
    assert!(summary.open_operations.is_empty(), "[{label}] {summary:?}");
    assert_eq!(summary.seq_gap_count, 0, "[{label}] {summary:?}");
    println!("[{label}] monitor events={} audit=clean", ev.len());
    ev
}
fn codes(ev: &[serde_json::Value]) -> BTreeSet<String> {
    ev.iter().filter_map(|e| e["code"].as_str().map(str::to_string)).collect()
}
fn assert_codes(ev: &[serde_json::Value], label: &str, required: &[&str]) {
    let have = codes(ev);
    for code in required {
        assert!(have.contains(*code), "[{label}] monitor missing cause {code}: {have:?}");
    }
}
fn count_op(ev: &[serde_json::Value], operation: &str, phase: &str) -> usize {
    ev.iter().filter(|e| e["operation"] == operation && e["phase"] == phase).count()
}
fn tool_result(msgs: &[Message]) -> Vec<String> {
    msgs.iter().filter(|m| m.role == "tool").map(|m| m.content.clone()).collect()
}

fn main() {
    let mut dir = std::env::temp_dir().join(format!("unified-wave15-{}", std::process::id()));
    for arg in std::env::args().skip(1) {
        if let Some(d) = arg.strip_prefix("--work-dir=") {
            dir = PathBuf::from(d);
        } else {
            eprintln!("unknown argument: {arg}");
            std::process::exit(2);
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    println!("work_dir={}", dir.display());

    // ---------- A: natural request, tool faults + 429 + repair ----------
    {
        let (sink, path) = mk_sink(&dir, "a");
        let request = "Research the gold shop sales for today; then prepare the closing pack \
            (collect the ledger totals, draft the closing note, check the cash arithmetic); \
            in parallel compute the checksum of the ledger totals; then verify the closing \
            pack against the ledger totals; finally write the verified closing summary to the output file";
        let plan = plan_request(request, &PlannerConfig { bug_monitor: sink.clone(), ..Default::default() }).unwrap();
        println!("[A] plan:\n{}", plan.describe());
        let ledger_calls = Arc::new(AtomicUsize::new(0));
        let write_calls = Arc::new(AtomicUsize::new(0));
        let mut tools = SimpleToolRegistry::new();
        {
            let c = Arc::clone(&ledger_calls);
            tools.register(ToolSpec::new("read_ledger", "Read ledger totals", serde_json::json!({"type":"object"})).read_only(),
                move |args| {
                    let n = c.fetch_add(1, Ordering::SeqCst);
                    if n == 0 { return Err("ledger locked SECRET_LEDGER".into()); }
                    let vals = args["values"].as_array().ok_or("values")?;
                    Ok(vals.iter().map(|v| v.as_i64().unwrap()).sum::<i64>().to_string())
                });
        }
        {
            let c = Arc::clone(&write_calls);
            let d = dir.join("a");
            tools.register(ToolSpec::new("write_artifact", "Write file", serde_json::json!({"type":"object"})),
                move |args| {
                    c.fetch_add(1, Ordering::SeqCst);
                    let name = args["path"].as_str().unwrap();
                    let content = args["content"].as_str().unwrap();
                    std::fs::write(d.join(name), content).map_err(|e| e.to_string())?;
                    Ok(format!("wrote {}", content.len()))
                });
        }
        let state = Arc::new(Mutex::new(HashMap::<String, usize>::new()));
        let st = Arc::clone(&state);
        let provider = MockProvider::from_fn(move |req, _| {
            let mut m = st.lock().unwrap();
            let n = { let e = m.entry(req.step_id.clone()).or_default(); *e += 1; *e };
            let step = req.step_id.as_str();
            let results = tool_result(&req.messages);
            if step.contains("collect-ledger") {
                return Ok(match n {
                    1 => ModelResponse::calls(vec![ToolCall::new("x1", "read_ledgr", serde_json::json!({}))]),
                    2 => ModelResponse::calls(vec![ToolCall::new("x2", "read_ledger", serde_json::json!({"values":[500,300,200]}))]),
                    3 => ModelResponse::calls(vec![ToolCall::new("x2", "read_ledger", serde_json::json!({"values":[999]}))]),
                    4 => ModelResponse::calls(vec![ToolCall::new("x3", "read_ledger", serde_json::json!({"values":[500,300,200]}))]),
                    _ => ModelResponse::text(format!("Ledger totals collected: {} RESEARCHED", results.last().cloned().unwrap_or_default())),
                });
            }
            if step.contains("check-cash") {
                if n == 1 { return Err(ProviderError::Http { status: 429, message: "slow down SECRET_429".into() }); }
                return Ok(ModelResponse::text("Cash arithmetic checked: 500+300+200=1000 VERIFIED"));
            }
            if step.starts_with("verify-") {
                return Ok(if req.attempt == 0 {
                    ModelResponse::text("Closing pack looks consistent.")
                } else { ModelResponse::text("Closing pack verified against ledger totals: 1000 VERIFIED") });
            }
            if step.starts_with("write-") {
                if results.is_empty() {
                    return Ok(ModelResponse::calls(vec![ToolCall::new("w1", "write_artifact",
                        serde_json::json!({"path":"closing.txt","content":"Gold shop closing\nTotal: 1000\nStatus: VERIFIED\n"}))]));
                }
                return Ok(ModelResponse::text("Closing summary written WRITTEN"));
            }
            if step.starts_with("research-") { return Ok(ModelResponse::text("Gold shop sales today: 500, 300, 200 RESEARCHED")); }
            if step.contains("draft-closing") { return Ok(ModelResponse::text("Closing note drafted around total 1000 WRITTEN")); }
            if step.contains("compute-checksum") { return Ok(ModelResponse::text("Checksum of ledger totals: abc RESULT")); }
            Ok(ModelResponse::text(format!("done {step}")))
        });
        let config = DagPatternConfig {
            max_parallel: 2, sleep_backoff: false,
            checkpoint_dir: Some(dir.join("a/checkpoints")),
            base: AgentLoopConfig { bug_monitor: sink.clone(), max_provider_retries: 1, max_repairs_per_step: 2, ..Default::default() },
            bug_monitor: Some(sink.clone()), ..Default::default()
        };
        let out = run_dag_pattern(&plan.nodes, &provider, &tools, None, &config, &CancellationToken::new()).unwrap();
        println!("[A] status={:?} calls={} dispatches={} cache={} ledger={} write={} final={:?}",
            out.status, out.model_calls, out.tool_dispatches, out.tool_cache_hits,
            ledger_calls.load(Ordering::SeqCst), write_calls.load(Ordering::SeqCst), out.final_text);
        for (id, n) in &out.nodes { println!("[A] node {id} {:?} attempts={} cause={:?} result={:?}", n.status, n.attempts, n.cause_code, n.result); }
        assert_eq!(out.status, LoopStatus::Completed);
        assert!(out.nodes.values().all(|n| n.status == NodeStatus::Completed), "{:?}", out.nodes);
        assert_eq!(ledger_calls.load(Ordering::SeqCst), 2, "locked once, then read once; conflict not dispatched");
        assert_eq!(write_calls.load(Ordering::SeqCst), 1);
        assert_eq!(out.tool_dispatches, 4, "unknown + locked + ledger + write");
        assert_eq!(std::fs::read_to_string(dir.join("a/closing.txt")).unwrap(),
            "Gold shop closing\nTotal: 1000\nStatus: VERIFIED\n");
        let ev = validate("A", &path, &["SECRET_LEDGER", "SECRET_429", "gold shop sales"]);
        assert_codes(&ev, "A", &["UNKNOWN_TOOL_CONFIG", "TOOL_DISPATCH_ERROR",
            "TOOL_DISPATCH_ID_CONFLICT_INTERNAL", "TASK_PROVIDER_HTTP_429",
            "VERIFIER_CRITERION_NOT_MET_INTERNAL"]);
    }

    // ---------- B: HITL deny in DAG ----------
    {
        let (sink, path) = mk_sink(&dir, "b");
        let delete_calls = Arc::new(AtomicUsize::new(0));
        let archive_calls = Arc::new(AtomicUsize::new(0));
        let mut tools = SimpleToolRegistry::new();
        { let c = Arc::clone(&delete_calls);
          tools.register(ToolSpec::new("delete_exports", "Delete old exports", serde_json::json!({"type":"object"})).destructive(),
            move |_| { c.fetch_add(1, Ordering::SeqCst); Ok("deleted".into()) }); }
        { let c = Arc::clone(&archive_calls);
          tools.register(ToolSpec::new("archive_exports", "Archive exports", serde_json::json!({"type":"object"})),
            move |_| { c.fetch_add(1, Ordering::SeqCst); Ok("archived".into()) }); }
        let provider = MockProvider::from_fn(|req, _| {
            let results = tool_result(&req.messages);
            if req.step_id == "cleanup" {
                if results.iter().any(|r| r.contains("human_rejected")) && !results.iter().any(|r| r.contains("archived")) {
                    return Ok(ModelResponse::calls(vec![ToolCall::new("a1", "archive_exports", serde_json::json!({}))]));
                }
                if results.iter().any(|r| r.contains("archived")) {
                    return Ok(ModelResponse::text("Exports archived instead of deleted DONE"));
                }
                return Ok(ModelResponse::calls(vec![ToolCall::new("d1", "delete_exports", serde_json::json!({}))]));
            }
            Ok(ModelResponse::text(format!("done {}", req.step_id)))
        });
        let nodes = vec![
            DagNode::new(PlanStep::new("prepare", "Prepare", "prepare")),
            DagNode::new(PlanStep::new("cleanup", "Cleanup", "clean exports").depends_on(&["prepare"]).criteria(&["contains:DONE"])),
        ];
        let config = DagPatternConfig {
            max_parallel: 2, sleep_backoff: false,
            checkpoint_dir: Some(dir.join("b/checkpoints")),
            base: AgentLoopConfig { bug_monitor: sink.clone(), ..Default::default() },
            bug_monitor: Some(sink.clone()), ..Default::default()
        };
        let out1 = run_dag_pattern(&nodes, &provider, &tools, None, &config, &CancellationToken::new()).unwrap();
        println!("[B] run1 status={:?} cleanup={:?} pending={:?} delete={} archive={}",
            out1.status, out1.nodes["cleanup"].status,
            out1.nodes["cleanup"].pending_interrupt.as_ref().map(|p| p.id.clone()),
            delete_calls.load(Ordering::SeqCst), archive_calls.load(Ordering::SeqCst));
        let id = out1.nodes["cleanup"].pending_interrupt.clone().unwrap().id;
        // wrong id
        let cfg_wrong = DagPatternConfig { human_answers: vec![HumanAnswer::approve("hitl-nope")], ..config.clone() };
        let outw = run_dag_pattern(&nodes, &provider, &tools, None, &cfg_wrong, &CancellationToken::new()).unwrap();
        println!("[B] wrong-id status={:?} cleanup={:?} delete={}", outw.status, outw.nodes["cleanup"].status, delete_calls.load(Ordering::SeqCst));
        // reject with secret reason
        let cfg_rej = DagPatternConfig { human_answers: vec![HumanAnswer::reject(&id, "keep them SECRET_REASON")], ..config.clone() };
        let out2 = run_dag_pattern(&nodes, &provider, &tools, None, &cfg_rej, &CancellationToken::new()).unwrap();
        println!("[B] reject status={:?} cleanup={:?} delete={} archive={} final={:?}",
            out2.status, out2.nodes["cleanup"].status, delete_calls.load(Ordering::SeqCst),
            archive_calls.load(Ordering::SeqCst), out2.final_text);
        assert_eq!(out1.status, LoopStatus::Interrupted);
        assert_eq!(outw.status, LoopStatus::Interrupted, "wrong id must not approve");
        assert_eq!(out2.status, LoopStatus::Completed);
        assert_eq!(delete_calls.load(Ordering::SeqCst), 0, "rejected tool never dispatched");
        assert_eq!(archive_calls.load(Ordering::SeqCst), 1);
        let ev = validate("B", &path, &["SECRET_REASON"]);
        assert_eq!(count_op(&ev, "hitl-interrupt", "finish"), 1);
        assert_eq!(count_op(&ev, "hitl-answer-unmatched", "finish"), 1,
            "wrong-id answer must be visible, not a silent poll");
        let resume: Vec<_> = ev.iter().filter(|e| e["operation"] == "hitl-resume").collect();
        assert_eq!(resume.len(), 1);
        assert_eq!(resume[0]["details"]["decision"], "rejected");
    }

    // ---------- C: cancel + resume ----------
    {
        let (sink, path) = mk_sink(&dir, "c");
        let cancel = CancellationToken::new();
        let cancel2 = cancel.clone();
        let tool_calls = Arc::new(AtomicUsize::new(0));
        let mut tools = SimpleToolRegistry::new();
        { let c = Arc::clone(&tool_calls);
          tools.register(ToolSpec::new("count", "Count", serde_json::json!({"type":"object"})).read_only(),
            move |_| { c.fetch_add(1, Ordering::SeqCst); Ok("42".into()) }); }
        let provider = MockProvider::from_fn(move |req, _| {
            let results = tool_result(&req.messages);
            match req.step_id.as_str() {
                "a" if results.is_empty() => Ok(ModelResponse::calls(vec![ToolCall::new("c1", "count", serde_json::json!({}))])),
                "a" => Ok(ModelResponse::text("a done 42")),
                "b" => { cancel2.cancel(); Ok(ModelResponse::text("b done")) }
                _ => Ok(ModelResponse::text(format!("done {}", req.step_id))),
            }
        });
        let plan = vec![
            PlanStep::new("a", "A", "x"),
            PlanStep::new("b", "B", "y").depends_on(&["a"]),
            PlanStep::new("c", "C", "z").depends_on(&["b"]),
        ];
        let config = AgentLoopConfig { checkpoint_path: Some(dir.join("c/cp.json")), bug_monitor: sink.clone(), ..Default::default() };
        let out1 = run_agent_loop(&plan, &provider, &tools, &config, &cancel).unwrap();
        println!("[C] run1 {:?} steps={:?} tool={}", out1.status,
            out1.steps.iter().map(|(k, v)| (k.clone(), format!("{:?}/{:?}", v.status, v.cause_code))).collect::<Vec<_>>(),
            tool_calls.load(Ordering::SeqCst));
        let provider2 = MockProvider::from_fn(|req, _| Ok(ModelResponse::text(format!("done {}", req.step_id))));
        let out2 = run_agent_loop(&plan, &provider2, &tools, &config, &CancellationToken::new()).unwrap();
        println!("[C] run2 {:?} provider2_calls={} tool={} final={:?}", out2.status, provider2.call_count(), tool_calls.load(Ordering::SeqCst), out2.final_text);
        assert_eq!(out1.status, LoopStatus::Cancelled);
        assert_eq!(out1.steps["c"].status, StepStatus::Pending);
        assert_eq!(out2.status, LoopStatus::Completed);
        assert_eq!(provider2.call_count(), 1, "only the unfinished step resumes");
        assert_eq!(tool_calls.load(Ordering::SeqCst), 1, "tool dispatched exactly once across cancel/resume");
        let ev = validate("C", &path, &[]);
        assert_codes(&ev, "C", &["TASK_CANCELLED"]);
    }

    // ---------- D: node timeout + retry ----------
    {
        let (sink, path) = mk_sink(&dir, "d");
        let calls = Arc::new(AtomicUsize::new(0));
        let c2 = Arc::clone(&calls);
        let provider = MockProvider::from_fn(move |req, _| {
            if req.step_id == "flaky" && c2.fetch_add(1, Ordering::SeqCst) == 0 {
                std::thread::sleep(std::time::Duration::from_millis(90));
                return Ok(ModelResponse::text("late recovered"));
            }
            Ok(ModelResponse::text(if req.step_id == "flaky" { "recovered".into() } else { format!("done {}", req.step_id) }))
        });
        let nodes = vec![
            DagNode::new(PlanStep::new("flaky", "F", "x").criteria(&["contains:recovered"])).timeout_ms(40).retry(RetryPolicy::new(1, 1, 2)),
            DagNode::new(PlanStep::new("sibling", "S", "x")),
            DagNode::new(PlanStep::new("after", "A", "x").depends_on(&["flaky"])),
        ];
        let config = DagPatternConfig { max_parallel: 2, sleep_backoff: false,
            checkpoint_dir: Some(dir.join("d/checkpoints")),
            base: AgentLoopConfig { bug_monitor: sink.clone(), ..Default::default() },
            bug_monitor: Some(sink.clone()), ..Default::default() };
        let out = run_dag_pattern(&nodes, &provider, &NoTools, None, &config, &CancellationToken::new()).unwrap();
        println!("[D] {:?} flaky={:?}/att{} cause={:?} retries={}", out.status, out.nodes["flaky"].status, out.nodes["flaky"].attempts, out.nodes["flaky"].cause_code, out.node_retries);
        assert_eq!(out.status, LoopStatus::Completed);
        assert_eq!(out.nodes["flaky"].attempts, 2, "late final answer discarded, node retried");
        assert_eq!(out.node_retries, 1);
        assert_eq!(out.nodes["sibling"].status, NodeStatus::Completed);
        assert_eq!(out.nodes["after"].status, NodeStatus::Completed);
        let ev = validate("D", &path, &[]);
        assert_codes(&ev, "D", &["DAG_NODE_TIMEOUT_INTERNAL"]);
        assert_eq!(count_op(&ev, "dag-node-timeout", "error"), 1);
        assert_eq!(count_op(&ev, "dag-node-retry", "finish"), 1);
    }

    // ---------- E: join Any + branch skip; fail-fast ----------
    {
        let (sink, path) = mk_sink(&dir, "e");
        let provider = MockProvider::from_fn(|req, _| match req.step_id.as_str() {
            "fast" => Ok(ModelResponse::text("fast data")),
            "bad" => { std::thread::sleep(std::time::Duration::from_millis(60)); Err(ProviderError::Fatal("bad branch SECRET_BAD".into())) }
            other => Ok(ModelResponse::text(format!("done {other}"))),
        });
        let nodes = vec![
            DagNode::new(PlanStep::new("fast", "F", "x")),
            DagNode::new(PlanStep::new("bad", "B", "x")),
            DagNode::new(PlanStep::new("joiner", "J", "x").depends_on(&["fast", "bad"])).join(JoinMode::Any),
            DagNode::new(PlanStep::new("maybe", "M", "x").depends_on(&["fast"])).when(BranchCondition::contains("fast", "absent-needle")),
            DagNode::new(PlanStep::new("after-maybe", "AM", "x").depends_on(&["maybe"])),
        ];
        let config = DagPatternConfig { max_parallel: 3, sleep_backoff: false,
            base: AgentLoopConfig { bug_monitor: sink.clone(), max_provider_retries: 0, ..Default::default() },
            bug_monitor: Some(sink.clone()), ..Default::default() };
        let out = run_dag_pattern(&nodes, &provider, &NoTools, None, &config, &CancellationToken::new()).unwrap();
        println!("[E] {:?} nodes={:?}", out.status, out.nodes.iter().map(|(k, v)| (k.clone(), format!("{:?}/{:?}", v.status, v.cause_code))).collect::<Vec<_>>());
        assert_eq!(out.status, LoopStatus::Failed);
        assert_eq!(out.nodes["fast"].status, NodeStatus::Completed);
        assert_eq!(out.nodes["bad"].status, NodeStatus::Failed);
        assert_eq!(out.nodes["joiner"].status, NodeStatus::Completed, "Any join runs on one success");
        assert_eq!(out.nodes["maybe"].status, NodeStatus::Skipped);
        assert_eq!(out.nodes["after-maybe"].status, NodeStatus::Skipped);
        let ev = validate("E", &path, &["SECRET_BAD", "absent-needle"]);
        assert_codes(&ev, "E", &["TASK_PROVIDER_FATAL_CONFIG"]);
        assert!(ev.iter().any(|e| e["details"]["task_id"] == "maybe"
            && e["details"]["skip_reason"] == "branch_condition_false"), "branch skip recorded");

        let (sink2, path2) = mk_sink(&dir, "e2");
        let provider2 = MockProvider::from_fn(|req, _| match req.step_id.as_str() {
            "boom" => Err(ProviderError::Fatal("boom SECRET_BOOM".into())),
            "slow" => { std::thread::sleep(std::time::Duration::from_millis(120)); Ok(ModelResponse::text("slow done")) }
            other => Ok(ModelResponse::text(format!("done {other}"))),
        });
        let nodes2 = vec![
            DagNode::new(PlanStep::new("boom", "B", "x")),
            DagNode::new(PlanStep::new("slow", "S", "x")),
            DagNode::new(PlanStep::new("queued", "Q", "x")),
        ];
        let config2 = DagPatternConfig { max_parallel: 2, sleep_backoff: false, failure_policy: FailurePolicy::FailFast,
            base: AgentLoopConfig { bug_monitor: sink2.clone(), max_provider_retries: 0, ..Default::default() },
            bug_monitor: Some(sink2.clone()), ..Default::default() };
        let t = std::time::Instant::now();
        let out2 = run_dag_pattern(&nodes2, &provider2, &NoTools, None, &config2, &CancellationToken::new()).unwrap();
        println!("[E2] {:?} elapsed_ms={} nodes={:?}", out2.status, t.elapsed().as_millis(),
            out2.nodes.iter().map(|(k, v)| (k.clone(), format!("{:?}/{:?}", v.status, v.cause_code))).collect::<Vec<_>>());
        assert_eq!(out2.status, LoopStatus::Failed);
        assert_eq!(out2.nodes["boom"].status, NodeStatus::Failed);
        assert_eq!(out2.nodes["slow"].status, NodeStatus::Pending, "in-flight abandoned, not completed");
        assert_eq!(out2.nodes["slow"].attempts, 1);
        assert_eq!(out2.nodes["slow"].cause_code.as_deref(), Some("DAG_FAIL_FAST_ABANDONED_INTERNAL"));
        assert_eq!(out2.nodes["queued"].status, NodeStatus::Pending);
        assert_eq!(out2.nodes["queued"].attempts, 0, "never dispatched");
        assert_eq!(out2.nodes["queued"].cause_code.as_deref(), Some("DAG_FAIL_FAST_ABANDONED_INTERNAL"));
        assert!(provider2.requests().iter().all(|r| r.step_id != "queued"));
        let ev = validate("E2", &path2, &["SECRET_BOOM"]);
        assert_eq!(count_op(&ev, "dag-fail-fast", "finish"), 1);
        assert!(ev.iter().any(|e| e["details"]["task_id"] == "queued"
            && e["details"]["dispatched"] == false
            && e["details"]["stop_reason"] == "fail_fast"), "queued node visible in timeline");
    }

    // ---------- F: validation battery ----------
    {
        let (sink, path) = mk_sink(&dir, "f");
        let provider = MockProvider::scripted(vec![]);
        let config = DagPatternConfig { sleep_backoff: false,
            base: AgentLoopConfig { bug_monitor: sink.clone(), ..Default::default() },
            bug_monitor: Some(sink.clone()), ..Default::default() };
        let cases: Vec<(&str, Vec<DagNode>)> = vec![
            ("cycle", vec![
                DagNode::new(PlanStep::new("a", "A", "x").depends_on(&["b"])),
                DagNode::new(PlanStep::new("b", "B", "x").depends_on(&["a"]))]),
            ("unknown-dep", vec![DagNode::new(PlanStep::new("a", "A", "x").depends_on(&["ghost"]))]),
            ("duplicate", vec![
                DagNode::new(PlanStep::new("a", "A", "x")),
                DagNode::new(PlanStep::new("a", "A2", "x"))]),
            ("self-dep", vec![DagNode::new(PlanStep::new("a", "A", "x").depends_on(&["a"]))]),
            ("timeout0", vec![DagNode::new(PlanStep::new("a", "A", "x")).timeout_ms(0)]),
            ("any-no-deps", vec![DagNode::new(PlanStep::new("a", "A", "x")).join(JoinMode::Any)]),
            ("empty-needle", vec![
                DagNode::new(PlanStep::new("a", "A", "x")),
                DagNode::new(PlanStep::new("b", "B", "x").depends_on(&["a"])).when(BranchCondition::contains("a", ""))]),
            ("empty-graph", vec![]),
        ];
        for (name, nodes) in cases {
            let r = run_dag_pattern(&nodes, &provider, &NoTools, None, &config, &CancellationToken::new());
            assert!(r.is_err(), "[F] {name} must fail closed");
            println!("[F] {name}: Err");
        }
        let bad_budget = DagPatternConfig { budget: BudgetLimits { soft_fraction: 1.5, ..Default::default() }, ..config.clone() };
        let r = run_dag_pattern(&[DagNode::new(PlanStep::new("a", "A", "x"))], &provider, &NoTools, None, &bad_budget, &CancellationToken::new());
        assert!(r.is_err(), "[F] bad-budget must fail closed");
        println!("[F] bad-budget: Err");
        for req in ["", "hello", "do (unbalanced thing; then finish it", "then then then"] {
            let r = plan_request(req, &PlannerConfig { bug_monitor: sink.clone(), ..Default::default() });
            assert!(r.is_err(), "[F] planner {req:?} must fail closed");
            println!("[F] planner {req:?}: Err");
        }
        assert_eq!(provider.call_count(), 0, "validation faults spend no model call");
        let ev = validate("F", &path, &[]);
        assert_codes(&ev, "F", &[
            "PLAN_DEPENDENCY_CYCLE_CONFIG", "PLAN_UNKNOWN_DEPENDENCY_CONFIG",
            "PLAN_DUPLICATE_STEP_ID_CONFIG", "DAG_PATTERN_TIMEOUT_INVALID_CONFIG",
            "DAG_PATTERN_JOIN_INVALID_CONFIG", "DAG_PATTERN_CONDITION_INVALID_CONFIG",
            "PLAN_EMPTY_CONFIG", "AGENT_BUDGET_INVALID_CONFIG",
            "PLANNER_EMPTY_REQUEST_CONFIG", "PLANNER_REQUEST_TOO_SHORT_CONFIG",
            "PLANNER_UNBALANCED_PARENTHESES_CONFIG"]);
    }

    // ---------- G: checkpoint corruption ----------
    {
        let (sink, path) = mk_sink(&dir, "g");
        let provider = MockProvider::from_fn(|req, _| Ok(ModelResponse::text(format!("done {}", req.step_id))));
        let nodes = vec![
            DagNode::new(PlanStep::new("a", "A", "x")),
            DagNode::new(PlanStep::new("b", "B", "x").depends_on(&["a"])),
        ];
        let config = DagPatternConfig { max_parallel: 1, max_model_calls: 1, sleep_backoff: false,
            checkpoint_dir: Some(dir.join("g/checkpoints")),
            base: AgentLoopConfig { bug_monitor: sink.clone(), ..Default::default() },
            bug_monitor: Some(sink.clone()), ..Default::default() };
        let out1 = run_dag_pattern(&nodes, &provider, &NoTools, None, &config, &CancellationToken::new()).unwrap();
        println!("[G] run1 {:?} calls={} files={:?}", out1.status, provider.call_count(),
            std::fs::read_dir(dir.join("g/checkpoints")).map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect::<Vec<_>>()));
        // corrupt every checkpoint file (primary + backup)
        for e in std::fs::read_dir(dir.join("g/checkpoints")).unwrap().flatten() {
            let mut v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(e.path()).unwrap()).unwrap();
            v["model_calls"] = serde_json::json!(999);
            std::fs::write(e.path(), v.to_string()).unwrap();
        }
        let config2 = DagPatternConfig { max_model_calls: 10, ..config.clone() };
        let r = run_dag_pattern(&nodes, &provider, &NoTools, None, &config2, &CancellationToken::new());
        assert!(r.is_err(), "[G] corrupt checkpoint must fail closed");
        assert_eq!(provider.call_count(), 1, "no dispatch on corrupt resume");
        println!("[G] corrupt resume: Err provider_calls={}", provider.call_count());
        let ev = validate("G", &path, &[]);
        let dag_errors: Vec<_> = ev.iter()
            .filter(|e| e["operation"] == "dag-run" && e["phase"] == "error").collect();
        assert_eq!(dag_errors.len(), 1);
        assert_eq!(dag_errors[0]["code"], "CHECKPOINT_CHECKSUM_MISMATCH_INTERNAL",
            "dag close repeats exact root, not generic io");
    }

    // ---------- H: monitor restart continuity ----------
    {
        let (sink, path) = mk_sink(&dir, "h");
        let provider = MockProvider::from_fn(|req, _| Ok(ModelResponse::text(format!("done {}", req.step_id))));
        let nodes = vec![DagNode::new(PlanStep::new("a", "A", "x"))];
        let config = DagPatternConfig { sleep_backoff: false,
            base: AgentLoopConfig { bug_monitor: sink.clone(), ..Default::default() },
            bug_monitor: Some(sink.clone()), ..Default::default() };
        run_dag_pattern(&nodes, &provider, &NoTools, None, &config, &CancellationToken::new()).unwrap();
        drop(sink); drop(config);
        // simulated process restart: fresh sink handle, same file
        let sink2 = MonitorSink::to_file(&path);
        let config2 = DagPatternConfig { sleep_backoff: false,
            base: AgentLoopConfig { bug_monitor: sink2.clone(), ..Default::default() },
            bug_monitor: Some(sink2.clone()), ..Default::default() };
        run_dag_pattern(&nodes, &provider, &NoTools, None, &config2, &CancellationToken::new()).unwrap();
        let ev = validate("H", &path, &[]);
        assert_eq!(ev[0]["seq"], 1);
        assert_eq!(ev.last().unwrap()["seq"].as_u64().unwrap(), ev.len() as u64,
            "seq continues across restart, no duplicates or gaps");
        assert_eq!(count_op(&ev, "dag-run", "start"), 2);
    }

    // ---------- I: parallel cap ----------
    {
        let (sink, path) = mk_sink(&dir, "i");
        let provider = MockProvider::from_fn(|req, _| {
            std::thread::sleep(std::time::Duration::from_millis(15));
            Ok(ModelResponse::text(format!("done {}", req.step_id)))
        });
        let nodes: Vec<DagNode> = (0..12).map(|i| DagNode::new(PlanStep::new(&format!("n{i}"), "N", "x"))).collect();
        let config = DagPatternConfig { max_parallel: 4, sleep_backoff: false,
            base: AgentLoopConfig { bug_monitor: sink.clone(), ..Default::default() },
            bug_monitor: Some(sink.clone()), ..Default::default() };
        let out = run_dag_pattern(&nodes, &provider, &NoTools, None, &config, &CancellationToken::new()).unwrap();
        println!("[I] {:?} peak={} calls={}", out.status, out.peak_parallel, provider.call_count());
        assert_eq!(out.status, LoopStatus::Completed);
        assert!(out.nodes.values().all(|n| n.status == NodeStatus::Completed));
        assert_eq!(provider.call_count(), 12);
        assert!(out.peak_parallel <= 4, "parallel cap respected: {}", out.peak_parallel);
        assert!(out.peak_parallel >= 2, "nodes really ran in parallel: {}", out.peak_parallel);
        validate("I", &path, &[]);
    }

    // ---------- J: cost budget ----------
    {
        let (sink, path) = mk_sink(&dir, "j");
        let provider = MockProvider::from_fn(|req, _| {
            std::thread::sleep(std::time::Duration::from_millis(10));
            Ok(ModelResponse::text(format!("done {}", req.step_id)))
        });
        let nodes: Vec<DagNode> = (0..6).map(|i| DagNode::new(PlanStep::new(&format!("n{i}"), "N", "x"))).collect();
        let config = DagPatternConfig { max_parallel: 3, sleep_backoff: false,
            budget: BudgetLimits { max_cost_micro_usd: Some(50), ..Default::default() },
            cost_table: CostTable::new(vec![]).with_default(ModelRate::new("mock", 1000, 1000)),
            base: AgentLoopConfig { bug_monitor: sink.clone(), model_label: Some("mock".into()), ..Default::default() },
            bug_monitor: Some(sink.clone()), ..Default::default() };
        let out = run_dag_pattern(&nodes, &provider, &NoTools, None, &config, &CancellationToken::new()).unwrap();
        println!("[J] {:?} provider_calls={} budget={:?} nodes={:?}", out.status, provider.call_count(), out.budget,
            out.nodes.iter().map(|(k, v)| (k.clone(), format!("{:?}", v.status))).collect::<Vec<_>>());
        assert_eq!(out.status, LoopStatus::BudgetExhausted);
        assert!(out.budget.cost_micro_usd <= 50, "cost cap respected: {:?}", out.budget);
        assert!(out.nodes.values().any(|n| n.status == NodeStatus::Completed));
        for node in out.nodes.values().filter(|n| n.status == NodeStatus::Pending) {
            assert_eq!(node.cause_code.as_deref(), Some("TASK_BUDGET_EXHAUSTED_CONFIG"),
                "pending node {} carries budget reason", node.step_id);
        }
        let ev = validate("J", &path, &[]);
        assert!(ev.iter().any(|e| e["operation"] == "budget-hard-stop"
            && e["details"]["budget_dimension"] == "cost_micro_usd"),
            "cost dimension recorded exactly");
    }
    println!("{{\"scenario\":\"wave15-orchestration-live\",\"status\":\"passed\",\"work_dir\":\"{}\"}}", dir.display());
    println!("wave15_live: all scenarios passed");
}
