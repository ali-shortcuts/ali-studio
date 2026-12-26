//! Wave 21 agent lane: P0 code-goal false completion, monitor
//! honesty, and video brief quality. Discovery ground truth:
//! "Fix the bug in calc.py so add returns the sum and the test
//! passes" completed on research/verify/report with the bug and
//! failing test untouched; video title was a truncated fragment
//! with generic script and no music.

use std::path::PathBuf;
use unified_orchestration::agent_core::{
    canonical_plan, decompose_goal, decompose_with_brain, is_code_mutation_objective,
    is_concrete_code_objective, run_freeform_goal, run_goal, video_brief, video_title,
    Action, ApprovalPolicy, ClosureBrain, GoalSpec, PlanNode, RunStatus,
};
use unified_orchestration::monitor::MonitorSink;
use unified_orchestration::specialists::{goal_templates, select_template};

const OBJECTIVE: &str =
    "Fix the bug in calc.py so add returns the sum and the test passes";

fn temp_root(name: &str) -> (PathBuf, PathBuf, PathBuf) {
    let root = std::env::temp_dir().join(format!("wave21-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (ws, st) = (root.join("ws"), root.join("state"));
    std::fs::create_dir_all(&ws).unwrap();
    std::fs::write(ws.join("calc.py"), "def add(a, b):\n    return a-b\n").unwrap();
    std::fs::write(
        ws.join("test_calc.py"),
        "from calc import add\nassert add(2, 3) == 5, add(2, 3)\nprint('ok')\n",
    ).unwrap();
    (root, ws, st)
}

fn spec(ws: &PathBuf, st: &PathBuf) -> GoalSpec {
    let mut s = GoalSpec::intake(OBJECTIVE, ws, st).unwrap();
    s.bug_monitor = MonitorSink::disabled();
    s.approval = ApprovalPolicy::AutoLocal;
    s
}

#[test]
fn canonical_code_plan_includes_edit_and_test_and_really_fixes() {
    assert!(is_code_mutation_objective(OBJECTIVE));
    assert!(is_concrete_code_objective(OBJECTIVE));
    let (_r, ws, st) = temp_root("fix");
    let s = spec(&ws, &st);
    let plan = canonical_plan(&s, vec![]);
    let ids: Vec<&str> = plan.iter().map(|n| n.id.as_str()).collect();
    assert_eq!(ids, ["research", "edit_code", "test_code", "verify", "report"],
        "code plan must include edit+test verify: {ids:?}");
    let test_node = plan.iter().find(|n| n.id == "test_code").unwrap();
    assert!(matches!(&test_node.action, Action::RunCommand { argv }
        if argv == &vec!["python3".to_string(), "test_calc.py".to_string()]),
        "detected test command: {:?}", test_node.action);

    let report = run_goal(&s, plan).unwrap();
    assert_eq!(report.status, RunStatus::Completed, "{:?}", report.failed_nodes);
    assert_eq!(std::fs::read_to_string(ws.join("calc.py")).unwrap(),
        "def add(a, b):\n    return a+b\n", "real diff on disk");
    assert!(report.artifacts.iter().any(|a| a.path == "calc.py" && a.bytes > 0));
    assert!(report.node_outputs["test_code"].starts_with("exit=0"),
        "{}", report.node_outputs["test_code"]);
    assert!(report.node_outputs["edit_code"].contains("changed=true"));
    assert!(report.node_outputs["edit_code"].contains("diff_lines=1"));
    assert!(!report.acceptance_evidence.is_empty());
    assert!(report.acceptance_evidence.iter().all(|e| e.passed),
        "{:?}", report.acceptance_evidence);
    for criterion in ["executable_node_ran", "code_edit_diff",
                      "code_test_pass", "artifacts_present"] {
        assert!(report.acceptance_evidence.iter()
            .any(|e| e.criterion == criterion && e.passed),
            "missing passed {criterion}: {:?}", report.acceptance_evidence);
    }
    assert!(report.proven.iter().any(|p| p.contains("acceptance verification passed")));
}

#[test]
fn research_only_plan_cannot_false_complete_code_goal() {
    let (root, ws, st) = temp_root("false");
    let mut s = spec(&ws, &st);
    let bugs = root.join("bugs.jsonl");
    s.bug_monitor = MonitorSink::to_file(&bugs);
    // The exact wave20 plan shape that false-completed.
    let plan = vec![
        PlanNode::new("research", "Research", vec![],
            Action::Research { query: OBJECTIVE.into() }),
        PlanNode::new("verify", "Verify", vec!["research".into()],
            Action::VerifyText { text: String::new(),
                criteria: vec!["non_empty".into()] }),
        PlanNode::new("report", "Report", vec!["verify".into()], Action::Report),
    ];
    let report = run_goal(&s, plan).unwrap();
    assert_eq!(report.status, RunStatus::VerificationFailed,
        "{:?}", report.failed_nodes);
    assert!(std::fs::read_to_string(ws.join("calc.py")).unwrap().contains("a-b"),
        "bug untouched and honestly reported");
    assert!(report.artifacts.is_empty());
    assert!(report.acceptance_evidence.iter()
        .any(|e| e.criterion == "code_edit_diff" && !e.passed));
    assert!(report.acceptance_evidence.iter()
        .any(|e| e.criterion == "code_test_pass" && !e.passed));
    assert!(!report.proven.iter().any(|p| p.contains("acceptance verification passed")),
        "proven must not claim acceptance: {:?}", report.proven);
    assert!(report.unproven.iter().any(|u| u.contains("false-completion guard")));
    assert!(report.timeline.iter()
        .any(|e| e.outcome == "false_completion_blocked"));
    assert!(report.next_manual_step.as_deref().unwrap()
        .contains("edit_code/test_code"));
    // Monitor records the block as a failure with a cause, not ok.
    let monitor = std::fs::read_to_string(&bugs).unwrap();
    assert!(monitor.contains("AGENT_CORE_FALSE_COMPLETION_BLOCKED"),
        "monitor: {monitor}");
}

#[test]
fn unfixable_code_goal_fails_honestly_never_completes() {
    let (_r, ws, st) = temp_root("unfixable");
    std::fs::write(ws.join("calc.py"),
        "def add(a, b):\n    return a * b * a\n").unwrap();
    let s = spec(&ws, &st);
    let report = run_goal(&s, canonical_plan(&s, vec![])).unwrap();
    assert_ne!(report.status, RunStatus::Completed,
        "must fail honestly: {:?}", report.failed_nodes);
    assert!(report.acceptance_evidence.iter()
        .any(|e| e.criterion == "code_edit_diff" && !e.passed),
        "{:?}", report.acceptance_evidence);
    assert!(!report.proven.iter().any(|p| p.contains("acceptance verification passed")));
}

#[test]
fn code_goal_pauses_for_edit_test_approval() {
    let (_r, ws, st) = temp_root("approval");
    let mut s = GoalSpec::intake(OBJECTIVE, &ws, &st).unwrap();
    s.bug_monitor = MonitorSink::disabled();
    // Default RequireApproval, nothing approved.
    let report = run_goal(&s, canonical_plan(&s, vec![])).unwrap();
    assert_eq!(report.status, RunStatus::PausedForApproval);
    assert!(report.pending_approvals.iter().any(|id| id == "edit_code"),
        "{:?}", report.pending_approvals);
    assert!(std::fs::read_to_string(ws.join("calc.py")).unwrap().contains("a-b"));
}

#[test]
fn freeform_and_brain_plans_include_test_node() {
    let d = decompose_goal(OBJECTIVE, &[]);
    assert!(d.nodes.iter().any(|n| n.id == "test_code"),
        "{:?}", d.nodes.iter().map(|n| &n.id).collect::<Vec<_>>());
    // Free-form execution also really fixes + tests.
    let (_r, ws, st) = temp_root("freeform");
    let s = spec(&ws, &st);
    let report = run_freeform_goal(&s, None).unwrap();
    assert_eq!(report.status, RunStatus::Completed, "{:?}", report.failed_nodes);
    assert!(std::fs::read_to_string(ws.join("calc.py")).unwrap().contains("a+b"));

    // A brain plan with only research is completed with edit+test.
    let brain = ClosureBrain {
        name: "thin-brain".into(),
        decompose_fn: |_o: &str, _c: &[String]| Ok(vec![
            PlanNode::new("research", "Research", vec![],
                Action::Research { query: "calc".into() }),
        ]),
    };
    let d = decompose_with_brain(OBJECTIVE, &[], Some(&brain));
    let ids: Vec<&str> = d.nodes.iter().map(|n| n.id.as_str()).collect();
    assert!(ids.contains(&"edit_code") && ids.contains(&"test_code"),
        "brain plan completed: {ids:?}");
}

#[test]
fn video_brief_title_script_music_quality() {
    let objective = "Make a 15 second vertical video ad for a Kabul bakery opening";
    assert_eq!(video_title(objective), "Kabul Bakery Opening");
    let brief = video_brief(objective);
    assert_eq!(brief.title, "Kabul Bakery Opening");
    assert!(!brief.title.ends_with(" a"), "no dangling fragment title");
    assert!(brief.script_lines.len() >= 5, "{:?}", brief.script_lines);
    assert!(brief.script_lines[0].contains("hook"));
    assert!(brief.script_lines.iter().all(|l| l.len() > 20));
    assert_eq!(brief.music_mood, "warm acoustic");
    assert_eq!(brief.music_tempo_bpm, 92);
    assert!(brief.music_direction.contains("ducked"));
    assert!(brief.music_direction.contains("royalty-free"));
    let block = brief.to_instruction_block();
    assert!(block.contains("Kabul Bakery Opening"));
    assert!(block.contains("music:"));

    // Canonical video plan carries the brief, not only the objective.
    let (_r, ws, st) = temp_root("video");
    let mut s = GoalSpec::intake(objective, &ws, &st).unwrap();
    s.bug_monitor = MonitorSink::disabled();
    s.approval = ApprovalPolicy::AutoLocal;
    let plan = canonical_plan(&s, vec![]);
    let produce = plan.iter().find(|n| n.id == "produce_video")
        .expect("produce_video node");
    match &produce.action {
        Action::Task { instruction } => {
            assert!(instruction.contains("Kabul Bakery Opening"), "{instruction}");
            assert!(instruction.contains("warm acoustic"), "{instruction}");
        }
        other => panic!("produce_video must be a task: {other:?}"),
    }
    // A note-only video plan cannot complete without a video artifact.
    let note_plan = vec![PlanNode::new("produce_video", "Produce", vec![],
        Action::Note { text: "video done (claimed)".into() })];
    let report = run_goal(&s, note_plan).unwrap();
    assert_eq!(report.status, RunStatus::VerificationFailed);
    assert!(report.acceptance_evidence.iter()
        .any(|e| e.criterion == "video_artifact" && !e.passed));
}

#[test]
fn media_template_has_title_and_music_steps() {
    let media = select_template("make a video about a bakery");
    let keys: Vec<&str> = media.steps.iter().map(|s| s.key.as_str()).collect();
    assert!(keys.contains(&"title") && keys.contains(&"music"), "{keys:?}");
    let edit = media.steps.iter().find(|s| s.key == "edit").unwrap();
    assert!(edit.depends_on.iter().any(|d| d == "music"));
    assert!(media.acceptance.iter().any(|a| a == "contains:title"));
    assert!(media.acceptance.iter().any(|a| a == "contains:music"));
    assert!(goal_templates().iter().all(|t| !t.acceptance.is_empty()));
}
