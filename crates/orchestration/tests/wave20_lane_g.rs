//! Wave 20 lane G: agent-core fixes + specialist live scenarios.
//! Fixes proven: (1) checkpoint completed outputs are not reused by
//! a different supplied plan with the same node ids; (2) the repair
//! retry never pushes usage past the step/cost budget; (3)
//! team_plan_nodes fails closed at plan time for unavailable tools.
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use unified_orchestration::agent_core::{
    run_goal, Action, ApprovalPolicy, Budget, GoalSpec, PlanNode, RunStatus,
};
use unified_orchestration::monitor::MonitorSink;
use unified_orchestration::specialists::{form_team, team_plan_nodes};

fn temp_root(name: &str) -> (PathBuf, PathBuf, PathBuf) {
    let root = std::env::temp_dir().join(format!("wave20g-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (ws, st) = (root.join("ws"), root.join("state"));
    std::fs::create_dir_all(&ws).unwrap();
    (root, ws, st)
}
fn spec(ws: &PathBuf, st: &PathBuf) -> GoalSpec {
    let mut s = GoalSpec::intake("Implement and test the greeting module", ws, st).unwrap();
    s.bug_monitor = MonitorSink::disabled();
    s.approval = ApprovalPolicy::AutoLocal;
    s
}

#[test]
fn different_plan_same_node_ids_does_not_reuse_checkpoint_outputs() {
    let (_r, ws, st) = temp_root("stale");
    let s = spec(&ws, &st);
    let plan_a = vec![PlanNode::new("write", "Write A", vec![],
        Action::WriteFile { path: "out.txt".into(), content: "A\n".into() })];
    assert_eq!(run_goal(&s, plan_a).unwrap().status, RunStatus::Completed);
    assert_eq!(std::fs::read_to_string(ws.join("out.txt")).unwrap(), "A\n");
    // Same objective/state/node id, different action: must re-run.
    let plan_b = vec![PlanNode::new("write", "Write B", vec![],
        Action::WriteFile { path: "out.txt".into(), content: "B\n".into() })];
    let report = run_goal(&s, plan_b).unwrap();
    assert_eq!(report.status, RunStatus::Completed, "{:?}", report.failed_nodes);
    assert!(report.recovered_nodes.is_empty(), "{:?}", report.recovered_nodes);
    assert_eq!(std::fs::read_to_string(ws.join("out.txt")).unwrap(), "B\n");
}

#[test]
fn retry_never_exceeds_step_budget() {
    let (_r, ws, st) = temp_root("retry-budget");
    let mut s = spec(&ws, &st);
    s.budget = Budget { max_steps: 1, max_wall_secs: 600, max_cost_units: 10_000 };
    // Failing node: without the fix the repair retry spends step 2.
    let plan = vec![PlanNode::new("boom", "Fail", vec![],
        Action::ReadFile { path: "missing.txt".into() })];
    let report = run_goal(&s, plan).unwrap();
    assert!(report.usage.steps <= 1, "steps={}", report.usage.steps);
    assert!(matches!(report.status, RunStatus::Failed | RunStatus::PausedBudget), "{:?}", report.status);
}

#[test]
fn specialist_live_scenarios_execute_end_to_end() {
    // Three live scenarios: code delivery, media production, data
    // analysis. Each forms a team, maps steps to typed local
    // actions, and runs through agent_core on a real workspace.
    for (name, goal) in [
        ("code", "Implement and test a code module with a script"),
        ("media", "Research pumps, write a script and edit a video with voice and subtitles, then test it"),
        ("data", "Analyze sales data, build a report and verify the numbers"),
    ] {
        let (_r, ws, st) = temp_root(name);
        std::fs::write(ws.join("notes.md"), "sales data report module script video\n").unwrap();
        let team = form_team(goal, Budget::default()).unwrap();
        assert!(team.has(unified_orchestration::specialists::SpecialistId::Planner));
        assert!(team.has(unified_orchestration::specialists::SpecialistId::Verifier));
        // Typed local action per step: research reads, verifier
        // verifies, everyone else records a note artifact text.
        let mut actions = BTreeMap::new();
        for step in &team.steps {
            let action = match step.owner {
                unified_orchestration::specialists::SpecialistId::Researcher
                | unified_orchestration::specialists::SpecialistId::Crawler => {
                    Action::Research { query: "sales".into() }
                }
                // Planner does not write files; it summarizes.
                unified_orchestration::specialists::SpecialistId::Planner => {
                    Action::Summarize { instruction: "plan".into() }
                }
                unified_orchestration::specialists::SpecialistId::Verifier
                | unified_orchestration::specialists::SpecialistId::Tester
                // Security is read-only by design: it verifies.
                | unified_orchestration::specialists::SpecialistId::Security => {
                    Action::VerifyText { text: "sales data report".into(),
                        criteria: vec!["contains:sales".into()] }
                }
                // Wave 21: a note is not a deliverable; steps that
                // produce something write a real artifact file.
                _ => Action::WriteFile {
                    path: format!("{}.txt", step.key),
                    content: format!("{} done\n", step.key),
                },
            };
            actions.insert(step.key.clone(), action);
        }
        let nodes = team_plan_nodes(&team, &actions, &BTreeSet::new()).unwrap();
        let s = spec(&ws, &st);
        let report = run_goal(&s, nodes).unwrap();
        assert_eq!(report.status, RunStatus::Completed,
            "{name}: {:?}", report.failed_nodes);
        assert_eq!(report.node_outputs.len(), team.steps.len(), "{name}");
    }
}

#[test]
fn unavailable_specialist_tool_fails_closed_at_plan_time() {
    let team = form_team(
        "Research pumps, write a script and edit a video, then test it",
        Budget::default()).unwrap();
    let mut actions = BTreeMap::new();
    // Telegram send has no live driver in agent core: plan must
    // refuse now, not mid-run.
    actions.insert("script".to_string(), Action::Connector {
        connector: "telegram".into(), request: "send hello".into() });
    // Scripter may be denied or unavailable; either way Err.
    assert!(team_plan_nodes(&team, &actions, &BTreeSet::new()).is_err());
}
