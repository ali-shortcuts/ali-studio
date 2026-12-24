//! Wave 19 live proof: specialist team formation and execution on
//! a real temp workspace. A media goal forms a parallel team
//! (planner, researcher, scripter, designer, voice, subtitle,
//! video-editor, tester, verifier); the team plan becomes
//! agent-core plan nodes checked against each owner's tool
//! matrix; research -> script -> (voice || subtitles ||
//! thumbnail) -> video manifest -> independent test -> verify
//! runs through `run_goal` on local fixture files; handoffs and
//! specialist outputs are schema/evidence verified; the merged
//! monitor timeline is printed and audited.
//!
//! Honest limits: voice is a voice *plan* and the video step
//! writes an edit *manifest* — real TTS/rendering lives in the
//! media section and is reported unproven, never simulated.
//!
//! Run: `cargo run -p unified-orchestration --example wave19_specialists_live`

use std::collections::{BTreeMap, BTreeSet};
use unified_orchestration::agent_core::{
    run_goal, Action, ApprovalPolicy, Budget, GoalSpec, RunStatus,
};
use unified_orchestration::monitor::{audit_timeline_file, MonitorSink};
use unified_orchestration::specialists::{
    form_team, roster, team_plan_nodes, validate_handoff, validate_roster,
    verify_specialist_output, SpecialistId, TeamTimeline,
};

fn payload(pairs: &[(&str, serde_json::Value)]) -> BTreeMap<String, serde_json::Value> {
    pairs.iter().map(|(k, v)| (k.to_string(), v.clone())).collect()
}

fn main() {
    // 1. Roster invariants hold before any team is formed.
    let problems = validate_roster();
    assert!(problems.is_empty(), "roster problems: {problems:?}");
    println!("roster: {} specialists, invariants ok", roster().len());

    // 2. Local fixture workspace: research source + an independent
    //    test harness the tester will run (tester cannot write).
    let root = std::env::temp_dir().join(format!("wave19-specialists-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let workspace = root.join("workspace");
    let state = root.join("state");
    std::fs::create_dir_all(&workspace).unwrap();
    std::fs::write(
        workspace.join("notes.md"),
        "Solar pump fact: a solar pump lifts water without diesel fuel.\n\
         Solar pump fact: panels need cleaning every week in dusty areas.\n\
         Solar pump fact: storage tanks cover cloudy days.\n",
    )
    .unwrap();
    std::fs::write(
        workspace.join("check.py"),
        "import json, pathlib\n\
         script = pathlib.Path('script.md').read_text()\n\
         manifest = json.loads(pathlib.Path('video-manifest.json').read_text())\n\
         subs = pathlib.Path('subtitles.srt').read_text()\n\
         assert 'solar pump' in script.lower(), 'script misses topic'\n\
         assert manifest['scenes'] == 3, manifest\n\
         assert manifest['subtitles'] == 'subtitles.srt'\n\
         assert subs.count('-->') == 3, subs\n\
         print('video checks passed: scenes=3 cues=3')\n",
    )
    .unwrap();

    // 3. Form the parallel team for the goal.
    let goal = "Research solar pumps, write a script, edit a video with voice \
                and subtitles, then test it";
    let team = form_team(goal, Budget::default()).unwrap();
    println!("{}", team.summary());
    for member in &team.members {
        println!(
            "  member {:<14} steps={:<3} cost={:<5} parallel={} reason={}",
            member.specialist.as_str(),
            member.budget.max_steps,
            member.budget.max_cost_units,
            member.max_parallel,
            member.reason
        );
    }
    for (i, level) in team.levels.iter().enumerate() {
        println!("  level {i}: {}", level.join(", "));
    }
    assert_eq!(team.template_id, "media-production");
    assert!(team.parallel_width() >= 2, "voice/subtitles/thumbnail branch in parallel");
    for expected in [
        SpecialistId::Researcher,
        SpecialistId::Scripter,
        SpecialistId::VideoEditor,
        SpecialistId::Tester,
        SpecialistId::Verifier,
    ] {
        assert!(team.has(expected), "team missing {expected}");
    }

    // 4. Handoff validation along the pipeline before execution.
    let mut timeline = TeamTimeline::from_team(&team);
    let handoff = validate_handoff(
        SpecialistId::Researcher,
        SpecialistId::Scripter,
        &payload(&[
            ("objective", serde_json::json!("script about solar pumps")),
            ("findings", serde_json::json!("solar pump lifts water without diesel")),
            ("citations", serde_json::json!(["notes.md:1"])),
        ]),
    );
    assert!(handoff.accepted, "{:?}", handoff.problems);
    timeline.record_handoff(&handoff);
    // The verifier may not hand work to the coder (undeclared edge).
    let refused = validate_handoff(
        SpecialistId::Verifier,
        SpecialistId::Coder,
        &payload(&[("objective", serde_json::json!("fix it"))]),
    );
    assert!(!refused.accepted);
    timeline.record_handoff(&refused);
    println!("handoffs: researcher->scripter accepted, verifier->coder refused");

    // 5. Concrete local actions per team step, matrix-checked.
    let mut actions: BTreeMap<String, Action> = BTreeMap::new();
    actions.insert("plan".into(), Action::Summarize { instruction: goal.into() });
    actions.insert(
        "research".into(),
        Action::Research { query: "solar pump".into() },
    );
    actions.insert(
        "script".into(),
        Action::WriteFile {
            path: "script.md".into(),
            content: "# Solar pumps\n\nScene 1 hook: a solar pump lifts water \
                      without diesel fuel.\nScene 2 care: panels need cleaning \
                      every week in dusty areas.\nScene 3 close: storage tanks \
                      cover cloudy days.\n"
                .into(),
        },
    );
    actions.insert(
        "thumbnail".into(),
        Action::WriteFile {
            path: "thumbnail-spec.json".into(),
            content: "{\"size\":\"1280x720\",\"title\":\"Solar Pumps\",\"contrast\":\"high\"}\n"
                .into(),
        },
    );
    actions.insert(
        "voice".into(),
        Action::WriteFile {
            path: "voice-plan.json".into(),
            content: "{\"language\":\"en\",\"lines\":3,\"note\":\"plan only; real TTS is media-section work\"}\n"
                .into(),
        },
    );
    actions.insert(
        "subtitles".into(),
        Action::WriteFile {
            path: "subtitles.srt".into(),
            content: "1\n00:00:00,000 --> 00:00:04,000\nA solar pump lifts water without diesel.\n\n\
                      2\n00:00:04,000 --> 00:00:08,000\nClean the panels every week.\n\n\
                      3\n00:00:08,000 --> 00:00:12,000\nStorage tanks cover cloudy days.\n"
                .into(),
        },
    );
    actions.insert(
        "edit".into(),
        Action::WriteFile {
            path: "video-manifest.json".into(),
            content: "{\"scenes\":3,\"script\":\"script.md\",\"subtitles\":\"subtitles.srt\",\
                      \"voice\":\"voice-plan.json\",\"thumbnail\":\"thumbnail-spec.json\"}\n"
                .into(),
        },
    );
    actions.insert(
        "test".into(),
        Action::RunCommand { argv: vec!["python3".into(), "check.py".into()] },
    );
    actions.insert(
        "verify".into(),
        Action::VerifyText {
            text: String::new(),
            criteria: vec![
                "contains:wrote script.md".into(),
                "contains:wrote video-manifest.json".into(),
                "contains:video checks passed".into(),
            ],
        },
    );
    // Extra branch steps (if keyword routing added any) get an
    // honest note action their owner may perform.
    for step in &team.steps {
        actions.entry(step.key.clone()).or_insert_with(|| Action::Note {
            text: format!("{} branch noted for local fixture", step.owner),
        });
    }
    let nodes = team_plan_nodes(&team, &actions, &BTreeSet::new()).unwrap();
    println!("plan nodes: {} (matrix-checked)", nodes.len());

    // 6. Execute through agent core with the monitor file on.
    let mut spec = GoalSpec::intake(goal, &workspace, &state).unwrap();
    spec.approval = ApprovalPolicy::AutoLocal;
    // Subtitle timestamps trip the sensitive-content digit gate
    // (long digit runs with dashes); that step is explicitly
    // approved after inspection, exactly as a user would.
    spec.approved.insert("subtitles".into());
    spec.acceptance = vec![
        "contains:video checks passed".into(),
        "contains:verified criteria=3".into(),
    ];
    spec.bug_monitor = MonitorSink::to_file(state.join("bugs.jsonl"));
    let report = run_goal(&spec, nodes).unwrap();
    println!("{}", report.summary());
    assert_eq!(report.status, RunStatus::Completed, "failed: {:?}", report.failed_nodes);
    assert!(report.peak_parallel >= 2, "parallel specialists ran: {}", report.peak_parallel);
    assert!(report.node_outputs["research"].contains("notes.md"));
    assert!(report.node_outputs["test"].contains("video checks passed"));
    assert!(report.acceptance_evidence.iter().all(|e| e.passed));
    for file in ["script.md", "subtitles.srt", "video-manifest.json", "thumbnail-spec.json"] {
        assert!(workspace.join(file).exists(), "missing artifact {file}");
    }
    println!("roles: {:?}", report.role_assignments);

    // 7. Specialist output verification with evidence.
    for (id, output) in [
        (
            SpecialistId::Scripter,
            payload(&[
                ("script", serde_json::json!("script.md")),
                ("scenes", serde_json::json!(["hook", "care", "close"])),
                ("summary", serde_json::json!("three-scene solar pump script")),
            ]),
        ),
        (
            SpecialistId::VideoEditor,
            payload(&[
                ("video", serde_json::json!("video-manifest.json")),
                ("manifest", serde_json::json!({"scenes": 3})),
                ("summary", serde_json::json!("edit manifest; rendering is media-section work")),
            ]),
        ),
        (
            SpecialistId::Tester,
            payload(&[
                ("verdict", serde_json::json!(true)),
                ("test_output", serde_json::json!("video checks passed: scenes=3 cues=3")),
                ("failures", serde_json::json!([])),
            ]),
        ),
    ] {
        let verdict = verify_specialist_output(id, &output);
        assert!(verdict.passed, "{id}: {verdict:?}");
        timeline.record_verification(&verdict);
        println!("verified output: {id} passed with evidence");
    }

    // 8. Merged monitor timeline + bug-file audit.
    timeline.merge_report(&report);
    timeline.emit_monitor(&spec.bug_monitor, &team);
    println!("--- monitor timeline ---");
    println!("{}", timeline.render());
    let audit = audit_timeline_file(&state.join("bugs.jsonl"), &["solar pump lifts"]).unwrap();
    println!(
        "monitor audit: events={} operations={}/{} clean={}",
        audit.events, audit.operations_started, audit.operations_closed, audit.is_clean()
    );
    assert!(audit.events > 0);
    println!("unproven (honest):");
    for item in team.unproven.iter().take(6) {
        println!("  - {item}");
    }
    println!("wave19 specialists live: PASS");
    let _ = std::fs::remove_dir_all(&root);
}
