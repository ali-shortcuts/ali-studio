//! Wave-16 live mission scenarios in a real binary (scripted
//! in-process model; real tools, files, checkpoints, memory):
//!
//! A natural gold-shop closing request (quoted note text,
//!   meanwhile-parallel checksum, sub-workflow pack) with unknown
//!   tool, locked ledger, HTTP 429, and final-criteria repair;
//!   budget exhausts first, resume completes, identical repeat is
//!   checkpoint-served with idempotent memory
//! B configuration faults (typo'd final criterion, unterminated
//!   quote, corrupt memory) spend zero model calls
//!
//! Every scenario audits the monitor timeline (sequence, pairing,
//! parents, exact causes, no request/secret/result text leaked).
//!
//! Run: `cargo run -p unified-orchestration --example wave16_live`
//! Optional: `--work-dir=DIR`.
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use unified_orchestration::agent_loop::*;
use unified_orchestration::checkpoint::MemoryUpsert;
use unified_orchestration::mission::*;
use unified_orchestration::monitor::audit_timeline_file;
use unified_orchestration::MonitorSink;

fn tool_results(messages: &[Message]) -> Vec<String> {
    messages
        .iter()
        .filter(|m| m.role == "tool")
        .map(|m| m.content.clone())
        .collect()
}

fn main() {
    let mut dir = std::env::temp_dir().join(format!("unified-wave16-{}", std::process::id()));
    for arg in std::env::args().skip(1) {
        if let Some(d) = arg.strip_prefix("--work-dir=") {
            dir = PathBuf::from(d);
        } else {
            eprintln!("unknown argument: {arg}");
            std::process::exit(2);
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    println!("work_dir={}", dir.display());

    // ---------- A: natural mission, faults, budget resume ----------
    {
        let sink = MonitorSink::to_file(dir.join("a/bugs.jsonl"));
        std::fs::create_dir_all(dir.join("a")).unwrap();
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
                    Ok(values.iter().map(|v| v.as_i64().unwrap()).sum::<i64>().to_string())
                },
            );
        }
        {
            let calls = Arc::clone(&write_calls);
            let out_dir = dir.join("a");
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
                    ModelResponse::text(
                        "Closing pack verified against ledger totals 1000 VERIFIED",
                    )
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
                return Ok(ModelResponse::text(
                    "Closing note drafted around total 1000 WRITTEN",
                ));
            }
            if step.contains("compute-checksum") {
                return Ok(ModelResponse::text("Checksum of ledger totals abc RESULT"));
            }
            Ok(ModelResponse::text(format!("done {step}")))
        });
        let config = MissionConfig {
            dag: DagPatternConfig {
                max_parallel: 2,
                max_model_calls: 3,
                sleep_backoff: false,
                checkpoint_dir: Some(dir.join("a/checkpoints")),
                base: AgentLoopConfig {
                    max_provider_retries: 1,
                    max_repairs_per_step: 2,
                    ..Default::default()
                },
                ..Default::default()
            },
            final_criteria: vec!["contains_ci:closing total".into(), "min_words:4".into()],
            memory: Some(MissionMemoryConfig::new(dir.join("a/memory.json"))),
            bug_monitor: sink.clone(),
            ..Default::default()
        };
        let run1 = run_mission(request, &provider, &tools, None, &config, &CancellationToken::new())
            .unwrap();
        println!("[A] run1 {}", run1.summary());
        println!("[A] plan:\n{}", run1.plan.describe());
        assert_eq!(run1.status, MissionStatus::BudgetExhausted);
        assert!(!dir.join("a/memory.json").exists());

        let mut config2 = config.clone();
        config2.dag.max_model_calls = 64;
        let run2 =
            run_mission(request, &provider, &tools, None, &config2, &CancellationToken::new())
                .unwrap();
        println!("[A] run2 {}", run2.summary());
        assert_eq!(run2.status, MissionStatus::Completed);
        assert!(matches!(run2.memory_upsert, Some(MemoryUpsert::Created(_))));
        assert_eq!(ledger_calls.load(Ordering::SeqCst), 2);
        assert_eq!(write_calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            std::fs::read_to_string(dir.join("a/closing.txt")).unwrap(),
            "Gold shop closing\nTotal: 1000\nStatus: VERIFIED\n"
        );

        let calls_before = provider.call_count();
        let run3 =
            run_mission(request, &provider, &tools, None, &config2, &CancellationToken::new())
                .unwrap();
        println!("[A] run3 {}", run3.summary());
        assert_eq!(run3.status, MissionStatus::Completed);
        assert_eq!(provider.call_count(), calls_before, "repeat is checkpoint-served");
        assert!(matches!(run3.memory_upsert, Some(MemoryUpsert::Unchanged(_))));

        let audit = audit_timeline_file(
            &dir.join("a/bugs.jsonl"),
            &["gold shop sales", "SECRET_LEDGER", "SECRET_429", "Closing total 1000"],
        )
        .unwrap();
        audit.require_clean().unwrap();
        println!(
            "[A] monitor events={} operations={:?} causes={:?} audit=clean",
            audit.events,
            audit.operations.keys().collect::<Vec<_>>(),
            audit.causes.keys().collect::<Vec<_>>()
        );
    }

    // ---------- B: config faults spend no model calls ----------
    {
        std::fs::create_dir_all(dir.join("b")).unwrap();
        let sink = MonitorSink::to_file(dir.join("b/bugs.jsonl"));
        let provider =
            MockProvider::from_fn(|req, _| Ok(ModelResponse::text(format!("done {}", req.step_id))));
        let base = MissionConfig {
            dag: DagPatternConfig { sleep_backoff: false, ..Default::default() },
            bug_monitor: sink.clone(),
            ..Default::default()
        };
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
        assert!(run_mission(
            "Research the figures; write the note \"ready",
            &provider,
            &NoTools,
            None,
            &base,
            &CancellationToken::new(),
        )
        .is_err());
        std::fs::write(dir.join("b/memory.json"), "not json").unwrap();
        let mut bad_memory = base.clone();
        bad_memory.memory = Some(MissionMemoryConfig::new(dir.join("b/memory.json")));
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
        let audit = audit_timeline_file(&dir.join("b/bugs.jsonl"), &[]).unwrap();
        audit.require_clean().unwrap();
        println!(
            "[B] monitor events={} causes={:?} audit=clean provider_calls=0",
            audit.events,
            audit.causes.keys().collect::<Vec<_>>()
        );
    }
    println!(
        "{{\"scenario\":\"wave16-orchestration-live\",\"status\":\"passed\",\"work_dir\":\"{}\"}}",
        dir.display()
    );
    println!("wave16_live: all scenarios passed");
}
