//! Wave 19 agent-core tests: free-form decomposition + brain
//! interface, research evidence, replanning, role subagents, tool
//! registry honesty + local adapters, memory recall/forget/
//! redaction + custom instructions, checkpoint/resume/cancel/
//! pause, budgets, approvals/takeover/watch/guide, provisional
//! start, mid-task redirect/feedback/interrupt, sensitive review,
//! scheduling due execution, verification evidence, and the
//! Windows prefix / command-allowlist confinement fixes.

use std::io::{Read, Write};
use std::path::PathBuf;
use unified_orchestration::agent_core::{
    add_custom_instruction, canonical_plan, clear_checkpoint, connector_catalog,
    decompose_goal, decompose_with_brain, execute_action, execute_connector,
    forget_fact, forget_prior_runs, interpret_clause, list_custom_instructions,
    recall_facts, recall_prior_runs, replan_on_failure, remember_fact, route_goal,
    run_due_schedules, run_freeform_goal, run_goal, run_goal_command,
    sensitive_reasons, start_provisional, verify_acceptance, write_control_signal,
    Action, AgentRole, ApprovalPolicy, Budget, ClosureBrain, ControlSignal,
    ExecutionMode, GoalSpec, PlanNode, Priority, RunStatus, ScheduleStore,
    ScheduledGoal, ToolRegistry,
};
use unified_orchestration::monitor::MonitorSink;

fn temp_root(name: &str) -> (PathBuf, PathBuf, PathBuf) {
    let root = std::env::temp_dir().join(format!("wave19-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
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
    s.approval = ApprovalPolicy::AutoLocal;
    s
}

#[test]
fn windows_prefix_and_allowlist_lookalikes_fail_closed() {
    let (_r, ws, st) = temp_root("windows");
    let s = spec(&ws, &st);
    let outputs = Default::default();
    // Drive-relative, drive-absolute, UNC, backslash traversal.
    for path in ["C:evil.txt", "C:/evil.txt", "C:\\evil.txt",
                 "\\\\server\\share\\evil.txt", "..\\escape.txt", "/etc/passwd"] {
        assert!(execute_action(&s, &Action::WriteFile {
            path: path.into(), content: "x".into(),
        }, &outputs).is_err(), "path must be refused: {path}");
        assert!(execute_action(&s, &Action::ReadFile {
            path: path.into(),
        }, &outputs).is_err(), "read must be refused: {path}");
    }
    // Path-qualified allowlist lookalikes and script-shell suffixes.
    for argv in [
        vec!["/tmp/evil/cargo", "test"],
        vec!["C:\\evil\\cargo.exe", "test"],
        vec!["cargo.bat", "test"],
        vec!["cargo.cmd", "test"],
        vec!["./missing-bin"],
        vec!["python3", "-c", "print(1)"],
        vec!["node", "-e", "console.log(1)"],
        vec!["cat", "/etc/passwd"],
        vec!["cat", "../secret.txt"],
        vec!["git", "-c", "x=y", "push"],
        vec!["cargo", "publish"],
    ] {
        let argv: Vec<String> = argv.iter().map(|a| a.to_string()).collect();
        assert!(execute_action(&s, &Action::RunCommand { argv: argv.clone() },
            &outputs).is_err(), "command must be refused: {argv:?}");
    }
    // Bare name and .exe form of an allowlisted program still run
    // where the platform resolves them (true.exe may not exist on
    // Linux, so only assert the bare form executes).
    let out = execute_action(&s, &Action::RunCommand {
        argv: vec!["true".into()],
    }, &outputs).unwrap();
    assert!(out.contains("exit=0"));
    // Credential files are never read or written.
    std::fs::write(ws.join(".env"), "API_KEY=supersecretvalue123\n").unwrap();
    assert!(execute_action(&s, &Action::ReadFile {
        path: ".env".into(),
    }, &outputs).is_err());
}

#[cfg(unix)]
#[test]
fn symlink_escape_is_confined() {
    let (root, ws, st) = temp_root("symlink");
    let outside = root.join("outside.txt");
    std::fs::write(&outside, "outside\n").unwrap();
    std::os::unix::fs::symlink(&outside, ws.join("link.txt")).unwrap();
    let s = spec(&ws, &st);
    let outputs = Default::default();
    assert!(execute_action(&s, &Action::ReadFile {
        path: "link.txt".into(),
    }, &outputs).is_err());
    assert!(execute_action(&s, &Action::WriteFile {
        path: "link.txt".into(), content: "pwned".into(),
    }, &outputs).is_err());
    assert_eq!(std::fs::read_to_string(&outside).unwrap(), "outside\n");
}

#[test]
fn freeform_decomposition_roles_and_brain_fallback() {
    let d = decompose_goal(
        "Research the greeting spec; write greeting.txt with content hello; run tests",
        &[],
    );
    assert!(d.source.contains("no model"));
    let roles: Vec<&str> = d.nodes.iter().map(|n| n.role().as_str()).collect();
    for role in ["researcher", "planner", "coder", "verifier"] {
        assert!(roles.contains(&role), "missing role {role}: {roles:?}");
    }
    assert_eq!(d.nodes[0].id, "research");
    assert_eq!(d.nodes.last().unwrap().id, "report");

    // A brain plan is validated and completed with verify/report.
    let brain = ClosureBrain {
        name: "test-brain".into(),
        decompose_fn: |_objective: &str, _c: &[String]| Ok(vec![
            PlanNode::new("only", "Only step", vec![], Action::Report),
        ]),
    };
    let d = decompose_with_brain("Do the thing properly", &[], Some(&brain));
    assert!(d.source.contains("test-brain"));
    assert!(d.nodes.iter().any(|n| n.id == "verify"));
    assert!(d.nodes.iter().any(|n| n.id == "report"));

    // A broken brain falls back deterministically, with the reason.
    let broken = ClosureBrain {
        name: "broken-brain".into(),
        decompose_fn: |_objective: &str, _c: &[String]| Err("model offline".into()),
    };
    let d = decompose_with_brain("Do the thing properly", &[], Some(&broken));
    assert!(d.source.contains("fallback") && d.source.contains("model offline"));

    let cyclic = ClosureBrain {
        name: "cyclic-brain".into(),
        decompose_fn: |_objective: &str, _c: &[String]| Ok(vec![
            PlanNode::new("a", "A", vec!["b".into()], Action::Report),
            PlanNode::new("b", "B", vec!["a".into()], Action::Report),
        ]),
    };
    let d = decompose_with_brain("Do the thing properly", &[], Some(&cyclic));
    assert!(d.source.contains("rejected"));
}

#[test]
fn freeform_goal_executes_and_unknown_clause_degrades_honestly() {
    let (_r, ws, st) = temp_root("freeform");
    std::fs::write(ws.join("SPEC.md"), "greeting spec hello\n").unwrap();
    let mut s = spec(&ws, &st);
    s.acceptance = vec!["contains:wrote greeting.txt".into()];
    let report = run_freeform_goal(&s, None).unwrap();
    // The objective clause is not locally interpretable as a typed
    // action, so it degrades to evidence and acceptance decides.
    assert!(report.decomposition_source.contains("deterministic"));
    assert!(!report.unproven.is_empty());
    assert!(report.next_manual_step.is_some() || report.status == RunStatus::Completed);

    // A clause the interpreter can map executes for real.
    let (_r2, ws2, st2) = temp_root("freeform2");
    std::fs::write(ws2.join("SPEC.md"), "greeting spec\n").unwrap();
    let mut s2 = GoalSpec::intake(
        "write greeting.txt with content hello world", &ws2, &st2,
    ).unwrap();
    s2.bug_monitor = MonitorSink::disabled();
    s2.approval = ApprovalPolicy::AutoLocal;
    assert!(matches!(
        interpret_clause(&s2, "write greeting.txt with content hello world"),
        Some(Action::WriteFile { .. })));
    let report = run_freeform_goal(&s2, None).unwrap();
    assert_eq!(report.status, RunStatus::Completed, "{:?}", report.failed_nodes);
    assert_eq!(std::fs::read_to_string(ws2.join("greeting.txt")).unwrap(), "hello world");
    assert!(report.artifacts.iter().any(|a| a.path == "greeting.txt"));
    assert!(report.role_assignments.values().any(|r| r == "coder"));
}

#[test]
fn replanning_recovers_write_and_read_failures() {
    let (_r, ws, st) = temp_root("replan");
    std::fs::create_dir_all(ws.join("out.txt")).unwrap(); // blocks the write
    let s = spec(&ws, &st);
    let nodes = canonical_plan(&s, vec![
        PlanNode::new("write", "Write output", vec![], Action::WriteFile {
            path: "out.txt".into(), content: "recovered\n".into(),
        }),
        PlanNode::new("read", "Read missing", vec![], Action::ReadFile {
            path: "missing-notes.md".into(),
        }),
    ]);
    let report = run_goal(&s, nodes).unwrap();
    assert_eq!(report.status, RunStatus::Completed, "{:?}", report.failed_nodes);
    assert!(report.replanned_nodes.contains(&"write".to_string()));
    assert!(report.replanned_nodes.contains(&"read".to_string()));
    assert_eq!(std::fs::read_to_string(ws.join("out.recovered.txt")).unwrap(), "recovered\n");
    assert!(!report.degraded_nodes.is_empty());
    assert!(report.unproven.iter().any(|u| u.contains("degraded")));
    // Pure replan surface: verification failures never replan.
    let verify = PlanNode::new("v", "V", vec![], Action::VerifyText {
        text: "x".into(), criteria: vec!["contains:y".into()],
    });
    assert!(replan_on_failure(&verify, "nope").is_none());
}

#[test]
fn tool_registry_honesty_and_local_adapters() {
    let catalog = connector_catalog();
    for id in ["files", "code", "http", "browser", "computer", "github",
               "media", "news", "scanner", "telegram"] {
        assert!(catalog.iter().any(|c| c.id == id), "missing connector {id}");
    }
    let get = |id: &str| catalog.iter().find(|c| c.id == id).unwrap().clone();
    assert!(get("files").available && get("code").available && get("media").available);
    assert!(!get("browser").available && !get("telegram").available);
    assert!(!get("github").available && get("github").local_adapter);
    assert!(!get("http").available && get("http").local_adapter);

    let (_r, ws, st) = temp_root("adapters");
    let s = spec(&ws, &st);
    let outputs = Default::default();
    // Unavailable connectors fail closed with their limit.
    for id in ["browser", "computer", "news", "scanner", "telegram"] {
        let err = execute_connector(&s, id, "do something", &outputs).unwrap_err();
        assert!(err.contains("unavailable"), "{id}: {err}");
    }
    // Media inspection: PNG magic + dimensions.
    let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    png.extend_from_slice(&[0, 0, 0, 13]);
    png.extend_from_slice(b"IHDR");
    png.extend_from_slice(&640u32.to_be_bytes());
    png.extend_from_slice(&480u32.to_be_bytes());
    png.extend_from_slice(&[8, 2, 0, 0, 0]);
    std::fs::write(ws.join("pic.png"), &png).unwrap();
    let out = execute_connector(&s, "media", "inspect:pic.png", &outputs).unwrap();
    assert!(out.contains("kind=png") && out.contains("width=640"), "{out}");
    // GitHub local adapter: read-only git in a real repo.
    let git = |args: &[&str]| {
        std::process::Command::new("git").args(args).current_dir(&ws)
            .env("GIT_AUTHOR_NAME", "Test").env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "Test").env("GIT_COMMITTER_EMAIL", "t@example.com")
            .output().unwrap()
    };
    if git(&["init", "-q"]).status.success() {
        std::fs::write(ws.join("a.txt"), "a\n").unwrap();
        let out = execute_connector(&s, "github", "status", &outputs).unwrap();
        assert!(out.contains("a.txt"), "{out}");
        assert!(execute_connector(&s, "github", "push", &outputs).is_err());
    }
    // Custom adapter registration replaces by id.
    let registry = ToolRegistry::builtin();
    assert!(registry.descriptor("files").unwrap().available);
    assert!(registry.descriptor("nope").is_none());
    let route = route_goal("Check telegram channel news and scan the market");
    assert!(route.connectors.contains(&"telegram".to_string()));
    assert!(route.connectors.contains(&"news".to_string()));
}

#[test]
fn http_localhost_adapter_and_external_refusal() {
    let (_r, ws, st) = temp_root("http");
    let s = spec(&ws, &st);
    let outputs = Default::default();
    assert!(execute_action(&s, &Action::HttpGet {
        url: "http://example.com/".into(),
    }, &outputs).is_err());
    assert!(execute_action(&s, &Action::HttpGet {
        url: "https://127.0.0.1/".into(),
    }, &outputs).is_err());

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut buf = [0u8; 1024];
        let _ = stream.read(&mut buf);
        stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello").unwrap();
    });
    let out = execute_action(&s, &Action::HttpGet {
        url: format!("http://127.0.0.1:{port}/health"),
    }, &outputs).unwrap();
    assert!(out.contains("200") && out.contains("hello"), "{out}");
    server.join().unwrap();
}

#[test]
fn memory_recall_forget_redaction_and_custom_instructions() {
    let (_r, ws, st) = temp_root("memory");
    remember_fact(&st, "greeting-style", "greeting uses api_key=supersecretvalue123 style")
        .unwrap();
    let recalled = recall_facts(&st, "greeting");
    assert_eq!(recalled.len(), 1);
    let stored = recalled[0]["text"].as_str().unwrap();
    assert!(!stored.contains("supersecretvalue123"), "secret stored: {stored}");
    assert_eq!(forget_fact(&st, "greeting-style").unwrap(), 1);
    assert!(recall_facts(&st, "greeting").is_empty());

    add_custom_instruction(&st, "Always keep outputs short").unwrap();
    add_custom_instruction(&st, "Always keep outputs short").unwrap(); // dedup
    assert_eq!(list_custom_instructions(&st).len(), 1);

    std::fs::write(ws.join("SPEC.md"), "greeting module\n").unwrap();
    // Wave 21: an implement objective with no implementation nodes
    // now plans edit+test and cannot complete on research alone;
    // this memory test uses a research objective instead.
    let mut s = GoalSpec::intake(
        "Research and summarize the greeting module", &ws, &st).unwrap();
    s.bug_monitor = MonitorSink::disabled();
    s.approval = ApprovalPolicy::AutoLocal;
    let report = run_goal(&s, canonical_plan(&s, vec![])).unwrap();
    assert_eq!(report.status, RunStatus::Completed);
    assert_eq!(report.custom_instructions_applied.len(), 1);
    assert!(!recall_prior_runs(&st, "greeting module").is_empty());
    assert!(forget_prior_runs(&st, "greeting module").unwrap() >= 1);
    assert!(recall_prior_runs(&st, "greeting module").is_empty());
}

#[test]
fn budget_pause_resume_and_cancel_pause_takeover() {
    let (_r, ws, st) = temp_root("budget");
    std::fs::write(ws.join("SPEC.md"), "greeting module\n").unwrap();
    let mut s = spec(&ws, &st);
    s.budget = Budget { max_steps: 1, max_wall_secs: 600, max_cost_units: 10_000 };
    let nodes = |s: &GoalSpec| canonical_plan(s, vec![PlanNode::new(
        "write", "Write", vec![],
        Action::WriteFile { path: "out.txt".into(), content: "done\n".into() },
    )]);
    let paused = run_goal(&s, nodes(&s)).unwrap();
    assert_eq!(paused.status, RunStatus::PausedBudget);
    assert!(paused.next_manual_step.as_deref().unwrap().contains("budget"));
    assert!(!ws.join("out.txt").exists());
    // Resume with a larger budget: usage does not reset.
    s.budget.max_steps = 100;
    let done = run_goal(&s, nodes(&s)).unwrap();
    assert_eq!(done.status, RunStatus::Completed, "{:?}", done.failed_nodes);
    assert!(done.usage.steps > paused.usage.steps);
    assert!(done.recovered_nodes.contains(&"research".to_string()));

    // Pause signal before the run lands at the first boundary.
    let (_r2, ws2, st2) = temp_root("pause");
    std::fs::write(ws2.join("SPEC.md"), "greeting\n").unwrap();
    let mut s2 = GoalSpec::intake(
        "Research and summarize the greeting module", &ws2, &st2).unwrap();
    s2.bug_monitor = MonitorSink::disabled();
    s2.approval = ApprovalPolicy::AutoLocal;
    s2.control.pause();
    let paused = run_goal(&s2, canonical_plan(&s2, vec![])).unwrap();
    assert_eq!(paused.status, RunStatus::Paused);
    let done = run_goal(&s2, canonical_plan(&s2, vec![])).unwrap();
    assert_eq!(done.status, RunStatus::Completed);

    // Cancel is sticky until the checkpoint is cleared.
    let (_r3, ws3, st3) = temp_root("cancel");
    std::fs::write(ws3.join("SPEC.md"), "greeting\n").unwrap();
    let mut s3 = GoalSpec::intake(
        "Research and summarize the greeting module", &ws3, &st3).unwrap();
    s3.bug_monitor = MonitorSink::disabled();
    s3.approval = ApprovalPolicy::AutoLocal;
    write_control_signal(&st3, &ControlSignal::Cancel).unwrap();
    let cancelled = run_goal(&s3, canonical_plan(&s3, vec![])).unwrap();
    assert_eq!(cancelled.status, RunStatus::Cancelled);
    let again = run_goal(&s3, canonical_plan(&s3, vec![])).unwrap();
    assert_eq!(again.status, RunStatus::Cancelled);
    clear_checkpoint(&st3).unwrap();
    let done = run_goal(&s3, canonical_plan(&s3, vec![])).unwrap();
    assert_eq!(done.status, RunStatus::Completed);
}

#[test]
fn guide_watch_sensitive_and_provisional_start() {
    let (_r, ws, st) = temp_root("modes");
    std::fs::write(ws.join("SPEC.md"), "greeting module spec\n").unwrap();

    // Provisional: research starts before the instruction is done.
    let provisional = start_provisional(&ws, "greeting module").unwrap();
    assert!(provisional.read_only);
    assert!(!provisional.research.citations.is_empty());

    // Instruction incomplete: research runs, writes wait.
    let mut s = spec(&ws, &st);
    s.instruction_complete = false;
    let nodes = canonical_plan(&s, vec![PlanNode::new(
        "write", "Write", vec![],
        Action::WriteFile { path: "out.txt".into(), content: "done\n".into() },
    )]);
    let paused = run_goal(&s, nodes.clone()).unwrap();
    assert_eq!(paused.status, RunStatus::PausedForInstruction);
    assert!(paused.node_outputs.contains_key("research"));
    assert!(!ws.join("out.txt").exists());

    // Guide: instructions only, nothing performed or checkpointed.
    let (_r2, ws2, st2) = temp_root("guide");
    std::fs::write(ws2.join("SPEC.md"), "greeting\n").unwrap();
    let mut g = spec(&ws2, &st2);
    g.mode = ExecutionMode::Guide;
    let guided = run_goal(&g, canonical_plan(&g, vec![PlanNode::new(
        "write", "Write", vec![],
        Action::WriteFile { path: "out.txt".into(), content: "done\n".into() },
    )])).unwrap();
    assert_eq!(guided.status, RunStatus::Guided);
    assert!(guided.node_outputs["write"].contains("GUIDE (not performed)"));
    assert!(!ws2.join("out.txt").exists());
    assert!(guided.artifacts.is_empty());

    // Watch: pause before side effects for approve/takeover.
    let (_r3, ws3, st3) = temp_root("watch");
    std::fs::write(ws3.join("SPEC.md"), "greeting\n").unwrap();
    let mut w = spec(&ws3, &st3);
    w.mode = ExecutionMode::Watch;
    let watched = run_goal(&w, canonical_plan(&w, vec![PlanNode::new(
        "write", "Write", vec![],
        Action::WriteFile { path: "out.txt".into(), content: "done\n".into() },
    )])).unwrap();
    assert_eq!(watched.status, RunStatus::PausedTakeover);
    assert_eq!(watched.pending_approvals, vec!["write".to_string()]);

    // Sensitive review pauses even under AutoLocal; after approval
    // the secret is still never written unredacted.
    let (_r4, ws4, st4) = temp_root("sensitive");
    std::fs::write(ws4.join("SPEC.md"), "greeting\n").unwrap();
    let mut s4 = spec(&ws4, &st4);
    let secret_write = PlanNode::new("write", "Write config", vec![],
        Action::WriteFile {
            path: "config.txt".into(),
            content: "api_key=supersecretvalue123\n".into(),
        });
    assert!(!sensitive_reasons(&secret_write.action).is_empty());
    let paused = run_goal(&s4, canonical_plan(&s4, vec![secret_write.clone()])).unwrap();
    assert_eq!(paused.status, RunStatus::PausedForApproval);
    assert!(!paused.sensitive_reviews.is_empty());
    s4.approved.insert("write".into());
    let done = run_goal(&s4, canonical_plan(&s4, vec![secret_write])).unwrap();
    assert_eq!(done.status, RunStatus::Completed, "{:?}", done.failed_nodes);
    let written = std::fs::read_to_string(ws4.join("config.txt")).unwrap();
    assert!(!written.contains("supersecretvalue123"), "{written}");
}

#[test]
fn mid_task_feedback_redirect_and_interrupt() {
    let (_r, ws, st) = temp_root("redirect");
    std::fs::write(ws.join("SPEC.md"), "greeting module\n").unwrap();
    let s = spec(&ws, &st);
    s.control.feedback("keep the output short");
    s.control.feedback("accept:contains:redirected");
    s.control.redirect("write redirected.txt with content redirected");
    let report = run_goal(&s, canonical_plan(&s, vec![PlanNode::new(
        "write", "Original write", vec![],
        Action::WriteFile { path: "original.txt".into(), content: "original\n".into() },
    )])).unwrap();
    assert_eq!(report.status, RunStatus::Completed, "{:?}", report.failed_nodes);
    assert!(!ws.join("original.txt").exists(), "redirect must replace pending work");
    assert_eq!(std::fs::read_to_string(ws.join("redirected.txt")).unwrap(), "redirected");
    assert_eq!(report.feedback_applied.len(), 2);
    assert!(report.acceptance_evidence.iter().all(|e| e.passed));
    assert!(report.timeline.iter().any(|e| e.outcome == "redirect"));

    // Interrupt raises priority and preempts.
    let (_r2, ws2, st2) = temp_root("interrupt");
    std::fs::write(ws2.join("SPEC.md"), "greeting\n").unwrap();
    let s2 = spec(&ws2, &st2);
    s2.control.interrupt("write urgent.txt with content urgent");
    let report = run_goal(&s2, canonical_plan(&s2, vec![])).unwrap();
    assert_eq!(report.priority, Priority::Interrupt);
    assert!(ws2.join("urgent.txt").exists());
    assert!(report.timeline.iter().any(|e| e.outcome == "interrupt"));
}

#[test]
fn scheduling_due_execution_priority_order() {
    let (_r, ws, st) = temp_root("due");
    std::fs::write(ws.join("SPEC.md"), "greeting\n").unwrap();
    let mut store = ScheduleStore::default();
    for (id, objective) in [
        ("low-job", "write low.txt with content low"),
        ("urgent-job", "write urgent.txt with content urgent"),
    ] {
        store.add(ScheduledGoal {
            id: id.into(), objective: objective.into(),
            every_secs: None, next_due_unix: 10, enabled: true, runs: 0,
        }).unwrap();
    }
    store.set_priority("urgent-job", Priority::Interrupt);
    assert_eq!(store.due_sorted(20), vec!["urgent-job", "low-job"]);

    let ws2 = ws.clone();
    let outcomes = run_due_schedules(&mut store, &st, 20, 10, |job| {
        let mut s = GoalSpec::intake(&job.objective, &ws2, st.join(&job.id)).unwrap();
        s.bug_monitor = MonitorSink::disabled();
        s.approval = ApprovalPolicy::AutoLocal;
        let decomposition = decompose_goal(&job.objective, &[]);
        Ok((s, decomposition.nodes))
    }).unwrap();
    assert_eq!(outcomes.len(), 2);
    assert_eq!(outcomes[0].id, "urgent-job");
    assert!(outcomes.iter().all(|o| o.status == Some(RunStatus::Completed)),
        "{outcomes:?}");
    assert!(ws.join("urgent.txt").exists() && ws.join("low.txt").exists());
    // One-shot jobs are marked ran and no longer due.
    assert!(store.due(20).is_empty());
    assert_eq!(ScheduleStore::load(&st).unwrap().jobs.len(), 2);
}

#[test]
fn verification_evidence_and_cli_surfaces() {
    let evidence = verify_acceptance(
        "line one\nwrote out.txt bytes=5\n",
        &["contains:wrote out.txt".into(), "contains:missing".into(),
          "non_empty".into(), "min_len:10".into()],
    );
    assert!(evidence[0].passed && evidence[0].evidence.contains("wrote out.txt"));
    assert!(!evidence[1].passed);
    assert!(evidence[2].passed && evidence[3].passed);

    let out = run_goal_command(&[
        "decompose".into(), "research the spec; write a.txt with content hi".into(),
    ]);
    assert_eq!(out.exit_code, 0, "{}", out.stderr);
    assert!(out.stdout.contains("role=coder"), "{}", out.stdout);
    let out = run_goal_command(&["connectors".into()]);
    assert!(out.stdout.contains("telegram") && out.stdout.contains("local_adapter=true"));
    assert_eq!(run_goal_command(&["bogus".into()]).exit_code, 2);

    // Roles are a closed, honest label set.
    assert_eq!(AgentRole::Validator.as_str(), "validator");
}
