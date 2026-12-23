//! Wave-11 live proof, end to end in this environment:
//! bounded conditional loop (early exit) -> conditional branch
//! (exactly one side) -> shared call budget total across resume ->
//! checkpoint corruption recovery (missing primary, backup wins) ->
//! exactly-once dispatch-id conflict refusal.
//!
//! Run: `cargo run -p unified-orchestration --example wave11_live`
//! Repeat runs are the monitor cycle: same assertions, same output
//! shape, fresh temp state each run.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use unified_orchestration::agent_loop::{
    bounded_loop, conditional_branch, run_agent_loop, run_dag_pattern, AgentLoopConfig,
    CancellationToken, ConditionKind, DagNode, DagPatternConfig, LoopCheckpoint, LoopStatus,
    MockProvider, ModelResponse, NodeStatus, PlanStep, SimpleToolRegistry, ToolCall, ToolSpec,
};
use unified_orchestration::MonitorSink;

fn config(max_parallel: usize) -> DagPatternConfig {
    DagPatternConfig {
        max_parallel,
        sleep_backoff: false,
        base: AgentLoopConfig {
            bug_monitor: MonitorSink::Disabled,
            max_provider_retries: 0,
            ..Default::default()
        },
        ..Default::default()
    }
}

fn main() {
    // 1) Bounded loop exits early on STOP; result joins settled.
    let provider = MockProvider::from_fn(|req, _| {
        Ok(ModelResponse::text(match req.step_id.as_str() {
            "work-iter-1" => "CONTINUE draft".to_string(),
            "work-iter-2" => "STOP final".to_string(),
            other => format!("result from {other}"),
        }))
    });
    let template = DagNode::new(PlanStep::new("work", "Work", "iterate {iteration}"));
    let nodes = bounded_loop(&template, 3, ConditionKind::Contains, "CONTINUE").unwrap();
    let out = run_dag_pattern(&nodes, &provider, &unified_orchestration::agent_loop::NoTools, None, &config(2), &CancellationToken::new()).unwrap();
    assert_eq!(out.status, LoopStatus::Completed);
    assert_eq!(out.nodes["work-iter-3"].status, NodeStatus::Skipped);
    assert_eq!(out.nodes["work-result"].status, NodeStatus::Completed);
    println!("[loop] bounded loop exited at iteration 2 of 3, result joined settled branches");

    // 2) Conditional branch runs exactly one side.
    let provider = MockProvider::from_fn(|req, _| {
        Ok(ModelResponse::text(match req.step_id.as_str() {
            "gate" => "verdict: APPROVED",
            "yes" => "then ran",
            "no" => "else ran",
            _ => "joined",
        }))
    });
    let nodes = conditional_branch(
        DagNode::new(PlanStep::new("gate", "Gate", "decide")),
        DagNode::new(PlanStep::new("yes", "Yes", "go")),
        DagNode::new(PlanStep::new("no", "No", "stop")),
        "APPROVED",
        "join",
        "Join",
        "combine",
    )
    .unwrap();
    let out = run_dag_pattern(&nodes, &provider, &unified_orchestration::agent_loop::NoTools, None, &config(2), &CancellationToken::new()).unwrap();
    assert_eq!(out.nodes["yes"].status, NodeStatus::Completed);
    assert_eq!(out.nodes["no"].status, NodeStatus::Skipped);
    assert_eq!(out.nodes["join"].status, NodeStatus::Completed);
    println!("[branch] exactly one side ran, join completed");

    // 3) Budget total across resume + missing-primary recovery.
    let dir = std::env::temp_dir().join(format!("unified-wave11-live-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let provider = MockProvider::from_fn(|req, _| {
        Ok(ModelResponse::text(format!("done {}", req.step_id)))
    });
    let nodes = vec![
        DagNode::new(PlanStep::new("a", "A", "x")),
        DagNode::new(PlanStep::new("b", "B", "x").depends_on(&["a"])),
    ];
    let cfg = DagPatternConfig {
        max_model_calls: 1,
        checkpoint_dir: Some(dir.clone()),
        ..config(1)
    };
    let out = run_dag_pattern(&nodes, &provider, &unified_orchestration::agent_loop::NoTools, None, &cfg, &CancellationToken::new()).unwrap();
    assert_eq!(out.status, LoopStatus::BudgetExhausted);
    assert_eq!(provider.call_count(), 1);
    let out = run_dag_pattern(&nodes, &provider, &unified_orchestration::agent_loop::NoTools, None, &cfg, &CancellationToken::new()).unwrap();
    assert_eq!(out.status, LoopStatus::BudgetExhausted);
    assert_eq!(provider.call_count(), 1, "resume granted fresh budget");
    println!("[budget] call cap is a total across resumes; same-config resume grants nothing");

    let cfg2 = DagPatternConfig { max_model_calls: 2, ..cfg.clone() };
    let out = run_dag_pattern(&nodes, &provider, &unified_orchestration::agent_loop::NoTools, None, &cfg2, &CancellationToken::new()).unwrap();
    assert_eq!(out.status, LoopStatus::Completed);
    assert_eq!(provider.call_count(), 2);
    // Crash window: primary deleted, backup must recover node b.
    let b_path = dir.join("b.json");
    std::fs::remove_file(&b_path).unwrap();
    let loaded = LoopCheckpoint::load_from(&b_path).unwrap();
    assert!(loaded.recovered_from_backup);
    let out = run_dag_pattern(&nodes, &provider, &unified_orchestration::agent_loop::NoTools, None, &cfg2, &CancellationToken::new()).unwrap();
    assert_eq!(out.status, LoopStatus::Completed);
    assert_eq!(provider.call_count(), 2, "recovered node re-ran");
    println!("[checkpoint] missing primary recovered from backup; completed node not re-run");
    let _ = std::fs::remove_dir_all(&dir);

    // 4) Exactly-once: reused call id with different args conflicts.
    let counter = Arc::new(AtomicUsize::new(0));
    let c2 = Arc::clone(&counter);
    let mut tools = SimpleToolRegistry::new();
    tools.register(
        ToolSpec::new("add", "Add two numbers", serde_json::json!({"type": "object"})),
        move |args| {
            c2.fetch_add(1, Ordering::SeqCst);
            Ok(format!("{}", args["a"].as_i64().unwrap() + args["b"].as_i64().unwrap()))
        },
    );
    let provider = MockProvider::from_fn(|_, i| match i {
        0 => Ok(ModelResponse::calls(vec![ToolCall::new("c1", "add", serde_json::json!({"a": 1, "b": 2}))])),
        1 => Ok(ModelResponse::calls(vec![ToolCall::new("c1", "add", serde_json::json!({"a": 10, "b": 20}))])),
        2 => Ok(ModelResponse::calls(vec![ToolCall::new("c2", "add", serde_json::json!({"a": 10, "b": 20}))])),
        _ => Ok(ModelResponse::text("done")),
    });
    let plan = vec![PlanStep::new("s", "S", "add").criteria(&["contains:done"])];
    let cfg = AgentLoopConfig { bug_monitor: MonitorSink::Disabled, ..Default::default() };
    let out = run_agent_loop(&plan, &provider, &tools, &cfg, &CancellationToken::new()).unwrap();
    assert_eq!(out.status, LoopStatus::Completed);
    assert_eq!(counter.load(Ordering::SeqCst), 2);
    assert!(out.evidence.iter().any(|e| e.kind == "tool_dispatch_conflict"));
    println!("[exactly-once] reused call id with different args refused, never cache-served");

    println!("wave11_live: all scenarios passed");
}
