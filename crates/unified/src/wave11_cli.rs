//! Wave 11 coordinator integration: skills registry, native agent
//! brain, agent training pack and engine detection wired into the
//! shipped binary (CLI + admin routes for the web frontend).
//! English-only surfaces. No external model is embedded: the brain
//! is the agent's own native parameter-trained router/planner.

use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use unified_skills::seed::{registry_with_adapters, Adapters};
use unified_skills::{ClosureAdapter, Registry, SearchFilter};

/// Registry with the media adapter bound to real native dispatch;
/// other engine skills stay descriptor-only until their section
/// dispatch is bound (honest count drops automatically).
pub fn bound_registry() -> Registry {
    let media = Arc::new(ClosureAdapter::new("ali-studio", |tool, args| {
        let name = if tool.contains('/') {
            tool.to_string()
        } else {
            format!("ali-studio/{tool}")
        };
        unified_media::dispatch_media_tool(&name, args)
            .map_err(|e| e.to_string())
    }));
    let adapters = Adapters {
        media: Some(media),
        ..Default::default()
    };
    registry_with_adapters(&adapters)
}

fn skill_json(d: &unified_skills::SkillDescriptor) -> Value {
    json!({
        "id": d.id, "name": d.name, "description": d.description,
        "category": d.category,
        "kind": if d.execution.is_native() { "native" } else { "engine" },
        "execution": d.execution.label(),
        "version": d.version, "tested": d.tested,
        "tags": d.tags, "tools": [],
    })
}

pub fn skills_admin_json(query: &str) -> Value {
    let reg = bound_registry();
    let q = query_param(query, "q").unwrap_or_default();
    let limit = query_param(query, "limit")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(200)
        .clamp(1, 1000);
    let filter = SearchFilter::default();
    let hits = reg.search(&q, &filter);
    let total = hits.len();
    let skills: Vec<Value> = hits.into_iter().take(limit).map(skill_json).collect();
    let report = reg.count_report();
    json!({
        "skills": skills, "total": total,
        "counts": serde_json::to_value(&report).unwrap_or(json!({})),
    })
}

pub fn query_param(query: &str, key: &str) -> Option<String> {
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k == key {
                return Some(
                    v.replace('+', " ")
                        .replace("%20", " ")
                        .replace("%2F", "/")
                        .replace("%2f", "/"),
                );
            }
        }
    }
    None
}

/// POST /admin/pipeline/plan: brain routes the request, native
/// make-video skill pipeline dry-runs + executes its native steps,
/// run persisted under data_dir for polling. Pixel rendering is
/// handed to the media engine and labelled, never faked.
pub fn pipeline_plan(data_dir: &Path, prompt: &str) -> Value {
    let brain = trained_brain(data_dir);
    let pred = brain.predict(prompt);
    let reg = bound_registry();
    let pipeline = unified_skills::seed::make_video_pipeline();
    let plan = unified_skills::dry_run(&reg, &pipeline);
    let run_id = format!(
        "run-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0)
    );
    let (steps, status, outputs) = match plan {
        Ok(plan) => {
            let input = json!({
                "script": {"topic": prompt, "points": [prompt], "target_seconds": 60},
                "publish": {"topic": prompt, "points": [prompt]}
            });
            let mut sink = unified_skills::VecSink::default();
            match unified_skills::run_pipeline(&reg, &pipeline, &input, &mut sink) {
                Ok(out) => {
                    let steps: Vec<Value> = plan
                        .steps
                        .iter()
                        .map(|s| {
                            json!({"id": s.node, "title": s.skill_id,
                                   "skill": s.skill_id, "detail": "",
                                   "status": "done", "progress": 100})
                        })
                        .collect();
                    (steps, "done", serde_json::to_value(&out.outputs).unwrap_or(json!({})))
                }
                Err(e) => (
                    plan.steps
                        .iter()
                        .map(|s| {
                            json!({"id": s.node, "title": s.skill_id,
                                   "skill": s.skill_id, "detail": "",
                                   "status": "pending", "progress": 0})
                        })
                        .collect(),
                    "failed",
                    json!({"error": format!("node {} failed: {}", e.failed_node, e.error.message)}),
                ),
            }
        }
        Err(errors) => (
            vec![],
            "failed",
            json!({"error": errors.join("; ")}),
        ),
    };
    let run = json!({
        "id": run_id, "title": prompt, "status": status,
        "created_at": unified_core::now_ms(),
        "progress": if status == "done" { 100 } else { 0 },
        "steps": steps, "outputs": outputs,
        "brain": {
            "section": pred.section, "confidence": pred.confidence,
            "tools": pred.tools.iter().map(|(t, p)| json!({"tool": t, "prob": p})).collect::<Vec<_>>(),
            "plan": pred.plan, "plan_score": pred.plan_score,
            "ask_first": pred.ask_first,
            "note": "native parameter-trained router; no external model embedded",
        },
        "rendered": false,
        "render_note": "native planning/authoring steps executed; pixel rendering runs through the media engine (studio render)",
    });
    persist_run(data_dir, &run);
    run
}

fn runs_path(data_dir: &Path) -> PathBuf {
    data_dir.join("pipeline-runs.json")
}

fn persist_run(data_dir: &Path, run: &Value) {
    let path = runs_path(data_dir);
    let mut runs: Vec<Value> = std::fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    runs.push(run.clone());
    if runs.len() > 50 {
        runs.drain(..runs.len() - 50);
    }
    let _ = std::fs::create_dir_all(data_dir);
    let _ = std::fs::write(&path, serde_json::to_string(&runs).unwrap_or_default());
}

pub fn pipeline_runs(data_dir: &Path) -> Value {
    let runs: Vec<Value> = std::fs::read_to_string(runs_path(data_dir))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    json!({ "runs": runs })
}

pub fn pipeline_run(data_dir: &Path, id: &str) -> Option<Value> {
    let runs: Vec<Value> = std::fs::read_to_string(runs_path(data_dir))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    runs.into_iter().find(|r| r["id"] == id)
}

/// Load persisted brain weights, or train natively (~seconds) and
/// persist under data_dir. Weights are the agent's own parameters.
pub fn trained_brain(data_dir: &Path) -> agent_brain::Brain {
    let path = data_dir.join("agent-brain.weights");
    if let Ok(brain) = agent_brain::Brain::load(&path) {
        return brain;
    }
    let mut brain = agent_brain::Brain::new_seeded(11);
    let train = agent_brain::data::train_set();
    let _ = brain.train_curriculum(&train, 14);
    let _ = std::fs::create_dir_all(data_dir);
    let _ = brain.save(&path);
    brain
}

/// Wave 15 registry wiring: the same skills/brain/engines surfaces
/// the CLI exposes, as JSON for MCP tools and admin routes, so no
/// connectable surface is CLI-only. Counts come from the registry
/// itself (`count_report`), never a hardcoded number.
pub fn skills_search_json(query: &str, limit: usize) -> Value {
    let reg = bound_registry();
    let hits = reg.search(query, &SearchFilter::default());
    let total = hits.len();
    let skills: Vec<Value> = hits
        .into_iter()
        .take(limit.clamp(1, 200))
        .map(skill_json)
        .collect();
    json!({
        "query": query,
        "total": total,
        "returned": skills.len(),
        "skills": skills,
        "counts": serde_json::to_value(reg.count_report()).unwrap_or(json!({})),
    })
}

/// One skill by exact id (GET /admin/skills/{id}); `None` is an
/// honest 404, never an invented descriptor.
pub fn skill_detail_json(id: &str) -> Option<Value> {
    let reg = bound_registry();
    let skill = reg.get(id)?;
    let d = skill.descriptor();
    let mut v = skill_json(d);
    v["executable"] = json!(skill.executable());
    v["mcp_tool"] = d.to_mcp_tool();
    Some(v)
}

/// Brain routing prediction (CLI `brain predict` parity). First call
/// in a fresh data dir trains natively and persists the weights,
/// exactly like the CLI and pipeline paths.
pub fn brain_predict_json(data_dir: &Path, request: &str) -> Value {
    let brain = trained_brain(data_dir);
    let p = brain.predict(request);
    json!({
        "section": p.section,
        "confidence": p.confidence,
        "tools": p.tools.iter()
            .map(|(t, pr)| json!({"tool": t, "prob": pr}))
            .collect::<Vec<_>>(),
        "skills": p.skills.iter()
            .map(|(t, pr)| json!({"skill": t, "prob": pr}))
            .collect::<Vec<_>>(),
        "plan": p.plan,
        "plan_score": p.plan_score,
        "ask_first": p.ask_first,
        "parameters": brain.param_count(),
        "note": "native parameter-trained router; no external model embedded",
    })
}

/// Engine detection (CLI `engines` parity): native vs engine-driven
/// labels come from the engines crate, never relabelled here.
pub fn engines_json() -> Value {
    let report = unified_engines::detect::DetectionReport::detect();
    let caps = unified_engines::capability_table(
        report.ffmpeg.present,
        report.blender.present,
    );
    json!({
        "summary": report.summary,
        "ffmpeg_present": report.ffmpeg.present,
        "blender_present": report.blender.present,
        "capabilities": caps.iter().map(|c| json!({
            "capability": c.capability,
            "execution": c.execution.label(),
        })).collect::<Vec<_>>(),
    })
}

pub fn skills_cli(args: &[String]) -> i32 {
    let sub = args.get(2).map(|s| s.as_str()).unwrap_or("count");
    let reg = bound_registry();
    match sub {
        "count" => {
            let report = reg.count_report();
            if args.iter().any(|a| a == "--json") {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&report).unwrap_or_default()
                );
            } else {
                for line in report.summary_lines() {
                    println!("{line}");
                }
            }
            0
        }
        "search" => {
            let q = args[3..]
                .iter()
                .filter(|a| !a.starts_with("--"))
                .cloned()
                .collect::<Vec<_>>()
                .join(" ");
            let hits = reg.search(&q, &SearchFilter::default());
            for d in hits.iter().take(50) {
                println!(
                    "{}  [{}]  {}",
                    d.id,
                    if d.execution.is_native() {
                        "native"
                    } else {
                        "engine"
                    },
                    d.name
                );
            }
            println!("{} match(es)", hits.len());
            0
        }
        _ => {
            eprintln!("usage: unified skills count|search <query> [--json]");
            2
        }
    }
}

pub fn brain_cli(args: &[String], data_dir: &Path) -> i32 {
    let sub = args.get(2).map(|s| s.as_str()).unwrap_or("eval");
    match sub {
        "predict" => {
            let req = args[3..].join(" ");
            if req.trim().is_empty() {
                eprintln!("usage: unified brain predict <request...>");
                return 2;
            }
            let brain = trained_brain(data_dir);
            let p = brain.predict(&req);
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({
                    "section": p.section, "confidence": p.confidence,
                    "tools": p.tools.iter().map(|(t, pr)| json!({"tool": t, "prob": pr})).collect::<Vec<_>>(),
                    "skills": p.skills.iter().map(|(t, pr)| json!({"skill": t, "prob": pr})).collect::<Vec<_>>(),
                    "plan": p.plan, "plan_score": p.plan_score,
                    "ask_first": p.ask_first,
                    "parameters": brain.param_count(),
                }))
                .unwrap_or_default()
            );
            0
        }
        "eval" => {
            let mut brain = agent_brain::Brain::new_seeded(11);
            let held = agent_brain::data::held_out_set();
            let before = brain.evaluate(&held);
            let train = agent_brain::data::train_set();
            let report = brain.train_curriculum(&train, 14);
            let after = brain.evaluate(&held);
            let _ = std::fs::create_dir_all(data_dir);
            let _ = brain.save(&data_dir.join("agent-brain.weights"));
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({
                    "parameters": brain.param_count(),
                    "train_examples": train.len(),
                    "held_out_examples": held.len(),
                    "epochs": 14, "final_loss": report.last_epoch_loss,
                    "before": {"section_accuracy": before.section_accuracy},
                    "after": {
                        "section_accuracy": after.section_accuracy,
                        "tool_micro_f1": after.tool_micro_f1,
                        "skill_micro_f1": after.skill_micro_f1,
                    },
                    "note": "native parameter training by gradient descent; no external model",
                }))
                .unwrap_or_default()
            );
            0
        }
        _ => {
            eprintln!("usage: unified brain predict <request...>|eval");
            2
        }
    }
}

pub fn agent_cli(args: &[String]) -> i32 {
    let sub = args.get(2).map(|s| s.as_str()).unwrap_or("summary");
    match sub {
        "summary" => {
            println!(
                "{}",
                serde_json::to_string_pretty(&agent_training::pack_summary())
                    .unwrap_or_default()
            );
            0
        }
        "prompt" => {
            let req = args[3..].join(" ");
            println!("{}", agent_training::system_prompt_for(&req, 3));
            0
        }
        _ => {
            eprintln!("usage: unified agent summary|prompt <request...>");
            2
        }
    }
}

pub fn engines_cli(_args: &[String]) -> i32 {
    let report = unified_engines::detect::DetectionReport::detect();
    for line in &report.summary {
        println!("{line}");
    }
    let caps = unified_engines::capability_table(
        report.ffmpeg.present,
        report.blender.present,
    );
    for c in &caps {
        println!("{}: {}", c.capability, c.execution.label());
    }
    0
}
