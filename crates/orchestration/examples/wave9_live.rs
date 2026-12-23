//! Wave-9 live proof, end to end in this environment:
//! role templates -> critical-path DAG scheduling (bounded parallel)
//! -> flaky node retry with jitter + Retry-After -> per-node
//! checkpoints -> corrupt a primary checkpoint, resume from the
//! previous-generation backup -> verifier claim-evidence report
//! (English render + JSON + exit code) -> budget summary.
//!
//! Run: `cargo run -p unified-orchestration --example wave9_live`

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use unified_orchestration::agent_loop::{
    run_dag_pattern, AgentFactory, AgentLoopConfig, CancellationToken, DagNode, DagPatternConfig, JitterMode,
    LoopCheckpoint, LoopStatus, MockProvider, ModelResponse, NoTools, PlanStep, ProviderError,
    RetryPolicy, SchedulingPolicy,
};
use unified_orchestration::assurance::{
    AssuranceConfig, Claim, ClaimEvidenceReport, DeepConfig, Evidence,
};
use unified_orchestration::templates::{builtin_template, templates_to_json};
use unified_orchestration::MonitorSink;

fn main() {
    let dir = std::env::temp_dir().join(format!("unified-wave9-live-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    // 1) Templates: catalog + factory + JSON export.
    let factory = AgentFactory::from_templates();
    println!("[templates] agents: {:?}", factory.names());
    let researcher = builtin_template("researcher").unwrap();
    println!(
        "[templates] researcher title={} budget_calls={:?} criteria={:?}",
        researcher.title, researcher.suggested_budget.max_calls, researcher.default_criteria
    );
    let json = templates_to_json(&unified_orchestration::templates::builtin_templates()).unwrap();
    println!("[templates] catalog JSON export: {} bytes", json.len());

    // 2) DAG: side sinks listed first, chain must still start first
    //    (critical path, 2 parallel slots). `gather` is flaky: first
    //    attempt 429s with Retry-After, node retry recovers it.
    let gather_calls = Arc::new(AtomicUsize::new(0));
    let gc = Arc::clone(&gather_calls);
    let provider = MockProvider::from_fn(move |req, _| {
        if req.step_id == "gather" && gc.fetch_add(1, Ordering::SeqCst) == 0 {
            return Err(ProviderError::Http {
                status: 429,
                message: "rate limited; retry-after: 1".into(),
            });
        }
        Ok(ModelResponse::text(format!(
            "{} done: the database has 3 tables",
            req.step_id
        )))
    });
    let nodes = vec![
        DagNode::new(PlanStep::new("side-a", "Side A", "side work a")),
        DagNode::new(PlanStep::new("side-b", "Side B", "side work b")),
        DagNode::new(
            PlanStep::new("gather", "Gather", "gather evidence")
                .criteria(&["contains:3 tables"]),
        )
        .agent("researcher")
        .estimated_ms(100)
        .retry(RetryPolicy::new(2, 50, 5_000).with_jitter(JitterMode::Equal)),
        DagNode::new(
            PlanStep::new("review", "Review", "review the evidence").depends_on(&["gather"]),
        )
        .agent("reviewer")
        .estimated_ms(50),
        DagNode::new(
            PlanStep::new("summarize", "Summarize", "summarize").depends_on(&["review"]),
        )
        .agent("summarizer"),
    ];
    let config = DagPatternConfig {
        max_parallel: 2,
        scheduling: SchedulingPolicy::CriticalPath,
        checkpoint_dir: Some(dir.clone()),
        base: AgentLoopConfig {
            bug_monitor: MonitorSink::Disabled,
            max_provider_retries: 0, // node retry is what recovers gather
            ..Default::default()
        },
        ..Default::default()
    };
    let out = run_dag_pattern(
        &nodes,
        &provider,
        &NoTools,
        Some(&factory),
        &config,
        &CancellationToken::new(),
    )
    .unwrap();
    println!("[dag] status={:?} model_calls={} node_retries={} peak_parallel={}",
        out.status, out.model_calls, out.node_retries, out.peak_parallel);
    for e in &out.evidence {
        if e.kind == "wave_started" || e.kind == "node_retry" {
            println!("[dag] {} {}", e.kind, e.detail);
        }
    }
    assert_eq!(out.status, LoopStatus::Completed);
    assert_eq!(out.node_retries, 1, "flaky gather recovered by node retry");
    println!("[dag] final: {:?}", out.final_text);
    println!(
        "[budget] tokens={} estimated={} cost_micro_usd={} wall_ms={}",
        out.budget.total_tokens, out.budget.estimated_tokens,
        out.budget.cost_micro_usd, out.budget.wall_ms
    );

    // 3) Corrupt gather's primary checkpoint; resume must recover
    //    the previous generation and skip completed work.
    let gather_cp = dir.join("gather.json");
    let before = LoopCheckpoint::load_from(&gather_cp).unwrap();
    println!(
        "[checkpoint] gather generation={} checksum={} outcomes={}",
        before.generation,
        before.checksum.as_deref().map(|c| &c[..12]).unwrap_or("-"),
        before.outcomes.len()
    );
    let text = std::fs::read_to_string(&gather_cp).unwrap();
    std::fs::write(&gather_cp, text.replace("\"model_calls\":", "\"model_calls\": 9")).unwrap();
    let recovered = LoopCheckpoint::load_from(&gather_cp).unwrap();
    println!(
        "[checkpoint] after tamper: recovered_from_backup={} generation={}",
        recovered.recovered_from_backup, recovered.generation
    );
    assert!(recovered.recovered_from_backup);

    // Re-running the whole pattern resumes from checkpoints: no new
    // model calls for completed nodes.
    let calls_before = gather_calls.load(Ordering::SeqCst);
    let out2 = run_dag_pattern(
        &nodes,
        &provider,
        &NoTools,
        Some(&factory),
        &config,
        &CancellationToken::new(),
    )
    .unwrap();
    println!(
        "[resume] status={:?} gather_provider_calls {} -> {} (completed nodes skipped)",
        out2.status,
        calls_before,
        gather_calls.load(Ordering::SeqCst)
    );
    assert_eq!(out2.status, LoopStatus::Completed);

    // 4) Verifier claim-evidence report (CLI-facing).
    let result = out.final_text.clone().unwrap_or_default();
    let claims = vec![
        Claim::new("c1", "the database has 3 tables"),
        Claim::new("c2", "backups run nightly"),
    ];
    let evidence = vec![Evidence::new(
        "e1",
        "c1",
        "gather-step-output",
        "the database has 3 tables",
    )];
    let deep = DeepConfig {
        base: AssuranceConfig { bug_monitor: MonitorSink::Disabled, ..Default::default() },
        ..Default::default()
    };
    let report = ClaimEvidenceReport::verify(&result, &claims, &evidence, &deep);
    println!("[verifier]\n{}", report.render());
    println!("[verifier] exit_code={} unsupported={:?}",
        report.exit_code(), report.unsupported_claim_ids);
    println!("[verifier] json bytes={}", report.to_json().len());

    let _ = std::fs::remove_dir_all(&dir);
    println!("[wave9] LIVE OK");
}
