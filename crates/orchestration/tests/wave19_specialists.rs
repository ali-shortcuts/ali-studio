//! Wave 19 specialist-agents tests: roster completeness and
//! invariants, tool-access matrix decisions (allow / approval /
//! deny / unavailable), input/output schema validation,
//! decomposition templates, parallel team formation, handoffs,
//! budget allocation, specialist verification, team-to-plan-node
//! conversion against agent_core, and the monitor timeline.

use std::collections::{BTreeMap, BTreeSet};
use unified_orchestration::agent_core::{plan_levels, Action, AgentRole, Budget};
use unified_orchestration::monitor::MonitorSink;
use unified_orchestration::specialists::{
    allocate_budgets, authorize, authorize_action, form_team, form_team_capped, goal_templates,
    roster, roster_json, select_template, specialist, team_plan_nodes, tool_availability,
    tool_for_action, validate_handoff, validate_roster, verify_specialist_output, Access,
    AccessDecision, SpecialistId, TeamTimeline, ToolKind,
};

fn payload(pairs: &[(&str, serde_json::Value)]) -> BTreeMap<String, serde_json::Value> {
    pairs.iter().map(|(k, v)| (k.to_string(), v.clone())).collect()
}

#[test]
fn roster_is_the_full_diverse_set_with_valid_invariants() {
    let all = roster();
    assert_eq!(all.len(), 24);
    let ids: Vec<&str> = all.iter().map(|s| s.id.as_str()).collect();
    for expected in [
        "planner", "researcher", "coder", "scripter", "crawler", "browser", "computer",
        "video-editor", "voice", "subtitle", "designer", "tester", "security", "data", "news",
        "telegram", "gateway", "media", "scanner", "writer", "translator", "analyst",
        "scheduler", "verifier",
    ] {
        assert!(ids.contains(&expected), "missing specialist {expected}");
        assert_eq!(SpecialistId::parse(expected).unwrap().as_str(), expected);
    }
    assert!(SpecialistId::parse("video_editor").is_some());
    assert!(SpecialistId::parse("overlord").is_none());
    let problems = validate_roster();
    assert!(problems.is_empty(), "roster problems: {problems:?}");
    for spec in &all {
        assert!(spec.capabilities.len() >= 4, "{} capabilities", spec.id);
        assert_eq!(spec.tool_access.len(), ToolKind::ALL.len(), "{} matrix", spec.id);
        assert!(!spec.input.fields.is_empty() && !spec.output.required_names().is_empty());
        assert!(!spec.verification.criteria.is_empty());
        assert!(!spec.verification.evidence_fields.is_empty());
        assert_eq!(spec.workflow.steps.len(), 3, "{} workflow", spec.id);
    }
    // Roster JSON is a real catalog surface.
    let json: serde_json::Value = serde_json::from_str(&roster_json()).unwrap();
    assert_eq!(json.as_array().unwrap().len(), 24);
}

#[test]
fn matrix_decisions_allow_approval_deny_unavailable() {
    use SpecialistId as S;
    use ToolKind as T;
    // Allow + available in core.
    assert_eq!(authorize(S::Coder, T::CodeRun, false, false), AccessDecision::Allowed);
    assert_eq!(authorize(S::Researcher, T::FilesRead, false, false), AccessDecision::Allowed);
    // Approval gate: telegram send, browser act, computer act.
    assert!(matches!(
        authorize(S::Telegram, T::TelegramSend, false, true),
        AccessDecision::NeedsApproval { .. }
    ));
    assert!(matches!(
        authorize(S::Browser, T::BrowserAct, false, true),
        AccessDecision::NeedsApproval { .. }
    ));
    assert!(matches!(
        authorize(S::Computer, T::ComputerAct, false, true),
        AccessDecision::NeedsApproval { .. }
    ));
    // Approved but no live driver in core: unavailable, not simulated.
    assert!(matches!(
        authorize(S::Telegram, T::TelegramSend, true, false),
        AccessDecision::Unavailable { .. }
    ));
    assert!(matches!(
        authorize(S::Browser, T::BrowserRead, true, false),
        AccessDecision::Unavailable { .. }
    ));
    // Host provides the section: approved use is allowed.
    assert_eq!(authorize(S::Browser, T::BrowserAct, true, true), AccessDecision::Allowed);
    // Deny is absolute, approval and host cannot lift it.
    assert!(matches!(
        authorize(S::Verifier, T::FilesWrite, true, true),
        AccessDecision::Denied { .. }
    ));
    assert!(matches!(
        authorize(S::Tester, T::FilesWrite, true, true),
        AccessDecision::Denied { .. }
    ));
    assert!(matches!(
        authorize(S::Coder, T::PublishSend, true, true),
        AccessDecision::Denied { .. }
    ));
    // Nobody may publish/send or act externally on Allow.
    for spec in roster() {
        for tool in [T::PublishSend, T::TelegramSend, T::BrowserAct, T::ComputerAct, T::GithubRemote] {
            assert_ne!(spec.access(tool), Access::Allow, "{} {tool:?}", spec.id);
        }
    }
    // Local adapters are honestly available; external lanes are not.
    assert!(tool_availability(T::HttpLocal).0);
    assert!(tool_availability(T::GithubLocal).0);
    assert!(!tool_availability(T::HttpExternal).0);
    assert!(!tool_availability(T::PublishSend).0);
}

#[test]
fn action_authorization_bridges_agent_core() {
    let write = Action::WriteFile { path: "x.txt".into(), content: "hi".into() };
    assert_eq!(tool_for_action(&write), ToolKind::FilesWrite);
    assert!(authorize_action(SpecialistId::Coder, &write, false, false).is_allowed());
    assert!(matches!(
        authorize_action(SpecialistId::Verifier, &write, true, true),
        AccessDecision::Denied { .. }
    ));
    let telegram = Action::Connector { connector: "telegram".into(), request: "send".into() };
    assert_eq!(tool_for_action(&telegram), ToolKind::TelegramSend);
    assert!(matches!(
        authorize_action(SpecialistId::Telegram, &telegram, false, true),
        AccessDecision::NeedsApproval { .. }
    ));
    // Unknown connector maps to the most restricted tool.
    let unknown = Action::Connector { connector: "mystery".into(), request: "go".into() };
    assert_eq!(tool_for_action(&unknown), ToolKind::PublishSend);
    // Core roles: checkers map to validator/verifier, never coder.
    assert_eq!(SpecialistId::Tester.core_role(), AgentRole::Validator);
    assert_eq!(SpecialistId::Verifier.core_role(), AgentRole::Verifier);
    assert_eq!(SpecialistId::Coder.core_role(), AgentRole::Coder);
}

#[test]
fn schemas_validate_required_types_and_unknown_fields() {
    let scripter = specialist(SpecialistId::Scripter);
    let good = payload(&[
        ("script", serde_json::json!("script.md")),
        // Wave 21: a complete title is a required scripter output.
        ("title", serde_json::json!("Kabul Bakery Opening")),
        ("scenes", serde_json::json!(["hook", "body", "close"])),
        ("summary", serde_json::json!("three scenes")),
    ]);
    assert!(scripter.output.validate(&good).is_empty());
    // Missing required, wrong type, escaping artifact, unknown field.
    let bad = payload(&[
        ("script", serde_json::json!("../escape.md")),
        ("scenes", serde_json::json!("not-a-list")),
        ("smuggled", serde_json::json!("x")),
    ]);
    let errors = scripter.output.validate(&bad);
    assert!(errors.iter().any(|e| e.contains("missing required field: summary")), "{errors:?}");
    assert!(errors.iter().any(|e| e.contains("scenes")), "{errors:?}");
    assert!(errors.iter().any(|e| e.contains("script")), "{errors:?}");
    assert!(errors.iter().any(|e| e.contains("unknown field")), "{errors:?}");
    // Absolute and Windows-drive artifacts are refused.
    for path in ["/etc/passwd", "C:/evil.md", "a\\b.md"] {
        let p = payload(&[
            ("script", serde_json::json!(path)),
            ("scenes", serde_json::json!([])),
            ("summary", serde_json::json!("s")),
        ]);
        assert!(!scripter.output.validate(&p).is_empty(), "path {path} must fail");
    }
}

#[test]
fn decomposition_templates_are_valid_dags_with_declared_edges() {
    let templates = goal_templates();
    assert!(templates.len() >= 8);
    for template in &templates {
        assert!(!template.steps.is_empty(), "{}", template.id);
        assert!(!template.acceptance.is_empty(), "{}", template.id);
        // Planner opens, verifier closes, every template.
        assert_eq!(template.steps.first().unwrap().owner, SpecialistId::Planner, "{}", template.id);
        assert_eq!(template.steps.last().unwrap().owner, SpecialistId::Verifier, "{}", template.id);
    }
    assert_eq!(
        select_template("Research a topic, write a script and edit a video, then test it").id,
        "media-production"
    );
    assert_eq!(select_template("Fix the compile bug in this code").id, "code-delivery");
    assert_eq!(select_template("Post the daily news headlines to telegram channel").id, "news-brief");
    assert_eq!(select_template("Do something entirely unspecified please").id, "generic");
    // Media pipeline shape: research -> script -> (voice || subtitles) -> edit -> test.
    let media = select_template("make a video");
    let level_of = |key: &str| {
        let nodes: Vec<_> = media
            .steps
            .iter()
            .map(|s| {
                unified_orchestration::agent_core::PlanNode::new(
                    &s.key,
                    &s.title,
                    s.depends_on.clone(),
                    Action::Report,
                )
            })
            .collect();
        plan_levels(&nodes)
            .unwrap()
            .iter()
            .position(|level| level.iter().any(|k| k == key))
            .unwrap()
    };
    assert!(level_of("research") < level_of("script"));
    assert_eq!(level_of("voice"), level_of("subtitles"), "voice and subtitles are parallel");
    assert!(level_of("subtitles") < level_of("edit"));
    assert!(level_of("edit") < level_of("test"));
    assert!(level_of("thumbnail") < level_of("test"));
}

#[test]
fn team_formation_media_goal_is_parallel_and_honest() {
    let team = form_team(
        "Research solar pumps, write a script, edit a video with voice and subtitles, then test it",
        Budget::default(),
    )
    .unwrap();
    assert_eq!(team.template_id, "media-production");
    for expected in [
        SpecialistId::Planner,
        SpecialistId::Researcher,
        SpecialistId::Scripter,
        SpecialistId::Designer,
        SpecialistId::Voice,
        SpecialistId::Subtitle,
        SpecialistId::VideoEditor,
        SpecialistId::Tester,
        SpecialistId::Verifier,
    ] {
        assert!(team.has(expected), "team missing {expected}: {}", team.summary());
    }
    assert!(team.parallel_width() >= 2, "parallel branches: {:?}", team.levels);
    assert!(!team.handoffs.is_empty());
    assert!(team.handoffs.iter().any(|h| h.from == SpecialistId::Researcher
        && h.to == SpecialistId::Scripter));
    assert!(team.handoffs.iter().any(|h| h.from == SpecialistId::Tester
        && h.to == SpecialistId::Verifier));
    // Budget shares fit inside the total.
    let steps: usize = team.members.iter().map(|m| m.budget.max_steps).sum();
    let cost: u64 = team.members.iter().map(|m| m.budget.max_cost_units).sum();
    assert!(steps <= team.total_budget.max_steps, "{steps}");
    assert!(cost <= team.total_budget.max_cost_units, "{cost}");
    // Blocked tools are stated, e.g. media editing has no core driver.
    assert!(team.unproven.iter().any(|u| u.contains("media-edit")), "{:?}", team.unproven);
    let editor = team.members.iter().find(|m| m.specialist == SpecialistId::VideoEditor).unwrap();
    assert!(editor.blocked_tools.iter().any(|t| t == "media-edit"));
    assert!(editor.approvals_needed.iter().any(|t| t == "media-edit"));
    // Every member has a reason; planner and verifier always present.
    assert!(team.members.iter().all(|m| !m.reason.is_empty()));
}

#[test]
fn team_formation_other_goals_and_rejections() {
    let code = form_team("Implement the greeting function and fix the bug", Budget::default()).unwrap();
    assert_eq!(code.template_id, "code-delivery");
    assert!(code.has(SpecialistId::Coder) && code.has(SpecialistId::Tester));
    assert!(code.has(SpecialistId::Security));
    // Security and docs branch in parallel after implement.
    let level = |key: &str| code.steps.iter().find(|s| s.key == key).unwrap().level;
    assert_eq!(level("security"), level("docs"));
    assert_eq!(level("test"), level("security"));

    let news = form_team("Collect news headlines and post a daily brief to the telegram channel", Budget::default()).unwrap();
    assert!(news.has(SpecialistId::News) && news.has(SpecialistId::Telegram));

    // Extra keyword specialists join as branches within the cap.
    let capped = form_team_capped(
        "Research and write a video script, translate it, design a thumbnail, schedule the post",
        Budget::default(),
        10,
    )
    .unwrap();
    assert!(capped.members.len() <= 10);
    assert!(capped.has(SpecialistId::Planner) && capped.has(SpecialistId::Verifier));

    assert!(form_team("short", Budget::default()).is_err());
    assert!(form_team_capped("a perfectly fine goal here", Budget::default(), 2).is_err());
}

#[test]
fn budget_allocation_proportional_capped_and_fail_closed() {
    let members = [SpecialistId::Planner, SpecialistId::Coder, SpecialistId::Verifier];
    let total = Budget { max_steps: 90, max_wall_secs: 3600, max_cost_units: 9000 };
    let shares = allocate_budgets(&members, total).unwrap();
    assert_eq!(shares.len(), 3);
    let steps: usize = shares.iter().map(|s| s.budget.max_steps).sum();
    let cost: u64 = shares.iter().map(|s| s.budget.max_cost_units).sum();
    assert!(steps <= 90 && cost <= 9000, "{steps} {cost}");
    // Coder (weight 20) gets more than planner (weight 10).
    let coder = shares.iter().find(|s| s.specialist == SpecialistId::Coder).unwrap();
    let planner = shares.iter().find(|s| s.specialist == SpecialistId::Planner).unwrap();
    assert!(coder.budget.max_cost_units > planner.budget.max_cost_units);
    // Wall time is capped per profile, not summed.
    assert!(shares.iter().all(|s| s.budget.max_wall_secs <= 3600));
    assert!(planner.budget.max_wall_secs <= 600);
    // Fail closed: empty, duplicate, starving totals.
    assert!(allocate_budgets(&[], total).is_err());
    assert!(allocate_budgets(&[SpecialistId::Coder, SpecialistId::Coder], total).is_err());
    assert!(allocate_budgets(
        &members,
        Budget { max_steps: 2, max_wall_secs: 60, max_cost_units: 2 }
    )
    .is_err());
}

#[test]
fn handoffs_require_declared_edge_schema_and_no_secrets() {
    // Researcher -> scripter with receiver inputs + sender output.
    let good = payload(&[
        ("objective", serde_json::json!("script about solar pumps")),
        ("findings", serde_json::json!("pumps cut diesel cost")),
        ("citations", serde_json::json!(["notes.md:1"])),
    ]);
    let verdict = validate_handoff(SpecialistId::Researcher, SpecialistId::Scripter, &good);
    assert!(verdict.accepted, "{:?}", verdict.problems);
    // Undeclared edge: verifier hands only to planner.
    let bad_edge = validate_handoff(SpecialistId::Verifier, SpecialistId::Coder, &good);
    assert!(!bad_edge.accepted);
    assert!(bad_edge.problems.iter().any(|p| p.contains("may not hand off")));
    // Missing receiver input (scripter needs objective).
    let missing = payload(&[("findings", serde_json::json!("x"))]);
    let verdict = validate_handoff(SpecialistId::Researcher, SpecialistId::Scripter, &missing);
    assert!(!verdict.accepted);
    assert!(verdict.problems.iter().any(|p| p.contains("objective")));
    // Undeclared field is refused.
    let mut smuggled = good.clone();
    smuggled.insert("backdoor".into(), serde_json::json!(true));
    assert!(!validate_handoff(SpecialistId::Researcher, SpecialistId::Scripter, &smuggled).accepted);
    // Self handoff refused.
    assert!(!validate_handoff(SpecialistId::Coder, SpecialistId::Coder, &good).accepted);
}

#[test]
fn specialist_verification_needs_schema_and_evidence() {
    let good = payload(&[
        ("changed_files", serde_json::json!(["greeting.rs"])),
        ("test_output", serde_json::json!("2 passed")),
        ("summary", serde_json::json!("implemented greet")),
    ]);
    let verdict = verify_specialist_output(SpecialistId::Coder, &good);
    assert!(verdict.passed, "{verdict:?}");
    assert!(verdict.evidence.iter().all(|e| e.passed));
    // Claim without evidence: empty test output never passes.
    let claim = payload(&[
        ("changed_files", serde_json::json!(["greeting.rs"])),
        ("test_output", serde_json::json!("")),
        ("summary", serde_json::json!("trust me")),
    ]);
    let verdict = verify_specialist_output(SpecialistId::Coder, &claim);
    assert!(!verdict.passed);
    assert!(verdict.missing_evidence.iter().any(|f| f == "test_output"));
    // Missing required field fails schema and criteria.
    let empty = payload(&[]);
    let verdict = verify_specialist_output(SpecialistId::Verifier, &empty);
    assert!(!verdict.passed && !verdict.schema_errors.is_empty());
    // Explicitly empty failures is evidence; empty citations is not.
    let tester = payload(&[
        ("verdict", serde_json::json!(true)),
        ("test_output", serde_json::json!("3 passed")),
        ("failures", serde_json::json!([])),
    ]);
    assert!(verify_specialist_output(SpecialistId::Tester, &tester).passed);
    let researcher = payload(&[
        ("findings", serde_json::json!("trust me")),
        ("citations", serde_json::json!([])),
    ]);
    let verdict = verify_specialist_output(SpecialistId::Researcher, &researcher);
    assert!(!verdict.passed && verdict.missing_evidence.iter().any(|f| f == "citations"));
    // Independent checkers are marked independent.
    assert!(specialist(SpecialistId::Verifier).verification.independent);
    assert!(specialist(SpecialistId::Tester).verification.independent);
    assert!(!specialist(SpecialistId::Coder).verification.independent);
}

#[test]
fn team_plan_nodes_check_matrix_before_execution() {
    let team = form_team("Research pumps, write a script and edit a video, then test it", Budget::default()).unwrap();
    let mut actions = BTreeMap::new();
    actions.insert(
        "research".to_string(),
        Action::Research { query: "solar pumps".into() },
    );
    actions.insert(
        "script".to_string(),
        Action::WriteFile { path: "script.md".into(), content: "scene 1".into() },
    );
    let nodes = team_plan_nodes(&team, &actions, &BTreeSet::new()).unwrap();
    assert_eq!(nodes.len(), team.steps.len());
    assert!(plan_levels(&nodes).is_ok());
    let script = nodes.iter().find(|n| n.id == "script").unwrap();
    assert_eq!(script.role(), AgentRole::Coder); // scripter executes as coder role
    // A denied action for the step owner fails before execution:
    // the tester step may not write files.
    let mut denied = BTreeMap::new();
    denied.insert(
        "test".to_string(),
        Action::WriteFile { path: "verdict.txt".into(), content: "pass".into() },
    );
    let err = team_plan_nodes(&team, &denied, &BTreeSet::new()).unwrap_err();
    assert!(err.contains("tester"), "{err}");
}

#[test]
fn team_timeline_orders_levels_handoffs_and_monitor() {
    let team = form_team("Research pumps, write a script and edit a video, then test it", Budget::default()).unwrap();
    let mut timeline = TeamTimeline::from_team(&team);
    assert_eq!(timeline.events.first().unwrap().phase, "team-formed");
    assert!(timeline.events.iter().any(|e| e.phase == "team-level" && e.outcome == "parallel"));
    assert!(timeline.events.iter().any(|e| e.phase == "handoff-planned"));
    let verdict = validate_handoff(
        SpecialistId::Researcher,
        SpecialistId::Scripter,
        &payload(&[
            ("objective", serde_json::json!("script")),
            ("findings", serde_json::json!("facts")),
        ]),
    );
    timeline.record_handoff(&verdict);
    let verification = verify_specialist_output(
        SpecialistId::Scripter,
        &payload(&[
            ("script", serde_json::json!("script.md")),
            ("title", serde_json::json!("Solar Pumps")),
            ("scenes", serde_json::json!(["hook"])),
            ("summary", serde_json::json!("one scene")),
        ]),
    );
    timeline.record_verification(&verification);
    // Sequence strictly increases by one.
    for (i, event) in timeline.events.iter().enumerate() {
        assert_eq!(event.seq, i + 1);
    }
    let rendered = timeline.render();
    assert!(rendered.contains("team-formed") && rendered.contains("handoff"));
    // Monitor emission to a temp file does not panic and writes.
    let dir = std::env::temp_dir().join(format!("wave19-specialists-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("bugs.jsonl");
    timeline.emit_monitor(&MonitorSink::to_file(&path), &team);
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("specialist-team-formed"), "{text}");
    assert!(text.contains("specialist-handoff"), "{text}");
    let _ = std::fs::remove_dir_all(&dir);
}
