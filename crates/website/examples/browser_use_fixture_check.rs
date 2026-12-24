//! Wave 17+ Browser Use fixture / local-page proof.
//!
//! Executes the full native plan -> act -> observe -> verify loop
//! against a local HTML fixture page (parsed by
//! `fixture_page_from_html`, driven by `FixtureDriver`): type into
//! search, click, verify the revealed result, scroll, drag the
//! slider, press a key, wait, and finish with a verified Done.
//! A second run proves the safety gate: clicking "Pay now" needs
//! human approval, the approver denies, and nothing is dispatched.
//!
//! No browser is launched (one-browser rule), no network request
//! is made, and no sign-in is automated. The real-browser CDP
//! driver attaches only to an existing tab of the already-open
//! browser; that path is compile-proven here and remains
//! live-unproven until run against Ali's open browser.
//!
//! Run: cargo run -j2 -p unified-website --example browser_use_fixture_check

use unified_website::browser_use::{
    local_fixture_driver, run_browser_use, ApprovalDecision, ApprovalRequest, BrowserAction,
    BrowserUsePolicy, DenyAllApprover, Expectation, GroundTarget, MouseButton, PlanDecision,
    Point, RunStatus, ScriptedPlanner,
};
use unified_website::WebsiteMonitorEvent;

fn main() {
    let policy = BrowserUsePolicy {
        retry_delay_millis: 0,
        allowed_host_suffixes: vec!["fixture.local".to_string()],
        ..Default::default()
    };

    // Run 1: complete a goal on the local fixture page.
    // Refs in LOCAL_FIXTURE_HTML order: e1 searchbox, e2 Search
    // button, e3 hidden result, e4 slider, e5 link, e6 Pay now.
    let mut driver = local_fixture_driver();
    let mut planner = ScriptedPlanner::new(vec![
        PlanDecision::act_expecting(
            BrowserAction::Type {
                target: Some(GroundTarget::element("e1")),
                text: "rust browser".to_string(),
                clear_first: true,
            },
            Expectation::ElementValue {
                role: Some("searchbox".to_string()),
                name: "Search".to_string(),
                expected: "rust browser".to_string(),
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
        PlanDecision::act(BrowserAction::Scroll { target: None, delta_x: 0.0, delta_y: 200.0 }),
        PlanDecision::act(BrowserAction::Drag {
            from: GroundTarget::element("e4"),
            to: GroundTarget::Point { point: Point::new(300.0, 12.0) },
            steps: 8,
        }),
        PlanDecision::act(BrowserAction::Key { keys: vec!["Tab".to_string()] }),
        PlanDecision::act(BrowserAction::Wait { millis: 10 }),
        PlanDecision::act(BrowserAction::Screenshot),
        PlanDecision::Done {
            summary: "searched the local fixture shop and verified the result".to_string(),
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
        "search the local fixture shop for rust browser",
        &mut monitor,
    )
    .expect("fixture run");
    assert_eq!(report.status, RunStatus::Completed, "{report:?}");
    assert_eq!(report.steps_executed, 7);
    assert!(
        report.timeline.iter().any(|e| e.code == "VERIFIED"),
        "verify-after-act must be in the timeline"
    );
    let timeline_json = serde_json::to_string(&report.timeline).unwrap();
    assert!(!timeline_json.contains("rust browser"), "typed text must not reach the timeline");
    assert_eq!(monitor.len(), report.timeline.len());
    let action_log = driver.action_log.clone();

    // Run 2: payment click is safety-gated; denial dispatches
    // nothing.
    let mut driver = local_fixture_driver();
    let mut planner = ScriptedPlanner::new(vec![PlanDecision::act(BrowserAction::Click {
        target: GroundTarget::role_name(Some("button"), "Pay now"),
        button: MouseButton::Left,
        click_count: 1,
        modifiers: vec![],
    })]);
    let mut monitor2: Vec<WebsiteMonitorEvent> = Vec::new();
    let denied = run_browser_use(
        &mut driver,
        &mut planner,
        &mut DenyAllApprover,
        &policy,
        "pay for the order",
        &mut monitor2,
    )
    .expect("denied run");
    assert_eq!(denied.status, RunStatus::DeniedByHuman);
    assert!(driver.action_log.is_empty(), "denied payment click must not dispatch");

    let out = serde_json::json!({
        "scenario": "wave17+ browser-use fixture/local-page proof (no browser launched, no network)",
        "run_1": {
            "status": format!("{:?}", report.status),
            "steps_executed": report.steps_executed,
            "final_url": report.final_url,
            "action_log": action_log,
            "timeline_events": report.timeline.len(),
            "monitor_events": monitor.len(),
            "phases": report.timeline.iter().map(|e| e.phase).collect::<Vec<_>>(),
        },
        "run_2_safety_gate": {
            "status": format!("{:?}", denied.status),
            "dispatched_actions": driver.action_log.len(),
        },
        "live_proof": {
            "fixture_local_page": true,
            "real_browser_cdp": false,
            "blocker": "one-browser rule: the CDP driver attaches only to an existing tab of the already-open browser and never launches a second browser; no such browser was attached in this lane, so real-tab proof remains pending on Ali's open browser",
            "live_verified": false,
        },
    });
    println!("{}", serde_json::to_string_pretty(&out).unwrap());
}
