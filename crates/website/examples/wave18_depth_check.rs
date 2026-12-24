//! Wave 18 fixture proof: depth gaps + browser-use integration.
//! No browser launched, no network, no sign-in automated.
//! Run: cargo run -j2 -p unified-website --example wave18_depth_check

use unified_website::browser_use::{
    local_fixture_driver, BrowserDriver, run_browser_use, ApprovalDecision, ApprovalRequest, BrowserAction,
    DenyAllApprover, Expectation, GroundTarget, MouseButton, PlanDecision, RunStatus,
    ScriptedPlanner,
};
use unified_website::depth::{
    browser_use_site_policy, chunk_tool_result, inspect_arena_perception, preflight_dispatch,
    prove_turn_pair, run_model_test_probe, turn_pair_snapshot, ChunkAssembler, PreflightDecision,
    ProbeEvidence, ScriptedProbe,
};
use unified_website::identity::ModelTestClaim;
use unified_website::one_browser::PageState;
use unified_website::traceability::coverage;
use unified_website::WebsiteMonitorEvent;

fn main() {
    // Browser-use fixture run under the wave-18 site policy shape
    // (host allowlist retargeted to the fixture host only).
    let mut policy = browser_use_site_policy("gemma").expect("gemma policy");
    policy.allowed_host_suffixes = vec!["fixture.local".to_string()];
    policy.retry_delay_millis = 0;
    let mut driver = local_fixture_driver();
    let mut planner = ScriptedPlanner::new(vec![
        PlanDecision::act_expecting(
            BrowserAction::Type {
                target: Some(GroundTarget::element("e1")),
                text: "wave18".to_string(),
                clear_first: true,
            },
            Expectation::ElementValue {
                role: Some("searchbox".to_string()),
                name: "Search".to_string(),
                expected: "wave18".to_string(),
            },
        ),
        PlanDecision::act_expecting(
            BrowserAction::Click {
                target: GroundTarget::element("e2"),
                button: MouseButton::Left,
                click_count: 1,
                modifiers: vec![],
            },
            Expectation::TextPresent { text: "Results ready".to_string() },
        ),
        PlanDecision::Done {
            summary: "fixture search verified".to_string(),
            expectation: Some(Expectation::TextPresent { text: "Results ready".to_string() }),
        },
    ]);
    let mut approver = |_request: &ApprovalRequest| ApprovalDecision::Approve;
    let mut monitor: Vec<WebsiteMonitorEvent> = Vec::new();
    let report = run_browser_use(
        &mut driver,
        &mut planner,
        &mut approver,
        &policy,
        "search the local fixture",
        &mut monitor,
    )
    .expect("fixture run");
    assert_eq!(report.status, RunStatus::Completed);

    // Arena stays read-only under browser-use; preflight refuses it.
    let arena_policy = browser_use_site_policy("arena").expect("arena policy");
    assert_eq!(format!("{:?}", arena_policy.approval_mode), "ReadOnly");
    assert!(matches!(
        preflight_dispatch("arena", PageState::Ready, None, 0, 0, 0),
        PreflightDecision::Refuse { .. }
    ));
    assert_eq!(
        preflight_dispatch("gemma", PageState::Ready, None, 0, 0, 0),
        PreflightDecision::Dispatch
    );

    // Depth pieces: chunk/spill round-trip, turn-pair proof,
    // fixture model-test probe, arena inventory shape.
    let (descriptor, chunks) = chunk_tool_result("call-1", &"y".repeat(3_000), 1_000).unwrap();
    let mut assembler = ChunkAssembler::new(descriptor);
    for chunk in &chunks {
        assembler.ack(chunk).unwrap();
    }
    assert_eq!(assembler.finish().unwrap().len(), 3_000);

    let before = turn_pair_snapshot(&["hi"], &["hello"]);
    let after = turn_pair_snapshot(&["hi", "again"], &["hello", "world"]);
    prove_turn_pair(&before, &after, "again", "world").unwrap();

    let mut claim = ModelTestClaim::new("ui2-0123456789abcdef0123456789abcdef").unwrap();
    let mut probe = ScriptedProbe {
        evidence: ProbeEvidence {
            listed_label: Some("Model Alpha".into()),
            selected_label: None,
            answer_text: None,
            followup_text: None,
            tool_marker_text: None,
            coding_steps: 0,
            blocked_code: None,
        },
        calls: 0,
    };
    let outcome = run_model_test_probe(&mut claim, "gemma", "Model Alpha", 0, &mut probe, 1_000)
        .unwrap();
    assert!(outcome.fixture_only && !outcome.live_verified);

    let perception = driver.perceive(false).expect("fixture perception");
    let inventory = inspect_arena_perception(&perception);

    let c = coverage();
    let out = serde_json::json!({
        "scenario": "wave18 depth + browser-use fixture proof (no browser launched, no network)",
        "browser_use_fixture_status": format!("{:?}", report.status),
        "arena_browser_use_mode": format!("{:?}", arena_policy.approval_mode),
        "inventory_dispatch_allowed": inventory.dispatch_allowed,
        "probe_fixture_only": outcome.fixture_only,
        "coverage": {
            "rows": c.rows, "implemented": c.implemented,
            "equivalent_better": c.equivalent_better, "partial": c.partial,
            "missing_code": c.missing_code,
            "code_parity_percent": (c.code_parity_percent * 10.0).round() / 10.0,
        },
        "live_verified": false,
        "blocker": "live guest/login turns still need Ali's one already-open browser; fixture proof is not a live turn",
    });
    println!("{}", serde_json::to_string_pretty(&out).unwrap());
    let _ = DenyAllApprover;
}
