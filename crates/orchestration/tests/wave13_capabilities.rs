//! Wave 13 capability tests (orchestration): DAG sub-workflows and
//! per-node budget caps. See docs/gateway-orchestration-wave13.md.

use unified_orchestration::agent_loop::{
    expand_subworkflows, run_dag_pattern, CancellationToken, DagNode, DagPatternConfig,
    LoopStatus, MockProvider, ModelResponse, NoTools, NodeStatus, PlanStep,
};
use unified_orchestration::hitl::BudgetLimits;
use unified_orchestration::monitor::MonitorSink;

fn step(id: &str, deps: &[&str]) -> PlanStep {
    PlanStep::new(id, id, &format!("do {id}")).depends_on(deps)
}

#[test]
fn subworkflow_expands_namespaces_and_rewires() {
    let nodes = vec![
        DagNode::new(step("prep", &[])),
        DagNode::new(step("build", &["prep"])).subworkflow(vec![
            DagNode::new(step("compile", &[])),
            DagNode::new(step("test", &["compile"])),
            DagNode::new(step("lint", &[])),
        ]),
        DagNode::new(step("ship", &["build"])),
    ];
    let expanded = expand_subworkflows(&nodes).unwrap();
    let ids: Vec<&str> = expanded.iter().map(|n| n.id()).collect();
    assert_eq!(
        ids,
        vec!["prep", "build__compile", "build__test", "build__lint", "ship"]
    );
    let by_id = |id: &str| expanded.iter().find(|n| n.id() == id).unwrap();
    // Entries inherit the container's dependencies.
    assert_eq!(by_id("build__compile").step.depends_on, vec!["prep"]);
    assert_eq!(by_id("build__lint").step.depends_on, vec!["prep"]);
    // Internal deps are namespaced.
    assert_eq!(by_id("build__test").step.depends_on, vec!["build__compile"]);
    // Dependents wait for every exit (test + lint).
    let mut ship_deps = by_id("ship").step.depends_on.clone();
    ship_deps.sort();
    assert_eq!(ship_deps, vec!["build__lint", "build__test"]);
}

#[test]
fn subworkflow_nested_and_container_budget_binds_children() {
    let cap = BudgetLimits { max_tokens: Some(500), ..Default::default() };
    let nodes = vec![DagNode::new(step("outer", &[]))
        .budget(cap)
        .subworkflow(vec![DagNode::new(step("inner", &[])).subworkflow(vec![
            DagNode::new(step("leaf", &[])),
        ])])];
    let expanded = expand_subworkflows(&nodes).unwrap();
    assert_eq!(expanded.len(), 1);
    assert_eq!(expanded[0].id(), "outer__inner__leaf");
    assert_eq!(
        expanded[0].policy.budget.as_ref().unwrap().max_tokens,
        Some(500)
    );
}

#[test]
fn subworkflow_rejects_empty_and_duplicate_expansion() {
    let empty = vec![DagNode::new(step("a", &[])).subworkflow(vec![])];
    assert!(expand_subworkflows(&empty).is_err());
    let dup = vec![
        DagNode::new(step("a", &[])).subworkflow(vec![DagNode::new(step("b", &[]))]),
        DagNode::new(step("a__b", &[])),
    ];
    assert!(expand_subworkflows(&dup).is_err());
}

#[test]
fn subworkflow_runs_end_to_end_with_shared_budget() {
    let provider = MockProvider::from_fn(|req, _| {
        Ok(ModelResponse::text(&format!("done {}", req.step_id)))
    });
    let nodes = vec![
        DagNode::new(step("build", &[])).subworkflow(vec![
            DagNode::new(step("compile", &[])),
            DagNode::new(step("test", &["compile"])),
        ]),
        DagNode::new(step("ship", &["build"])),
    ];
    let config = DagPatternConfig {
        bug_monitor: Some(MonitorSink::Disabled),
        ..Default::default()
    };
    let out = run_dag_pattern(&nodes, &provider, &NoTools, None, &config,
        &CancellationToken::new())
        .unwrap();
    assert_eq!(out.status, LoopStatus::Completed, "{}", out.evidence_text());
    assert_eq!(out.nodes["build__compile"].status, NodeStatus::Completed);
    assert_eq!(out.nodes["build__test"].status, NodeStatus::Completed);
    assert_eq!(out.nodes["ship"].status, NodeStatus::Completed);
    assert_eq!(out.model_calls, 3);
    assert!(out.budget.total_tokens > 0);
}

#[test]
fn per_node_budget_caps_one_node_not_the_graph() {
    // Node "greedy" may make at most 1 model call; it needs a repair
    // round (criteria unmet first), so its own cap stops it while
    // the sibling still completes under the shared budget.
    let provider = MockProvider::from_fn(|req, _| {
        if req.step_id == "greedy" {
            Ok(ModelResponse::text("nope"))
        } else {
            Ok(ModelResponse::text("fine result"))
        }
    });
    let greedy = DagNode::new(
        PlanStep::new("greedy", "greedy", "do greedy").criteria(&["contains:EXPECTED"]),
    )
    .budget(BudgetLimits { max_calls: Some(1), ..Default::default() });
    let nodes = vec![greedy, DagNode::new(step("sibling", &[]))];
    let config = DagPatternConfig {
        max_parallel: 2,
        bug_monitor: Some(MonitorSink::Disabled),
        ..Default::default()
    };
    let out = run_dag_pattern(&nodes, &provider, &NoTools, None, &config,
        &CancellationToken::new())
        .unwrap();
    assert_eq!(out.nodes["sibling"].status, NodeStatus::Completed, "{}", out.evidence_text());
    assert_ne!(out.nodes["greedy"].status, NodeStatus::Completed);
    // Exactly one call was spent on greedy (its cap), one on sibling.
    assert_eq!(provider.call_count(), 2, "{}", out.evidence_text());
}
