//! Wave 18 live proof: agent core 0-to-100 on a real temp
//! workspace - goal intake, cited local research, plan DAG,
//! approval pause, parallel file writes, real `rustc --test`
//! execution, acceptance verification, checkpoint recovery,
//! scheduling, memory recall, monitor timeline, proven/unproven
//! report. No model call; the deterministic router is labelled.
//!
//! Run: `cargo run -p unified-orchestration --example wave18_live`

use std::path::PathBuf;
use unified_orchestration::agent_core::{
    canonical_plan, connector_catalog, recall_prior_runs, run_goal, Action,
    GoalSpec, PlanNode, RunStatus, ScheduleStore, ScheduledGoal,
};
use unified_orchestration::monitor::MonitorSink;

fn main() {
    let root = std::env::temp_dir().join(format!("wave18-agent-core-{}", std::process::id()));
    let workspace = root.join("workspace");
    let state = root.join("state");
    std::fs::create_dir_all(&workspace).unwrap();
    std::fs::write(
        workspace.join("SPEC.md"),
        "Greeting module spec: greet(name) returns Hello, <name>! and shout uppercases it.\n",
    )
    .unwrap();

    let objective = "Implement and test the greeting module from SPEC.md";
    let mut spec = GoalSpec::intake(objective, &workspace, &state).unwrap();
    spec.acceptance = vec!["contains:exit=0".into(), "contains:wrote greeting.rs".into()];
    spec.bug_monitor = MonitorSink::to_file(state.join("bugs.jsonl"));
    // Default policy: RequireApproval.

    let implementation = vec![
        PlanNode::new("write-lib", "Write greeting module", vec![], Action::WriteFile {
            path: "greeting.rs".into(),
            content: "pub fn greet(name: &str) -> String { format!(\"Hello, {name}!\") }\n\
                      pub fn shout(name: &str) -> String { greet(name).to_uppercase() }\n".into(),
        }),
        PlanNode::new("write-test", "Write greeting tests", vec![], Action::WriteFile {
            path: "greeting_test.rs".into(),
            content: "include!(\"greeting.rs\");\n\
                      #[test] fn greets() { assert_eq!(greet(\"Ali\"), \"Hello, Ali!\"); }\n\
                      #[test] fn shouts() { assert_eq!(shout(\"Ali\"), \"HELLO, ALI!\"); }\n".into(),
        }),
        PlanNode::new(
            "test", "Compile and run tests",
            vec!["write-lib".into(), "write-test".into()],
            Action::RunCommand { argv: vec![
                "rustc".into(), "--edition=2021".into(), "--test".into(),
                "greeting_test.rs".into(), "-o".into(), "greeting_test_bin".into(),
                // chained below via second node; rustc only compiles here
            ]},
        ),
        PlanNode::new(
            "run-tests", "Execute test binary", vec!["test".into()],
            Action::RunCommand { argv: vec!["./greeting_test_bin".into()] },
        ),
    ];
    // Phase 1: approval gate pauses before any write.
    let paused = run_goal(&spec, canonical_plan(&spec, implementation.clone())).unwrap();
    println!("{}", paused.summary());
    assert_eq!(paused.status, RunStatus::PausedForApproval);
    assert!(paused.pending_approvals.contains(&"write-lib".to_string()));
    assert!(!workspace.join("greeting.rs").exists(), "no write before approval");
    assert!(paused.node_outputs.contains_key("research"), "research ran read-only");
    println!("research output:\n{}", paused.node_outputs["research"]);
    assert!(paused.node_outputs["research"].contains("SPEC.md:1"));

    // Phase 2: approve the side-effect nodes; resume recovers
    // research from checkpoint and completes 0-to-100.
    spec.approved = ["write-lib", "write-test", "test", "run-tests"]
        .iter().map(|s| s.to_string()).collect();
    let done = run_goal(&spec, canonical_plan(&spec, implementation)).unwrap();
    println!("{}", done.summary());
    assert_eq!(done.status, RunStatus::Completed, "failed: {:?}", done.failed_nodes);
    assert!(done.recovered_nodes.contains(&"research".to_string()));
    assert!(done.peak_parallel >= 2, "parallel subagents: {}", done.peak_parallel);
    assert!(workspace.join("greeting.rs").exists());
    println!("test output:\n{}", done.node_outputs["run-tests"]);
    assert!(done.node_outputs["run-tests"].contains("2 passed"));

    // Scheduling + memory + connectors.
    let mut store = ScheduleStore::load(&state).unwrap();
    store.add(ScheduledGoal {
        id: "nightly-greeting-check".into(),
        objective: objective.into(),
        every_secs: Some(86_400),
        next_due_unix: 1_000,
        enabled: true,
        runs: 0,
    }).unwrap();
    store.save(&state).unwrap();
    assert_eq!(ScheduleStore::load(&state).unwrap().due(2_000),
               vec!["nightly-greeting-check".to_string()]);
    assert!(!recall_prior_runs(&state, "greeting module").is_empty());
    let catalog = connector_catalog();
    assert!(catalog.iter().any(|c| c.id == "files" && c.available));
    assert!(catalog.iter().any(|c| c.id == "github" && !c.available));

    println!("timeline:");
    for event in &done.timeline {
        println!("  {:>2} {} {:?} {} {}", event.seq, event.phase, event.node,
                 event.outcome, event.detail);
    }
    println!("proven:");
    for claim in &done.proven { println!("  - {claim}"); }
    println!("unproven:");
    for claim in &done.unproven { println!("  - {claim}"); }
    let bugs = std::fs::read_to_string(state.join("bugs.jsonl")).unwrap_or_default();
    println!("monitor events recorded: {}", bugs.lines().count());
    assert!(bugs.contains("agent-core-run"));
    println!("wave18_live: agent core 0-to-100 proof passed (workspace {})",
             PathBuf::from(&workspace).display());
    let _ = std::fs::remove_dir_all(&root);
}
