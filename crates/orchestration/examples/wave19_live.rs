//! Wave 19 live proof: agent core all-doing on a real temp
//! workspace - provisional start before the instruction completes,
//! free-form decomposition, parallel role subagents, failure
//! recovery by replanning, mid-task feedback + pause + resume,
//! guide-vs-do, budget/usage accounting, custom instructions,
//! memory recall/forget, localhost http + media adapters,
//! scheduling due execution, verification evidence, and the
//! proven/unproven report. No model call; the deterministic core
//! is labelled as such.
//!
//! Run: `cargo run -p unified-orchestration --example wave19_live`

use std::io::{Read, Write};
use unified_orchestration::agent_core::{
    add_custom_instruction, canonical_plan, connector_catalog, decompose_goal,
    forget_fact, list_custom_instructions, recall_facts, remember_fact,
    run_due_schedules, run_goal, start_provisional, Action, ApprovalPolicy,
    ExecutionMode, GoalSpec, PlanNode, Priority, RunStatus, ScheduleStore,
    ScheduledGoal,
};
use unified_orchestration::monitor::MonitorSink;

fn main() {
    let root = std::env::temp_dir().join(format!("wave19-agent-core-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let workspace = root.join("workspace");
    let state = root.join("state");
    std::fs::create_dir_all(&workspace).unwrap();
    std::fs::write(
        workspace.join("SPEC.md"),
        "Greeting module spec: greet(name) returns Hello, <name>! and shout uppercases it.\n",
    ).unwrap();
    // A directory where a file write will land: real failure, real replan.
    std::fs::create_dir_all(workspace.join("out.txt")).unwrap();

    // 1. Provisional start: read-only research before the full
    //    instruction exists. Nothing is written.
    let provisional = start_provisional(&workspace, "greeting module").unwrap();
    println!("provisional: read_only={} citations={} questions={}",
             provisional.read_only, provisional.research.citations.len(),
             provisional.questions.len());
    assert!(provisional.read_only && !provisional.research.citations.is_empty());

    // 2. Custom instruction memory (applied to every run).
    add_custom_instruction(&state, "Keep outputs short and concrete").unwrap();
    assert_eq!(list_custom_instructions(&state).len(), 1);
    remember_fact(&state, "greeting-style", "greeting output is one line").unwrap();
    assert_eq!(recall_facts(&state, "greeting").len(), 1);

    // 3. Main run: parallel writes, one blocked -> replanned to a
    //    recovered path; a real rustc test compile+run; acceptance
    //    verified with evidence.
    let objective = "Implement and test the greeting module from SPEC.md";
    let mut spec = GoalSpec::intake(objective, &workspace, &state).unwrap();
    spec.approval = ApprovalPolicy::AutoLocal;
    spec.acceptance = vec![
        "contains:wrote out.recovered.txt".into(),
        "contains:2 passed".into(),
    ];
    spec.bug_monitor = MonitorSink::to_file(state.join("bugs.jsonl"));
    let implementation = vec![
        PlanNode::new("write-lib", "Write greeting module", vec![], Action::WriteFile {
            path: "greeting.rs".into(),
            content: "pub fn greet(name: &str) -> String { format!(\"Hello, {name}!\") }\n\
                      pub fn shout(name: &str) -> String { greet(name).to_uppercase() }\n".into(),
        }),
        PlanNode::new("write-blocked", "Write output (blocked path)", vec![],
            Action::WriteFile { path: "out.txt".into(), content: "done\n".into() }),
        PlanNode::new("write-test", "Write greeting tests", vec!["write-lib".into()],
            Action::WriteFile {
                path: "greeting_test.rs".into(),
                content: "include!(\"greeting.rs\");\n\
                          #[test] fn greets() { assert_eq!(greet(\"Ali\"), \"Hello, Ali!\"); }\n\
                          #[test] fn shouts() { assert_eq!(shout(\"Ali\"), \"HELLO, ALI!\"); }\n".into(),
            }),
        PlanNode::new("compile", "Compile tests", vec!["write-test".into()],
            Action::RunCommand { argv: vec![
                "rustc".into(), "--edition=2021".into(), "--test".into(),
                "greeting_test.rs".into(), "-o".into(), "greeting_test_bin".into(),
            ]}),
        PlanNode::new("run-tests", "Execute test binary", vec!["compile".into()],
            Action::RunCommand { argv: vec!["./greeting_test_bin".into()] }),
    ];
    let done = run_goal(&spec, canonical_plan(&spec, implementation)).unwrap();
    println!("{}", done.summary());
    assert_eq!(done.status, RunStatus::Completed, "failed: {:?}", done.failed_nodes);
    assert!(done.peak_parallel >= 2, "parallel subagents: {}", done.peak_parallel);
    assert!(done.replanned_nodes.contains(&"write-blocked".to_string()));
    assert_eq!(std::fs::read_to_string(workspace.join("out.recovered.txt")).unwrap(), "done\n");
    assert!(done.node_outputs["run-tests"].contains("2 passed"));
    assert!(done.acceptance_evidence.iter().all(|e| e.passed));
    assert_eq!(done.custom_instructions_applied.len(), 1);
    assert!(done.artifacts.iter().any(|a| a.path == "greeting.rs"));
    println!("roles: {:?}", done.role_assignments);
    println!("usage: steps={} cost={} replans={}",
             done.usage.steps, done.usage.cost_units, done.usage.replans);

    // 4. Mid-task feedback + pause, then resume. A python step
    //    waits for a flag file; while it runs the user sends
    //    feedback and pauses. The pause lands at the next safe
    //    boundary; resume completes from checkpoint.
    let state2 = root.join("state2");
    std::fs::write(workspace.join("wait.py"),
        "import os, time\nfor _ in range(200):\n    if os.path.exists('go.flag'):\n        break\n    time.sleep(0.05)\nprint('waited')\n").unwrap();
    let mut spec2 = GoalSpec::intake(
        "Wait then write the final greeting note", &workspace, &state2).unwrap();
    spec2.approval = ApprovalPolicy::AutoLocal;
    spec2.bug_monitor = MonitorSink::disabled();
    let control = spec2.control.clone();
    let nodes2 = canonical_plan(&spec2, vec![
        PlanNode::new("wait", "Wait for user flag", vec![],
            Action::RunCommand { argv: vec!["python3".into(), "wait.py".into()] }),
        PlanNode::new("note", "Write final note", vec!["wait".into()],
            Action::WriteFile { path: "note.txt".into(), content: "final\n".into() }),
    ]);
    let spec2_run = spec2.clone();
    let handle = std::thread::spawn(move || run_goal(&spec2_run, nodes2));
    std::thread::sleep(std::time::Duration::from_millis(400));
    control.feedback("keep the note to one line");
    control.pause();
    std::fs::write(workspace.join("go.flag"), "go\n").unwrap();
    let paused = handle.join().unwrap().unwrap();
    println!("mid-task: {}", paused.summary());
    assert_eq!(paused.status, RunStatus::Paused);
    assert_eq!(paused.feedback_applied.len(), 1);
    assert!(!workspace.join("note.txt").exists());
    let nodes2 = canonical_plan(&spec2, vec![
        PlanNode::new("wait", "Wait for user flag", vec![],
            Action::RunCommand { argv: vec!["python3".into(), "wait.py".into()] }),
        PlanNode::new("note", "Write final note", vec!["wait".into()],
            Action::WriteFile { path: "note.txt".into(), content: "final\n".into() }),
    ]);
    let resumed = run_goal(&spec2, nodes2).unwrap();
    assert_eq!(resumed.status, RunStatus::Completed, "{:?}", resumed.failed_nodes);
    assert!(resumed.recovered_nodes.contains(&"wait".to_string()));
    assert_eq!(std::fs::read_to_string(workspace.join("note.txt")).unwrap(), "final\n");

    // 5. Guide vs do: guide produces instructions, performs nothing.
    let state3 = root.join("state3");
    let mut guide = GoalSpec::intake(
        "Guide me to write the greeting note", &workspace, &state3).unwrap();
    guide.mode = ExecutionMode::Guide;
    guide.bug_monitor = MonitorSink::disabled();
    let guided = run_goal(&guide, canonical_plan(&guide, vec![
        PlanNode::new("write", "Write guided note", vec![], Action::WriteFile {
            path: "guided.txt".into(), content: "guided\n".into(),
        }),
    ])).unwrap();
    assert_eq!(guided.status, RunStatus::Guided);
    assert!(guided.node_outputs["write"].contains("GUIDE (not performed)"));
    assert!(!workspace.join("guided.txt").exists());
    println!("guide next step: {:?}", guided.next_manual_step);

    // 6. Local adapters: localhost http + media inspection.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut buf = [0u8; 1024];
        let _ = stream.read(&mut buf);
        stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok").unwrap();
    });
    let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    png.extend_from_slice(&[0, 0, 0, 13]);
    png.extend_from_slice(b"IHDR");
    png.extend_from_slice(&2u32.to_be_bytes());
    png.extend_from_slice(&3u32.to_be_bytes());
    png.extend_from_slice(&[8, 2, 0, 0, 0]);
    std::fs::write(workspace.join("dot.png"), &png).unwrap();
    let state4 = root.join("state4");
    let mut spec4 = GoalSpec::intake(
        "Check the local health endpoint and inspect the image", &workspace, &state4).unwrap();
    spec4.approval = ApprovalPolicy::AutoLocal;
    spec4.bug_monitor = MonitorSink::disabled();
    let adapters = run_goal(&spec4, vec![
        PlanNode::new("health", "Localhost health", vec![], Action::HttpGet {
            url: format!("http://127.0.0.1:{port}/health"),
        }),
        PlanNode::new("image", "Inspect image", vec![], Action::MediaInspect {
            path: "dot.png".into(),
        }),
    ]).unwrap();
    server.join().unwrap();
    assert_eq!(adapters.status, RunStatus::Completed, "{:?}", adapters.failed_nodes);
    assert!(adapters.node_outputs["health"].contains("ok"));
    assert!(adapters.node_outputs["image"].contains("kind=png"));
    println!("adapters: {} | {}", adapters.node_outputs["health"].lines().next().unwrap(),
             adapters.node_outputs["image"]);

    // 7. Scheduling: due execution, interrupt priority first.
    let mut store = ScheduleStore::default();
    for (id, objective) in [
        ("routine", "write routine.txt with content routine"),
        ("urgent", "write urgent.txt with content urgent"),
    ] {
        store.add(ScheduledGoal {
            id: id.into(), objective: objective.into(),
            every_secs: None, next_due_unix: 10, enabled: true, runs: 0,
        }).unwrap();
    }
    store.set_priority("urgent", Priority::Interrupt);
    let ws = workspace.clone();
    let outcomes = run_due_schedules(&mut store, &state, 20, 10, |job| {
        let mut s = GoalSpec::intake(&job.objective, &ws, state.join(&job.id)).unwrap();
        s.approval = ApprovalPolicy::AutoLocal;
        s.bug_monitor = MonitorSink::disabled();
        Ok((s.clone(), decompose_goal(&job.objective, &[]).nodes))
    }).unwrap();
    assert_eq!(outcomes[0].id, "urgent");
    assert!(outcomes.iter().all(|o| o.status == Some(RunStatus::Completed)));
    println!("scheduled: {:?}", outcomes.iter().map(|o| &o.id).collect::<Vec<_>>());

    // 8. Memory forget + connector honesty + final report.
    assert_eq!(forget_fact(&state, "greeting-style").unwrap(), 1);
    let catalog = connector_catalog();
    for c in &catalog {
        println!("connector {} available={} local_adapter={}", c.id, c.available, c.local_adapter);
    }
    assert!(catalog.iter().any(|c| c.id == "telegram" && !c.available));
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
    println!("wave19_live: agent core all-doing proof passed (workspace {})",
             workspace.display());
    let _ = std::fs::remove_dir_all(&root);
}
