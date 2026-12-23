//! Wave-16 end-to-end mission scenarios: natural-language request
//! -> plan (quoted text, meanwhile-parallel, sub-workflow) -> DAG
//! execution with injected faults (unknown tool, locked tool,
//! HTTP 429, verifier repair, budget exhaustion, HITL rejection,
//! checkpoint corruption) -> verified final text -> provenance
//! memory, with the monitor timeline audited for pairing,
//! sequence continuity, exact causes, and zero text leakage.
//!
//! The runnable live version is `examples/wave16_live.rs`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use unified_orchestration::agent_loop::{
    AgentLoopConfig, CancellationToken, DagPatternConfig, MockProvider, ModelResponse,
    NoTools, ProviderError, SimpleToolRegistry, ToolCall, ToolSpec,
};
use unified_orchestration::checkpoint::{MemoryUpsert, ProvenanceMemory};
use unified_orchestration::hitl::HumanAnswer;
use unified_orchestration::mission::{
    run_mission, MissionConfig, MissionMemoryConfig, MissionStatus,
};
use unified_orchestration::monitor::{audit_timeline_file, MonitorSink};

fn temp_dir(tag: &str) -> PathBuf {
    static COUNTER: AtomicUsize = AtomicUsize::new(0);
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!(
        "unified-wave16-mission-{tag}-{}-{n}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn tool_results(messages: &[unified_orchestration::agent_loop::Message]) -> Vec<String> {
    messages
        .iter()
        .filter(|m| m.role == "tool")
        .map(|m| m.content.clone())
        .collect()
}

#[test]
fn mission_recovers_from_tool_429_verifier_and_budget_faults() {
    let dir = temp_dir("recover");
    let sink = MonitorSink::to_file(dir.join("bugs.jsonl"));
    // Quoted "; then" and "(now)" are literal note text, not steps;
    // "meanwhile" runs the checksum parallel to the closing pack.
    let request = "Step 1: Research the gold shop sales for today; \
        then prepare the closing pack (collect the ledger totals, \
        draft the closing note \"ready; then go (now)\", check the cash arithmetic); \
        meanwhile compute the checksum of the ledger totals; \
        then verify the closing pack against the ledger totals; \
        finally write the verified closing summary to the output file";

    let ledger_calls = Arc::new(AtomicUsize::new(0));
    let write_calls = Arc::new(AtomicUsize::new(0));
    let mut tools = SimpleToolRegistry::new();
    {
        let calls = Arc::clone(&ledger_calls);
        tools.register(
            ToolSpec::new("read_ledger", "Read ledger", serde_json::json!({"type": "object"}))
                .read_only(),
            move |args| {
                if calls.fetch_add(1, Ordering::SeqCst) == 0 {
                    return Err("ledger locked SECRET_LEDGER".into());
                }
                let values = args["values"].as_array().ok_or("values")?;
                Ok(values
                    .iter()
                    .map(|v| v.as_i64().unwrap())
                    .sum::<i64>()
                    .to_string())
            },
        );
    }
    {
        let calls = Arc::clone(&write_calls);
        let out_dir = dir.clone();
        tools.register(
            ToolSpec::new("write_artifact", "Write file", serde_json::json!({"type": "object"})),
            move |args| {
                calls.fetch_add(1, Ordering::SeqCst);
                std::fs::write(
                    out_dir.join(args["path"].as_str().unwrap()),
                    args["content"].as_str().unwrap(),
                )
                .map_err(|e| e.to_string())?;
                Ok("written".into())
            },
        );
    }

    let per_step = Arc::new(Mutex::new(HashMap::<String, usize>::new()));
    let state = Arc::clone(&per_step);
    let provider = MockProvider::from_fn(move |req, _| {
        let n = {
            let mut map = state.lock().unwrap();
            let entry = map.entry(req.step_id.clone()).or_default();
            *entry += 1;
            *entry
        };
        let step = req.step_id.as_str();
        let results = tool_results(&req.messages);
        if step.contains("collect-ledger") {
            return Ok(match n {
                1 => ModelResponse::calls(vec![ToolCall::new(
                    "x1",
                    "read_ledgr",
                    serde_json::json!({}),
                )]),
                2 | 3 => ModelResponse::calls(vec![ToolCall::new(
                    if n == 2 { "x2" } else { "x3" },
                    "read_ledger",
                    serde_json::json!({"values": [500, 300, 200]}),
                )]),
                _ => ModelResponse::text("Ledger totals collected: 1000 RESEARCHED"),
            });
        }
        if step.contains("check-cash") {
            if n == 1 {
                return Err(ProviderError::Http {
                    status: 429,
                    message: "slow down SECRET_429".into(),
                });
            }
            return Ok(ModelResponse::text(
                "Cash arithmetic checked 500+300+200=1000 VERIFIED",
            ));
        }
        if step.starts_with("verify-") {
            return Ok(if req.attempt == 0 {
                ModelResponse::text("Closing pack looks consistent.")
            } else {
                ModelResponse::text("Closing pack verified against ledger totals 1000 VERIFIED")
            });
        }
        if step.starts_with("write-") {
            if results.is_empty() {
                return Ok(ModelResponse::calls(vec![ToolCall::new(
                    "w1",
                    "write_artifact",
                    serde_json::json!({
                        "path": "closing.txt",
                        "content": "Gold shop closing\nTotal: 1000\nStatus: VERIFIED\n"
                    }),
                )]));
            }
            // First final misses the mission final criteria
            // (contains_ci:closing total, min_words:4): repaired.
            return Ok(if req.attempt == 0 {
                ModelResponse::text("Summary written WRITTEN")
            } else {
                ModelResponse::text("Closing total 1000 summary written WRITTEN")
            });
        }
        if step.starts_with("research-") {
            return Ok(ModelResponse::text("Gold shop sales today 500 300 200 RESEARCHED"));
        }
        if step.contains("draft-closing") {
            return Ok(ModelResponse::text("Closing note drafted around total 1000 WRITTEN"));
        }
        if step.contains("compute-checksum") {
            return Ok(ModelResponse::text("Checksum of ledger totals abc RESULT"));
        }
        Ok(ModelResponse::text(format!("done {step}")))
    });

    let memory_path = dir.join("memory.json");
    let config = MissionConfig {
        dag: DagPatternConfig {
            max_parallel: 2,
            max_model_calls: 3,
            sleep_backoff: false,
            checkpoint_dir: Some(dir.join("checkpoints")),
            base: AgentLoopConfig {
                max_provider_retries: 1,
                max_repairs_per_step: 2,
                ..Default::default()
            },
            ..Default::default()
        },
        final_criteria: vec!["contains_ci:closing total".into(), "min_words:4".into()],
        memory: Some(MissionMemoryConfig::new(&memory_path)),
        bug_monitor: sink.clone(),
        ..Default::default()
    };

    // Run 1: budget exhausts mid-mission; nothing remembered yet.
    let run1 = run_mission(
        request,
        &provider,
        &tools,
        None,
        &config,
        &CancellationToken::new(),
    )
    .unwrap();
    assert_eq!(run1.status, MissionStatus::BudgetExhausted, "{}", run1.summary());
    assert_eq!(run1.plan.expanded().unwrap().len(), 7, "{}", run1.plan.describe());
    assert!(!memory_path.exists(), "unfinished mission must not be remembered");
    assert!(
        run1.budget_headroom
            .iter()
            .any(|h| h.dimension == "calls" && h.remaining == Some(0)),
        "calls headroom exhausted: {:?}",
        run1.budget_headroom
    );

    // Run 2: larger budget resumes from checkpoints and completes
    // through every injected fault.
    let mut config2 = config.clone();
    config2.dag.max_model_calls = 64;
    let run2 = run_mission(
        request,
        &provider,
        &tools,
        None,
        &config2,
        &CancellationToken::new(),
    )
    .unwrap();
    assert_eq!(run2.status, MissionStatus::Completed, "{}", run2.summary());
    assert!(run2.final_verification.as_ref().unwrap().passed);
    assert_eq!(ledger_calls.load(Ordering::SeqCst), 2, "locked once, read once");
    assert_eq!(write_calls.load(Ordering::SeqCst), 1, "exactly-once write");
    assert_eq!(
        std::fs::read_to_string(dir.join("closing.txt")).unwrap(),
        "Gold shop closing\nTotal: 1000\nStatus: VERIFIED\n"
    );
    assert!(matches!(run2.memory_upsert, Some(MemoryUpsert::Created(_))));
    let store = ProvenanceMemory::load_from(&memory_path).unwrap();
    assert_eq!(store.current().len(), 1);
    assert!(store.current()[0].text.contains("Closing total 1000"));
    store.verify().unwrap();

    // Run 3: identical mission is fully checkpoint-served — no new
    // model calls, no duplicate memory, no self-recall.
    let calls_before = provider.call_count();
    let run3 = run_mission(
        request,
        &provider,
        &tools,
        None,
        &config2,
        &CancellationToken::new(),
    )
    .unwrap();
    assert_eq!(run3.status, MissionStatus::Completed, "{}", run3.summary());
    assert_eq!(provider.call_count(), calls_before, "completed nodes not re-run");
    assert!(matches!(run3.memory_upsert, Some(MemoryUpsert::Unchanged(_))));
    assert!(run3.recalled.is_empty(), "own record excluded from recall");
    assert_eq!(write_calls.load(Ordering::SeqCst), 1);

    // Timeline: paired, sequenced, exact causes, zero text leakage.
    let audit = audit_timeline_file(
        &dir.join("bugs.jsonl"),
        &[
            "gold shop sales",
            "SECRET_LEDGER",
            "SECRET_429",
            "Closing total 1000",
            "ready; then go",
        ],
    )
    .unwrap();
    audit.require_clean().unwrap();
    for cause in [
        "UNKNOWN_TOOL_CONFIG",
        "TOOL_DISPATCH_ERROR",
        "TASK_PROVIDER_HTTP_429",
        "TASK_BUDGET_EXHAUSTED_CONFIG",
        "VERIFIER_CRITERION_NOT_MET_INTERNAL",
    ] {
        assert!(audit.causes.contains_key(cause), "missing {cause}: {:?}", audit.causes);
    }
    for operation in ["mission-run", "plan-request", "dag-run", "verifier-layers"] {
        assert!(
            audit.operations.contains_key(operation),
            "missing {operation}: {:?}",
            audit.operations
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn mission_hitl_rejection_archives_instead_of_deleting() {
    let dir = temp_dir("hitl");
    let sink = MonitorSink::to_file(dir.join("bugs.jsonl"));
    let delete_calls = Arc::new(AtomicUsize::new(0));
    let archive_calls = Arc::new(AtomicUsize::new(0));
    let mut tools = SimpleToolRegistry::new();
    {
        let calls = Arc::clone(&delete_calls);
        tools.register(
            ToolSpec::new("delete_exports", "Delete", serde_json::json!({"type": "object"}))
                .destructive(),
            move |_| {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok("deleted".into())
            },
        );
    }
    {
        let calls = Arc::clone(&archive_calls);
        tools.register(
            ToolSpec::new("archive_exports", "Archive", serde_json::json!({"type": "object"})),
            move |_| {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok("archived".into())
            },
        );
    }
    let provider = MockProvider::from_fn(|req, _| {
        let results = tool_results(&req.messages);
        if req.step_id.contains("clean-old-exports") {
            if results.iter().any(|r| r.contains("archived")) {
                return Ok(ModelResponse::text("Exports archived instead of deleted"));
            }
            if results.iter().any(|r| r.contains("human_rejected")) {
                return Ok(ModelResponse::calls(vec![ToolCall::new(
                    "a1",
                    "archive_exports",
                    serde_json::json!({}),
                )]));
            }
            return Ok(ModelResponse::calls(vec![ToolCall::new(
                "d1",
                "delete_exports",
                serde_json::json!({}),
            )]));
        }
        if req.step_id.starts_with("write-") {
            return Ok(ModelResponse::text("Cleanup summary written WRITTEN"));
        }
        // "Prepare ..." is a Write-kind step: marker required.
        Ok(ModelResponse::text(format!("done {} WRITTEN", req.step_id)))
    });
    let request = "Prepare the export folder; then clean the old exports carefully; \
        finally write the cleanup summary note";
    let memory_path = dir.join("memory.json");
    let config = MissionConfig {
        dag: DagPatternConfig {
            max_parallel: 1,
            sleep_backoff: false,
            checkpoint_dir: Some(dir.join("checkpoints")),
            ..Default::default()
        },
        memory: Some(MissionMemoryConfig::new(&memory_path)),
        bug_monitor: sink.clone(),
        ..Default::default()
    };

    let run1 = run_mission(request, &provider, &tools, None, &config, &CancellationToken::new())
        .unwrap();
    assert_eq!(run1.status, MissionStatus::Interrupted, "{}", run1.summary());
    assert_eq!(delete_calls.load(Ordering::SeqCst), 0);
    assert!(!memory_path.exists(), "parked mission not remembered");
    let interrupt_id = run1.run.pending_interrupts[0].id.clone();

    // Wrong-id answer stays parked and is visible in the timeline.
    let mut wrong = config.clone();
    wrong.dag.human_answers = vec![HumanAnswer::approve("hitl-nope")];
    let run_wrong =
        run_mission(request, &provider, &tools, None, &wrong, &CancellationToken::new())
            .unwrap();
    assert_eq!(run_wrong.status, MissionStatus::Interrupted);
    assert_eq!(delete_calls.load(Ordering::SeqCst), 0);

    // Rejection: the model archives instead; delete never dispatched.
    let mut rejected = config.clone();
    rejected.dag.human_answers =
        vec![HumanAnswer::reject(&interrupt_id, "keep them SECRET_REASON")];
    let run2 =
        run_mission(request, &provider, &tools, None, &rejected, &CancellationToken::new())
            .unwrap();
    assert_eq!(run2.status, MissionStatus::Completed, "{}", run2.summary());
    assert_eq!(delete_calls.load(Ordering::SeqCst), 0, "rejected tool never dispatched");
    assert_eq!(archive_calls.load(Ordering::SeqCst), 1);
    assert!(memory_path.exists(), "completed mission remembered");

    let audit = audit_timeline_file(&dir.join("bugs.jsonl"), &["SECRET_REASON"]).unwrap();
    audit.require_clean().unwrap();
    assert!(audit.operations.contains_key("hitl-answer-unmatched"), "{:?}", audit.operations);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn mission_checkpoint_corruption_recovers_or_fails_closed() {
    let request = "Research the depot figures; then compute the figure checksum; \
        finally write the figure summary note";
    let make_provider = || {
        MockProvider::from_fn(|req, _| {
            let results = tool_results(&req.messages);
            if req.step_id.starts_with("research-") && results.is_empty() {
                return Ok(ModelResponse::calls(vec![ToolCall::new(
                    "c1",
                    "count_figures",
                    serde_json::json!({}),
                )]));
            }
            if req.step_id.starts_with("research-") {
                return Ok(ModelResponse::text("Depot figures counted RESEARCHED"));
            }
            if req.step_id.starts_with("compute-") {
                return Ok(ModelResponse::text("Figure checksum abc RESULT"));
            }
            Ok(ModelResponse::text("Figure summary written WRITTEN"))
        })
    };
    let corrupt = |path: &PathBuf| {
        let mut value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        value["model_calls"] = serde_json::json!(999);
        std::fs::write(path, value.to_string()).unwrap();
    };

    // Primary corrupt, backup intact: resume recovers, tool once.
    {
        let dir = temp_dir("ckpt-backup");
        let sink = MonitorSink::to_file(dir.join("bugs.jsonl"));
        let tool_calls = Arc::new(AtomicUsize::new(0));
        let mut tools = SimpleToolRegistry::new();
        {
            let calls = Arc::clone(&tool_calls);
            tools.register(
                ToolSpec::new("count_figures", "Count", serde_json::json!({"type": "object"}))
                    .read_only(),
                move |_| {
                    calls.fetch_add(1, Ordering::SeqCst);
                    Ok("42".into())
                },
            );
        }
        let provider = make_provider();
        let config = MissionConfig {
            dag: DagPatternConfig {
                max_parallel: 1,
                max_model_calls: 2,
                sleep_backoff: false,
                checkpoint_dir: Some(dir.join("checkpoints")),
                ..Default::default()
            },
            bug_monitor: sink.clone(),
            ..Default::default()
        };
        let run1 =
            run_mission(request, &provider, &tools, None, &config, &CancellationToken::new())
                .unwrap();
        assert_eq!(run1.status, MissionStatus::BudgetExhausted, "{}", run1.summary());
        let primary = dir.join("checkpoints/research-depot-figures.json");
        assert!(primary.exists(), "node checkpoint written");
        corrupt(&primary);
        let mut config2 = config.clone();
        config2.dag.max_model_calls = 32;
        let run2 =
            run_mission(request, &provider, &tools, None, &config2, &CancellationToken::new())
                .unwrap();
        assert_eq!(run2.status, MissionStatus::Completed, "{}", run2.summary());
        assert_eq!(tool_calls.load(Ordering::SeqCst), 1, "dispatch ledger survived recovery");
        audit_timeline_file(&dir.join("bugs.jsonl"), &[])
            .unwrap()
            .require_clean()
            .unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    // Primary and backup corrupt: fail closed before any dispatch.
    {
        let dir = temp_dir("ckpt-both");
        let sink = MonitorSink::to_file(dir.join("bugs.jsonl"));
        let mut tools = SimpleToolRegistry::new();
        tools.register(
            ToolSpec::new("count_figures", "Count", serde_json::json!({"type": "object"}))
                .read_only(),
            |_| Ok("42".into()),
        );
        let provider = make_provider();
        let config = MissionConfig {
            dag: DagPatternConfig {
                max_parallel: 1,
                max_model_calls: 2,
                sleep_backoff: false,
                checkpoint_dir: Some(dir.join("checkpoints")),
                ..Default::default()
            },
            bug_monitor: sink.clone(),
            ..Default::default()
        };
        run_mission(request, &provider, &tools, None, &config, &CancellationToken::new())
            .unwrap();
        for entry in std::fs::read_dir(dir.join("checkpoints")).unwrap().flatten() {
            corrupt(&entry.path());
        }
        let calls_before = provider.call_count();
        let mut config2 = config.clone();
        config2.dag.max_model_calls = 32;
        let result =
            run_mission(request, &provider, &tools, None, &config2, &CancellationToken::new());
        assert!(result.is_err(), "corrupt checkpoint must fail closed");
        assert_eq!(provider.call_count(), calls_before, "no dispatch on corrupt resume");
        let audit = audit_timeline_file(&dir.join("bugs.jsonl"), &[]).unwrap();
        audit.require_clean().unwrap();
        assert!(
            audit.causes.contains_key("CHECKPOINT_CHECKSUM_MISMATCH_INTERNAL"),
            "{:?}",
            audit.causes
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn mission_config_faults_spend_no_model_calls() {
    let dir = temp_dir("config-faults");
    let sink = MonitorSink::to_file(dir.join("bugs.jsonl"));
    let provider = MockProvider::from_fn(|req, _| {
        Ok(ModelResponse::text(format!("done {}", req.step_id)))
    });
    let base = MissionConfig {
        dag: DagPatternConfig { sleep_backoff: false, ..Default::default() },
        bug_monitor: sink.clone(),
        ..Default::default()
    };

    // Typo'd final criterion: rejected before planning.
    let mut bad_criteria = base.clone();
    bad_criteria.final_criteria = vec!["contain:total".into()];
    assert!(run_mission(
        "Research the figures; write the summary note",
        &provider,
        &NoTools,
        None,
        &bad_criteria,
        &CancellationToken::new(),
    )
    .is_err());

    // Unplannable request and unterminated quote.
    for request in ["hi", "Research the figures; write the note \"ready"] {
        assert!(
            run_mission(request, &provider, &NoTools, None, &base, &CancellationToken::new())
                .is_err(),
            "{request:?} must fail closed"
        );
    }

    // Corrupt provenance memory: fail closed, do not run amnesiac.
    let memory_path = dir.join("memory.json");
    std::fs::write(&memory_path, "not json").unwrap();
    let mut bad_memory = base.clone();
    bad_memory.memory = Some(MissionMemoryConfig::new(&memory_path));
    assert!(run_mission(
        "Research the figures; write the summary note",
        &provider,
        &NoTools,
        None,
        &bad_memory,
        &CancellationToken::new(),
    )
    .is_err());

    assert_eq!(provider.call_count(), 0, "config faults spend no model calls");
    let audit = audit_timeline_file(&dir.join("bugs.jsonl"), &[]).unwrap();
    audit.require_clean().unwrap();
    for cause in [
        "MISSION_FINAL_CRITERIA_INVALID_CONFIG",
        "PLANNER_REQUEST_TOO_SHORT_CONFIG",
        "PLANNER_UNTERMINATED_QUOTE_CONFIG",
        "MISSION_MEMORY_LOAD_INTERNAL",
    ] {
        assert!(audit.causes.contains_key(cause), "missing {cause}: {:?}", audit.causes);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn mission_recalls_current_facts_and_supersedes_changed_result() {
    let dir = temp_dir("recall");
    let sink = MonitorSink::to_file(dir.join("bugs.jsonl"));
    let memory_path = dir.join("memory.json");
    // Seed: an old convention superseded by the current one. Only
    // the current fact may be recalled/injected.
    {
        let mut store = ProvenanceMemory::new();
        let old = store
            .remember(
                "ops",
                "Depot closing convention OLD_CONVENTION cash only",
                "ops:depot",
                0.8,
            )
            .unwrap();
        store
            .supersede(
                &old,
                "Depot closing convention DEPOT_CONVENTION cash plus card",
                "ops:depot",
                0.9,
            )
            .unwrap();
        store.save_to(&memory_path).unwrap();
    }

    let changed = Arc::new(AtomicBool::new(false));
    let phase = Arc::clone(&changed);
    let provider = MockProvider::from_fn(move |req, _| {
        if req.step_id.starts_with("write-") {
            let total = if phase.load(Ordering::SeqCst) { 1200 } else { 1000 };
            return Ok(ModelResponse::text(format!(
                "Depot closing total {total} written WRITTEN"
            )));
        }
        Ok(ModelResponse::text("Depot closing figures researched RESEARCHED"))
    });
    let request = "Research the depot closing figures; \
        finally write the depot closing summary note";
    let config = MissionConfig {
        dag: DagPatternConfig {
            max_parallel: 1,
            sleep_backoff: false,
            checkpoint_dir: Some(dir.join("checkpoints")),
            ..Default::default()
        },
        memory: Some(MissionMemoryConfig::new(&memory_path)),
        bug_monitor: sink.clone(),
        ..Default::default()
    };

    let run1 = run_mission(request, &provider, &NoTools, None, &config, &CancellationToken::new())
        .unwrap();
    assert_eq!(run1.status, MissionStatus::Completed, "{}", run1.summary());
    assert_eq!(run1.recalled.len(), 1, "only the current fact recalled");
    assert!(run1.recalled[0].record.text.contains("DEPOT_CONVENTION"));
    // The recalled fact reached the model; the superseded one did not.
    let prompts: Vec<String> = provider
        .requests()
        .iter()
        .flat_map(|r| r.messages.iter().map(|m| m.content.clone()))
        .collect();
    assert!(prompts.iter().any(|p| p.contains("DEPOT_CONVENTION")));
    assert!(prompts.iter().all(|p| !p.contains("OLD_CONVENTION")));

    // Same request, changed result (fresh checkpoints): the mission
    // record supersedes instead of duplicating.
    changed.store(true, Ordering::SeqCst);
    let _ = std::fs::remove_dir_all(dir.join("checkpoints"));
    let run2 = run_mission(request, &provider, &NoTools, None, &config, &CancellationToken::new())
        .unwrap();
    assert_eq!(run2.status, MissionStatus::Completed, "{}", run2.summary());
    assert!(
        matches!(run2.memory_upsert, Some(MemoryUpsert::Superseded { .. })),
        "{:?}",
        run2.memory_upsert
    );
    let store = ProvenanceMemory::load_from(&memory_path).unwrap();
    store.verify().unwrap();
    let mission_records: Vec<_> = store
        .current()
        .into_iter()
        .filter(|r| r.category == "mission")
        .collect();
    assert_eq!(mission_records.len(), 1);
    assert!(mission_records[0].text.contains("total 1200"));

    // Recalled/stored fact text never reaches the monitor timeline.
    let audit = audit_timeline_file(
        &dir.join("bugs.jsonl"),
        &["DEPOT_CONVENTION", "OLD_CONVENTION", "depot closing figures"],
    )
    .unwrap();
    audit.require_clean().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}
