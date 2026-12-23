//! Wave-14 integration tests: natural-language request -> plan ->
//! sub-workflow DAG -> tool execution -> failure injection ->
//! recovery -> verified result, with exactly-once dispatch,
//! budget caps, and a complete monitor timeline. The runnable
//! live version is `examples/wave14_live.rs`
//! (`tests-live/orchestration-wave14/run.sh`).

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use unified_orchestration::agent_loop::{
    run_dag_pattern, AgentLoopConfig, CancellationToken, DagPatternConfig, LoopStatus,
    MockProvider, ModelResponse, NodeStatus, ProviderError, SimpleToolRegistry, ToolCall,
    ToolSpec,
};
use unified_orchestration::hitl::BudgetLimits;
use unified_orchestration::planner::{plan_request, PlannerConfig, StepKind};
use unified_orchestration::MonitorSink;

const REQUEST: &str = "Research the depot fuel figures for March; \
    then build the monthly report (collect the station totals, draft the \
    summary sections, check the arithmetic); in parallel compute the \
    checksum of the station totals; then verify the report against the \
    station totals; finally write the verified summary to the output file";

#[test]
fn nl_request_plans_to_subworkflow_dag_with_kinds_and_caps() {
    let config = PlannerConfig {
        per_node_budget: Some(BudgetLimits { max_calls: Some(6), ..Default::default() }),
        bug_monitor: MonitorSink::Disabled,
        ..Default::default()
    };
    let plan = plan_request(REQUEST, &config).unwrap();
    assert_eq!(plan.clause_count, 5);
    assert_eq!(plan.subworkflow_count, 1);
    let leaves = plan.expanded().unwrap();
    assert_eq!(leaves.len(), 7);
    assert_eq!(plan.kinds["research-depot-fuel"], StepKind::Research);
    assert_eq!(
        plan.kinds["build-monthly-report__check-arithmetic"],
        StepKind::Verify
    );
    // Leading verb wins: collecting totals is research, not compute.
    assert_eq!(
        plan.kinds["build-monthly-report__collect-station-totals"],
        StepKind::Research
    );
    assert_eq!(plan.kinds["compute-checksum-station"], StepKind::Compute);
    // Parallel compute shares research as its only dependency;
    // verify joins the report exit and the checksum.
    let deps = |id: &str| {
        leaves.iter().find(|n| n.id() == id).unwrap().step.depends_on.clone()
    };
    assert_eq!(deps("compute-checksum-station"), vec!["research-depot-fuel"]);
    let mut verify_deps = deps("verify-report-against");
    verify_deps.sort();
    assert_eq!(
        verify_deps,
        vec![
            "build-monthly-report__check-arithmetic",
            "compute-checksum-station"
        ]
    );
    for leaf in &leaves {
        assert_eq!(leaf.policy.budget.as_ref().unwrap().max_calls, Some(6));
        assert_eq!(leaf.policy.retry.max_retries, 1);
    }
}

#[test]
fn planned_dag_recovers_from_failure_and_budget_resume() {
    let dir = std::env::temp_dir().join(format!(
        "unified-wave14-test-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let sink = MonitorSink::to_file(dir.join("bugs.jsonl"));

    let plan = plan_request(
        REQUEST,
        &PlannerConfig {
            per_node_budget: Some(BudgetLimits {
                max_calls: Some(6),
                ..Default::default()
            }),
            bug_monitor: sink.clone(),
            ..Default::default()
        },
    )
    .unwrap();

    let write_calls = Arc::new(AtomicUsize::new(0));
    let mut tools = SimpleToolRegistry::new();
    tools.register(
        ToolSpec::new("sum_numbers", "Sum", serde_json::json!({"type": "object"})).read_only(),
        |args| {
            let total: i64 = args["values"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_i64().unwrap())
                .sum();
            Ok(total.to_string())
        },
    );
    tools.register(
        ToolSpec::new("checksum", "Checksum", serde_json::json!({"type": "object"})).read_only(),
        |args| Ok(format!("chk:{}", args["text"].as_str().unwrap())),
    );
    {
        let counter = Arc::clone(&write_calls);
        let dir = dir.clone();
        tools.register(
            ToolSpec::new("write_artifact", "Write", serde_json::json!({"type": "object"})),
            move |args| {
                counter.fetch_add(1, Ordering::SeqCst);
                std::fs::write(
                    dir.join(args["path"].as_str().unwrap()),
                    args["content"].as_str().unwrap(),
                )
                .map_err(|e| e.to_string())?;
                Ok("written".into())
            },
        );
    }

    let transient_done = Arc::new(AtomicBool::new(false));
    let write_repeated = Arc::new(AtomicBool::new(false));
    let provider = MockProvider::from_fn(move |req, _| {
        let step = req.step_id.as_str();
        let tool_result = req
            .messages
            .iter()
            .rev()
            .find(|m| m.role == "tool")
            .map(|m| m.content.clone());
        if step.contains("collect-station-totals") {
            return Ok(match tool_result {
                Some(sum) => {
                    ModelResponse::text(format!("Station totals sum={sum} RESEARCHED"))
                }
                None => ModelResponse::calls(vec![ToolCall::new(
                    "sum-1",
                    "sum_numbers",
                    serde_json::json!({"values": [1200, 850, 430]}),
                )]),
            });
        }
        if step.contains("compute-checksum") {
            return Ok(match tool_result {
                Some(chk) => ModelResponse::text(format!("Checksum {chk} RESULT")),
                None => ModelResponse::calls(vec![ToolCall::new(
                    "chk-1",
                    "checksum",
                    serde_json::json!({"text": "1200,850,430"}),
                )]),
            });
        }
        if step.contains("check-arithmetic") {
            if !transient_done.swap(true, Ordering::SeqCst) {
                return Err(ProviderError::Transient("injected failure".into()));
            }
            return Ok(ModelResponse::text("1200+850+430=2480 VERIFIED"));
        }
        if step.starts_with("verify-") {
            return Ok(if req.attempt == 0 {
                ModelResponse::text("Totals look consistent.")
            } else {
                ModelResponse::text("Report total 2480 VERIFIED")
            });
        }
        if step.starts_with("write-") {
            if tool_result.is_none() || !write_repeated.swap(true, Ordering::SeqCst) {
                return Ok(ModelResponse::calls(vec![ToolCall::new(
                    "write-1",
                    "write_artifact",
                    serde_json::json!({"path": "summary.txt", "content": "total 2480 VERIFIED\n"}),
                )]));
            }
            return Ok(ModelResponse::text("Summary written WRITTEN"));
        }
        if step.starts_with("research-") {
            return Ok(ModelResponse::text("Figures 1200, 850, 430 RESEARCHED"));
        }
        Ok(ModelResponse::text("Sections drafted WRITTEN"))
    });

    let config = DagPatternConfig {
        max_parallel: 2,
        max_model_calls: 3,
        checkpoint_dir: Some(dir.join("checkpoints")),
        sleep_backoff: false,
        base: AgentLoopConfig {
            bug_monitor: sink.clone(),
            max_provider_retries: 0,
            ..Default::default()
        },
        bug_monitor: Some(sink.clone()),
        ..Default::default()
    };
    let run1 = run_dag_pattern(
        &plan.nodes,
        &provider,
        &tools,
        None,
        &config,
        &CancellationToken::new(),
    )
    .unwrap();
    assert_eq!(run1.status, LoopStatus::BudgetExhausted, "{}", run1.evidence_text());

    let config2 = DagPatternConfig { max_model_calls: 32, ..config.clone() };
    let run2 = run_dag_pattern(
        &plan.nodes,
        &provider,
        &tools,
        None,
        &config2,
        &CancellationToken::new(),
    )
    .unwrap();
    assert_eq!(run2.status, LoopStatus::Completed, "{}", run2.evidence_text());
    assert!(run2.nodes.values().all(|n| n.status == NodeStatus::Completed));
    assert!(run2.node_retries >= 1, "transient failure recovered by node retry");
    assert_eq!(write_calls.load(Ordering::SeqCst), 1, "exactly-once write");
    assert!(run2.tool_cache_hits >= 1, "repeated write call served from cache");
    assert_eq!(
        std::fs::read_to_string(dir.join("summary.txt")).unwrap(),
        "total 2480 VERIFIED\n"
    );

    // Monitor timeline: paired starts/closes, exact causes, no leaks.
    let text = std::fs::read_to_string(dir.join("bugs.jsonl")).unwrap();
    assert!(!text.contains("depot fuel figures"), "request text leaked");
    assert!(!text.contains("injected failure"), "error text leaked");
    let events: Vec<serde_json::Value> = text
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let mut starts = std::collections::BTreeSet::new();
    let mut closes = std::collections::BTreeSet::new();
    let mut causes = std::collections::BTreeSet::new();
    let mut operations = std::collections::BTreeSet::new();
    for event in &events {
        operations.insert(event["operation"].as_str().unwrap().to_string());
        if let Some(corr) = event["correlation_id"].as_str() {
            if event["phase"] == "start" {
                starts.insert(corr.to_string());
            } else {
                assert!(closes.insert(corr.to_string()), "duplicate close {corr}");
            }
        }
        if let Some(code) = event["cause"]["code"].as_str() {
            causes.insert(code.to_string());
        }
    }
    assert_eq!(starts, closes, "every operation closes exactly once");
    for operation in [
        "plan-request",
        "dag-run",
        "dag-subworkflow-expanded",
        "dag-node",
        "model-call",
        "tool-dispatch",
        "verifier-gate",
    ] {
        assert!(operations.contains(operation), "missing {operation}");
    }
    assert!(causes.contains("TASK_PROVIDER_TRANSIENT_NETWORK"), "{causes:?}");
    assert!(causes.contains("TASK_BUDGET_EXHAUSTED_CONFIG"), "{causes:?}");
    let _ = std::fs::remove_dir_all(&dir);
}
