//! Wave 18 agent-core tests (capped): intake/routing, plan DAG,
//! approval pause + recovery, confinement/allowlist fail-closed,
//! scheduling, connector honesty.

use std::path::PathBuf;
use unified_orchestration::agent_core::{
    canonical_plan, connector_catalog, execute_action, plan_levels, route_goal, run_goal,
    run_goal_command, Action, ApprovalPolicy, GoalKind, GoalSpec, PlanNode, RunStatus,
    ScheduleStore, ScheduledGoal,
};
use unified_orchestration::monitor::MonitorSink;

fn temp_root(name: &str) -> (PathBuf, PathBuf, PathBuf) {
    let root = std::env::temp_dir().join(format!("wave18-{name}-{}", std::process::id()));
    let workspace = root.join("ws");
    let state = root.join("state");
    std::fs::create_dir_all(&workspace).unwrap();
    (root, workspace, state)
}

fn spec(workspace: &PathBuf, state: &PathBuf) -> GoalSpec {
    let mut s = GoalSpec::intake(
        "Implement and test the greeting module", workspace, state,
    ).unwrap();
    s.bug_monitor = MonitorSink::disabled();
    s
}

#[test]
fn intake_and_routing_are_honest() {
    let (_r, ws, st) = temp_root("intake");
    assert!(GoalSpec::intake("hi", &ws, &st).is_err());
    assert!(GoalSpec::intake("a valid objective here", ws.join("missing"), &st).is_err());
    let route = route_goal("Fix the code bug and run tests on GitHub");
    assert_eq!(route.kind, GoalKind::Code);
    assert!(route.connectors.contains(&"github".to_string()));
    assert!(route.brain.contains("not used"));
}

#[test]
fn plan_levels_parallel_and_cycle_rejected() {
    let nodes = vec![
        PlanNode::new("a", "A", vec![], Action::Report),
        PlanNode::new("b", "B", vec![], Action::Report),
        PlanNode::new("c", "C", vec!["a".into(), "b".into()], Action::Report),
    ];
    let levels = plan_levels(&nodes).unwrap();
    assert_eq!(levels.len(), 2);
    assert_eq!(levels[0].len(), 2);
    let cyclic = vec![
        PlanNode::new("a", "A", vec!["b".into()], Action::Report),
        PlanNode::new("b", "B", vec!["a".into()], Action::Report),
    ];
    assert!(plan_levels(&cyclic).is_err());
}

#[test]
fn approval_pause_then_recovery_completes() {
    let (_r, ws, st) = temp_root("approval");
    std::fs::write(ws.join("SPEC.md"), "greeting module spec\n").unwrap();
    let mut s = spec(&ws, &st);
    s.acceptance = vec!["contains:wrote out.txt".into()];
    let nodes = |s: &GoalSpec| canonical_plan(s, vec![PlanNode::new(
        "write", "Write output", vec![],
        Action::WriteFile { path: "out.txt".into(), content: "done\n".into() },
    )]);
    let paused = run_goal(&s, nodes(&s)).unwrap();
    assert_eq!(paused.status, RunStatus::PausedForApproval);
    assert!(!ws.join("out.txt").exists());
    s.approved.insert("write".into());
    let done = run_goal(&s, nodes(&s)).unwrap();
    assert_eq!(done.status, RunStatus::Completed, "{:?}", done.failed_nodes);
    assert!(done.recovered_nodes.contains(&"research".to_string()));
    assert_eq!(std::fs::read_to_string(ws.join("out.txt")).unwrap(), "done\n");
    assert!(!done.unproven.is_empty());
}

#[test]
fn confinement_allowlist_and_connectors_fail_closed() {
    let (_r, ws, st) = temp_root("closed");
    let mut s = spec(&ws, &st);
    s.approval = ApprovalPolicy::AutoLocal;
    let outputs = Default::default();
    assert!(execute_action(&s, &Action::WriteFile {
        path: "../escape.txt".into(), content: "x".into(),
    }, &outputs).is_err());
    assert!(execute_action(&s, &Action::RunCommand {
        argv: vec!["rm".into(), "-rf".into(), ".".into()],
    }, &outputs).is_err());
    assert!(execute_action(&s, &Action::RunCommand {
        argv: vec!["git".into(), "push".into()],
    }, &outputs).is_err());
    let err = execute_action(&s, &Action::Connector {
        connector: "github".into(), request: "open a pull request".into(),
    }, &outputs).unwrap_err();
    assert!(err.contains("unavailable"));
    let catalog = connector_catalog();
    assert!(catalog.iter().filter(|c| c.available).count() >= 3);
    assert!(catalog.iter().filter(|c| !c.available).count() >= 3);
}

#[test]
fn schedule_due_and_no_catchup_storm() {
    let (_r, _ws, st) = temp_root("schedule");
    let mut store = ScheduleStore::default();
    store.add(ScheduledGoal {
        id: "daily".into(), objective: "check greeting module".into(),
        every_secs: Some(100), next_due_unix: 0, enabled: true, runs: 0,
    }).unwrap();
    store.add(ScheduledGoal {
        id: "once".into(), objective: "one shot goal".into(),
        every_secs: None, next_due_unix: 0, enabled: true, runs: 0,
    }).unwrap();
    assert_eq!(store.due(50).len(), 2);
    store.mark_ran("daily", 10_000).unwrap();
    store.mark_ran("once", 10_000).unwrap();
    assert!(store.due(10_000).is_empty());
    store.save(&st).unwrap();
    assert_eq!(ScheduleStore::load(&st).unwrap().jobs.len(), 2);
}

#[test]
fn goal_command_adapter_read_only_surfaces() {
    let out = run_goal_command(&["connectors".into(), "--json".into()]);
    assert_eq!(out.exit_code, 0);
    assert!(out.stdout.contains("\"github\""));
    assert_eq!(run_goal_command(&["bogus".into()]).exit_code, 2);
}
