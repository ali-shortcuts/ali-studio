//! Wave-10 live proof, end to end in this environment:
//! work-conserving DAG scheduling (slot refill, no wave barrier) ->
//! early Any-join -> per-node timeout with retry -> fail-fast
//! partial-failure policy -> shared budget call cap exact under
//! concurrency -> English-only templates + verifier report.
//!
//! Run: `cargo run -p unified-orchestration --example wave10_live`

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use unified_orchestration::agent_loop::{
    run_dag_pattern, AgentLoopConfig, CancellationToken, DagNode, DagPatternConfig,
    FailurePolicy, JoinMode, LoopStatus, MockProvider, ModelResponse, NoTools, PlanStep,
    RetryPolicy,
};
use unified_orchestration::assurance::{
    AssuranceConfig, Claim, ClaimEvidenceReport, DeepConfig, Evidence,
};
use unified_orchestration::hitl::BudgetLimits;
use unified_orchestration::templates::builtin_templates;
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
    // 0) Shipped surfaces are English-only.
    for t in builtin_templates() {
        assert!(
            !t.title
                .chars()
                .chain(t.description.chars())
                .any(|c| ('\u{0600}'..='\u{06ff}').contains(&c)),
            "template {} must be English-only",
            t.id
        );
    }
    println!("[english] {} templates, English-only titles/descriptions",
        builtin_templates().len());

    // 1) Work-conserving refill + early Any-join: slow(300ms) and
    //    fast(10ms) occupy 2 slots; third starts at ~10ms (not after
    //    the wave), and the Any-join runs off fast without waiting
    //    for slow to settle.
    let provider = MockProvider::from_fn(|req, _| {
        match req.step_id.as_str() {
            "slow" => std::thread::sleep(Duration::from_millis(300)),
            "fast" => std::thread::sleep(Duration::from_millis(10)),
            _ => {}
        }
        Ok(ModelResponse::text(format!("result {}", req.step_id)))
    });
    let nodes = vec![
        DagNode::new(PlanStep::new("slow", "Slow", "x")),
        DagNode::new(PlanStep::new("fast", "Fast", "x")),
        DagNode::new(PlanStep::new("third", "Third", "x")),
        DagNode::new(
            PlanStep::new("join", "Join", "combine").depends_on(&["fast", "slow"]),
        )
        .join(JoinMode::Any),
    ];
    let t0 = Instant::now();
    let out = run_dag_pattern(
        &nodes, &provider, &NoTools, None, &config(2), &CancellationToken::new(),
    )
    .unwrap();
    println!(
        "[dag] status={:?} peak_parallel={} elapsed_ms={}",
        out.status,
        out.peak_parallel,
        t0.elapsed().as_millis()
    );
    for e in &out.evidence {
        if e.kind == "wave_started" {
            println!("[dag] {} {}", e.kind, e.detail);
        }
    }
    assert_eq!(out.status, LoopStatus::Completed);
    assert_eq!(out.nodes["join"].status, unified_orchestration::agent_loop::NodeStatus::Completed);

    // 2) Per-node timeout: first attempt stalls past its 40ms
    //    deadline before dispatching a tool; retry with a fresh
    //    deadline recovers. Sibling unaffected.
    let calls = Arc::new(AtomicUsize::new(0));
    let calls2 = Arc::clone(&calls);
    let provider = MockProvider::from_fn(move |req, _| {
        if req.step_id == "flaky" && calls2.fetch_add(1, Ordering::SeqCst) == 0 {
            std::thread::sleep(Duration::from_millis(90));
            return Ok(ModelResponse::calls(vec![
                unified_orchestration::agent_loop::ToolCall::new(
                    "c1",
                    "add",
                    serde_json::json!({"a": 1, "b": 2}),
                ),
            ]));
        }
        Ok(ModelResponse::text(format!("done {}", req.step_id)))
    });
    let nodes = vec![
        DagNode::new(PlanStep::new("flaky", "Flaky", "x"))
            .timeout_ms(40)
            .retry(RetryPolicy::new(1, 1, 2)),
        DagNode::new(PlanStep::new("sibling", "Sibling", "x")),
    ];
    let out = run_dag_pattern(
        &nodes, &provider, &NoTools, None, &config(2), &CancellationToken::new(),
    )
    .unwrap();
    println!(
        "[timeout] status={:?} flaky_attempts={} node_retries={}",
        out.status, out.nodes["flaky"].attempts, out.node_retries
    );
    assert_eq!(out.status, LoopStatus::Completed);
    assert!(out.evidence.iter().any(|e| e.kind == "node_timeout"));

    // 3) Fail-fast: terminal failure stops new dispatch.
    let provider = MockProvider::from_fn(|req, _| {
        if req.step_id == "bad" {
            Ok(ModelResponse::refusal("no"))
        } else {
            std::thread::sleep(Duration::from_millis(30));
            Ok(ModelResponse::text(format!("done {}", req.step_id)))
        }
    });
    let nodes = vec![
        DagNode::new(PlanStep::new("bad", "Bad", "x")),
        DagNode::new(PlanStep::new("slow", "Slow", "x")),
        DagNode::new(PlanStep::new("queued", "Queued", "x")),
    ];
    let cfg = DagPatternConfig {
        failure_policy: FailurePolicy::FailFast,
        ..config(2)
    };
    let out = run_dag_pattern(
        &nodes, &provider, &NoTools, None, &cfg, &CancellationToken::new(),
    )
    .unwrap();
    println!(
        "[fail-fast] status={:?} queued_attempts={}",
        out.status, out.nodes["queued"].attempts
    );
    assert_eq!(out.status, LoopStatus::Failed);
    assert_eq!(out.nodes["queued"].attempts, 0);

    // 4) Shared budget: 8 parallel nodes, call cap 3 -> exactly 3
    //    provider calls (atomic admission, no check-then-charge race).
    let provider = MockProvider::from_fn(|req, _| {
        std::thread::sleep(Duration::from_millis(20));
        Ok(ModelResponse::text(format!("done {}", req.step_id)))
    });
    let nodes: Vec<DagNode> = (0..8)
        .map(|i| DagNode::new(PlanStep::new(&format!("n{i}"), "N", "x")))
        .collect();
    let cfg = DagPatternConfig {
        budget: BudgetLimits { max_calls: Some(3), ..Default::default() },
        ..config(8)
    };
    let out = run_dag_pattern(
        &nodes, &provider, &NoTools, None, &cfg, &CancellationToken::new(),
    )
    .unwrap();
    println!(
        "[budget] status={:?} provider_calls={} budget_calls={}",
        out.status,
        provider.call_count(),
        out.budget.calls
    );
    assert_eq!(provider.call_count(), 3);
    assert_eq!(out.status, LoopStatus::BudgetExhausted);

    // 5) English verifier report.
    let claims = vec![Claim::new("c1", "result fast")];
    let evidence = vec![Evidence::new("e1", "c1", "fast-step", "result fast")];
    let deep = DeepConfig {
        base: AssuranceConfig { bug_monitor: MonitorSink::Disabled, ..Default::default() },
        ..Default::default()
    };
    let report = ClaimEvidenceReport::verify("result fast", &claims, &evidence, &deep);
    print!("[verifier]\n{}", report.render());
    println!("[verifier] exit_code={}", report.exit_code());
    assert_eq!(report.exit_code(), 0);

    println!("[wave10] LIVE OK");
}
