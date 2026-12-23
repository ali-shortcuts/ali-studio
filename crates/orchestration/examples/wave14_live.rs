//! Wave-14 live end-to-end scenario, in a real binary:
//!
//! natural-language multi-step request
//!   -> deterministic planner (`plan_request`)
//!   -> sub-workflow DAG (parenthesised group expands, parallel
//!      clause shares dependencies, frontier join)
//!   -> tool execution (real sum / checksum / file write)
//!   -> failure injection (transient provider error on the
//!      arithmetic check; verifier rejection on the verify step)
//!   -> budget exhaustion mid-run, then resume with a raised cap
//!      from per-node checkpoints (completed nodes not re-run,
//!      tool dispatch exactly-once across the resume)
//!   -> node retry + verifier repair recovery
//!   -> verified final result + artifact file checked on disk
//!   -> per-node budget cap proof (greedy node stopped by its own
//!      cap, sibling completes)
//!   -> complete monitor timeline validated (seq continuity,
//!      start/close pairing, parent linkage, exact failure causes,
//!      no request/prompt/result text leaked)
//!
//! The model is a scripted in-process provider: this proves the
//! orchestration chain, not a live website/gateway model. Tools
//! do real work and the artifact is a real file.
//!
//! Run: `cargo run -p unified-orchestration --example wave14_live`
//! Optional: `--work-dir=DIR` `--request="..."`.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use unified_orchestration::agent_loop::{
    run_dag_pattern, AgentLoopConfig, CancellationToken, DagNode, DagPatternConfig, LoopStatus,
    MockProvider, ModelResponse, NodeStatus, PlanStep, ProviderError, SimpleToolRegistry,
    ToolCall, ToolSpec,
};
use unified_orchestration::hitl::BudgetLimits;
use unified_orchestration::planner::{plan_request, PlannerConfig};
use unified_orchestration::{verify_with_monitor, MonitorSink};

const DEFAULT_REQUEST: &str = "Research the depot fuel figures for March; \
    then build the monthly report (collect the station totals, draft the \
    summary sections, check the arithmetic); in parallel compute the \
    checksum of the station totals; then verify the report against the \
    station totals; finally write the verified summary to the output file";

const ARTIFACT: &str = "Monthly depot report\nStation total: 2480\nStatus: VERIFIED\n";

#[derive(Default)]
struct ProviderState {
    calls_per_step: HashMap<String, usize>,
    transient_injected: bool,
    write_repeated: bool,
}

fn tool_result(messages: &[unified_orchestration::agent_loop::Message]) -> Option<String> {
    messages
        .iter()
        .rev()
        .find(|m| m.role == "tool")
        .map(|m| m.content.clone())
}

fn marker_from_prompt(messages: &[unified_orchestration::agent_loop::Message]) -> String {
    for message in messages {
        if let Some(pos) = message.content.find("exact word ") {
            let rest = &message.content[pos + "exact word ".len()..];
            let marker: String = rest
                .chars()
                .take_while(|c| c.is_ascii_uppercase() || *c == '_')
                .collect();
            if !marker.is_empty() {
                return marker;
            }
        }
    }
    String::new()
}

fn main() {
    let mut work_dir: Option<PathBuf> = None;
    let mut request = DEFAULT_REQUEST.to_string();
    for arg in std::env::args().skip(1) {
        if let Some(dir) = arg.strip_prefix("--work-dir=") {
            work_dir = Some(PathBuf::from(dir));
        } else if let Some(text) = arg.strip_prefix("--request=") {
            request = text.to_string();
        } else {
            eprintln!("unknown argument: {arg}");
            std::process::exit(2);
        }
    }
    let work_dir = work_dir.unwrap_or_else(|| {
        std::env::temp_dir().join(format!("unified-wave14-live-{}", std::process::id()))
    });
    let _ = std::fs::remove_dir_all(&work_dir);
    std::fs::create_dir_all(&work_dir).unwrap();
    let monitor_path = work_dir.join("bugs.jsonl");
    let sink = MonitorSink::to_file(&monitor_path);

    // ---- 1. Natural-language request -> plan -> sub-workflow DAG ----
    println!("[request] {request}");
    let planner_config = PlannerConfig {
        per_node_budget: Some(BudgetLimits {
            max_calls: Some(6),
            ..Default::default()
        }),
        bug_monitor: sink.clone(),
        ..Default::default()
    };
    let plan = plan_request(&request, &planner_config).unwrap();
    println!(
        "[plan] clauses={} subworkflows={} fingerprint={}",
        plan.clause_count, plan.subworkflow_count, plan.request_fingerprint
    );
    println!("{}", plan.describe());
    let leaves = plan.expanded().unwrap();
    assert_eq!(plan.subworkflow_count, 1, "report group must be a sub-workflow");
    assert_eq!(leaves.len(), 7, "expanded leaf count: {}", plan.describe());
    for leaf in &leaves {
        assert_eq!(
            leaf.policy.budget.as_ref().unwrap().max_calls,
            Some(6),
            "per-node cap stamped on {}",
            leaf.id()
        );
    }

    // ---- 2. Real tools with dispatch counters ----
    let sum_calls = Arc::new(AtomicUsize::new(0));
    let checksum_calls = Arc::new(AtomicUsize::new(0));
    let write_calls = Arc::new(AtomicUsize::new(0));
    let mut tools = SimpleToolRegistry::new();
    {
        let counter = Arc::clone(&sum_calls);
        tools.register(
            ToolSpec::new(
                "sum_numbers",
                "Sum a list of numbers",
                serde_json::json!({"type":"object","properties":{"values":{"type":"array"}}}),
            )
            .read_only(),
            move |args| {
                counter.fetch_add(1, Ordering::SeqCst);
                let values = args["values"]
                    .as_array()
                    .ok_or("sum_numbers needs a values array")?;
                let mut total: i64 = 0;
                for value in values {
                    total += value.as_i64().ok_or("sum_numbers values must be integers")?;
                }
                Ok(total.to_string())
            },
        );
    }
    {
        let counter = Arc::clone(&checksum_calls);
        tools.register(
            ToolSpec::new(
                "checksum",
                "FNV-1a checksum of a text",
                serde_json::json!({"type":"object","properties":{"text":{"type":"string"}}}),
            )
            .read_only(),
            move |args| {
                counter.fetch_add(1, Ordering::SeqCst);
                let text = args["text"].as_str().ok_or("checksum needs text")?;
                let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
                for b in text.as_bytes() {
                    hash ^= u64::from(*b);
                    hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
                }
                Ok(format!("{hash:016x}"))
            },
        );
    }
    {
        let counter = Arc::clone(&write_calls);
        let dir = work_dir.clone();
        tools.register(
            ToolSpec::new(
                "write_artifact",
                "Write a text artifact file in the work directory",
                serde_json::json!({"type":"object","properties":{"path":{"type":"string"},"content":{"type":"string"}}}),
            ),
            move |args| {
                counter.fetch_add(1, Ordering::SeqCst);
                let name = args["path"].as_str().ok_or("write_artifact needs path")?;
                if name.contains('/') || name.contains('\\') || name.contains("..") {
                    return Err("write_artifact path must be a plain file name".into());
                }
                let content = args["content"]
                    .as_str()
                    .ok_or("write_artifact needs content")?;
                let path = dir.join(name);
                std::fs::write(&path, content).map_err(|e| e.to_string())?;
                let back = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
                if back != content {
                    return Err("write_artifact read-back mismatch".into());
                }
                Ok(format!("wrote {} bytes to {name}", content.len()))
            },
        );
    }

    // ---- 3. Scripted model with failure injection ----
    let state = Arc::new(Mutex::new(ProviderState::default()));
    let provider_state = Arc::clone(&state);
    let provider = MockProvider::from_fn(move |req, _index| {
        let mut state = provider_state.lock().unwrap();
        *state.calls_per_step.entry(req.step_id.clone()).or_default() += 1;
        let step = req.step_id.as_str();
        let result = tool_result(&req.messages);
        if step.contains("collect-station-totals") {
            return Ok(match result {
                Some(sum) => ModelResponse::text(format!(
                    "Station totals collected: sum={sum} RESEARCHED"
                )),
                None => ModelResponse::calls(vec![ToolCall::new(
                    "sum-1",
                    "sum_numbers",
                    serde_json::json!({"values": [1200, 850, 430]}),
                )]),
            });
        }
        if step.contains("compute-checksum") {
            return Ok(match result {
                Some(sum) => ModelResponse::text(format!(
                    "Checksum of station totals: {sum} RESULT"
                )),
                None => ModelResponse::calls(vec![ToolCall::new(
                    "chk-1",
                    "checksum",
                    serde_json::json!({"text": "1200,850,430"}),
                )]),
            });
        }
        if step.contains("check-arithmetic") {
            if !state.transient_injected {
                state.transient_injected = true;
                return Err(ProviderError::Transient(
                    "injected transient failure SECRET_INJECTED".into(),
                ));
            }
            return Ok(ModelResponse::text(
                "Arithmetic checked: 1200+850+430=2480 VERIFIED",
            ));
        }
        if step.starts_with("verify-") {
            // First attempt omits the marker: the verifier gate
            // must reject it and spend a repair round.
            return Ok(if req.attempt == 0 {
                ModelResponse::text("Report totals look consistent with station totals.")
            } else {
                ModelResponse::text(
                    "Report verified against station totals: 2480 VERIFIED",
                )
            });
        }
        if step.starts_with("write-") {
            if result.is_none() {
                return Ok(ModelResponse::calls(vec![ToolCall::new(
                    "write-1",
                    "write_artifact",
                    serde_json::json!({"path": "summary.txt", "content": ARTIFACT}),
                )]));
            }
            if !state.write_repeated {
                // Repeat the exact same call id + arguments: the
                // dispatch ledger must serve it from cache.
                state.write_repeated = true;
                return Ok(ModelResponse::calls(vec![ToolCall::new(
                    "write-1",
                    "write_artifact",
                    serde_json::json!({"path": "summary.txt", "content": ARTIFACT}),
                )]));
            }
            return Ok(ModelResponse::text("Summary written to summary.txt WRITTEN"));
        }
        if step.starts_with("research-") {
            return Ok(ModelResponse::text(
                "Depot fuel figures for March: stations 1200, 850, 430 RESEARCHED",
            ));
        }
        if step.contains("draft-summary") {
            return Ok(ModelResponse::text(
                "Summary sections drafted around station total 2480 WRITTEN",
            ));
        }
        // Generic fallback for a custom request: follow the
        // planner's marker instruction from the prompt.
        let marker = marker_from_prompt(&req.messages);
        Ok(ModelResponse::text(format!("Step {step} done {marker}")))
    });

    // ---- 4. Budget exhaustion mid-run, then resume ----
    let checkpoint_dir = work_dir.join("checkpoints");
    let config = DagPatternConfig {
        max_parallel: 2,
        max_model_calls: 3,
        checkpoint_dir: Some(checkpoint_dir),
        sleep_backoff: false,
        base: AgentLoopConfig {
            bug_monitor: sink.clone(),
            max_provider_retries: 0,
            max_repairs_per_step: 2,
            ..Default::default()
        },
        bug_monitor: Some(sink.clone()),
        budget: BudgetLimits {
            max_tokens: Some(100_000),
            ..Default::default()
        },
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
    println!(
        "[budget] run1 status={:?} model_calls={} completed={}",
        run1.status,
        run1.model_calls,
        run1.nodes
            .values()
            .filter(|n| n.status == NodeStatus::Completed)
            .count()
    );
    assert_eq!(run1.status, LoopStatus::BudgetExhausted, "{}", run1.evidence_text());
    assert!(
        run1.nodes.values().any(|n| n.status == NodeStatus::Completed),
        "some node completed before the cap: {}",
        run1.evidence_text()
    );
    assert_eq!(write_calls.load(Ordering::SeqCst), 0, "write step not reached yet");

    let config2 = DagPatternConfig {
        max_model_calls: 32,
        ..config.clone()
    };
    let run2 = run_dag_pattern(
        &plan.nodes,
        &provider,
        &tools,
        None,
        &config2,
        &CancellationToken::new(),
    )
    .unwrap();
    println!(
        "[resume] status={:?} model_calls={} tool_dispatches={} cache_hits={} node_retries={} peak_parallel={}",
        run2.status,
        run2.model_calls,
        run2.tool_dispatches,
        run2.tool_cache_hits,
        run2.node_retries,
        run2.peak_parallel
    );
    println!("{}", run2.evidence_text());
    assert_eq!(run2.status, LoopStatus::Completed, "{}", run2.evidence_text());
    for leaf in &leaves {
        assert_eq!(
            run2.nodes[leaf.id()].status,
            NodeStatus::Completed,
            "{}: {}",
            leaf.id(),
            run2.evidence_text()
        );
    }
    // Recovery proofs: transient failure retried at node level,
    // verifier rejection repaired, budget resume finished the DAG.
    assert!(run2.node_retries >= 1, "node retry after injected failure");
    assert!(state.lock().unwrap().transient_injected);
    // Exactly-once dispatch across budget resume + repeated call id.
    assert_eq!(sum_calls.load(Ordering::SeqCst), 1, "sum dispatched once");
    assert_eq!(checksum_calls.load(Ordering::SeqCst), 1, "checksum dispatched once");
    assert_eq!(write_calls.load(Ordering::SeqCst), 1, "artifact written once");
    assert!(run2.tool_cache_hits >= 1, "repeated call id served from cache");
    let research_calls = state
        .lock()
        .unwrap()
        .calls_per_step
        .get("research-depot-fuel")
        .copied()
        .unwrap_or(0);
    assert_eq!(research_calls, 1, "completed node not re-run on resume");
    assert!(run2.budget.total_tokens > 0, "budget ledger charged");
    assert!(run2.model_calls <= 32, "shared call cap respected");

    // ---- 5. Verified result + artifact on disk ----
    let final_text = run2.final_text.clone().unwrap_or_default();
    let artifact = std::fs::read_to_string(work_dir.join("summary.txt")).unwrap();
    assert_eq!(artifact, ARTIFACT);
    let (ok, failures) = verify_with_monitor(
        &format!("{final_text}\n{artifact}"),
        &[
            "contains:WRITTEN".to_string(),
            "contains:Station total: 2480".to_string(),
            "contains:Status: VERIFIED".to_string(),
            "no_secrets".to_string(),
            "non_empty".to_string(),
        ],
        &sink,
    );
    assert!(ok, "final verification failed: {failures:?}");
    println!("[verified] final={final_text:?} artifact_bytes={}", artifact.len());

    // ---- 6. Per-node budget cap binds one node, not the graph ----
    let greedy = DagNode::new(
        PlanStep::new("greedy", "Greedy", "keep trying")
            .criteria(&["contains:EXPECTED"]),
    )
    .budget(BudgetLimits {
        max_calls: Some(1),
        ..Default::default()
    });
    let nodes = vec![
        greedy,
        DagNode::new(PlanStep::new("sibling", "Sibling", "do the sibling step")),
    ];
    let cap_provider = MockProvider::from_fn(|req, _| {
        Ok(ModelResponse::text(if req.step_id == "greedy" {
            "nope"
        } else {
            "fine result"
        }))
    });
    let cap_config = DagPatternConfig {
        max_parallel: 2,
        sleep_backoff: false,
        base: AgentLoopConfig {
            bug_monitor: sink.clone(),
            max_provider_retries: 0,
            ..Default::default()
        },
        bug_monitor: Some(sink.clone()),
        ..Default::default()
    };
    let capped = run_dag_pattern(
        &nodes,
        &cap_provider,
        &unified_orchestration::agent_loop::NoTools,
        None,
        &cap_config,
        &CancellationToken::new(),
    )
    .unwrap();
    println!(
        "[per-node-cap] greedy={:?} sibling={:?} provider_calls={}",
        capped.nodes["greedy"].status,
        capped.nodes["sibling"].status,
        cap_provider.call_count()
    );
    assert_eq!(capped.nodes["sibling"].status, NodeStatus::Completed);
    assert_ne!(capped.nodes["greedy"].status, NodeStatus::Completed);
    assert_eq!(cap_provider.call_count(), 2, "greedy stopped at its own cap of 1");

    // ---- 7. Complete monitor timeline validation ----
    let text = std::fs::read_to_string(&monitor_path).unwrap();
    for leaked in ["SECRET_INJECTED", "depot fuel figures", "Station total: 2480"] {
        assert!(!text.contains(leaked), "monitor leaked {leaked:?}");
    }
    let events: Vec<serde_json::Value> = text
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert!(!events.is_empty());
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut starts: BTreeMap<String, String> = BTreeMap::new();
    let mut closes: BTreeMap<String, usize> = BTreeMap::new();
    let mut parents: BTreeSet<String> = BTreeSet::new();
    let mut causes: BTreeSet<String> = BTreeSet::new();
    let mut prev_seq: Option<u64> = None;
    for event in &events {
        let seq = event["seq"].as_u64().expect("seq present");
        if let Some(prev) = prev_seq {
            assert_eq!(seq, prev + 1, "monitor seq gap at {seq}");
        }
        prev_seq = Some(seq);
        assert_eq!(event["section"], "orchestration", "{event}");
        let operation = event["operation"].as_str().unwrap_or("?");
        let phase = event["phase"].as_str().unwrap_or("?");
        *counts.entry(format!("{operation}/{phase}")).or_default() += 1;
        if let Some(corr) = event["correlation_id"].as_str() {
            if phase == "start" {
                assert!(
                    starts.insert(corr.to_string(), operation.to_string()).is_none(),
                    "duplicate start for {corr}"
                );
            } else {
                *closes.entry(corr.to_string()).or_default() += 1;
            }
        }
        if let Some(parent) = event["parent_correlation_id"].as_str() {
            parents.insert(parent.to_string());
        }
        if let Some(code) = event["cause"]["code"].as_str() {
            causes.insert(code.to_string());
        }
    }
    for (corr, operation) in &starts {
        assert_eq!(
            closes.get(corr).copied().unwrap_or(0),
            1,
            "operation {operation} ({corr}) must close exactly once"
        );
    }
    for corr in closes.keys() {
        assert!(starts.contains_key(corr), "orphan close {corr}");
    }
    for parent in &parents {
        assert!(starts.contains_key(parent), "orphan parent {parent}");
    }
    for required in [
        "plan-request/start",
        "plan-request/finish",
        "dag-run/start",
        "dag-run/finish",
        "dag-subworkflow-expanded/finish",
        "dag-node/start",
        "dag-node-retry/finish",
        "model-call/start",
        "tool-dispatch/start",
        "tool-dispatch/finish",
        "verifier-gate/start",
        "verifier-criteria/finish",
    ] {
        assert!(
            counts.get(required).copied().unwrap_or(0) >= 1,
            "timeline missing {required}: {counts:?}"
        );
    }
    for cause in ["TASK_PROVIDER_TRANSIENT_NETWORK", "TASK_BUDGET_EXHAUSTED_CONFIG"] {
        assert!(causes.contains(cause), "timeline missing cause {cause}: {causes:?}");
    }
    println!(
        "[monitor] events={} operations={} causes={:?}",
        events.len(),
        starts.len(),
        causes
    );
    for (key, count) in &counts {
        println!("[monitor] {key} x{count}");
    }

    println!(
        "{{\"scenario\":\"wave14-orchestration-live\",\"status\":\"passed\",\
         \"leaves\":{},\"model_calls\":{},\"tool_dispatches\":{},\"cache_hits\":{},\
         \"node_retries\":{},\"monitor_events\":{},\"work_dir\":\"{}\"}}",
        leaves.len(),
        run2.model_calls,
        run2.tool_dispatches,
        run2.tool_cache_hits,
        run2.node_retries,
        events.len(),
        work_dir.display()
    );
    println!("wave14_live: all scenarios passed");
}
