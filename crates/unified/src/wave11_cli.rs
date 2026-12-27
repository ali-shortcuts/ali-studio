//! Wave 11 coordinator integration: skills registry, native agent
//! brain, agent training pack and engine detection wired into the
//! shipped binary (CLI + admin routes for the web frontend).
//! English-only surfaces. No external model is embedded: the brain
//! is the agent's own native parameter-trained router/planner.

use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use unified_skills::seed::{registry_with_adapters, Adapters};
use unified_skills::{ClosureAdapter, Registry, SearchFilter};

/// Registry with the media adapter bound to real native dispatch;
/// other engine skills stay descriptor-only until their section
/// dispatch is bound (honest count drops automatically).
pub fn bound_registry() -> Arc<Registry> {
    // Wave 21: building the 12k-skill registry per admin/MCP call
    // made every skills/pipeline request pay full construction.
    // The registry is immutable after binding, so cache it for the
    // process lifetime and share it.
    static CACHE: OnceLock<Arc<Registry>> = OnceLock::new();
    CACHE.get_or_init(|| {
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
        Arc::new(registry_with_adapters(&adapters))
    }).clone()
}

/// Strict `limit`/`offset` query validation (wave 21): a present but
/// invalid value is an error, never a silent default or clamp.
/// `limit=-1`, `limit=abc`, `limit=0`, and over-cap values all fail.
pub fn parse_limit_offset(query: &str, default_limit: usize,
                          max_limit: usize) -> Result<(usize, usize), String> {
    let parse = |key: &str, default: usize, min: usize, max: usize|
        -> Result<usize, String> {
        match query_param(query, key) {
            None => Ok(default),
            Some(raw) => {
                let n: usize = raw.parse().map_err(|_| format!(
                    "{key} must be an integer {min}..={max}, got {raw:?}"))?;
                if n < min || n > max {
                    return Err(format!(
                        "{key} must be an integer {min}..={max}, got {raw:?}"));
                }
                Ok(n)
            }
        }
    };
    Ok((parse("limit", default_limit, 1, max_limit)?,
        parse("offset", 0, 0, 100_000)?))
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

pub fn skills_admin_json(query: &str) -> Result<Value, String> {
    let reg = bound_registry();
    let q = query_param(query, "q").unwrap_or_default();
    if q.chars().count() > 500 {
        return Err("q must be at most 500 characters".into());
    }
    let (limit, offset) = parse_limit_offset(query, 200, 1000)?;
    let page = reg.search_page(&q, &SearchFilter::default(), offset, limit);
    let skills: Vec<Value> = page.hits.iter().map(|d| skill_json(d)).collect();
    let report = reg.count_report();
    Ok(json!({
        "skills": skills,
        "total": page.total_matches,
        "total_matches": page.total_matches,
        "returned": page.returned,
        "limit": page.limit,
        "offset": page.offset,
        "has_more": page.has_more,
        "registry_totals": serde_json::to_value(page.registry_totals)
            .unwrap_or(json!({})),
        "counts": serde_json::to_value(&report).unwrap_or(json!({})),
    }))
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

/// Execute the native make-video pipeline with the prompt fed as
/// the `topic` runtime input of the script/publish nodes. Wave 21
/// verify: this used to gate on `dry_run`, which validates with an
/// empty runtime, so every run failed validation with
/// "required input 'topic' is not fed" and executed nothing.
/// Validation must see the same runtime input execution gets.
pub fn execute_video_pipeline(
    prompt: &str,
) -> (Vec<Value>, &'static str, Value, u64) {
    let reg = bound_registry();
    let pipeline = unified_skills::seed::make_video_pipeline();
    let input = json!({
        "script": {"topic": prompt, "points": [prompt],
                   "target_seconds": 60},
        "publish": {"topic": prompt, "points": [prompt]}
    });
    let plan = match unified_skills::validate_pipeline(
        &reg, &pipeline, &input)
    {
        Ok(plan) => plan,
        Err(errors) => {
            return (vec![], "failed",
                    json!({"error": errors.join("; ")}), 0);
        }
    };
    let step = |node: &str, skill: &str, status: &str| json!({
        "id": node, "title": skill, "skill": skill, "detail": "",
        "status": status,
        "progress": if status == "done" { 100 } else { 0 },
    });
    let mut sink = unified_skills::VecSink::default();
    match unified_skills::run_pipeline(&reg, &pipeline, &input, &mut sink) {
        Ok(out) => {
            let steps = plan.steps.iter()
                .map(|s| step(&s.node, &s.skill_id, "done")).collect();
            (steps, "done",
             serde_json::to_value(&out.outputs).unwrap_or(json!({})), 100)
        }
        Err(e) => {
            let done = e.completed.len() as u64;
            let total = plan.steps.len().max(1) as u64;
            let steps = plan.steps.iter().map(|s| {
                let status = if e.completed.contains(&s.node) {
                    "done"
                } else if s.node == e.failed_node {
                    "failed"
                } else {
                    "pending"
                };
                step(&s.node, &s.skill_id, status)
            }).collect();
            (steps, "failed",
             json!({"error": format!("node {} failed: {}",
                                     e.failed_node, e.error.message),
                    "completed": e.completed}),
             done * 100 / total)
        }
    }
}

/// POST /admin/pipeline/plan: brain routes the request, native
/// make-video skill pipeline dry-runs + executes its native steps,
/// run persisted under data_dir for polling. Pixel rendering is
/// handed to the media engine and labelled, never faked.
pub fn pipeline_plan(data_dir: &Path, prompt: &str) -> Result<Value, String> {
    // Bounded prompt + a shorter brain budget than CLI predict: an
    // HTTP plan request must answer (or honestly 503) instead of
    // hanging behind first-run training (wave 21 pipeline hang).
    if prompt.trim().is_empty() || prompt.chars().count() > 8000 {
        return Err("pipeline_plan: prompt must be 1..=8000 characters".into());
    }
    let brain = trained_brain_with_timeout(
        data_dir, Duration::from_millis(10_000))?;
    let pred = brain.predict(prompt);
    let run_id = format!(
        "run-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0)
    );
    let (steps, status, outputs, progress) =
        execute_video_pipeline(prompt);
    let run = json!({
        "id": run_id, "title": prompt, "status": status,
        "created_at": unified_core::now_ms(),
        "progress": progress,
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
    Ok(run)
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

// ---------------------------------------------------------------------------
// Wave 21 brain access. The old path trained the full 36,780-example
// curriculum (14 epochs) synchronously on first predict, with no
// progress and no bound: CLI and MCP `brain_predict` hung silently
// for minutes and blocked the serial MCP session. Now:
//   * persisted weights load directly (fast path);
//   * first run goes through the brain crate's own
//     `load_or_train_fast` (budgeted stratified curriculum, atomic
//     persist) with stage progress on stderr — never silent;
//   * the trained brain is cached in-process, so MCP/admin repeat
//     calls never reload or retrain;
//   * loading/training runs on a worker thread with a hard caller
//     timeout (`UNIFIED_BRAIN_TIMEOUT_MS`, default 15 s): on timeout
//     the caller gets an honest error instead of a hang, and in a
//     long-lived serve/mcp process the worker finishes into the
//     cache so a retry succeeds;
//   * `unified brain eval` remains the explicit full-training path
//     and replaces the quick weights with fully trained ones.
// ---------------------------------------------------------------------------

// Epochs for `load_or_train_fast`: release trains the shipped
// 14-epoch budgeted curriculum; debug uses the curriculum minimum
// so the test suite stays responsive.
#[cfg(not(debug_assertions))]
const BRAIN_FAST_EPOCHS: usize = 14;
#[cfg(debug_assertions)]
const BRAIN_FAST_EPOCHS: usize = 4;
const BRAIN_DEFAULT_TIMEOUT_MS: u64 = 15_000;
const BRAIN_MAX_REQUEST_CHARS: usize = 8000;

fn brain_timeout() -> Duration {
    let ms = std::env::var("UNIFIED_BRAIN_TIMEOUT_MS").ok()
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|n| (100..=120_000).contains(n))
        .unwrap_or(BRAIN_DEFAULT_TIMEOUT_MS);
    Duration::from_millis(ms)
}

fn brain_cache() -> &'static Mutex<HashMap<PathBuf, Arc<agent_brain::Brain>>> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, Arc<agent_brain::Brain>>>> =
        OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn brain_inflight() -> &'static Mutex<std::collections::HashSet<PathBuf>> {
    static INFLIGHT: OnceLock<Mutex<std::collections::HashSet<PathBuf>>> =
        OnceLock::new();
    INFLIGHT.get_or_init(|| Mutex::new(std::collections::HashSet::new()))
}

/// Progress line for first-run training (stderr only, so MCP
/// stdio stdout and CLI JSON stay clean). Pure formatter so the
/// exact wording is unit-tested.
fn brain_progress_line(stage: usize, epochs_done: usize, total: usize)
    -> String
{
    format!("brain: training stage {} — epoch {epochs_done}/{total}",
            stage + 1)
}

/// Load persisted weights, or train via the brain crate's
/// `load_or_train_fast` with progress. Runs on the worker thread;
/// never called directly by a caller that must stay responsive.
fn load_or_quick_train(path: &Path) -> Arc<agent_brain::Brain> {
    let mut last_stage = usize::MAX;
    let (brain, trained_now) = agent_brain::Brain::load_or_train_fast(
        path, 11, BRAIN_FAST_EPOCHS,
        &mut |stage, epochs_done, total| {
            if stage != last_stage {
                last_stage = stage;
                eprintln!("{}", brain_progress_line(stage, epochs_done, total));
            }
        });
    if trained_now {
        eprintln!("brain: training done; weights persisted for next time");
    }
    Arc::new(brain)
}

/// The trained brain for `data_dir`, cached in-process, with a hard
/// caller timeout. `Err` is an honest, retryable message — never a
/// silent hang.
pub fn trained_brain_with_timeout(
    data_dir: &Path,
    timeout: Duration,
) -> Result<Arc<agent_brain::Brain>, String> {
    let path = data_dir.join("agent-brain.weights");
    if let Some(brain) = brain_cache().lock()
        .unwrap_or_else(|e| e.into_inner()).get(&path).cloned()
    {
        return Ok(brain);
    }
    // One worker per weights path; concurrent callers wait on the
    // cache instead of starting duplicate training.
    let start_worker = {
        let mut inflight = brain_inflight().lock()
            .unwrap_or_else(|e| e.into_inner());
        inflight.insert(path.clone())
    };
    if start_worker {
        let worker_path = path.clone();
        std::thread::spawn(move || {
            // A panicking worker must clear the in-flight mark, or
            // every later caller would wait out its timeout forever.
            let loaded = std::panic::catch_unwind(
                std::panic::AssertUnwindSafe(
                    || load_or_quick_train(&worker_path)));
            if let Ok(brain) = loaded {
                brain_cache().lock().unwrap_or_else(|e| e.into_inner())
                    .insert(worker_path.clone(), brain);
            }
            brain_inflight().lock().unwrap_or_else(|e| e.into_inner())
                .remove(&worker_path);
        });
    }
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(brain) = brain_cache().lock()
            .unwrap_or_else(|e| e.into_inner()).get(&path).cloned()
        {
            return Ok(brain);
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "brain is still training (first run trains the native                  router); timed out after {} ms instead of hanging.                  Retry — in a long-lived serve/mcp process training                  continues in the background — or raise                  UNIFIED_BRAIN_TIMEOUT_MS, or run `unified brain eval`                  once to train fully",
                timeout.as_millis()));
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Replace the cached brain (full `brain eval` training) so later
/// predicts in this process use the fully trained weights.
fn cache_brain(data_dir: &Path, brain: agent_brain::Brain) {
    brain_cache().lock().unwrap_or_else(|e| e.into_inner())
        .insert(data_dir.join("agent-brain.weights"), Arc::new(brain));
}

/// Wave 15 registry wiring: the same skills/brain/engines surfaces
/// the CLI exposes, as JSON for MCP tools and admin routes, so no
/// connectable surface is CLI-only. Counts come from the registry
/// itself (`count_report`), never a hardcoded number.
pub fn skills_search_json(query: &str, limit: usize) -> Value {
    skills_search_page_json(query, limit, 0)
}

/// Skills search through the registry's own `search_page` (the
/// same paging the admin route uses), so MCP/CLI totals, has_more
/// and registry totals can never drift from the registry.
pub fn skills_search_page_json(query: &str, limit: usize, offset: usize)
    -> Value
{
    let reg = bound_registry();
    let page = reg.search_page(
        query, &SearchFilter::default(), offset, limit.clamp(1, 200));
    let skills: Vec<Value> = page.hits.iter().map(|d| skill_json(d)).collect();
    json!({
        "query": query,
        "total": page.total_matches,
        "total_matches": page.total_matches,
        "returned": page.returned,
        "limit": page.limit,
        "offset": page.offset,
        "has_more": page.has_more,
        "skills": skills,
        "counts": serde_json::to_value(reg.count_report()).unwrap_or(json!({})),
        "registry_totals": serde_json::to_value(page.registry_totals)
            .unwrap_or(json!({})),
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
pub fn brain_predict_json(data_dir: &Path, request: &str)
    -> Result<Value, String>
{
    brain_predict_json_with_timeout(data_dir, request, brain_timeout())
}

/// CLI predict may wait out first-run training (progress is on
/// stderr); MCP/admin keep the short default budget so a serial
/// session or HTTP request never hangs behind training.
pub fn brain_predict_json_with_timeout(
    data_dir: &Path, request: &str, timeout: Duration,
) -> Result<Value, String>
{
    let request = request.trim();
    if request.is_empty() {
        return Err("brain_predict: request is required".into());
    }
    if request.chars().count() > BRAIN_MAX_REQUEST_CHARS {
        return Err(format!(
            "brain_predict: request exceeds {BRAIN_MAX_REQUEST_CHARS} characters"));
    }
    let brain = trained_brain_with_timeout(data_dir, timeout)?;
    let p = brain.predict(request);
    Ok(json!({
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
        "trained_examples": brain.trained_examples,
        "note": "native parameter-trained router; no external model embedded; first predict quick-trains a bounded subset and persists it, `unified brain eval` trains fully",
    }))
}

/// Engine detection (CLI `engines` parity): native vs engine-driven
/// labels come from the engines crate, never relabelled here.
/// Engine detection spawns ffmpeg/blender probes; cache the report
/// for 60 s so admin/CLI/MCP repeats are instant (wave 21:
/// `GET /admin/engines` took 11 s, `engines probe` 5.9 s).
fn cached_detection() -> unified_engines::detect::DetectionReport {
    static CACHE: OnceLock<Mutex<Option<(
        Instant, unified_engines::detect::DetectionReport)>>> =
        OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(None));
    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, report)) = &*guard {
        if at.elapsed() < Duration::from_secs(60) {
            return report.clone();
        }
    }
    let report = unified_engines::detect::DetectionReport::detect();
    *guard = Some((Instant::now(), report.clone()));
    report
}

pub fn engines_json() -> Value {
    let report = cached_detection();
    let caps = unified_engines::capability_table(
        report.ffmpeg.present,
        report.blender.present,
    );
    let counts = unified_engines::inventory::counts(
        report.ffmpeg.present,
        report.blender.present,
    );
    json!({
        "summary": report.summary,
        "ffmpeg_present": report.ffmpeg.present,
        "blender_present": report.blender.present,
        "counts": counts,
        "capabilities": caps.iter().map(|c| json!({
            "capability": c.capability,
            "execution": c.execution.label(),
        })).collect::<Vec<_>>(),
    })
}

/// FFmpeg-native slice only: capability rows executed in Rust plus
/// the filter registry split. Compressed codecs stay engine-driven;
/// nothing here claims otherwise.
pub fn ffmpeg_native_json() -> Value {
    let report = cached_detection();
    let caps = unified_engines::capability_table(
        report.ffmpeg.present,
        report.blender.present,
    );
    let registry = unified_engines::native_graph::filter_registry();
    let native_filters: Vec<&str> = registry.iter()
        .filter(|f| f.native).map(|f| f.name.as_str()).collect();
    let engine_filters: Vec<&str> = registry.iter()
        .filter(|f| !f.native).map(|f| f.name.as_str()).collect();
    json!({
        "ffmpeg_present": report.ffmpeg.present,
        "counts": unified_engines::inventory::counts(
            report.ffmpeg.present, report.blender.present),
        "native_capabilities": caps.iter()
            .filter(|c| c.execution.is_native())
            .map(|c| c.capability.clone()).collect::<Vec<_>>(),
        "engine_capabilities": caps.iter()
            .filter(|c| !c.execution.is_native())
            .map(|c| json!({"capability": c.capability,
                            "execution": c.execution.label()}))
            .collect::<Vec<_>>(),
        "native_filters": native_filters,
        "engine_filters": engine_filters,
        "note": "native rows run in Rust on decoded/packet data; \
                 compressed codec decode/encode stays ffmpeg engine work",
    })
}

/// Browser-use status/probe (wave 17 wiring). Read-only: it never
/// launches a browser, creates a tab, or touches cookies/storage.
/// A CDP probe runs only when a port is explicitly supplied, and
/// only against the already-open browser on loopback; tab titles
/// and URLs are never returned, only the page-tab count.
pub fn browser_use_json(debug_port: Option<u16>) -> Value {
    use unified_website::one_browser;
    let executable = one_browser::find_browser_executable(None);
    let (reachable, browser, page_tabs, error) = match debug_port {
        None => (Value::Null, Value::Null, Value::Null,
                 json!("not probed: pass --port=N (CLI) or debug_port (MCP)")),
        Some(port) => match one_browser::probe_browser(port) {
            Ok(info) => {
                let tabs = one_browser::list_tabs(port)
                    .map(|t| t.iter().filter(|x| x.kind == "page").count());
                (json!(true), json!(info.browser),
                 tabs.map(|n| json!(n)).unwrap_or(Value::Null),
                 Value::Null)
            }
            Err(e) => (json!(false), Value::Null, Value::Null, json!(e)),
        },
    };
    json!({
        "section": "browser-use",
        "one_browser_rule": true,
        "launches_browser": false,
        "executable_found": executable.is_some(),
        "executable": executable.map(|p| p.display().to_string()),
        "candidates": one_browser::browser_candidates().iter()
            .map(|p| p.display().to_string()).collect::<Vec<_>>(),
        "debug_port": debug_port,
        "browser_reachable": reachable,
        "browser": browser,
        "page_tabs": page_tabs,
        "probe_error": error,
        "actions": ["navigate", "click", "type", "scroll", "drag",
                    "key", "wait", "screenshot"],
        "safety": "confirm-risky by default; sign-in/CAPTCHA/password \
                   surfaces are human-only; no eval, cookie, storage, \
                   download or upload action exists",
        "live_proven": false,
        "note": "loop/grounding/safety are fixture-proven; real-tab \
                 proof needs Ali's already-open browser",
    })
}

/// Computer-use status/probe (wave 17 wiring). Read-only capability
/// report from the core crate; live input is never claimed proven.
pub fn computer_use_json() -> Value {
    json!({
        "section": "computer-use",
        "capabilities": unified_core::computer_use::platform_capabilities(),
        "actions": ["click", "move", "drag", "type", "key", "scroll",
                    "wait", "screenshot", "launch_app"],
        "modes": ["observe_only", "approve_each", "auto_safe"],
        "safety": "destructive actions always need human approval; \
                   app/URL allowlists fail closed; launch_app off by default",
        "live_proven": false,
        "note": "dry-run executor and safety gates are unit-proven; \
                 live desktop input is unproven in this environment",
    })
}

fn print_json_or_lines(value: &Value, json_flag: bool, lines: &[String]) {
    if json_flag {
        println!("{}", serde_json::to_string_pretty(value).unwrap_or_default());
    } else {
        for line in lines {
            println!("{line}");
        }
    }
}

/// Parse `--port=N` / `--debug-port=N`; `Err` on a malformed value
/// so a typo never silently probes the wrong endpoint.
fn debug_port_arg(args: &[String]) -> Result<Option<u16>, String> {
    // Bug hunt 2026-12-26: a second port flag was silently ignored,
    // so the probe could hit a different endpoint than the last flag
    // the user typed suggested.
    let mut found: Option<u16> = None;
    for a in args {
        for prefix in ["--port=", "--debug-port="] {
            if let Some(v) = a.strip_prefix(prefix) {
                if found.is_some() {
                    return Err("port flag given more than once".into());
                }
                found = Some(v.parse::<u16>()
                    .ok()
                    .filter(|p| *p != 0)
                    .ok_or_else(|| format!(
                        "invalid {prefix}{v} (expected 1..=65535)"))?);
            }
        }
    }
    Ok(found)
}

fn probe_flags_ok(args: &[String], allow_port: bool) -> bool {
    args.iter().skip(3).all(|a| a == "--json"
        || a.starts_with("--config=")
        || (allow_port && (a.starts_with("--port=")
            || a.starts_with("--debug-port="))))
}

pub fn browser_use_cli(args: &[String], data_dir: &Path) -> i32 {
    let sub = args.get(2).map(|s| s.as_str()).unwrap_or("probe");
    match sub {
        "plan" | "actions" => surface_plan_actions_cli(args, data_dir, true),
        "probe" | "status" => {
            if !probe_flags_ok(args, true) {
                eprintln!("usage: unified browser-use probe [--port=N] [--json]");
                return 2;
            }
            let port = match debug_port_arg(args) {
                Ok(p) => p,
                Err(e) => {
                    eprintln!("browser-use: {e}");
                    return 2;
                }
            };
            let v = browser_use_json(port);
            let lines = vec![
                format!("browser-use: one-browser rule, never launches a browser"),
                format!("executable_found: {}", v["executable_found"]),
                format!("browser_reachable: {}", v["browser_reachable"]),
                format!("live_proven: false (fixture-proven; real tab pending)"),
            ];
            print_json_or_lines(&v, args.iter().any(|a| a == "--json"), &lines);
            0
        }
        "help" => {
            println!("usage: unified browser-use probe [--port=N] [--json]");
            println!("       unified browser-use plan --actions-file=F [--json] [objective...]");
            println!("       unified browser-use actions --actions-file=F [--port=N] \
                      [--mode=guide|do] [--approve] [--json] [objective...]");
            println!("probe is read-only; plan annotates; actions dispatch only \
                      into the one already-open tab (guide by default, \
                      sensitive review pauses, no launch, no sign-in automation)");
            0
        }
        _ => {
            eprintln!("usage: unified browser-use probe|plan|actions ... (try: unified browser-use help)");
            2
        }
    }
}

pub fn computer_use_cli(args: &[String], data_dir: &Path) -> i32 {
    let sub = args.get(2).map(|s| s.as_str()).unwrap_or("probe");
    match sub {
        "plan" | "actions" => surface_plan_actions_cli(args, data_dir, false),
        "probe" | "status" | "capabilities" => {
            if !probe_flags_ok(args, false) {
                eprintln!("usage: unified computer-use probe [--json]");
                return 2;
            }
            let v = computer_use_json();
            let caps = &v["capabilities"];
            let lines = vec![
                format!("computer-use: os={} dry_run={} input={} screenshot={}",
                        caps["os"], caps["dry_run"], caps["input"],
                        caps["screenshot"]),
                "live_proven: false (dry-run/safety unit-proven)".to_string(),
            ];
            print_json_or_lines(&v, args.iter().any(|a| a == "--json"), &lines);
            0
        }
        "help" => {
            println!("usage: unified computer-use probe [--json]");
            println!("       unified computer-use plan --actions-file=F [--json] [objective...]");
            println!("       unified computer-use actions --actions-file=F \
                      [--mode=guide|do] [--approve] [--dry-run] [--json] [objective...]");
            println!("probe/plan are read-only; live desktop execution fails \
                      closed (unproven); --dry-run is a labelled virtual desktop");
            0
        }
        _ => {
            eprintln!("usage: unified computer-use probe|plan|actions ... (try: unified computer-use help)");
            2
        }
    }
}

pub fn skills_cli(args: &[String]) -> i32 {
    let sub = args.get(2).map(|s| s.as_str()).unwrap_or("count");
    let json_flag = args.iter().any(|a| a == "--json");
    let unknown_flag = args.iter().skip(3).any(|a| a.starts_with("--")
        && a != "--json" && !a.starts_with("--config=")
        && !a.starts_with("--limit=") && !a.starts_with("--offset="));
    // Bug hunt 2026-12-26: duplicate --limit/--offset silently kept
    // the first, and both were dead flags on `skills count`.
    for key in ["--limit=", "--offset="] {
        if args.iter().filter(|a| a.starts_with(key)).count() > 1 {
            eprintln!("usage: unified skills search <query> [--limit=1..200] [--offset=N] [--json] ({key} given more than once)");
            return 2;
        }
        if sub == "count" && args.iter().any(|a| a.starts_with(key)) {
            eprintln!("usage: unified skills count [--json] ({key} does not apply to count)");
            return 2;
        }
    }
    let page_arg = |key: &str, default: usize, lo: usize, hi: usize|
        -> Result<usize, ()> {
        match args.iter().find_map(|a| a.strip_prefix(key)) {
            None => Ok(default),
            Some(raw) => raw.parse::<usize>()
                .ok().filter(|n| (lo..=hi).contains(n)).ok_or(()),
        }
    };
    let (limit, offset) = match (page_arg("--limit=", 50, 1, 200),
                                 page_arg("--offset=", 0, 0, 100_000)) {
        (Ok(l), Ok(o)) => (l, o),
        _ => {
            eprintln!("usage: unified skills search <query> [--limit=1..200] [--offset=N] [--json]");
            return 2;
        }
    };
    if unknown_flag {
        eprintln!("usage: unified skills count|search <query> [--json]");
        return 2;
    }
    let reg = bound_registry();
    match sub {
        "count" => {
            if args.iter().skip(3).any(|a| !a.starts_with("--")) {
                eprintln!("usage: unified skills count [--json]");
                return 2;
            }
            let report = reg.count_report();
            if json_flag {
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
            if q.trim().is_empty() {
                eprintln!("usage: unified skills search <query> [--json]");
                return 2;
            }
            if json_flag {
                println!("{}", serde_json::to_string_pretty(
                    &skills_search_page_json(&q, limit, offset))
                    .unwrap_or_default());
                return 0;
            }
            let page = reg.search_page(
                &q, &SearchFilter::default(), offset, limit);
            for d in page.hits.iter() {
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
            println!("{} match(es), showing {} (offset {}){}",
                page.total_matches, page.returned, page.offset,
                if page.has_more { ", more available" } else { "" });
            0
        }
        _ => {
            eprintln!("usage: unified skills count|search <query> [--json]");
            2
        }
    }
}

/// Free-text request tail (`brain predict`, `agent prompt`): the
/// global --config= flag is dropped, `--` makes the rest literal,
/// and any other --flag is a usage error instead of silently
/// becoming part of the request text (bug hunt 2026-12-26).
fn request_text(args: &[String]) -> Result<String, String> {
    let mut words: Vec<&str> = Vec::new();
    let mut literal = false;
    for a in &args[3.min(args.len())..] {
        if literal {
            words.push(a);
        } else if a == "--" {
            literal = true;
        } else if a.starts_with("--config=") {
            continue;
        } else if a.starts_with("--") {
            return Err(format!("unknown flag {a}"));
        } else {
            words.push(a);
        }
    }
    Ok(words.join(" "))
}

/// Extra tail arguments beyond the allowed exact flags / --config=,
/// for subcommands that take no free arguments.
fn extra_args<'a>(args: &'a [String], allowed: &[&str]) -> Option<&'a str> {
    args.iter().skip(3).map(|a| a.as_str()).find(|a| {
        !a.starts_with("--config=") && !allowed.contains(a)
    })
}

pub fn brain_cli(args: &[String], data_dir: &Path) -> i32 {
    // No subcommand is a usage error, never a silent full training
    // run (`unified brain` used to hang in eval; wave 21).
    let Some(sub) = args.get(2).map(|s| s.as_str()) else {
        eprintln!("usage: unified brain predict <request...>|eval");
        return 2;
    };
    match sub {
        "predict" => {
            let req = match request_text(args) {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("brain predict: {e}");
                    return 2;
                }
            };
            if req.trim().is_empty() {
                eprintln!("usage: unified brain predict <request...>");
                return 2;
            }
            if !data_dir.join("agent-brain.weights").exists() {
                eprintln!("brain: first run — training the native router (progress below, persisted for next time)...");
            }
            match brain_predict_json_with_timeout(
                data_dir, &req, Duration::from_secs(300)) {
                Ok(v) => {
                    println!("{}", serde_json::to_string_pretty(&v)
                        .unwrap_or_default());
                    0
                }
                Err(e) => {
                    eprintln!("brain predict: {e}");
                    1
                }
            }
        }
        "eval" => {
            // A mistyped extra argument must not start full training.
            if let Some(extra) = extra_args(args, &[]) {
                eprintln!("brain eval: unexpected argument {extra:?}");
                return 2;
            }
            // Explicit full training: progress on stderr so it never
            // looks hung, results on stdout.
            eprintln!("brain eval: training fully on the native dataset                        (this is the slow, explicit path)...");
            let mut brain = agent_brain::Brain::new_seeded(11);
            let held = agent_brain::data::held_out_set();
            let before = brain.evaluate(&held);
            let train = agent_brain::data::train_set();
            let report = brain.train_curriculum(&train, 14);
            let after = brain.evaluate(&held);
            let _ = std::fs::create_dir_all(data_dir);
            let weights = data_dir.join("agent-brain.weights");
            let tmp = weights.with_extension(format!(
                "weights.tmp-{}-{}",
                std::process::id(),
                crate::next_tmp_seq()
            ));
            if brain.save(&tmp).is_ok()
                && crate::rename_replace(&tmp, &weights).is_err()
            {
                let _ = std::fs::remove_file(&tmp);
            }
            let params = brain.param_count();
            cache_brain(data_dir, brain);
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({
                    "parameters": params,
                    "train_examples": train.len(),
                    "held_out_examples": held.len(),
                    "epochs": 14, "final_loss": report.last_epoch_loss,
                    "seconds": report.seconds,
                    "before": {"section_accuracy": before.section_accuracy},
                    "after": {
                        "section_accuracy": after.section_accuracy,
                        "tool_micro_f1": after.tool_micro_f1,
                        "skill_micro_f1": after.skill_micro_f1,
                    },
                    "note": "native parameter training by gradient descent; no external model; weights persisted for predict",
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
            if let Some(extra) = extra_args(args, &[]) {
                eprintln!("agent summary: unexpected argument {extra:?}");
                return 2;
            }
            println!(
                "{}",
                serde_json::to_string_pretty(&agent_training::pack_summary())
                    .unwrap_or_default()
            );
            0
        }
        "prompt" => {
            let req = match request_text(args) {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("agent prompt: {e}");
                    return 2;
                }
            };
            if req.trim().is_empty() {
                eprintln!("usage: unified agent prompt <request...>");
                return 2;
            }
            println!("{}", agent_training::system_prompt_for(&req, 3));
            0
        }
        // Wave 21 ext tools (web/data/ops + code read-only slice):
        // same strict dispatcher as MCP/admin/repl.
        "tools" => {
            if let Some(extra) = extra_args(args, &["--json"]) {
                eprintln!("agent tools: unexpected argument {extra:?}");
                return 2;
            }
            let mut names: Vec<&str> =
                crate::ext_tools::EXT_TOOL_NAMES.to_vec();
            names.extend(["code_repo_map", "code_search", "code_review_diff"]);
            if args.iter().any(|a| a == "--json") {
                println!("{}", serde_json::to_string_pretty(&json!({
                    "tools": names,
                    "usage": "unified agent tool <name> [json-args]",
                })).unwrap_or_default());
            } else {
                for name in names { println!("{name}"); }
                println!("run one: unified agent tool <name> [json-args]");
            }
            0
        }
        "tool" => {
            let Some(name) = args.get(3).map(|s| s.as_str()) else {
                eprintln!("usage: unified agent tool <name> [json-args] (list: unified agent tools)");
                return 2;
            };
            let raw = args.get(4).map(|s| s.as_str()).unwrap_or("{}");
            if args.len() > 5 {
                eprintln!("usage: unified agent tool <name> [json-args]");
                return 2;
            }
            let tool_args: Value = match serde_json::from_str(raw) {
                Ok(v @ Value::Object(_)) => v,
                _ => {
                    eprintln!("agent tool: json-args must be a JSON object");
                    return 2;
                }
            };
            let result = if crate::ext_tools::is_ext_tool(name) {
                crate::ext_tools::ext_tool_dispatch(name, &tool_args)
            } else if crate::is_code_tool(name) {
                crate::code_tool_dispatch(name, &tool_args)
            } else {
                eprintln!("agent tool: unknown tool {name:?} (list: unified agent tools)");
                return 2;
            };
            match result {
                Ok(v) => {
                    println!("{}", serde_json::to_string_pretty(&v)
                        .unwrap_or_default());
                    0
                }
                Err(e) => { eprintln!("agent tool: {e}"); 1 }
            }
        }
        _ => {
            eprintln!("usage: unified agent summary|prompt <request...>|tools [--json]|tool <name> [json-args]");
            2
        }
    }
}

pub fn engines_cli(args: &[String]) -> i32 {
    // `engines --json` is probe --json (wave 21: documented form
    // used to exit 2 with usage).
    let sub = match args.get(2).map(|s| s.as_str()) {
        None | Some("--json") => "probe",
        Some(s) if s.starts_with("--config=") => "probe",
        Some(s) => s,
    };
    let json_flag = args.iter().any(|a| a == "--json");
    // Bug hunt 2026-12-26: unknown flags / extra words were ignored.
    if matches!(sub, "probe" | "status" | "ffmpeg-native") {
        let tail_start = if args.get(2).map(|s| s.as_str()) == Some(sub) {
            3
        } else {
            2
        };
        if let Some(extra) = args.iter().skip(tail_start)
            .map(|a| a.as_str())
            .find(|a| *a != "--json" && !a.starts_with("--config="))
        {
            eprintln!("engines {sub}: unexpected argument {extra:?}");
            return 2;
        }
    }
    match sub {
        // `engines` / `engines probe`: detection summary + the
        // honest capability table (34 rows at wave 17).
        "probe" | "status" => {
            if json_flag {
                println!("{}", serde_json::to_string_pretty(&engines_json())
                    .unwrap_or_default());
                return 0;
            }
            let report = cached_detection();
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
        "ffmpeg-native" => {
            let v = ffmpeg_native_json();
            let counts = &v["counts"];
            let lines = vec![
                format!("ffmpeg-native: {} capability rows ({} native, \
                         {} engine-driven, {} engine-absent-unproven)",
                        counts["capability_rows"], counts["native_rows"],
                        counts["engine_driven_rows"],
                        counts["engine_absent_unproven_rows"]),
                format!("native filters: {}",
                        v["native_filters"].as_array().map(|a| a.len()).unwrap_or(0)),
                format!("engine filters: {}",
                        v["engine_filters"].as_array().map(|a| a.len()).unwrap_or(0)),
                "compressed codecs stay ffmpeg engine work".to_string(),
            ];
            print_json_or_lines(&v, json_flag, &lines);
            0
        }
        "help" => {
            println!("usage: unified engines [probe|ffmpeg-native] [--json]");
            0
        }
        _ => {
            eprintln!("usage: unified engines [probe|ffmpeg-native] [--json]");
            2
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wave21_pipeline_topic_is_fed_and_steps_execute() {
        // Verify defect: dry_run validated with empty runtime, so
        // script/publish 'topic' was never fed and nothing ran.
        let (steps, status, outputs, progress) =
            execute_video_pipeline("Kabul bakery opening");
        assert_eq!(status, "done", "{outputs}");
        assert_eq!(progress, 100);
        assert_eq!(steps.len(), 9, "{steps:?}");
        assert!(steps.iter().all(|s| s["status"] == "done"),
                "{steps:?}");
        assert!(outputs.get("script").is_some(), "{outputs}");
        assert!(outputs.get("publish").is_some(), "{outputs}");
        assert!(!outputs.to_string().contains("is not fed"),
                "{outputs}");
    }

    #[test]
    fn wave17_probe_surfaces_are_honest_and_read_only() {
        // Browser-use: no port => no probe attempted, never launches.
        let v = browser_use_json(None);
        assert_eq!(v["launches_browser"], json!(false));
        assert_eq!(v["one_browser_rule"], json!(true));
        assert_eq!(v["live_proven"], json!(false));
        assert!(v["browser_reachable"].is_null());
        assert!(v["probe_error"].as_str().unwrap().contains("not probed"));
        // Computer-use: dry-run proven, live input never claimed.
        let v = computer_use_json();
        assert_eq!(v["live_proven"], json!(false));
        assert_eq!(v["capabilities"]["dry_run"], json!("proven"));
        assert_ne!(v["capabilities"]["input"], json!("proven"));
        // Engines: 34 rows, native + engine split adds up, and the
        // ffmpeg-native view agrees with the full table.
        let v = engines_json();
        let c = &v["counts"];
        assert_eq!(c["capability_rows"], json!(34));
        assert_eq!(
            c["native_rows"].as_u64().unwrap()
                + c["engine_driven_rows"].as_u64().unwrap()
                + c["engine_absent_unproven_rows"].as_u64().unwrap(),
            34
        );
        let n = ffmpeg_native_json();
        assert_eq!(n["counts"], v["counts"]);
        assert_eq!(
            n["native_capabilities"].as_array().unwrap().len() as u64,
            c["native_rows"].as_u64().unwrap()
        );
        assert!(!n["native_filters"].as_array().unwrap().is_empty());
        // Wave 20: loudnorm + vidstabdetect are native equivalents
        // (registry 64/64 native), no longer engine-only filters.
        assert!(n["native_filters"].as_array().unwrap()
            .iter().any(|f| f.as_str().map(|x| x.contains("loudnorm")).unwrap_or(false)),
            "{n}");
        // Port parsing fails closed on typos.
        let args = |s: &str| vec!["unified".into(), "browser-use".into(),
                                  "probe".into(), s.into()];
        assert_eq!(debug_port_arg(&args("--port=9222")).unwrap(), Some(9222));
        assert!(debug_port_arg(&args("--port=0")).is_err());
        assert!(debug_port_arg(&args("--port=abc")).is_err());
        assert_eq!(debug_port_arg(&args("--json")).unwrap(), None);
    }
}

// ---------------------------------------------------------------------------
// Wave 19: agent behavior surfaces (Skydive-style controls, honest wiring).
//
// One persisted behavior store (`<data_dir>/agent-surfaces.json`) backs the
// CLI, the MCP tools, the admin routes the web chat calls, so every surface
// sees the same settings, goals, usage budget and live timeline. Defaults
// are the safe ones: text input, guide mode (annotate, never dispatch),
// overlay cards on, sensitive review on, Esc-twice stop on.
//
// Honesty rules enforced here, not just documented:
// - guide mode executes nothing, on any surface;
// - browser actions dispatch only into the one already-open browser
//   (attach-existing-tab); no port / no browser / no tab is an error,
//   never a simulated success and never a launched second browser;
// - computer actions never touch a real desktop from this surface:
//   live input is unproven, so execution fails closed; an explicitly
//   requested dry run is labelled dry-run, never task success;
// - GitHub / browser / computer connectors inside a goal fail closed
//   through agent_core; external actions (push/publish/send) do not exist;
// - a corrupt store is an error, never silently reset over user state.
// ---------------------------------------------------------------------------

pub const BEHAVIOR_TOOL_NAMES: &[&str] = &[
    "goal_plan", "goal_run", "goal_status", "goal_resume", "goal_cancel",
    "goal_schedule", "goal_takeover", "browser_use_plan",
    "browser_use_actions", "computer_use_plan", "computer_use_actions",
    "behavior_inventory", "behavior_status", "behavior_settings",
    "behavior_stop", "behavior_timeline", "behavior_usage_continue",
];

pub fn is_behavior_tool(name: &str) -> bool {
    BEHAVIOR_TOOL_NAMES.contains(&name)
}

/// Behavior surfaces in the inventory (voice/text, guide/do, overlay,
/// stop, speeds, instructions, shortcut, sensitive review, budget,
/// timeline, goal, browser-use, computer-use). The inventory test
/// asserts its computed total equals this, so status/about/help
/// counts cannot drift from the inventory rows.
pub const BEHAVIOR_SURFACE_COUNT: usize = 13;

/// Wave-19 top-level/subcommand registry additions. Since wave-19
/// integration the base registry in wave10.rs carries these entries
/// natively (40 top-level commands); the completion/about surfaces
/// in main.rs still augment from this table as an idempotent safety
/// merge, so help, completions and counts cannot drift from dispatch.
pub const WAVE19_CLI_COMMANDS: &[(&str, &str, &[&str])] = &[
    ("goal", "agent goals 0-to-100: plan/run/status/resume/cancel/schedule",
     &["plan", "run", "status", "resume", "cancel", "schedule",
       "takeover", "stop", "connectors", "research", "schedule-list",
       "help"]),
    ("behavior", "agent behavior controls: voice/text, guide/do, overlay, speeds, budget",
     &["inventory", "status", "settings", "set", "timeline", "usage",
       "continue", "stop", "help"]),
    ("browser-use", "browser-use probe/plan/actions in the one already-open tab",
     &["probe", "status", "plan", "actions", "help"]),
    ("computer-use", "computer-use probe/plan/actions (live desktop fails closed)",
     &["probe", "status", "capabilities", "plan", "actions", "help"]),
];

/// Merge WAVE19_CLI_COMMANDS into a base capabilities object
/// (`{top_level_commands, subcommands, commands:[{name,summary,
/// subcommands}]}`) and recompute the counts from the merged list.
pub fn augment_cli_capabilities(base: &Value) -> Value {
    let mut commands: Vec<Value> = base["commands"].as_array()
        .cloned().unwrap_or_default();
    for (name, summary, subs) in WAVE19_CLI_COMMANDS {
        let entry = json!({ "name": name, "summary": summary,
                            "subcommands": subs });
        match commands.iter_mut()
            .find(|c| c["name"].as_str() == Some(name))
        {
            Some(existing) => *existing = entry,
            None => {
                // Keep behavior next to goal for readable listings.
                let pos = commands.iter()
                    .position(|c| c["name"].as_str() == Some("goal"))
                    .map(|i| i + 1).unwrap_or(commands.len());
                commands.insert(pos, entry);
            }
        }
    }
    let sub_total: usize = commands.iter()
        .map(|c| c["subcommands"].as_array().map(|a| a.len()).unwrap_or(0))
        .sum();
    json!({
        "version": base["version"].clone(),
        "top_level_commands": commands.len(),
        "subcommands": sub_total,
        "commands": commands,
    })
}

/// Merge the wave-19 commands into a shell completion script rendered
/// from the base registry. Idempotent per shell.
pub fn augment_completion_script(shell: &str, script: &str) -> String {
    let mut out = script.to_string();
    match shell {
        "bash" => {
            if !out.contains(" behavior ") {
                out = out.replacen(" goal browser-use ",
                    " goal behavior browser-use ", 1);
            }
            for (name, _, subs) in WAVE19_CLI_COMMANDS {
                let line = format!(
                    "      {name}) COMPREPLY=( $(compgen -W \"{}\" -- \"$cur\") ) ;;\n",
                    subs.join(" "));
                if out.contains(&line) {
                    continue;
                }
                // Replace a stale case line for this command, else
                // insert before the catch-all case.
                let stale = format!("      {name}) COMPREPLY=");
                if let Some(start) = out.find(&stale) {
                    if let Some(end) = out[start..].find("\n") {
                        out.replace_range(start..start + end + 1, &line);
                        continue;
                    }
                }
                out = out.replacen("      *) COMPREPLY=",
                    &format!("{line}      *) COMPREPLY="), 1);
            }
        }
        "zsh" => {
            if !out.contains("'behavior'") {
                out = out.replacen("'goal' 'browser-use'",
                    "'goal' 'behavior' 'browser-use'", 1);
            }
        }
        "fish" => {
            if !out.contains("-a behavior ") {
                out.push_str(
                    "complete -c unified -n __fish_use_subcommand -a behavior -d \"agent behavior controls: voice/text, guide/do, overlay, speeds, budget\"\n");
            }
            for (name, _, subs) in WAVE19_CLI_COMMANDS {
                let marker = format!("__fish_seen_subcommand_from {name} ");
                if !out.contains(&marker) {
                    out.push_str(&format!(
                        "complete -c unified -n \"{marker}\" -a \"{}\"\n",
                        subs.join(" ")));
                }
            }
        }
        "powershell" => {
            if !out.contains("'behavior'") {
                out = out.replacen("'goal', 'browser-use'",
                    "'goal', 'behavior', 'browser-use'", 1);
            }
        }
        _ => {}
    }
    out
}

fn now_ms_u64() -> u64 {
    unified_core::now_ms() as u64
}

fn surfaces_path(data_dir: &Path) -> PathBuf {
    data_dir.join("agent-surfaces.json")
}

fn default_settings() -> Value {
    json!({
        "input_mode": "text",
        "execution_mode": "guide",
        "overlay_annotations": true,
        "watch_cards": true,
        "cursor_speed": 1.0,
        "action_speed": 1.0,
        "custom_instructions": "",
        "shortcut": "ctrl+shift+space",
        "sensitive_review": true,
        "esc_twice_stop": true,
        "budget_max_actions": 100,
        "budget_max_tokens": 0,
    })
}

fn default_store() -> Value {
    json!({
        "version": 1,
        "settings": default_settings(),
        "usage": {
            "actions_used": 0, "tokens_used": 0,
            "paused_reason": Value::Null,
            "period_started_ms": now_ms_u64(),
            "note": "tokens are counted only when a provider reports them; \
                     0 budget means unlimited for that dimension",
        },
        "goals": [],
        "timeline": [],
        "seq": 0,
    })
}

/// Load the behavior store. A missing file is a fresh default; a corrupt
/// or wrong-shaped file fails closed so user state is never overwritten.
fn load_store(data_dir: &Path) -> Result<Value, String> {
    let path = surfaces_path(data_dir);
    if !path.exists() {
        return Ok(default_store());
    }
    let text = std::fs::read_to_string(&path)
        .map_err(|e| format!("agent-surfaces store unreadable: {e}"))?;
    let mut store: Value = serde_json::from_str(&text).map_err(|e| {
        format!("agent-surfaces store is corrupt ({e}); refusing to overwrite it")
    })?;
    if !store.is_object() || !store["settings"].is_object()
        || !store["goals"].is_array() || !store["timeline"].is_array()
    {
        return Err("agent-surfaces store has an unexpected shape; \
                    refusing to overwrite it".into());
    }
    // Fill any settings keys added after the store was written.
    let defaults = default_settings();
    if let (Some(s), Some(d)) = (store["settings"].as_object_mut(), defaults.as_object()) {
        for (k, v) in d {
            s.entry(k.clone()).or_insert_with(|| v.clone());
        }
    }
    if !store["usage"].is_object() {
        store["usage"] = default_store()["usage"].clone();
    }
    Ok(store)
}

fn save_store(data_dir: &Path, store: &Value) -> Result<(), String> {
    std::fs::create_dir_all(data_dir).map_err(|e| format!("data dir: {e}"))?;
    // Unique temp name + retrying rename: the old fixed
    // `agent-surfaces.json.tmp` collided between concurrent
    // processes/threads saving the same store, and a plain rename
    // over the existing store fails on Windows while antivirus or
    // another process briefly holds it open (see
    // crate::rename_replace).
    let tmp = data_dir.join(format!(
        "agent-surfaces.json.tmp-{}-{}",
        std::process::id(),
        crate::next_tmp_seq()
    ));
    let text = serde_json::to_string_pretty(store).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, text).map_err(|e| format!("agent-surfaces write: {e}"))?;
    crate::rename_replace(&tmp, &surfaces_path(data_dir)).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("agent-surfaces rename: {e}")
    })
}

fn timeline_push(store: &mut Value, surface: &str, kind: &str,
                 goal_id: Option<&str>, detail: &str) {
    let seq = store["seq"].as_u64().unwrap_or(0) + 1;
    store["seq"] = json!(seq);
    let detail: String = detail.chars().take(240).collect();
    if let Some(events) = store["timeline"].as_array_mut() {
        events.push(json!({
            "seq": seq, "at_ms": now_ms_u64(), "surface": surface,
            "kind": kind, "goal_id": goal_id, "detail": detail,
        }));
        if events.len() > 300 {
            events.drain(..events.len() - 300);
        }
    }
}

fn budget_state(store: &Value) -> Value {
    let s = &store["settings"];
    let u = &store["usage"];
    let max_a = s["budget_max_actions"].as_u64().unwrap_or(0);
    let max_t = s["budget_max_tokens"].as_u64().unwrap_or(0);
    let used_a = u["actions_used"].as_u64().unwrap_or(0);
    let used_t = u["tokens_used"].as_u64().unwrap_or(0);
    let exceeded = (max_a > 0 && used_a >= max_a) || (max_t > 0 && used_t >= max_t);
    json!({
        "max_actions": max_a, "actions_used": used_a,
        "actions_remaining": if max_a == 0 { Value::Null }
            else { json!(max_a.saturating_sub(used_a)) },
        "max_tokens": max_t, "tokens_used": used_t,
        "tokens_remaining": if max_t == 0 { Value::Null }
            else { json!(max_t.saturating_sub(used_t)) },
        "exceeded": exceeded,
        "paused_reason": u["paused_reason"],
        "paused": exceeded || !u["paused_reason"].is_null(),
    })
}

/// Validate a shortcut chord: modifiers + one key, or a bare F-key.
/// Normalized to lowercase `ctrl+shift+space` form.
pub fn validate_shortcut(raw: &str) -> Result<String, String> {
    let parts: Vec<String> = raw.split('+')
        .map(|p| p.trim().to_ascii_lowercase()).filter(|p| !p.is_empty()).collect();
    if parts.is_empty() || parts.len() > 4 {
        return Err(format!("invalid shortcut {raw:?} (example: ctrl+shift+space)"));
    }
    let (mods, key) = parts.split_at(parts.len() - 1);
    let key = &key[0];
    let key_ok = (key.chars().count() == 1
        && key.chars().next().is_some_and(|c| c.is_ascii_alphanumeric()))
        || matches!(key.as_str(), "space" | "escape" | "enter" | "tab"
            | "f1" | "f2" | "f3" | "f4" | "f5" | "f6" | "f7" | "f8"
            | "f9" | "f10" | "f11" | "f12");
    if !key_ok {
        return Err(format!("invalid shortcut key {key:?}"));
    }
    let mut seen = std::collections::BTreeSet::new();
    for m in mods {
        if !matches!(m.as_str(), "ctrl" | "alt" | "shift" | "meta") || !seen.insert(m.clone()) {
            return Err(format!("invalid shortcut modifier {m:?}"));
        }
    }
    if mods.is_empty() && !key.starts_with('f') {
        return Err("shortcut needs a modifier (ctrl/alt/shift/meta) \
                    or must be an F-key".into());
    }
    Ok(parts.join("+"))
}

/// Strict settings patch shared by CLI `behavior set`, MCP
/// `behavior_settings` and the web settings card. Unknown keys and
/// out-of-range values are errors; nothing is partially applied.
pub fn behavior_settings_update(data_dir: &Path, patch: &Value) -> Result<Value, String> {
    let obj = patch.as_object()
        .ok_or("settings patch must be a JSON object")?;
    if obj.is_empty() {
        return Err("settings patch is empty".into());
    }
    let mut store = load_store(data_dir)?;
    let mut next = store["settings"].clone();
    for (key, value) in obj {
        match key.as_str() {
            "input_mode" => {
                let v = value.as_str().filter(|v| matches!(*v, "voice" | "text"))
                    .ok_or("input_mode must be \"voice\" or \"text\"")?;
                next[key] = json!(v);
            }
            "execution_mode" => {
                let v = value.as_str().filter(|v| matches!(*v, "guide" | "do"))
                    .ok_or("execution_mode must be \"guide\" or \"do\"")?;
                next[key] = json!(v);
            }
            "overlay_annotations" | "watch_cards" | "sensitive_review"
            | "esc_twice_stop" => {
                let v = value.as_bool()
                    .ok_or_else(|| format!("{key} must be a boolean"))?;
                next[key] = json!(v);
            }
            "cursor_speed" | "action_speed" => {
                let v = value.as_f64().filter(|v| (0.25..=4.0).contains(v))
                    .ok_or_else(|| format!("{key} must be a number 0.25..=4"))?;
                next[key] = json!(v);
            }
            "custom_instructions" => {
                let v = value.as_str().ok_or("custom_instructions must be a string")?;
                if v.chars().count() > 2_000 {
                    return Err("custom_instructions exceeds 2000 characters".into());
                }
                next[key] = json!(v);
            }
            "shortcut" => {
                let v = value.as_str().ok_or("shortcut must be a string")?;
                next[key] = json!(validate_shortcut(v)?);
            }
            "budget_max_actions" => {
                let v = value.as_u64().filter(|v| *v <= 100_000)
                    .ok_or("budget_max_actions must be an integer 0..=100000 (0 = unlimited)")?;
                next[key] = json!(v);
            }
            "budget_max_tokens" => {
                let v = value.as_u64().filter(|v| *v <= 1_000_000_000)
                    .ok_or("budget_max_tokens must be an integer 0..=1000000000 (0 = unlimited)")?;
                next[key] = json!(v);
            }
            other => return Err(format!("unknown setting {other:?}")),
        }
    }
    store["settings"] = next;
    timeline_push(&mut store, "behavior", "settings_updated", None,
                  &format!("keys={}", obj.keys().cloned().collect::<Vec<_>>().join(",")));
    save_store(data_dir, &store)?;
    Ok(json!({
        "settings": store["settings"],
        "budget": budget_state(&store),
        "note": "voice input uses the browser speech API in web chat and \
                 fails closed where unavailable; guide mode never dispatches",
    }))
}

pub fn behavior_settings_json(data_dir: &Path) -> Result<Value, String> {
    let store = load_store(data_dir)?;
    Ok(json!({ "settings": store["settings"], "budget": budget_state(&store) }))
}

/// The behavior inventory: every Skydive-style control, where it is
/// wired, and its honest proof state. Counts are computed, not typed.
pub fn behavior_inventory_json(data_dir: &Path) -> Result<Value, String> {
    let store = load_store(data_dir)?;
    let row = |id: &str, cli: &str, mcp: &str, web: &str, state: &str, note: &str| json!({
        "id": id, "cli": cli, "mcp": mcp, "web": web, "state": state, "note": note,
    });
    let surfaces = vec![
        row("voice_text_toggle", "behavior set --input-mode=voice|text",
            "behavior_settings", "Agent card toggle + mic button",
            "browser_dependent",
            "web voice uses the browser SpeechRecognition API; unavailable \
             browsers fail closed to text, never fake a transcript"),
        row("guide_do_modes", "behavior set --mode=guide|do; goal run --mode=",
            "behavior_settings, goal_run, browser_use_actions, computer_use_actions",
            "Agent card Guide/Do segmented control", "wired",
            "guide annotates and dispatches nothing on every surface"),
        row("overlay_annotation_cards", "goal plan / browser-use plan / computer-use plan",
            "goal_plan, browser_use_plan, computer_use_plan",
            "overlay cards in the activity panel", "wired",
            "cards are data for the overlay; no real desktop overlay window exists yet"),
        row("stop_esc_twice", "behavior stop; goal cancel <id>",
            "behavior_stop, goal_cancel",
            "Stop button; Esc twice within 900ms", "wired",
            "stop cancels planned/paused goals and pauses usage; a running \
             synchronous goal cannot be interrupted mid-node"),
        row("cursor_action_speed", "behavior set --cursor-speed=N --action-speed=N",
            "behavior_settings", "Agent card sliders", "wired",
            "action speed scales wait/drag pacing in browser plans; cursor \
             speed is stored for the desktop driver and shown on cards"),
        row("custom_instructions", "behavior set --instructions=TEXT",
            "behavior_settings", "Agent card textarea", "wired",
            "stored instructions are attached to goal plans; they never \
             override safety gates"),
        row("shortcut", "behavior set --shortcut=ctrl+shift+space",
            "behavior_settings", "Agent card rebind + global key handler",
            "web_only",
            "the chord works inside web chat; no OS-global hotkey is registered"),
        row("sensitive_review_pause", "goal run (pauses), --approve=node,...",
            "goal_run, goal_resume", "approval card", "wired",
            "side-effect and external-connector nodes pause for review; \
             sign-in/CAPTCHA/password surfaces stay human-only"),
        row("usage_budget_pause_continue",
            "behavior usage|continue; goal resume --continue-budget",
            "behavior_status, behavior_usage_continue, goal_resume",
            "budget meter + Continue button", "wired",
            "action budget counted from executed nodes; tokens only when a \
             provider reports them"),
        row("live_timeline", "behavior timeline",
            "behavior_timeline, behavior_status",
            "live activity panel (polls behavior status)", "wired",
            "one persisted timeline across CLI/MCP/web; typed text and goal \
             text are never recorded, ids and counts only"),
        row("goal_plan_run_status_resume_cancel_schedule",
            "goal plan|run|status|resume|cancel|schedule|takeover",
            "goal_plan, goal_run, goal_status, goal_resume, goal_cancel, \
             goal_schedule, goal_takeover",
            "Plan goal + approval/takeover/watch cards", "wired",
            "local file/code/research goals run for real through agent_core; \
             browser/computer/GitHub connectors fail closed; schedules are \
             persisted and due-listed, no background daemon auto-runs them"),
        row("browser_use_plan_actions_probe",
            "browser-use plan|actions|probe",
            "browser_use_plan, browser_use_actions, browser_use_probe",
            "watch card (probe state)", "fail_closed_live",
            "actions dispatch only into the one already-open browser tab; \
             real-tab proof is still pending on Ali's browser"),
        row("computer_use_plan_actions_probe",
            "computer-use plan|actions|probe",
            "computer_use_plan, computer_use_actions, computer_use_probe",
            "watch card (capability state)", "fail_closed_live",
            "plan/classify/dry-run are real; live desktop input is unproven \
             and execution fails closed, never simulated as success"),
    ];
    let mut counts = std::collections::BTreeMap::new();
    for s in &surfaces {
        *counts.entry(s["state"].as_str().unwrap_or("").to_string())
            .or_insert(0usize) += 1;
    }
    Ok(json!({
        "surfaces": surfaces,
        "counts": { "total": surfaces.len(), "by_state": counts },
        "settings": store["settings"],
        "budget": budget_state(&store),
        "goals_total": store["goals"].as_array().map(|g| g.len()).unwrap_or(0),
        "live_proven": false,
        "note": "wired means the surface exists and is tested locally; \
                 live browser/desktop proof remains pending and labelled",
    }))
}

fn goal_summary(goal: &Value) -> Value {
    json!({
        "id": goal["id"], "objective": goal["objective"],
        "status": goal["status"], "workspace": goal["workspace"],
        "created_ms": goal["created_ms"], "updated_ms": goal["updated_ms"],
        "pending_approvals": goal["pending_approvals"],
        "approved": goal["approved"],
        "schedule": goal["schedule"],
        "nodes": goal["plan"].as_array().map(|p| p.len()).unwrap_or(0),
    })
}

pub fn behavior_status_json(data_dir: &Path) -> Result<Value, String> {
    let store = load_store(data_dir)?;
    let goals: Vec<Value> = store["goals"].as_array().cloned().unwrap_or_default()
        .iter().map(goal_summary).collect();
    let mut by_status = std::collections::BTreeMap::new();
    for g in &goals {
        *by_status.entry(g["status"].as_str().unwrap_or("").to_string())
            .or_insert(0usize) += 1;
    }
    let timeline: Vec<Value> = store["timeline"].as_array().cloned()
        .unwrap_or_default().into_iter().rev().take(50).collect();
    // Due schedules are reported, never auto-run: no daemon exists.
    let state_dir = data_dir.join("agent");
    let due = unified_orchestration::agent_core::ScheduleStore::load(&state_dir)
        .map(|s| s.due(now_ms_u64() / 1000)).unwrap_or_default();
    Ok(json!({
        "settings": store["settings"],
        "budget": budget_state(&store),
        "usage": store["usage"],
        "goals": goals,
        "goal_counts": { "total": goals.len(), "by_status": by_status },
        "schedules_due": due,
        "schedules_note": "due goals are listed for the host loop; \
                           nothing auto-runs without an explicit run/resume",
        "timeline": timeline,
        "browser_use": browser_use_json(None),
        "computer_use": computer_use_json(),
        "live_proven": false,
    }))
}

pub fn behavior_timeline_json(data_dir: &Path, limit: usize) -> Result<Value, String> {
    let store = load_store(data_dir)?;
    let events: Vec<Value> = store["timeline"].as_array().cloned()
        .unwrap_or_default().into_iter().rev()
        .take(limit.clamp(1, 300)).collect();
    Ok(json!({ "events": events, "returned": events.len() }))
}

/// Continue past a budget/stop pause: explicit human decision, counters
/// reset for a new period, timeline records it. Never automatic.
pub fn behavior_usage_continue_json(data_dir: &Path) -> Result<Value, String> {
    let mut store = load_store(data_dir)?;
    store["usage"]["actions_used"] = json!(0);
    store["usage"]["tokens_used"] = json!(0);
    store["usage"]["paused_reason"] = Value::Null;
    store["usage"]["period_started_ms"] = json!(now_ms_u64());
    timeline_push(&mut store, "behavior", "usage_continued", None,
                  "human continued past the usage pause; counters reset");
    save_store(data_dir, &store)?;
    Ok(json!({ "budget": budget_state(&store), "usage": store["usage"] }))
}

/// Stop: cancel every not-yet-finished goal and pause usage. Completed
/// goals stay completed; nothing is rewritten as success or failure.
pub fn behavior_stop_json(data_dir: &Path, goal_id: Option<&str>) -> Result<Value, String> {
    let mut store = load_store(data_dir)?;
    let mut stopped = Vec::new();
    if let Some(goals) = store["goals"].as_array_mut() {
        for goal in goals.iter_mut() {
            let id = goal["id"].as_str().unwrap_or("").to_string();
            if goal_id.is_some_and(|want| want != id) {
                continue;
            }
            let status = goal["status"].as_str().unwrap_or("");
            if matches!(status, "planned" | "guide_ready" | "paused_approval"
                | "paused_sensitive" | "paused_budget" | "paused_takeover"
                | "paused" | "paused_instruction" | "scheduled")
            {
                goal["status"] = json!("cancelled");
                goal["updated_ms"] = json!(now_ms_u64());
                stopped.push(id);
            }
        }
    }
    if let Some(want) = goal_id {
        if stopped.is_empty() {
            return Err(format!(
                "goal {want} is not in a stoppable state (unknown, completed or already cancelled)"));
        }
    }
    // Disable persisted schedules for stopped goals, like cancel.
    if !stopped.is_empty() {
        let state_dir = data_dir.join("agent");
        if let Ok(mut schedules) = ScheduleStore::load(&state_dir) {
            let mut changed = false;
            for job in schedules.jobs.iter_mut() {
                if stopped.contains(&job.id) && job.enabled {
                    job.enabled = false;
                    changed = true;
                }
            }
            if changed {
                let _ = schedules.save(&state_dir);
            }
        }
    }
    store["usage"]["paused_reason"] = json!("stopped");
    timeline_push(&mut store, "behavior", "stopped", goal_id,
                  &format!("stopped_goals={}", stopped.len()));
    save_store(data_dir, &store)?;
    Ok(json!({
        "stopped_goals": stopped,
        "budget": budget_state(&store),
        "note": "usage stays paused until behavior continue / usage continue",
    }))
}

/// Overlay annotation cards for a list of steps. When annotations are
/// off the list is empty and says why, so no surface invents cards.
fn overlay_cards(settings: &Value, steps: &[Value]) -> Value {
    if settings["overlay_annotations"].as_bool() != Some(true) {
        return json!({ "enabled": false, "cards": [],
                       "note": "overlay annotations are off in behavior settings" });
    }
    let cards: Vec<Value> = steps.iter().enumerate().map(|(i, step)| json!({
        "step": i + 1,
        "id": step["id"],
        "title": step["title"],
        "annotation": format!("Step {}: {}", i + 1,
            step["title"].as_str().unwrap_or("")),
        "action_kind": step["action_kind"],
        "risk": step["risk"],
        "requires_approval": step["requires_approval"],
        "cursor_speed": settings["cursor_speed"],
        "action_speed": settings["action_speed"],
    })).collect();
    json!({ "enabled": true, "cards": cards })
}

fn watch_card(settings: &Value, title: &str, status: &str, detail: &str) -> Value {
    if settings["watch_cards"].as_bool() != Some(true) {
        return Value::Null;
    }
    json!({ "kind": "watch", "title": title, "status": status, "detail": detail,
            "live_proven": false })
}

// ---------------------------------------------------------------------------
// Goal surfaces over agent_core (plan/run/status/resume/cancel/schedule/
// takeover). Typed caller nodes are accepted as JSON; without them the
// canonical research -> verify -> report plan runs for real, and the
// planner's proposed decomposition is shown as proposal only — write/code
// steps are never invented or faked without typed actions or a model.
// ---------------------------------------------------------------------------

use unified_orchestration::agent_core::{
    canonical_plan, plan_levels, route_goal, run_goal, video_brief, Action,
    ApprovalPolicy, GoalSpec, PlanNode, RunStatus as GoalRunStatus,
    ScheduleStore, ScheduledGoal, SideEffect,
};

fn node_step_json(node: &PlanNode) -> Value {
    let (kind, risk, approval) = match &node.action {
        Action::Research { .. } => ("research", "safe", false),
        Action::ReadFile { .. } => ("read_file", "safe", false),
        Action::VerifyText { .. } => ("verify", "safe", false),
        Action::Report => ("report", "safe", false),
        Action::WriteFile { .. } => ("write_file", "sensitive", true),
        Action::RunCommand { .. } => ("run_command", "sensitive", true),
        Action::Connector { connector, .. } => {
            let _ = connector;
            ("connector", "external_fail_closed", true)
        }
        Action::HttpGet { .. } => ("http_get", "safe", false),
        Action::MediaInspect { .. } => ("media_inspect", "safe", false),
        Action::Task { .. } => ("task", "sensitive", true),
        Action::Summarize { .. } => ("summarize", "safe", false),
        Action::Note { .. } => ("note", "safe", false),
    };
    json!({
        "id": node.id, "title": node.title, "depends_on": node.depends_on,
        "action_kind": kind, "risk": risk, "requires_approval": approval,
        "side_effect": format!("{:?}", node.action.side_effect()),
    })
}

fn strict_plan_nodes(raw: &Value) -> Result<Vec<PlanNode>, String> {
    let arr = raw.as_array().ok_or("nodes must be an array of plan nodes")?;
    if arr.is_empty() || arr.len() > 64 {
        return Err("nodes must contain 1..=64 plan nodes".into());
    }
    for node in arr {
        let obj = node.as_object().ok_or("each plan node must be an object")?;
        for key in obj.keys() {
            if !matches!(key.as_str(),
                "id" | "title" | "depends_on" | "action" | "role") {
                return Err(format!("unknown plan node field {key:?}"));
            }
        }
        let action = obj.get("action").and_then(Value::as_object)
            .ok_or("plan node action must be an object with an \"action\" tag")?;
        let tag = action.get("action").and_then(Value::as_str)
            .ok_or("plan node action needs an \"action\" tag")?;
        let allowed: &[&str] = match tag {
            "research" => &["action", "query"],
            "read_file" => &["action", "path"],
            "write_file" => &["action", "path", "content"],
            "run_command" => &["action", "argv"],
            "verify_text" => &["action", "text", "criteria"],
            "connector" => &["action", "connector", "request"],
            "http_get" => &["action", "url"],
            "media_inspect" => &["action", "path"],
            "task" | "summarize" => &["action", "instruction"],
            "note" => &["action", "text"],
            "report" => &["action"],
            other => return Err(format!("unknown plan action {other:?}")),
        };
        for key in action.keys() {
            if !allowed.contains(&key.as_str()) {
                return Err(format!("unknown field {key:?} for action {tag:?}"));
            }
        }
    }
    let nodes: Vec<PlanNode> = serde_json::from_value(raw.clone())
        .map_err(|e| format!("invalid plan nodes: {e}"))?;
    plan_levels(&nodes)?;
    Ok(nodes)
}


/// Wave 20: a video-making goal must produce a real video file or
/// fail honestly — never complete on a research/verify/report plan
/// with no artifact. Detection is deliberately narrow (a creation
/// verb plus a video noun) so research-about-video goals keep the
/// canonical plan.
pub fn is_video_objective(objective: &str) -> bool {
    let text = objective.to_ascii_lowercase();
    let noun = ["video", "clip", "movie", "reel", "mp4"]
        .iter().any(|w| text.contains(w));
    let verb = ["make", "create", "produce", "render", "generate", "build"]
        .iter().any(|w| text.contains(w));
    noun && verb
}

fn video_plan_nodes(spec: &GoalSpec) -> Vec<PlanNode> {
    // Wave 21 integration: the deterministic brief (real title,
    // timed script beats, music direction) rides in the
    // produce_video instruction exactly as canonical_plan embeds
    // it, so the stored plan itself carries title/script/music —
    // not only the raw objective. The runner additionally passes
    // the same brief structurally as AgentVideoRequest.brief.
    let brief = video_brief(&spec.objective);
    canonical_plan(spec, vec![PlanNode::new(
        "produce_video",
        "Produce the video file with the native agent-video pipeline",
        vec![],
        Action::Task { instruction: format!(
            "produce video file for goal: {}\n{}",
            spec.objective, brief.to_instruction_block()) },
    )])
}

/// Wave 21 integration: resolve the brief a video goal runs with.
/// The brief stored at plan time wins (the plan the user approved
/// is the plan that runs); goals planned before briefs were stored
/// (or typed produce_video nodes) get a fresh deterministic brief
/// from the objective instead of silently rendering brief-less.
fn goal_video_brief(goal: &Value) -> (Value, unified_media::agent_video::VideoBriefInput) {
    let stored = &goal["video_brief"];
    if stored.is_object() {
        if let Ok(brief) = serde_json::from_value::<
            unified_media::agent_video::VideoBriefInput>(stored.clone()) {
            if brief.title.as_deref().is_some_and(|t| !t.trim().is_empty())
                || !brief.script_lines.is_empty() {
                return (stored.clone(), brief);
            }
        }
    }
    let brief = video_brief(goal["objective"].as_str().unwrap_or(""));
    let value = serde_json::to_value(&brief).unwrap_or(json!({}));
    let input = serde_json::from_value(value.clone()).unwrap_or_default();
    (value, input)
}

#[allow(clippy::too_many_arguments)]
pub fn goal_plan_json(data_dir: &Path, objective: &str,
                      workspace: Option<&str>, acceptance: &[String],
                      nodes: Option<&Value>) -> Result<Value, String> {
    let workspace = match workspace {
        Some(w) if !w.trim().is_empty() => PathBuf::from(w),
        _ => std::env::current_dir().map_err(|e| format!("workspace: {e}"))?,
    };
    let state_dir = data_dir.join("agent");
    let mut spec = GoalSpec::intake(objective, workspace.clone(), state_dir)?;
    spec.acceptance = acceptance.to_vec();
    let route = route_goal(objective);
    // Planner decomposition is a proposal for the human/model; only
    // typed nodes (or the canonical research plan) are executable.
    let proposed: Vec<Value> = unified_orchestration::planner::plan_request(
        objective, &unified_orchestration::planner::PlannerConfig::default())
        .map(|plan| plan.expanded().unwrap_or_default().iter().map(|n| json!({
            "id": n.id(), "title": n.step.title,
            "kind": plan.kinds.get(n.id()).map(|k| k.as_str()).unwrap_or("generic"),
            "executable": false,
            "note": "proposal only; supply typed nodes or a connected model to execute",
        })).collect())
        .unwrap_or_default();
    let video_goal = nodes.is_none() && is_video_objective(objective);
    let brief_json = if video_goal {
        serde_json::to_value(video_brief(objective)).unwrap_or(json!({}))
    } else {
        Value::Null
    };
    let nodes = match nodes {
        Some(raw) => strict_plan_nodes(raw)?,
        None if video_goal => video_plan_nodes(&spec),
        None => canonical_plan(&spec, Vec::new()),
    };
    let levels = plan_levels(&nodes)?;
    let mut store = load_store(data_dir)?;
    let seq = store["seq"].as_u64().unwrap_or(0) + 1;
    let id = format!("goal-{}-{seq}", now_ms_u64());
    let steps: Vec<Value> = nodes.iter().map(node_step_json).collect();
    let goal = json!({
        "id": id, "objective": spec.objective,
        "workspace": workspace.display().to_string(),
        "status": "planned",
        "created_ms": now_ms_u64(), "updated_ms": now_ms_u64(),
        "acceptance": acceptance, "approved": [],
        "kind": if video_goal { "video" } else { "general" },
        "video_brief": brief_json.clone(),
        "pending_approvals": [], "schedule": Value::Null,
        "plan": serde_json::to_value(&nodes).unwrap_or(json!([])),
        "report": Value::Null,
    });
    if let Some(goals) = store["goals"].as_array_mut() {
        goals.push(goal.clone());
        if goals.len() > 100 {
            goals.drain(..goals.len() - 100);
        }
    }
    timeline_push(&mut store, "goal", "goal_planned", Some(&id),
                  &format!("nodes={} levels={}", nodes.len(), levels.len()));
    save_store(data_dir, &store)?;
    let settings = store["settings"].clone();
    Ok(json!({
        "goal": goal_summary(&goal),
        "route": serde_json::to_value(&route).unwrap_or(json!({})),
        "plan": steps, "levels": levels,
        "video_brief": brief_json,
        "proposed_steps": proposed,
        "custom_instructions": settings["custom_instructions"],
        "execution_mode": settings["execution_mode"],
        "overlay": overlay_cards(&settings, &steps),
        "watch": watch_card(&settings, "Goal planned", "planned",
            "Guide mode annotates only. Switch to Do and approve side-effect nodes to execute."),
        "next": "goal run <id> (guide: cards only) or goal run <id> --mode=do --approve=<node,...>",
    }))
}

fn find_goal_mut<'a>(store: &'a mut Value, id: &str) -> Result<&'a mut Value, String> {
    store["goals"].as_array_mut()
        .and_then(|goals| goals.iter_mut().find(|g| g["id"] == id))
        .ok_or_else(|| format!("unknown goal id {id:?}; list with goal status"))
}

fn goal_cards(settings: &Value, goal: &Value) -> Value {
    let status = goal["status"].as_str().unwrap_or("");
    let mut cards = Vec::new();
    if matches!(status, "paused_approval" | "paused_sensitive") {
        cards.push(json!({
            "kind": "approval", "goal_id": goal["id"], "status": status,
            "pending_approvals": goal["pending_approvals"],
            "detail": "Sensitive or side-effect nodes are paused for your review. \
                       Approve named nodes to continue; nothing ran yet for them.",
            "actions": ["approve_and_resume", "takeover", "cancel"],
        }));
    }
    if status == "paused_takeover" {
        cards.push(json!({
            "kind": "takeover", "goal_id": goal["id"], "status": status,
            "detail": "You have taken over. The agent is paused and will not \
                       act until you resume it.",
            "actions": ["resume", "cancel"],
        }));
    }
    if status == "paused_budget" {
        cards.push(json!({
            "kind": "budget", "goal_id": goal["id"], "status": status,
            "detail": "Usage budget reached. Continue explicitly to reset the \
                       period counters, or cancel.",
            "actions": ["continue_budget", "cancel"],
        }));
    }
    if let Some(watch) = watch_card(settings, "Goal watch", status,
        "Live timeline below mirrors CLI/MCP/web events for this goal.")
        .as_object().cloned()
    {
        let mut watch = Value::Object(watch);
        watch["goal_id"] = goal["id"].clone();
        cards.push(watch);
    }
    json!(cards)
}

#[allow(clippy::too_many_arguments)]
pub fn goal_run_json(data_dir: &Path, id: &str, approved: &[String],
                     execution_mode: Option<&str>, continue_budget: bool,
                     surface: &str) -> Result<Value, String> {
    if let Some(mode) = execution_mode {
        if !matches!(mode, "guide" | "do") {
            return Err("execution_mode must be \"guide\" or \"do\"".into());
        }
    }
    let mut store = load_store(data_dir)?;
    if continue_budget {
        store["usage"]["actions_used"] = json!(0);
        store["usage"]["tokens_used"] = json!(0);
        store["usage"]["paused_reason"] = Value::Null;
        store["usage"]["period_started_ms"] = json!(now_ms_u64());
        timeline_push(&mut store, surface, "usage_continued", Some(id),
                      "human continued past the usage pause");
    }
    let settings = store["settings"].clone();
    let mode = execution_mode
        .unwrap_or_else(|| settings["execution_mode"].as_str().unwrap_or("guide"))
        .to_string();
    // Snapshot goal fields before mutating the store.
    let goal = store["goals"].as_array()
        .and_then(|goals| goals.iter().find(|g| g["id"] == id).cloned())
        .ok_or_else(|| format!("unknown goal id {id:?}; list with goal status"))?;
    let status = goal["status"].as_str().unwrap_or("").to_string();
    if matches!(status.as_str(), "cancelled" | "completed") {
        return Err(format!("goal {id} is {status} and cannot run again; plan a new goal"));
    }
    let nodes: Vec<PlanNode> = serde_json::from_value(goal["plan"].clone())
        .map_err(|e| format!("stored plan for goal {id} is unreadable: {e}"))?;
    let steps: Vec<Value> = nodes.iter().map(node_step_json).collect();
    let paused_reply = |store: &mut Value, new_status: &str, pending: Vec<String>,
                        kind: &str, detail: &str|
     -> Result<Value, String> {
        {
            let goal = find_goal_mut(store, id)?;
            goal["status"] = json!(new_status);
            goal["pending_approvals"] = json!(pending);
            goal["updated_ms"] = json!(now_ms_u64());
        }
        timeline_push(store, surface, kind, Some(id), detail);
        save_store(data_dir, store)?;
        let goal = store["goals"].as_array()
            .and_then(|g| g.iter().find(|g| g["id"] == id).cloned())
            .unwrap_or(json!({}));
        Ok(json!({
            "goal": goal_summary(&goal), "executed": false,
            "execution_mode": mode,
            "overlay": overlay_cards(&settings, &steps),
            "cards": goal_cards(&settings, &goal),
            "budget": budget_state(store),
        }))
    };
    if status == "paused_takeover" && execution_mode.is_none() {
        // Resume must be explicit about mode so a takeover is never
        // silently overridden by a default run call.
        return paused_reply(&mut store, "paused_takeover", vec![],
            "takeover_held", "takeover held; resume with an explicit mode");
    }
    if mode == "guide" {
        return paused_reply(&mut store, "guide_ready", vec![],
            "goal_guide", "guide mode: annotation cards only, nothing dispatched");
    }
    let budget = budget_state(&store);
    if budget["exceeded"].as_bool() == Some(true)
        || budget["paused_reason"] == "budget"
        || budget["paused_reason"] == "stopped"
    {
        return paused_reply(&mut store, "paused_budget", vec![],
            "budget_paused", "usage budget or stop pause; continue explicitly");
    }
    // Merge approvals (stored + this call), validated against the plan.
    let mut approved_set: std::collections::BTreeSet<String> = goal["approved"]
        .as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
        .unwrap_or_default();
    for node_id in approved {
        if !nodes.iter().any(|n| &n.id == node_id) {
            return Err(format!("approved node {node_id:?} is not in goal {id}'s plan"));
        }
        approved_set.insert(node_id.clone());
    }
    // Sensitive review pause: side-effect / external nodes need named
    // approval before anything in their level runs.
    if settings["sensitive_review"].as_bool() == Some(true) {
        let pending: Vec<String> = nodes.iter()
            .filter(|n| n.action.side_effect() != SideEffect::ReadOnly
                && !approved_set.contains(&n.id))
            .map(|n| n.id.clone()).collect();
        if !pending.is_empty() {
            return paused_reply(&mut store, "paused_sensitive", pending,
                "sensitive_review_paused",
                "side-effect nodes await sensitive review approval");
        }
    }
    // Wave 20 video goals: execute the real agent-video pipeline.
    // Completion requires a verified non-empty MP4 on disk; any
    // failure is status=failed with the exact error, never a
    // completed goal with no file.
    let is_video_goal = goal["kind"].as_str() == Some("video")
        || nodes.iter().any(|n| n.id == "produce_video");
    if is_video_goal {
        if !approved_set.contains("produce_video") {
            return paused_reply(&mut store, "paused_approval",
                vec!["produce_video".to_string()],
                "video_approval_paused",
                "producing the video file needs named approval of the produce_video node");
        }
        let workspace = goal["workspace"].as_str().unwrap_or(".").to_string();
        let output_dir = PathBuf::from(&workspace)
            .join("goal-video").join(id);
        let mut req = unified_media::agent_video::AgentVideoRequest::new(
            goal["objective"].as_str().unwrap_or("").to_string());
        // Wave 21 integration: consume the orchestration brief in
        // the media pipeline (title/script/music fill absent
        // fields; explicit request fields would win).
        let (brief_json, brief_input) = goal_video_brief(&goal);
        req.brief = Some(brief_input);
        req.scene_count = Some(3);
        req.target_duration_secs = Some(12.0);
        let (new_status, report_json) =
            match unified_media::agent_video::run_agent_video(&req, &output_dir) {
                Ok(report) => {
                    let path = PathBuf::from(&report.video_path);
                    let bytes = std::fs::metadata(&path)
                        .map(|m| m.len()).unwrap_or(0);
                    if report.ok && bytes > 0 && bytes == report.video_bytes {
                        ("completed", json!({
                            "ok": true, "kind": "video",
                            "video_brief": brief_json.clone(),
                            "title": report.title,
                            "music_label": report.music_label,
                            "video_path": report.video_path,
                            "video_bytes": bytes,
                            "video_sha256": report.video_sha256,
                            "duration_secs": report.duration_secs,
                            "width": report.width, "height": report.height,
                            "qc": serde_json::to_value(&report.qc)
                                .unwrap_or(json!({})),
                            "honesty": report.honesty,
                        }))
                    } else {
                        ("failed", json!({
                            "ok": false, "kind": "video",
                            "video_brief": brief_json.clone(),
                            "error": "agent-video finished without a verified non-empty MP4",
                            "video_path": report.video_path,
                            "video_bytes": bytes,
                        }))
                    }
                }
                Err(e) => ("failed", json!({
                    "ok": false, "kind": "video",
                    "video_brief": brief_json.clone(),
                    "error": e,
                    "video_path": Value::Null,
                    "note": "no video file was produced; the goal is failed, not completed",
                })),
            };
        {
            let goal = find_goal_mut(&mut store, id)?;
            goal["status"] = json!(new_status);
            goal["approved"] = json!(approved_set.iter().collect::<Vec<_>>());
            goal["pending_approvals"] = json!([]);
            goal["report"] = report_json.clone();
            goal["updated_ms"] = json!(now_ms_u64());
        }
        let used = store["usage"]["actions_used"].as_u64().unwrap_or(0) + 1;
        store["usage"]["actions_used"] = json!(used);
        timeline_push(&mut store, surface, "goal_video_finished", Some(id),
                      &format!("status={new_status}"));
        save_store(data_dir, &store)?;
        let goal = store["goals"].as_array()
            .and_then(|g| g.iter().find(|g| g["id"] == id).cloned())
            .unwrap_or(json!({}));
        return Ok(json!({
            "goal": goal_summary(&goal), "executed": true,
            "execution_mode": mode,
            "report": report_json,
            "overlay": overlay_cards(&settings, &steps),
            "cards": goal_cards(&settings, &goal),
            "budget": budget_state(&store),
        }));
    }
    let workspace = goal["workspace"].as_str().unwrap_or(".").to_string();
    let mut spec = GoalSpec::intake(
        goal["objective"].as_str().unwrap_or(""),
        PathBuf::from(&workspace), data_dir.join("agent"))?;
    spec.acceptance = goal["acceptance"].as_array()
        .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
        .unwrap_or_default();
    spec.approval = ApprovalPolicy::RequireApproval;
    spec.approved = approved_set.clone();
    let report = run_goal(&spec, nodes.clone())?;
    let executed_nodes = report.node_outputs.len() + report.failed_nodes.len();
    let new_status = match report.status {
        GoalRunStatus::Completed => "completed",
        GoalRunStatus::Guided => "guide_ready",
        GoalRunStatus::PausedForApproval => "paused_approval",
        GoalRunStatus::Paused => "paused",
        GoalRunStatus::PausedForInstruction => "paused_instruction",
        GoalRunStatus::PausedBudget => "paused_budget",
        GoalRunStatus::PausedTakeover => "paused_takeover",
        GoalRunStatus::Cancelled => "cancelled",
        GoalRunStatus::Failed => "failed",
        GoalRunStatus::VerificationFailed => "verification_failed",
    };
    // Cap stored outputs; the full evidence stays in the run report
    // returned here, the store keeps a bounded watch copy.
    let mut report_json = serde_json::to_value(&report).unwrap_or(json!({}));
    if let Some(outputs) = report_json["node_outputs"].as_object_mut() {
        for (_, v) in outputs.iter_mut() {
            if let Some(text) = v.as_str() {
                *v = json!(text.chars().take(1_000).collect::<String>());
            }
        }
    }
    {
        let goal = find_goal_mut(&mut store, id)?;
        goal["status"] = json!(new_status);
        goal["approved"] = json!(approved_set.iter().collect::<Vec<_>>());
        goal["pending_approvals"] = json!(report.pending_approvals);
        goal["report"] = report_json.clone();
        goal["updated_ms"] = json!(now_ms_u64());
    }
    let used = store["usage"]["actions_used"].as_u64().unwrap_or(0)
        + executed_nodes as u64;
    store["usage"]["actions_used"] = json!(used);
    if (budget_state(&store)["exceeded"].as_bool() == Some(true)
        || new_status == "paused_budget")
        && new_status != "completed"
    {
        store["usage"]["paused_reason"] = json!("budget");
    }
    for event in &report.timeline {
        timeline_push(&mut store, surface, &format!("goal_{}", event.phase),
                      Some(id), &format!("{} {}", event.outcome,
                          event.node.as_deref().unwrap_or("")));
    }
    timeline_push(&mut store, surface, "goal_run_finished", Some(id),
                  &format!("status={new_status} executed_nodes={executed_nodes}"));
    save_store(data_dir, &store)?;
    let goal = store["goals"].as_array()
        .and_then(|g| g.iter().find(|g| g["id"] == id).cloned())
        .unwrap_or(json!({}));
    Ok(json!({
        "goal": goal_summary(&goal), "executed": true,
        "execution_mode": mode,
        "report": report_json,
        "overlay": overlay_cards(&settings, &steps),
        "cards": goal_cards(&settings, &goal),
        "budget": budget_state(&store),
    }))
}

pub fn goal_status_json(data_dir: &Path, id: Option<&str>) -> Result<Value, String> {
    let store = load_store(data_dir)?;
    let settings = store["settings"].clone();
    match id {
        Some(id) => {
            let goal = store["goals"].as_array()
                .and_then(|goals| goals.iter().find(|g| g["id"] == id).cloned())
                .ok_or_else(|| format!("unknown goal id {id:?}"))?;
            let nodes: Vec<PlanNode> = serde_json::from_value(goal["plan"].clone())
                .unwrap_or_default();
            let steps: Vec<Value> = nodes.iter().map(node_step_json).collect();
            Ok(json!({
                "goal": goal_summary(&goal), "plan": steps,
                "report": goal["report"],
                "overlay": overlay_cards(&settings, &steps),
                "cards": goal_cards(&settings, &goal),
                "budget": budget_state(&store),
            }))
        }
        None => Ok(json!({
            "goals": store["goals"].as_array().cloned().unwrap_or_default()
                .iter().map(goal_summary).collect::<Vec<_>>(),
            "budget": budget_state(&store),
        })),
    }
}

pub fn goal_cancel_json(data_dir: &Path, id: &str) -> Result<Value, String> {
    let mut store = load_store(data_dir)?;
    let status = {
        let goal = find_goal_mut(&mut store, id)?;
        let status = goal["status"].as_str().unwrap_or("").to_string();
        if status == "completed" {
            return Err(format!("goal {id} already completed; nothing to cancel"));
        }
        goal["status"] = json!("cancelled");
        goal["pending_approvals"] = json!([]);
        goal["updated_ms"] = json!(now_ms_u64());
        status
    };
    // Disable any persisted schedule for this goal.
    let state_dir = data_dir.join("agent");
    if let Ok(mut schedules) = ScheduleStore::load(&state_dir) {
        let mut changed = false;
        for job in schedules.jobs.iter_mut() {
            if job.id == id && job.enabled {
                job.enabled = false;
                changed = true;
            }
        }
        if changed {
            let _ = schedules.save(&state_dir);
        }
    }
    timeline_push(&mut store, "goal", "goal_cancelled", Some(id),
                  &format!("was={status}"));
    save_store(data_dir, &store)?;
    goal_status_json(data_dir, Some(id))
}

pub fn goal_takeover_json(data_dir: &Path, id: &str) -> Result<Value, String> {
    let mut store = load_store(data_dir)?;
    {
        let goal = find_goal_mut(&mut store, id)?;
        let status = goal["status"].as_str().unwrap_or("");
        if matches!(status, "completed" | "cancelled") {
            return Err(format!("goal {id} is {status}; takeover needs a live goal"));
        }
        goal["status"] = json!("paused_takeover");
        goal["updated_ms"] = json!(now_ms_u64());
    }
    timeline_push(&mut store, "goal", "goal_takeover", Some(id),
                  "human took over; agent paused");
    save_store(data_dir, &store)?;
    goal_status_json(data_dir, Some(id))
}

pub fn goal_schedule_json(data_dir: &Path, id: &str, delay_secs: u64,
                          every_secs: Option<u64>) -> Result<Value, String> {
    if delay_secs > 31_536_000 {
        return Err("delay_secs must be 0..=31536000".into());
    }
    if every_secs == Some(0) || every_secs.is_some_and(|e| e > 31_536_000) {
        return Err("every_secs must be 1..=31536000 when given".into());
    }
    let mut store = load_store(data_dir)?;
    let objective = {
        let goal = find_goal_mut(&mut store, id)?;
        let status = goal["status"].as_str().unwrap_or("");
        if matches!(status, "completed" | "cancelled") {
            return Err(format!("goal {id} is {status}; schedule a live goal"));
        }
        goal["objective"].as_str().unwrap_or("").to_string()
    };
    let state_dir = data_dir.join("agent");
    let mut schedules = ScheduleStore::load(&state_dir)?;
    schedules.jobs.retain(|job| job.id != id);
    let next_due = now_ms_u64() / 1000 + delay_secs;
    schedules.add(ScheduledGoal {
        id: id.to_string(), objective, every_secs,
        next_due_unix: next_due, enabled: true, runs: 0,
    })?;
    schedules.save(&state_dir)?;
    {
        let goal = find_goal_mut(&mut store, id)?;
        goal["status"] = json!("scheduled");
        goal["schedule"] = json!({
            "next_due_unix": next_due, "every_secs": every_secs,
            "enabled": true,
            "note": "persisted and due-listed; no background daemon auto-runs it",
        });
        goal["updated_ms"] = json!(now_ms_u64());
    }
    timeline_push(&mut store, "goal", "goal_scheduled", Some(id),
                  &format!("next_due_unix={next_due} every_secs={every_secs:?}"));
    save_store(data_dir, &store)?;
    goal_status_json(data_dir, Some(id))
}

// ---------------------------------------------------------------------------
// Browser-use / computer-use plan + actions surfaces. Planning is real
// validation + safety classification + overlay cards. Execution is
// fail-closed: browser actions go only into the one already-open tab
// through run_browser_use; computer actions never touch a real desktop
// from here (live input unproven), dry run only when explicitly asked
// and always labelled as such.
// ---------------------------------------------------------------------------

use unified_website::browser_use as bu;

fn strict_browser_actions(raw: &Value) -> Result<Vec<bu::BrowserAction>, String> {
    let arr = raw.as_array().ok_or("actions must be an array")?;
    if arr.is_empty() || arr.len() > 50 {
        return Err("actions must contain 1..=50 browser actions".into());
    }
    for action in arr {
        let obj = action.as_object().ok_or("each browser action must be an object")?;
        let tag = obj.get("type").and_then(Value::as_str)
            .ok_or("browser action needs a \"type\" tag")?;
        let allowed: &[&str] = match tag {
            "navigate" => &["type", "url"],
            "click" => &["type", "target", "button", "click_count", "modifiers"],
            "type" => &["type", "target", "text", "clear_first"],
            "scroll" => &["type", "target", "delta_x", "delta_y"],
            "drag" => &["type", "from", "to", "steps"],
            "key" => &["type", "keys"],
            "wait" => &["type", "millis"],
            "screenshot" => &["type"],
            other => return Err(format!(
                "unknown browser action {other:?} (no eval/cookie/storage/download action exists)")),
        };
        for key in obj.keys() {
            if !allowed.contains(&key.as_str()) {
                return Err(format!("unknown field {key:?} for browser action {tag:?}"));
            }
        }
    }
    serde_json::from_value(raw.clone())
        .map_err(|e| format!("invalid browser actions: {e}"))
}

fn browser_step_json(index: usize, action: &bu::BrowserAction,
                     settings: &Value) -> Value {
    // Validate against an empty perception: navigate/key/wait/scroll
    // rules are fully checked; element targets honestly report that
    // live perception is required instead of pretending to ground.
    let perception = bu::Perception::new(
        "about:blank", "", bu::Viewport::default(), (0.0, 0.0), None,
        Vec::new(), "");
    let policy = bu::BrowserUsePolicy::default();
    let (validation, safety) = match bu::validate_action(action, &perception, &policy) {
        Ok(validated) => {
            let decision = bu::evaluate_safety(&validated, &perception, &policy);
            ("valid", serde_json::to_value(&decision).unwrap_or(json!({})))
        }
        Err(e) => {
            let needs_live = matches!(action,
                bu::BrowserAction::Click { .. } | bu::BrowserAction::Drag { .. })
                || matches!(action, bu::BrowserAction::Type { target: Some(_), .. });
            (if needs_live { "needs_live_perception" } else { "invalid" },
             json!({ "decision": "unvalidated", "code": e.code,
                     "message": e.message }))
        }
    };
    let mut step = json!({
        "id": format!("browser-{}", index + 1),
        "title": action.summary(None),
        "action_kind": action.kind(),
        "risk": if matches!(action, bu::BrowserAction::Wait { .. }
            | bu::BrowserAction::Screenshot | bu::BrowserAction::Scroll { .. })
            { "safe" } else { "sensitive" },
        "requires_approval": !matches!(action, bu::BrowserAction::Wait { .. }
            | bu::BrowserAction::Screenshot),
        "validation": validation,
        "safety_preview": safety,
    });
    if let bu::BrowserAction::Wait { millis } = action {
        let speed = settings["action_speed"].as_f64().unwrap_or(1.0);
        step["effective_wait_ms"] = json!((*millis as f64 / speed) as u64);
    }
    step
}

pub fn browser_plan_json(data_dir: &Path, objective: &str,
                         actions: &Value) -> Result<Value, String> {
    if objective.trim().is_empty() || objective.chars().count() > 4_000 {
        return Err("objective must be 1..=4000 characters".into());
    }
    let actions = strict_browser_actions(actions)?;
    let mut store = load_store(data_dir)?;
    let settings = store["settings"].clone();
    let steps: Vec<Value> = actions.iter().enumerate()
        .map(|(i, a)| browser_step_json(i, a, &settings)).collect();
    timeline_push(&mut store, "browser-use", "browser_plan", None,
                  &format!("actions={}", actions.len()));
    save_store(data_dir, &store)?;
    Ok(json!({
        "objective": objective, "steps": steps,
        "overlay": overlay_cards(&settings, &steps),
        "execution_mode": settings["execution_mode"],
        "custom_instructions": settings["custom_instructions"],
        "watch": watch_card(&settings, "Browser-use plan", "planned",
            "Guide mode shows these cards only. Do mode dispatches into the one already-open tab."),
        "live_proven": false,
        "note": "element targets ground against live perception at run time; \
                 sign-in/CAPTCHA/password surfaces are human-only",
    }))
}

#[allow(clippy::too_many_arguments)]
pub fn browser_actions_json(data_dir: &Path, objective: &str, actions: &Value,
                            debug_port: Option<u16>, approved: bool,
                            execution_mode: Option<&str>) -> Result<Value, String> {
    let plan = browser_plan_json(data_dir, objective, actions)?;
    let actions = strict_browser_actions(actions)?;
    let mut store = load_store(data_dir)?;
    let settings = store["settings"].clone();
    let mode = execution_mode
        .unwrap_or_else(|| settings["execution_mode"].as_str().unwrap_or("guide"));
    if !matches!(mode, "guide" | "do") {
        return Err("execution_mode must be \"guide\" or \"do\"".into());
    }
    if mode == "guide" {
        timeline_push(&mut store, "browser-use", "browser_guide", None,
                      "guide mode: cards only, nothing dispatched");
        save_store(data_dir, &store)?;
        return Ok(json!({
            "executed": false, "execution_mode": "guide", "plan": plan,
            "note": "guide mode annotates; switch to do to dispatch",
        }));
    }
    if budget_state(&store)["paused"].as_bool() == Some(true) {
        timeline_push(&mut store, "browser-use", "budget_paused", None,
                      "usage pause blocks browser actions");
        save_store(data_dir, &store)?;
        return Ok(json!({
            "executed": false, "status": "paused_budget", "plan": plan,
            "budget": budget_state(&store),
            "cards": [{ "kind": "budget", "status": "paused_budget",
                        "actions": ["continue_budget", "cancel"] }],
        }));
    }
    let sensitive = actions.iter().any(|a| !matches!(a,
        bu::BrowserAction::Wait { .. } | bu::BrowserAction::Screenshot
        | bu::BrowserAction::Scroll { .. }));
    if sensitive && settings["sensitive_review"].as_bool() == Some(true) && !approved {
        timeline_push(&mut store, "browser-use", "sensitive_review_paused", None,
                      "browser actions await sensitive review approval");
        save_store(data_dir, &store)?;
        return Ok(json!({
            "executed": false, "status": "paused_sensitive", "plan": plan,
            "cards": [{ "kind": "approval", "status": "paused_sensitive",
                        "detail": "Review the overlay cards, then approve to dispatch into the one already-open tab.",
                        "actions": ["approve_and_run", "takeover", "cancel"] }],
        }));
    }
    // Fail closed: no port, no already-open browser, or no matching tab
    // is an error. A browser/tab is never launched or created here.
    let port = debug_port.ok_or(
        "BROWSER_UNAVAILABLE: pass debug_port of the one already-open browser; \
         no browser is launched for you")?;
    let mut driver = bu::CdpBrowserDriver::attach_existing_tab(
        port, &bu::TabSelector::FirstPage)?;
    // Action speed paces waits and drag interpolation in the real run.
    let speed = settings["action_speed"].as_f64().unwrap_or(1.0);
    let paced: Vec<bu::BrowserAction> = actions.into_iter().map(|a| match a {
        bu::BrowserAction::Wait { millis } => bu::BrowserAction::Wait {
            millis: ((millis as f64 / speed) as u64).min(bu::MAX_WAIT_MILLIS),
        },
        bu::BrowserAction::Drag { from, to, steps } => bu::BrowserAction::Drag {
            from, to,
            steps: ((steps as f64 * speed).round() as u8).clamp(1, 60),
        },
        other => other,
    }).collect();
    let mut decisions: Vec<bu::PlanDecision> = paced.into_iter()
        .map(bu::PlanDecision::act).collect();
    decisions.push(bu::PlanDecision::Done {
        summary: "scripted browser actions finished".into(), expectation: None,
    });
    let mut planner = bu::ScriptedPlanner::new(decisions);
    let mut approver = |_req: &bu::ApprovalRequest| {
        if approved { bu::ApprovalDecision::Approve }
        else { bu::ApprovalDecision::Deny }
    };
    let policy = bu::BrowserUsePolicy::default();
    let mut monitor: Vec<unified_website::WebsiteMonitorEvent> = Vec::new();
    let report = bu::run_browser_use(
        &mut driver, &mut planner, &mut approver, &policy, objective, &mut monitor)?;
    let used = store["usage"]["actions_used"].as_u64().unwrap_or(0)
        + u64::from(report.steps_executed);
    store["usage"]["actions_used"] = json!(used);
    timeline_push(&mut store, "browser-use", "browser_actions_finished", None,
                  &format!("status={:?} steps={}", report.status,
                           report.steps_executed));
    save_store(data_dir, &store)?;
    Ok(json!({
        "executed": report.steps_executed > 0,
        "execution_mode": "do",
        "report": serde_json::to_value(&report).unwrap_or(json!({})),
        "plan": plan,
        "budget": budget_state(&store),
        "live_proven": false,
        "note": "report is from the real tab loop; live proof is recorded \
                 only after Ali's browser run is reviewed",
    }))
}

use unified_core::computer_use as cu;

fn strict_computer_actions(raw: &Value) -> Result<Vec<cu::Action>, String> {
    let arr = raw.as_array().ok_or("actions must be an array")?;
    if arr.is_empty() || arr.len() > 50 {
        return Err("actions must contain 1..=50 computer actions".into());
    }
    arr.iter().map(|a| {
        let obj = a.as_object().ok_or("each computer action must be an object")?;
        let tag = obj.get("type").and_then(Value::as_str)
            .ok_or("computer action needs a \"type\" tag")?;
        let allowed: &[&str] = match tag {
            "click" | "double_click" => &["type", "x", "y", "button", "count", "keys"],
            "move" => &["type", "x", "y"],
            "drag" => &["type", "path", "keys"],
            "type" => &["type", "text", "sensitive"],
            "key" | "keypress" => &["type", "keys"],
            "scroll" => &["type", "x", "y", "scroll_x", "scroll_y"],
            "wait" => &["type", "ms"],
            "screenshot" => &["type"],
            "launch_app" => &["type", "app_id"],
            other => return Err(format!("unknown computer action {other:?}")),
        };
        for key in obj.keys() {
            if !allowed.contains(&key.as_str()) {
                return Err(format!("unknown field {key:?} for computer action {tag:?}"));
            }
        }
        cu::Action::from_model_json(a)
    }).collect()
}

fn computer_step_json(index: usize, action: &cu::Action,
                      display: cu::Display) -> Value {
    let observation = cu::Observation::new(0, display);
    let policy = cu::SafetyPolicy::default();
    let gate = policy.evaluate(action, &observation);
    let assessment = cu::classify(action, Some(&observation));
    json!({
        "id": format!("computer-{}", index + 1),
        "title": action.redacted_summary(),
        "action_kind": action.kind_name(),
        "risk": format!("{:?}", assessment.level).to_ascii_lowercase(),
        "requires_approval": action.is_mutating(),
        "validation": match action.validate(display) {
            Ok(()) => "valid".to_string(),
            Err(e) => format!("invalid: {e}"),
        },
        "gate_preview": serde_json::to_value(&gate).unwrap_or(json!({})),
    })
}

pub fn computer_plan_json(data_dir: &Path, objective: &str, actions: &Value,
                          width: Option<i32>, height: Option<i32>)
    -> Result<Value, String>
{
    if objective.trim().is_empty() || objective.chars().count() > 4_000 {
        return Err("objective must be 1..=4000 characters".into());
    }
    let actions = strict_computer_actions(actions)?;
    let display = cu::Display {
        width: width.unwrap_or(1920).clamp(320, 16_384),
        height: height.unwrap_or(1080).clamp(240, 16_384),
        scale_milli: 1000,
    };
    let mut store = load_store(data_dir)?;
    let settings = store["settings"].clone();
    let steps: Vec<Value> = actions.iter().enumerate()
        .map(|(i, a)| computer_step_json(i, a, display)).collect();
    timeline_push(&mut store, "computer-use", "computer_plan", None,
                  &format!("actions={}", actions.len()));
    save_store(data_dir, &store)?;
    Ok(json!({
        "objective": objective, "steps": steps,
        "display": { "width": display.width, "height": display.height },
        "overlay": overlay_cards(&settings, &steps),
        "execution_mode": settings["execution_mode"],
        "custom_instructions": settings["custom_instructions"],
        "capabilities": cu::platform_capabilities(),
        "watch": watch_card(&settings, "Computer-use plan", "planned",
            "Live desktop input is unproven; execution fails closed. Dry run is labelled and touches nothing."),
        "live_proven": false,
    }))
}

#[allow(clippy::too_many_arguments)]
pub fn computer_actions_json(data_dir: &Path, objective: &str, actions: &Value,
                             dry_run: bool, approved: bool,
                             execution_mode: Option<&str>,
                             width: Option<i32>, height: Option<i32>)
    -> Result<Value, String>
{
    let plan = computer_plan_json(data_dir, objective, actions, width, height)?;
    let actions = strict_computer_actions(actions)?;
    let mut store = load_store(data_dir)?;
    let settings = store["settings"].clone();
    let mode = execution_mode
        .unwrap_or_else(|| settings["execution_mode"].as_str().unwrap_or("guide"));
    if !matches!(mode, "guide" | "do") {
        return Err("execution_mode must be \"guide\" or \"do\"".into());
    }
    if mode == "guide" && !dry_run {
        timeline_push(&mut store, "computer-use", "computer_guide", None,
                      "guide mode: cards only, nothing dispatched");
        save_store(data_dir, &store)?;
        return Ok(json!({
            "executed": false, "execution_mode": "guide", "plan": plan,
            "note": "guide mode annotates; real desktop execution fails closed (live input unproven)",
        }));
    }
    if budget_state(&store)["paused"].as_bool() == Some(true) {
        save_store(data_dir, &store)?;
        return Ok(json!({
            "executed": false, "status": "paused_budget", "plan": plan,
            "budget": budget_state(&store),
            "cards": [{ "kind": "budget", "status": "paused_budget",
                        "actions": ["continue_budget", "cancel"] }],
        }));
    }
    let sensitive = actions.iter().any(|a| a.is_mutating());
    if sensitive && settings["sensitive_review"].as_bool() == Some(true)
        && !approved && !dry_run
    {
        timeline_push(&mut store, "computer-use", "sensitive_review_paused", None,
                      "computer actions await sensitive review approval");
        save_store(data_dir, &store)?;
        return Ok(json!({
            "executed": false, "status": "paused_sensitive", "plan": plan,
            "cards": [{ "kind": "approval", "status": "paused_sensitive",
                        "detail": "Review the overlay cards. Even approved, live desktop input fails closed until proven on the host.",
                        "actions": ["approve_and_run", "takeover", "cancel"] }],
        }));
    }
    if !dry_run {
        // Fail closed, always, from this surface: no proven live desktop
        // driver + human approver channel exists here yet.
        timeline_push(&mut store, "computer-use", "desktop_unavailable", None,
                      "live desktop execution refused (unproven)");
        save_store(data_dir, &store)?;
        return Err(format!(
            "DESKTOP_UNAVAILABLE: live desktop input is unproven in this \
             environment (input={:?}, screenshot={:?}); plan and dry-run \
             are available, real execution is never simulated",
            cu::platform_capabilities().input,
            cu::platform_capabilities().screenshot));
    }
    // Explicit dry run: virtual desktop, gated, labelled. This proves
    // the action sequence shape only — never that a real task succeeded.
    let display = cu::Display {
        width: width.unwrap_or(1920).clamp(320, 16_384),
        height: height.unwrap_or(1080).clamp(240, 16_384),
        scale_milli: 1000,
    };
    let observation = cu::Observation::new(0, display);
    let policy = cu::SafetyPolicy {
        mode: cu::RunMode::AutoSafe, ..cu::SafetyPolicy::default()
    };
    let mut executor = cu::DryRunExecutor::new(observation.clone());
    let mut results = Vec::new();
    for action in &actions {
        match policy.evaluate(action, &observation) {
            cu::GateDecision::Deny { reasons } => results.push(json!({
                "action": action.kind_name(), "dry_run": "denied",
                "reasons": reasons,
            })),
            cu::GateDecision::NeedsApproval { .. } if !approved => results.push(json!({
                "action": action.kind_name(), "dry_run": "needs_approval",
            })),
            _ => match cu::Executor::perform(&mut executor, action) {
                Ok(note) => results.push(json!({
                    "action": action.kind_name(), "dry_run": "performed_virtual",
                    "note": note,
                })),
                Err(e) => results.push(json!({
                    "action": action.kind_name(), "dry_run": "error", "error": e,
                })),
            },
        }
    }
    timeline_push(&mut store, "computer-use", "computer_dry_run", None,
                  &format!("actions={} virtual only", actions.len()));
    save_store(data_dir, &store)?;
    Ok(json!({
        "executed": false, "dry_run": true, "live": false,
        "status": "dry_run_only", "results": results, "plan": plan,
        "note": "virtual desktop only; this is not evidence a real task succeeded",
    }))
}

// ---------------------------------------------------------------------------
// CLI surfaces: goal / behavior / browser-use plan+actions /
// computer-use plan+actions. JSON with --json everywhere; human lines
// otherwise. Exit codes: 0 ok (including honest pauses), 1 failed or
// unavailable, 2 usage.
// ---------------------------------------------------------------------------

struct CliArgs {
    flags: std::collections::BTreeMap<String, String>,
    switches: std::collections::BTreeSet<String>,
    positional: Vec<String>,
}

fn parse_cli_args(args: &[String], start: usize,
                  value_flags: &[&str]) -> Result<CliArgs, String> {
    parse_cli_args_switches(args, start, value_flags,
        &["--json", "--help", "--continue-budget", "--approve", "--dry-run"])
}

fn parse_cli_args_switches(args: &[String], start: usize,
                  value_flags: &[&str],
                  switch_flags: &[&str]) -> Result<CliArgs, String> {
    let mut out = CliArgs {
        flags: Default::default(), switches: Default::default(),
        positional: Vec::new(),
    };
    let mut i = start;
    while i < args.len() {
        let arg = &args[i];
        if arg == "--" {
            out.positional.extend(args[i + 1..].iter().cloned());
            break;
        } else if arg.starts_with("--") && arg.contains('=') {
            // Bug hunt 2026-12-26: only `--name=value` is a flag; a
            // positional containing '=' (`set x=1`) used to be
            // rejected as an unknown flag, a switch given a value
            // (`--json=true`) was misreported as unknown, and a
            // repeated value flag silently overwrote the first.
            let (name, value) = arg.split_once('=').unwrap();
            if name == "--config" {
                // Global config flag, accepted by every command.
                i += 1;
                continue;
            }
            if switch_flags.contains(&name) {
                return Err(format!("{name} does not take a value"));
            }
            if !value_flags.contains(&name) {
                return Err(format!("unknown flag {name}"));
            }
            if out.flags.contains_key(name) {
                return Err(format!("{name} given more than once"));
            }
            out.flags.insert(name.to_string(), value.to_string());
        } else if value_flags.contains(&arg.as_str()) {
            if out.flags.contains_key(arg.as_str()) {
                return Err(format!("{arg} given more than once"));
            }
            let value = args.get(i + 1)
                .ok_or_else(|| format!("{arg} needs a value"))?;
            // A known flag/switch is never swallowed as the value;
            // `--flag=VALUE` remains the escape hatch.
            let value_name = value.split_once('=')
                .map_or(value.as_str(), |(n, _)| n);
            if value_flags.contains(&value_name)
                || switch_flags.contains(&value_name)
                || value_name == "--config"
            {
                return Err(format!(
                    "{arg} needs a value (use {arg}=VALUE for a value                      that looks like a flag)"));
            }
            out.flags.insert(arg.clone(), value.clone());
            i += 1;
        } else if arg.starts_with("--") {
            if !switch_flags.contains(&arg.as_str()) {
                return Err(format!("unknown flag {arg}"));
            }
            // Duplicate switches are rejected like duplicate value
            // flags, never silently merged.
            if !out.switches.insert(arg.clone()) {
                return Err(format!("{arg} given more than once"));
            }
        } else {
            out.positional.push(arg.clone());
        }
        i += 1;
    }
    Ok(out)
}

fn cli_result(result: Result<Value, String>, json_flag: bool,
              human: impl Fn(&Value) -> Vec<String>) -> i32 {
    match result {
        Ok(value) => {
            let failed = matches!(value["goal"]["status"].as_str(),
                Some("failed" | "verification_failed"));
            print_json_or_lines(&value, json_flag, &human(&value));
            if failed { 1 } else { 0 }
        }
        Err(e) => {
            if json_flag {
                println!("{}", json!({ "ok": false, "error": e }));
            } else {
                eprintln!("error: {e}");
            }
            1
        }
    }
}

fn read_json_input(parsed: &CliArgs, flag: &str) -> Result<Option<Value>, String> {
    // Bug hunt 2026-12-26: giving both the inline flag and the file
    // flag silently used the file, and the file read was unbounded.
    if parsed.flags.contains_key(flag)
        && parsed.flags.contains_key(&format!("{flag}-file"))
    {
        return Err(format!(
            "give only one of {flag} or {flag}-file, not both"));
    }
    if let Some(path) = parsed.flags.get(&format!("{flag}-file")) {
        const MAX_JSON_INPUT_BYTES: u64 = 4 * 1024 * 1024;
        use std::io::Read as _;
        let mut bytes = Vec::new();
        std::fs::File::open(path)
            .and_then(|f| f.take(MAX_JSON_INPUT_BYTES + 1)
                .read_to_end(&mut bytes))
            .map_err(|e| format!("read {path}: {e}"))?;
        if bytes.len() as u64 > MAX_JSON_INPUT_BYTES {
            return Err(format!(
                "{path} exceeds {MAX_JSON_INPUT_BYTES} bytes"));
        }
        let text = String::from_utf8(bytes)
            .map_err(|_| format!("{path} is not valid UTF-8"))?;
        return serde_json::from_str(&text).map(Some)
            .map_err(|e| format!("{path} is not valid JSON: {e}"));
    }
    match parsed.flags.get(flag) {
        Some(text) => serde_json::from_str(text).map(Some)
            .map_err(|e| format!("{flag} is not valid JSON: {e}")),
        None => Ok(None),
    }
}

pub const GOAL_CLI_HELP: &str = "\
usage: unified goal plan [--workspace=DIR] [--accept=a;b] [--nodes-file=F] [--json] <objective...>
       unified goal run|resume <id> [--mode=guide|do] [--approve=node,...] [--continue-budget] [--json]
       unified goal status [id] [--json]
       unified goal cancel|takeover <id> [--json]
       unified goal schedule <id> [--delay-secs=N] [--every-secs=N] [--json]
       unified goal stop [--json]
       unified goal connectors|research|schedule-list ... (read-only agent core)
guide mode (default) annotates and executes nothing; do mode runs local
file/code/research nodes for real and pauses on sensitive review/budget.";

pub fn goal_cli(args: &[String], data_dir: &Path) -> i32 {
    let sub = args.get(2).map(|s| s.as_str()).unwrap_or("status");
    let json_flag = args.iter().any(|a| a == "--json");
    match sub {
        "connectors" | "research" | "schedule-list" => {
            let mut tail: Vec<String> = Vec::new();
            for a in args.iter().skip(2)
                .filter(|a| !a.starts_with("--config="))
            {
                // agent_core's adapter takes `--flag value` only.
                match a.split_once('=') {
                    Some((name @ ("--state" | "--workspace"), value)) => {
                        tail.push(name.to_string());
                        tail.push(value.to_string());
                    }
                    _ => tail.push(a.clone()),
                }
            }
            // Default to this surface's own state/workspace so the
            // read-only agent-core commands see the same schedules
            // `goal schedule` wrote, without the user knowing paths.
            if sub == "schedule-list"
                && !tail.iter().any(|a| a == "--state"
                    || a.starts_with("--state="))
            {
                tail.push("--state".into());
                tail.push(data_dir.join("agent").display().to_string());
            }
            if sub == "research"
                && !tail.iter().any(|a| a == "--workspace"
                    || a.starts_with("--workspace="))
            {
                if let Ok(cwd) = std::env::current_dir() {
                    tail.push("--workspace".into());
                    tail.push(cwd.display().to_string());
                }
            }
            let out = unified_orchestration::agent_core::run_goal_command(&tail);
            if !out.stdout.is_empty() {
                println!("{}", out.stdout);
            }
            if !out.stderr.is_empty() {
                eprintln!("{}", out.stderr);
            }
            out.exit_code
        }
        "help" => { println!("{GOAL_CLI_HELP}"); 0 }
        "plan" => {
            let parsed = match parse_cli_args(args, 3,
                &["--workspace", "--accept", "--nodes", "--nodes-file"]) {
                Ok(p) => p,
                Err(e) => { eprintln!("goal plan: {e}\n{GOAL_CLI_HELP}"); return 2; }
            };
            let objective = parsed.positional.join(" ");
            if objective.trim().is_empty() {
                eprintln!("goal plan: objective is required\n{GOAL_CLI_HELP}");
                return 2;
            }
            let acceptance: Vec<String> = parsed.flags.get("--accept")
                .map(|a| a.split(';').map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty()).collect())
                .unwrap_or_default();
            let nodes = match read_json_input(&parsed, "--nodes") {
                Ok(n) => n,
                Err(e) => { eprintln!("goal plan: {e}"); return 2; }
            };
            cli_result(
                goal_plan_json(data_dir, &objective,
                    parsed.flags.get("--workspace").map(String::as_str),
                    &acceptance, nodes.as_ref()),
                json_flag,
                |v| vec![
                    format!("goal {} planned ({} nodes, mode={})",
                        v["goal"]["id"].as_str().unwrap_or(""),
                        v["goal"]["nodes"], v["execution_mode"].as_str().unwrap_or("")),
                    format!("next: {}", v["next"].as_str().unwrap_or("")),
                ])
        }
        "run" | "resume" => {
            let parsed = match parse_cli_args(args, 3, &["--mode", "--approve"]) {
                Ok(p) => p,
                Err(e) => { eprintln!("goal {sub}: {e}\n{GOAL_CLI_HELP}"); return 2; }
            };
            let Some(id) = parsed.positional.first() else {
                eprintln!("goal {sub}: goal id is required\n{GOAL_CLI_HELP}");
                return 2;
            };
            if parsed.positional.len() > 1 {
                eprintln!("goal {sub}: unexpected argument {:?}\n{GOAL_CLI_HELP}",
                          parsed.positional[1]);
                return 2;
            }
            let approved: Vec<String> = parsed.flags.get("--approve")
                .map(|a| a.split(',').map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty()).collect())
                .unwrap_or_default();
            cli_result(
                goal_run_json(data_dir, id, &approved,
                    parsed.flags.get("--mode").map(String::as_str),
                    parsed.switches.contains("--continue-budget"), "cli"),
                json_flag,
                |v| vec![format!("goal {} status={} executed={}",
                    v["goal"]["id"].as_str().unwrap_or(""),
                    v["goal"]["status"].as_str().unwrap_or(""),
                    v["executed"])])
        }
        "status" => {
            let extra: Vec<&String> = args.iter().skip(3)
                .filter(|a| *a != "--json" && !a.starts_with("--config="))
                .collect();
            if extra.len() > 1 || extra.first().is_some_and(|a| a.starts_with("--")) {
                eprintln!("goal status: expected at most one goal id\n{GOAL_CLI_HELP}");
                return 2;
            }
            let id = extra.first().map(|a| a.as_str());
            cli_result(goal_status_json(data_dir, id), json_flag, |v| {
                match v["goals"].as_array() {
                    Some(goals) => goals.iter().map(|g| format!(
                        "{} {} {}", g["id"].as_str().unwrap_or(""),
                        g["status"].as_str().unwrap_or(""),
                        g["objective"].as_str().unwrap_or(""))).collect(),
                    None => vec![format!("goal {} status={}",
                        v["goal"]["id"].as_str().unwrap_or(""),
                        v["goal"]["status"].as_str().unwrap_or(""))],
                }
            })
        }
        "cancel" | "takeover" => {
            let extra: Vec<&String> = args.iter().skip(3)
                .filter(|a| *a != "--json" && !a.starts_with("--config="))
                .collect();
            if extra.len() > 1 {
                eprintln!("goal {sub}: expected exactly one goal id");
                return 2;
            }
            let Some(id) = extra.first().filter(|a| !a.starts_with("--")) else {
                eprintln!("goal {sub}: goal id is required");
                return 2;
            };
            let result = if sub == "cancel" {
                goal_cancel_json(data_dir, id)
            } else {
                goal_takeover_json(data_dir, id)
            };
            cli_result(result, json_flag, |v| vec![format!(
                "goal {} status={}", id,
                v["goal"]["status"].as_str().unwrap_or(""))])
        }
        "schedule" => {
            let parsed = match parse_cli_args(args, 3,
                &["--delay-secs", "--every-secs"]) {
                Ok(p) => p,
                Err(e) => { eprintln!("goal schedule: {e}"); return 2; }
            };
            let Some(id) = parsed.positional.first() else {
                eprintln!("goal schedule: goal id is required");
                return 2;
            };
            if parsed.positional.len() > 1 {
                eprintln!("goal schedule: unexpected argument {:?}",
                          parsed.positional[1]);
                return 2;
            }
            let parse_u64 = |name: &str| -> Result<Option<u64>, String> {
                match parsed.flags.get(name) {
                    None => Ok(None),
                    Some(v) => v.parse::<u64>().map(Some)
                        .map_err(|_| format!("{name} must be a non-negative integer")),
                }
            };
            let (delay, every) = match (parse_u64("--delay-secs"),
                                        parse_u64("--every-secs")) {
                (Ok(d), Ok(e)) => (d.unwrap_or(0), e),
                (Err(e), _) | (_, Err(e)) => {
                    eprintln!("goal schedule: {e}");
                    return 2;
                }
            };
            cli_result(goal_schedule_json(data_dir, id, delay, every), json_flag,
                |v| vec![format!("goal {} scheduled next_due={}",
                    id, v["goal"]["schedule"]["next_due_unix"])])
        }
        "stop" => {
            // A mistyped extra word must not stop every goal.
            if let Some(extra) = extra_args(args, &["--json"]) {
                eprintln!("goal stop: unexpected argument {extra:?}\n{GOAL_CLI_HELP}");
                return 2;
            }
            cli_result(behavior_stop_json(data_dir, None), json_flag,
            |v| vec![format!("stopped {} goal(s); usage paused until continue",
                v["stopped_goals"].as_array().map(|a| a.len()).unwrap_or(0))])
        }
        _ => { eprintln!("{GOAL_CLI_HELP}"); 2 }
    }
}

pub const BEHAVIOR_CLI_HELP: &str = "\
usage: unified behavior inventory|status|settings|timeline|usage [--json]
       unified behavior set [--input-mode=voice|text] [--mode=guide|do]
         [--overlay=on|off] [--watch=on|off] [--cursor-speed=N]
         [--action-speed=N] [--instructions=TEXT] [--shortcut=CHORD]
         [--sensitive-review=on|off] [--esc-twice=on|off]
         [--budget-actions=N] [--budget-tokens=N] [--json]
       unified behavior continue|stop [--json]
Defaults are safe: text input, guide mode, overlay on, sensitive review on.";

pub fn behavior_cli(args: &[String], data_dir: &Path) -> i32 {
    let sub = args.get(2).map(|s| s.as_str()).unwrap_or("status");
    let json_flag = args.iter().any(|a| a == "--json");
    // Bug hunt 2026-12-26: extra words on no-argument subcommands
    // were ignored (`behavior stop typo` still stopped everything).
    if matches!(sub, "inventory" | "status" | "settings" | "usage"
                     | "continue" | "stop")
    {
        if let Some(extra) = extra_args(args, &["--json"]) {
            eprintln!("behavior {sub}: unexpected argument {extra:?}\n{BEHAVIOR_CLI_HELP}");
            return 2;
        }
    }
    match sub {
        "help" => { println!("{BEHAVIOR_CLI_HELP}"); 0 }
        "inventory" => cli_result(behavior_inventory_json(data_dir), json_flag, |v| {
            let mut lines = vec![format!("behavior surfaces: {} (live_proven=false)",
                v["counts"]["total"])];
            if let Some(surfaces) = v["surfaces"].as_array() {
                for s in surfaces {
                    lines.push(format!("{} [{}] cli: {} | mcp: {} | web: {}",
                        s["id"].as_str().unwrap_or(""),
                        s["state"].as_str().unwrap_or(""),
                        s["cli"].as_str().unwrap_or(""),
                        s["mcp"].as_str().unwrap_or(""),
                        s["web"].as_str().unwrap_or("")));
                }
            }
            lines
        }),
        "status" => cli_result(behavior_status_json(data_dir), json_flag, |v| vec![
            format!("mode={} input={} goals={} budget_paused={}",
                v["settings"]["execution_mode"].as_str().unwrap_or(""),
                v["settings"]["input_mode"].as_str().unwrap_or(""),
                v["goal_counts"]["total"], v["budget"]["paused"]),
            "live_proven=false (browser/desktop proof pending)".to_string(),
        ]),
        "settings" => cli_result(behavior_settings_json(data_dir), json_flag,
            |v| vec![serde_json::to_string_pretty(&v["settings"]).unwrap_or_default()]),
        "timeline" => {
            let mut limit = 50usize;
            let mut limit_seen = false;
            for a in args.iter().skip(3) {
                if a == "--json" || a.starts_with("--config=") {
                    continue;
                }
                match a.strip_prefix("--limit=")
                    .and_then(|v| v.parse::<usize>().ok())
                    .filter(|n| (1..=300).contains(n))
                {
                    Some(n) if !limit_seen => {
                        limit_seen = true;
                        limit = n;
                    }
                    _ => {
                        eprintln!("behavior timeline: expected [--limit=1..=300] [--json]");
                        return 2;
                    }
                }
            }
            cli_result(behavior_timeline_json(data_dir, limit), json_flag, |v| {
                v["events"].as_array().cloned().unwrap_or_default().iter()
                    .map(|e| format!("#{} {} {} {}",
                        e["seq"], e["surface"].as_str().unwrap_or(""),
                        e["kind"].as_str().unwrap_or(""),
                        e["detail"].as_str().unwrap_or(""))).collect()
            })
        }
        "usage" => cli_result(behavior_status_json(data_dir)
                .map(|v| json!({ "budget": v["budget"], "usage": v["usage"] })),
            json_flag,
            |v| vec![format!("actions {}/{} tokens {}/{} paused={}",
                v["budget"]["actions_used"], v["budget"]["max_actions"],
                v["budget"]["tokens_used"], v["budget"]["max_tokens"],
                v["budget"]["paused"])]),
        "continue" => cli_result(behavior_usage_continue_json(data_dir), json_flag,
            |_| vec!["usage pause cleared; counters reset for a new period".into()]),
        "stop" => cli_result(behavior_stop_json(data_dir, None), json_flag,
            |v| vec![format!("stopped {} goal(s)",
                v["stopped_goals"].as_array().map(|a| a.len()).unwrap_or(0))]),
        "set" => {
            let parsed = match parse_cli_args(args, 3, &[
                "--input-mode", "--mode", "--overlay", "--watch",
                "--cursor-speed", "--action-speed", "--instructions",
                "--shortcut", "--sensitive-review", "--esc-twice",
                "--budget-actions", "--budget-tokens",
            ]) {
                Ok(p) => p,
                Err(e) => { eprintln!("behavior set: {e}\n{BEHAVIOR_CLI_HELP}"); return 2; }
            };
            if !parsed.positional.is_empty() {
                eprintln!("behavior set: unexpected argument {:?}",
                          parsed.positional[0]);
                return 2;
            }
            if parsed.flags.is_empty() {
                eprintln!("behavior set: nothing to set (give at least                            one setting flag)\n{BEHAVIOR_CLI_HELP}");
                return 2;
            }
            let on_off = |name: &str| -> Result<Option<bool>, String> {
                match parsed.flags.get(name).map(String::as_str) {
                    None => Ok(None),
                    Some("on" | "true") => Ok(Some(true)),
                    Some("off" | "false") => Ok(Some(false)),
                    Some(other) => Err(format!("{name} must be on or off, got {other:?}")),
                }
            };
            let mut patch = json!({});
            let mut build = || -> Result<(), String> {
                if let Some(v) = parsed.flags.get("--input-mode") {
                    patch["input_mode"] = json!(v);
                }
                if let Some(v) = parsed.flags.get("--mode") {
                    patch["execution_mode"] = json!(v);
                }
                for (flag, key) in [("--overlay", "overlay_annotations"),
                                    ("--watch", "watch_cards"),
                                    ("--sensitive-review", "sensitive_review"),
                                    ("--esc-twice", "esc_twice_stop")] {
                    if let Some(v) = on_off(flag)? {
                        patch[key] = json!(v);
                    }
                }
                for (flag, key) in [("--cursor-speed", "cursor_speed"),
                                    ("--action-speed", "action_speed")] {
                    if let Some(v) = parsed.flags.get(flag) {
                        patch[key] = json!(v.parse::<f64>()
                            .map_err(|_| format!("{flag} must be a number"))?);
                    }
                }
                if let Some(v) = parsed.flags.get("--instructions") {
                    patch["custom_instructions"] = json!(v);
                }
                if let Some(v) = parsed.flags.get("--shortcut") {
                    patch["shortcut"] = json!(v);
                }
                for (flag, key) in [("--budget-actions", "budget_max_actions"),
                                    ("--budget-tokens", "budget_max_tokens")] {
                    if let Some(v) = parsed.flags.get(flag) {
                        patch[key] = json!(v.parse::<u64>()
                            .map_err(|_| format!("{flag} must be a non-negative integer"))?);
                    }
                }
                Ok(())
            };
            if let Err(e) = build() {
                eprintln!("behavior set: {e}");
                return 2;
            }
            cli_result(behavior_settings_update(data_dir, &patch), json_flag,
                |v| vec![format!("settings updated: mode={} input={} shortcut={}",
                    v["settings"]["execution_mode"].as_str().unwrap_or(""),
                    v["settings"]["input_mode"].as_str().unwrap_or(""),
                    v["settings"]["shortcut"].as_str().unwrap_or(""))])
        }
        _ => { eprintln!("{BEHAVIOR_CLI_HELP}"); 2 }
    }
}

fn surface_plan_actions_cli(args: &[String], data_dir: &Path,
                            browser: bool) -> i32 {
    let name = if browser { "browser-use" } else { "computer-use" };
    let sub = args.get(2).map(|s| s.as_str()).unwrap_or("probe");
    let json_flag = args.iter().any(|a| a == "--json");
    let parsed = match parse_cli_args(args, 3, &[
        "--actions", "--actions-file", "--port", "--debug-port", "--mode",
        "--width", "--height",
    ]) {
        Ok(p) => p,
        Err(e) => { eprintln!("{name} {sub}: {e}"); return 2; }
    };
    // Bug hunt 2026-12-26: flags that do nothing on this
    // surface/subcommand were accepted and ignored, --port plus
    // --debug-port silently kept one, and a non-numeric --width was
    // dropped instead of reported.
    let dead: &[&str] = match (browser, sub) {
        (true, "plan") => &["--port", "--debug-port", "--mode",
                            "--width", "--height"],
        (true, _) => &["--width", "--height"],
        (false, "plan") => &["--port", "--debug-port", "--mode"],
        (false, _) => &["--port", "--debug-port"],
    };
    for flag_name in dead {
        if parsed.flags.contains_key(*flag_name) {
            eprintln!("{name} {sub}: {flag_name} does not apply here");
            return 2;
        }
    }
    let dead_switches: &[&str] = match (browser, sub) {
        (_, "plan") => &["--approve", "--dry-run", "--continue-budget"],
        (true, _) => &["--dry-run", "--continue-budget"],
        (false, _) => &["--continue-budget"],
    };
    for flag_name in dead_switches {
        if parsed.switches.contains(*flag_name) {
            eprintln!("{name} {sub}: {flag_name} does not apply here");
            return 2;
        }
    }
    if parsed.flags.contains_key("--port")
        && parsed.flags.contains_key("--debug-port")
    {
        eprintln!("{name} {sub}: give only one of --port or --debug-port");
        return 2;
    }
    for flag in ["--width", "--height"] {
        if let Some(v) = parsed.flags.get(flag) {
            match v.parse::<i32>() {
                Ok(n) if (1..=16_384).contains(&n) => {}
                _ => {
                    eprintln!("{name} {sub}: {flag} must be an integer                                1..=16384, got {v:?}");
                    return 2;
                }
            }
        }
    }
    let objective = if parsed.positional.is_empty() {
        format!("{name} actions")
    } else {
        parsed.positional.join(" ")
    };
    let actions = match read_json_input(&parsed, "--actions") {
        Ok(Some(a)) => a,
        Ok(None) => {
            eprintln!("{name} {sub}: --actions=JSON or --actions-file=FILE is required");
            return 2;
        }
        Err(e) => { eprintln!("{name} {sub}: {e}"); return 2; }
    };
    let port = parsed.flags.get("--port").or_else(|| parsed.flags.get("--debug-port"))
        .map(|v| v.parse::<u16>().ok().filter(|p| *p != 0));
    if port == Some(None) {
        eprintln!("{name} {sub}: --port must be 1..=65535");
        return 2;
    }
    let dim = |flag: &str| parsed.flags.get(flag)
        .and_then(|v| v.parse::<i32>().ok());
    let result = if browser && sub == "plan" {
        browser_plan_json(data_dir, &objective, &actions)
    } else if browser {
        browser_actions_json(data_dir, &objective, &actions, port.flatten(),
            parsed.switches.contains("--approve"),
            parsed.flags.get("--mode").map(String::as_str))
    } else if sub == "plan" {
        computer_plan_json(data_dir, &objective, &actions,
            dim("--width"), dim("--height"))
    } else {
        computer_actions_json(data_dir, &objective, &actions,
            parsed.switches.contains("--dry-run"),
            parsed.switches.contains("--approve"),
            parsed.flags.get("--mode").map(String::as_str),
            dim("--width"), dim("--height"))
    };
    cli_result(result, json_flag, |v| vec![
        format!("{name} {sub}: executed={} status={}",
            v["executed"], v["status"].as_str().unwrap_or("planned")),
        "live_proven=false".to_string(),
    ])
}

// ---------------------------------------------------------------------------
// MCP tools for the same surfaces, strict schemas (additionalProperties:
// false everywhere) and strict argument validation in dispatch, matching
// the probe-tool pattern. Listed in every profile from main.rs.
// ---------------------------------------------------------------------------

fn mcp_tool(name: &str, title: &str, description: &str, properties: Value,
            required: &[&str], read_only: bool, open_world: bool) -> Value {
    json!({
        "name": name, "title": title, "description": description,
        "inputSchema": {
            "type": "object", "properties": properties,
            "required": required, "additionalProperties": false,
        },
        "annotations": {
            "readOnlyHint": read_only, "destructiveHint": false,
            "idempotentHint": read_only, "openWorldHint": open_world,
        },
    })
}

pub fn behavior_mcp_tool_defs() -> Vec<Value> {
    let id = json!({ "type": "string", "minLength": 1, "maxLength": 128,
                     "description": "Goal id from goal_plan." });
    let mode = json!({ "type": "string", "enum": ["guide", "do"],
        "description": "guide annotates and dispatches nothing; do executes. Default: behavior setting (guide)." });
    let objective = json!({ "type": "string", "minLength": 1, "maxLength": 4000 });
    let actions = json!({ "type": "array", "minItems": 1, "maxItems": 50,
        "items": { "type": "object", "additionalProperties": true },
        "description": "Typed actions; unknown types/fields are rejected in dispatch." });
    vec![
        mcp_tool("goal_plan", "Plan a goal",
            "Plan a 0-to-100 goal: route, executable plan DAG (typed nodes if given, else canonical research/verify/report), planner proposal, overlay annotation cards. Executes nothing.",
            json!({
                "objective": objective,
                "workspace": { "type": "string", "description": "Existing workspace directory; default current directory." },
                "acceptance": { "type": "array", "maxItems": 32,
                    "items": { "type": "string", "maxLength": 500 } },
                "nodes": { "type": "array", "minItems": 1, "maxItems": 64,
                    "items": { "type": "object", "additionalProperties": true },
                    "description": "Typed plan nodes {id,title,depends_on,action}; strict in dispatch." },
            }), &["objective"], false, false),
        mcp_tool("goal_run", "Run a goal",
            "Run a planned goal. Guide mode returns cards only. Do mode executes local nodes for real, pauses on sensitive review and usage budget; browser/computer/GitHub connectors fail closed.",
            json!({ "id": id, "execution_mode": mode,
                "approved": { "type": "array", "maxItems": 64,
                    "items": { "type": "string" } },
                "continue_budget": { "type": "boolean" } }),
            &["id"], false, false),
        mcp_tool("goal_status", "Goal status",
            "One goal with plan/report/cards, or all goals when id is omitted.",
            json!({ "id": id }), &[], true, false),
        mcp_tool("goal_resume", "Resume a goal",
            "Resume a paused goal (approval, sensitive review, budget, takeover) with named approvals. Takeover resume needs an explicit execution_mode.",
            json!({ "id": id, "execution_mode": mode,
                "approved": { "type": "array", "maxItems": 64,
                    "items": { "type": "string" } },
                "continue_budget": { "type": "boolean" } }),
            &["id"], false, false),
        mcp_tool("goal_cancel", "Cancel a goal",
            "Cancel a live goal and disable its schedule. Completed goals cannot be cancelled.",
            json!({ "id": id }), &["id"], false, false),
        mcp_tool("goal_schedule", "Schedule a goal",
            "Persist a one-shot or recurring schedule. Due goals are listed in behavior_status; no background daemon auto-runs them.",
            json!({ "id": id,
                "delay_secs": { "type": "integer", "minimum": 0, "maximum": 31536000 },
                "every_secs": { "type": "integer", "minimum": 1, "maximum": 31536000 } }),
            &["id"], false, false),
        mcp_tool("goal_takeover", "Take over a goal",
            "Pause a goal for human takeover; the agent will not act until an explicit resume.",
            json!({ "id": id }), &["id"], false, false),
        mcp_tool("browser_use_plan", "Plan browser actions",
            "Validate typed browser actions, preview safety, and return overlay annotation cards. Dispatches nothing.",
            json!({ "objective": objective, "actions": actions }),
            &["objective", "actions"], true, false),
        mcp_tool("browser_use_actions", "Run browser actions",
            "Guide mode: cards only. Do mode: dispatch into the one already-open browser tab (debug_port required); no browser/tab is ever launched or created; sensitive actions pause unless approved.",
            json!({ "objective": objective, "actions": actions,
                "debug_port": { "type": "integer", "minimum": 1, "maximum": 65535 },
                "approved": { "type": "boolean" },
                "execution_mode": mode }),
            &["objective", "actions"], false, true),
        mcp_tool("computer_use_plan", "Plan computer actions",
            "Validate typed desktop actions, classify risk, preview safety gates, return overlay cards. Touches no real desktop.",
            json!({ "objective": objective, "actions": actions,
                "width": { "type": "integer", "minimum": 320, "maximum": 16384 },
                "height": { "type": "integer", "minimum": 240, "maximum": 16384 } }),
            &["objective", "actions"], true, false),
        mcp_tool("computer_use_actions", "Run computer actions (fail-closed)",
            "Live desktop execution fails closed (unproven). Guide returns cards; dry_run=true runs a labelled virtual desktop only, never claimed as real success.",
            json!({ "objective": objective, "actions": actions,
                "dry_run": { "type": "boolean" },
                "approved": { "type": "boolean" },
                "execution_mode": mode,
                "width": { "type": "integer", "minimum": 320, "maximum": 16384 },
                "height": { "type": "integer", "minimum": 240, "maximum": 16384 } }),
            &["objective", "actions"], false, false),
        mcp_tool("behavior_inventory", "Behavior inventory",
            "Every agent behavior control (voice/text, guide/do, overlay, stop, speeds, instructions, shortcut, sensitive review, budget, timeline) with CLI/MCP/web wiring and honest proof state.",
            json!({}), &[], true, false),
        mcp_tool("behavior_status", "Behavior status",
            "Settings, usage budget, goals, due schedules, live timeline tail, browser/computer probe state.",
            json!({}), &[], true, false),
        mcp_tool("behavior_settings", "Behavior settings",
            "Read settings, or update them with a strict patch (unknown keys and out-of-range values are errors).",
            json!({ "patch": { "type": "object", "additionalProperties": true,
                "description": "Keys: input_mode, execution_mode, overlay_annotations, watch_cards, cursor_speed, action_speed, custom_instructions, shortcut, sensitive_review, esc_twice_stop, budget_max_actions, budget_max_tokens." } }),
            &[], false, false),
        mcp_tool("behavior_stop", "Stop agent work",
            "Stop one goal, or all live goals when id is omitted; usage pauses until continue.",
            json!({ "id": id }), &[], false, false),
        mcp_tool("behavior_timeline", "Live timeline",
            "Persisted cross-surface timeline, newest first. Goal/typed text is never recorded.",
            json!({ "limit": { "type": "integer", "minimum": 1, "maximum": 300 } }),
            &[], true, false),
        mcp_tool("behavior_usage_continue", "Continue past usage pause",
            "Explicit human continue: reset usage counters and clear the budget/stop pause.",
            json!({}), &[], false, false),
    ]
}

fn strict_args(name: &str, a: &Value, allowed: &[&str],
               required: &[&str]) -> Result<serde_json::Map<String, Value>, String> {
    let bad = |msg: String| format!("invalid arguments for {name}: {msg}");
    let obj = match a {
        Value::Null => serde_json::Map::new(),
        Value::Object(o) => o.clone(),
        _ => return Err(bad("arguments must be an object".into())),
    };
    for key in obj.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(bad(format!("unknown argument '{}'",
                crate::mcp_hygiene::bounded_echo(key))));
        }
    }
    for key in required {
        if obj.get(*key).is_none_or(Value::is_null) {
            return Err(bad(format!("missing required {key:?}")));
        }
    }
    Ok(obj)
}

fn arg_str(obj: &serde_json::Map<String, Value>, key: &str)
    -> Result<Option<String>, String>
{
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(format!("invalid arguments: {key:?} must be a string")),
    }
}

fn arg_bool(obj: &serde_json::Map<String, Value>, key: &str)
    -> Result<Option<bool>, String>
{
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(_) => Err(format!("invalid arguments: {key:?} must be a boolean")),
    }
}

fn arg_u64(obj: &serde_json::Map<String, Value>, key: &str, max: u64)
    -> Result<Option<u64>, String>
{
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v.as_u64().filter(|n| *n <= max).map(Some)
            .ok_or_else(|| format!(
                "invalid arguments: {key:?} must be an integer 0..={max}")),
    }
}

fn arg_str_list(obj: &serde_json::Map<String, Value>, key: &str)
    -> Result<Vec<String>, String>
{
    match obj.get(key) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(items)) => {
            if items.len() > 64 {
                return Err(format!("invalid arguments: {key:?} exceeds 64 items"));
            }
            items.iter().map(|v| v.as_str().map(str::to_string)
                .ok_or_else(|| format!(
                    "invalid arguments: {key:?} items must be strings"))).collect()
        }
        Some(_) => Err(format!("invalid arguments: {key:?} must be an array")),
    }
}

pub fn behavior_mcp_dispatch(name: &str, a: &Value, data_dir: &Path)
    -> Result<Value, String>
{
    match name {
        "goal_plan" => {
            let obj = strict_args(name, a,
                &["objective", "workspace", "acceptance", "nodes"], &["objective"])?;
            goal_plan_json(data_dir,
                &arg_str(&obj, "objective")?.unwrap_or_default(),
                arg_str(&obj, "workspace")?.as_deref(),
                &arg_str_list(&obj, "acceptance")?,
                obj.get("nodes"))
        }
        "goal_run" | "goal_resume" => {
            let obj = strict_args(name, a,
                &["id", "execution_mode", "approved", "continue_budget"], &["id"])?;
            goal_run_json(data_dir,
                &arg_str(&obj, "id")?.unwrap_or_default(),
                &arg_str_list(&obj, "approved")?,
                arg_str(&obj, "execution_mode")?.as_deref(),
                arg_bool(&obj, "continue_budget")?.unwrap_or(false), "mcp")
        }
        "goal_status" => {
            let obj = strict_args(name, a, &["id"], &[])?;
            goal_status_json(data_dir, arg_str(&obj, "id")?.as_deref())
        }
        "goal_cancel" => {
            let obj = strict_args(name, a, &["id"], &["id"])?;
            goal_cancel_json(data_dir, &arg_str(&obj, "id")?.unwrap_or_default())
        }
        "goal_takeover" => {
            let obj = strict_args(name, a, &["id"], &["id"])?;
            goal_takeover_json(data_dir, &arg_str(&obj, "id")?.unwrap_or_default())
        }
        "goal_schedule" => {
            let obj = strict_args(name, a, &["id", "delay_secs", "every_secs"],
                &["id"])?;
            goal_schedule_json(data_dir,
                &arg_str(&obj, "id")?.unwrap_or_default(),
                arg_u64(&obj, "delay_secs", 31_536_000)?.unwrap_or(0),
                arg_u64(&obj, "every_secs", 31_536_000)?)
        }
        "browser_use_plan" => {
            let obj = strict_args(name, a, &["objective", "actions"],
                &["objective", "actions"])?;
            browser_plan_json(data_dir,
                &arg_str(&obj, "objective")?.unwrap_or_default(),
                &obj["actions"])
        }
        "browser_use_actions" => {
            let obj = strict_args(name, a,
                &["objective", "actions", "debug_port", "approved",
                  "execution_mode"],
                &["objective", "actions"])?;
            let port = arg_u64(&obj, "debug_port", 65_535)?
                .filter(|p| *p > 0).map(|p| p as u16);
            if obj.contains_key("debug_port") && port.is_none() {
                return Err("invalid arguments: \"debug_port\" must be 1..=65535".into());
            }
            browser_actions_json(data_dir,
                &arg_str(&obj, "objective")?.unwrap_or_default(),
                &obj["actions"], port,
                arg_bool(&obj, "approved")?.unwrap_or(false),
                arg_str(&obj, "execution_mode")?.as_deref())
        }
        "computer_use_plan" => {
            let obj = strict_args(name, a,
                &["objective", "actions", "width", "height"],
                &["objective", "actions"])?;
            computer_plan_json(data_dir,
                &arg_str(&obj, "objective")?.unwrap_or_default(),
                &obj["actions"],
                arg_u64(&obj, "width", 16_384)?.map(|n| n as i32),
                arg_u64(&obj, "height", 16_384)?.map(|n| n as i32))
        }
        "computer_use_actions" => {
            let obj = strict_args(name, a,
                &["objective", "actions", "dry_run", "approved",
                  "execution_mode", "width", "height"],
                &["objective", "actions"])?;
            computer_actions_json(data_dir,
                &arg_str(&obj, "objective")?.unwrap_or_default(),
                &obj["actions"],
                arg_bool(&obj, "dry_run")?.unwrap_or(false),
                arg_bool(&obj, "approved")?.unwrap_or(false),
                arg_str(&obj, "execution_mode")?.as_deref(),
                arg_u64(&obj, "width", 16_384)?.map(|n| n as i32),
                arg_u64(&obj, "height", 16_384)?.map(|n| n as i32))
        }
        "behavior_inventory" => {
            strict_args(name, a, &[], &[])?;
            behavior_inventory_json(data_dir)
        }
        "behavior_status" => {
            strict_args(name, a, &[], &[])?;
            behavior_status_json(data_dir)
        }
        "behavior_settings" => {
            let obj = strict_args(name, a, &["patch"], &[])?;
            match obj.get("patch") {
                None | Some(Value::Null) => behavior_settings_json(data_dir),
                Some(patch) => behavior_settings_update(data_dir, patch),
            }
        }
        "behavior_stop" => {
            let obj = strict_args(name, a, &["id"], &[])?;
            behavior_stop_json(data_dir, arg_str(&obj, "id")?.as_deref())
        }
        "behavior_timeline" => {
            let obj = strict_args(name, a, &["limit"], &[])?;
            behavior_timeline_json(data_dir,
                arg_u64(&obj, "limit", 300)?.unwrap_or(50) as usize)
        }
        "behavior_usage_continue" => {
            strict_args(name, a, &[], &[])?;
            behavior_usage_continue_json(data_dir)
        }
        other => Err(format!("unknown tool: {}",
            crate::mcp_hygiene::bounded_echo(other))),
    }
}

#[cfg(test)]
mod wave19_tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        // Unique per call and genuinely newly created: the old
        // fixed per-pid name reused a previous run's directory
        // whenever remove_dir_all failed, which on Windows happens
        // while antivirus/indexer holds the files — stale store
        // state then leaked into the next test.
        for _ in 0..100 {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let dir = std::env::temp_dir().join(format!(
                "unified-wave19-{tag}-{}-{}-{nanos}",
                std::process::id(),
                crate::next_tmp_seq()
            ));
            match std::fs::create_dir(&dir) {
                Ok(()) => return dir,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    continue;
                }
                Err(e) => panic!("create temp dir {}: {e}", dir.display()),
            }
        }
        panic!("could not create a fresh temp dir");
    }

    #[test]
    fn save_store_replaces_existing_and_survives_concurrent_saves() {
        // Rename-over-existing is the Windows-fragile step (the
        // destination may be briefly locked there), and concurrent
        // saves must not collide on one fixed temp name.
        let dir = temp_dir("store-replace");
        let mut store = default_store();
        save_store(&dir, &store).unwrap();
        store["seq"] = json!(41);
        save_store(&dir, &store).unwrap();
        assert_eq!(load_store(&dir).unwrap()["seq"], json!(41));
        // No temp residue after successful saves.
        let names: Vec<String> = std::fs::read_dir(&dir).unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["agent-surfaces.json".to_string()],
                   "{names:?}");
        // Concurrent saves of the same store: every writer uses its
        // own temp file, so none fails on a vanished/shared temp.
        let handles: Vec<_> = (0..8).map(|i| {
            let dir = dir.clone();
            std::thread::spawn(move || {
                let mut store = default_store();
                store["seq"] = json!(100 + i);
                save_store(&dir, &store)
            })
        }).collect();
        for h in handles {
            h.join().unwrap().unwrap();
        }
        let seq = load_store(&dir).unwrap()["seq"].as_u64().unwrap();
        assert!((100..108).contains(&seq), "seq={seq}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn wave19_settings_guide_sensitive_budget_and_goal_flow() {
        let dir = temp_dir("goal");
        let workspace = dir.join("ws");
        std::fs::create_dir_all(&workspace).unwrap();
        std::fs::write(workspace.join("SPEC.md"),
            "build the report totals carefully\n").unwrap();
        // Defaults are safe; strict patch rejects junk without applying.
        let s = behavior_settings_json(&dir).unwrap();
        assert_eq!(s["settings"]["execution_mode"], json!("guide"));
        assert_eq!(s["settings"]["input_mode"], json!("text"));
        assert!(behavior_settings_update(&dir, &json!({"bogus": 1})).is_err());
        assert!(behavior_settings_update(&dir,
            &json!({"cursor_speed": 99.0})).is_err());
        assert!(behavior_settings_update(&dir,
            &json!({"shortcut": "space"})).is_err());
        let s = behavior_settings_update(&dir, &json!({
            "input_mode": "voice", "custom_instructions": "Be brief.",
            "shortcut": "Ctrl+Shift+K", "budget_max_actions": 2,
        })).unwrap();
        assert_eq!(s["settings"]["shortcut"], json!("ctrl+shift+k"));

        // Plan with a typed write node: guide executes nothing, do mode
        // pauses for sensitive review, approval then runs for real.
        let plan = goal_plan_json(&dir, "build the report totals",
            Some(workspace.to_str().unwrap()), &[],
            Some(&json!([
                {"id": "write", "title": "Write totals file", "depends_on": [],
                 "action": {"action": "write_file", "path": "totals.txt",
                            "content": "total=42\n"}},
                {"id": "report", "title": "Report", "depends_on": ["write"],
                 "action": {"action": "report"}},
            ]))).unwrap();
        let id = plan["goal"]["id"].as_str().unwrap().to_string();
        assert_eq!(plan["overlay"]["enabled"], json!(true));
        assert_eq!(plan["overlay"]["cards"].as_array().unwrap().len(), 2);
        let guided = goal_run_json(&dir, &id, &[], None, false, "test").unwrap();
        assert_eq!(guided["executed"], json!(false));
        assert_eq!(guided["goal"]["status"], json!("guide_ready"));
        assert!(!workspace.join("totals.txt").exists());
        let paused = goal_run_json(&dir, &id, &[], Some("do"), false, "test")
            .unwrap();
        assert_eq!(paused["goal"]["status"], json!("paused_sensitive"));
        assert_eq!(paused["cards"][0]["kind"], json!("approval"));
        assert!(!workspace.join("totals.txt").exists());
        let done = goal_run_json(&dir, &id, &["write".into()], Some("do"),
            false, "test").unwrap();
        assert_eq!(done["goal"]["status"], json!("completed"), "{done}");
        assert_eq!(std::fs::read_to_string(workspace.join("totals.txt")).unwrap(),
            "total=42\n");
        // Budget: 2 executed nodes hit the cap; next goal pauses, then
        // explicit continue clears it. Cancel/takeover/schedule states.
        let plan2 = goal_plan_json(&dir, "research the report totals",
            Some(workspace.to_str().unwrap()), &[], None).unwrap();
        let id2 = plan2["goal"]["id"].as_str().unwrap().to_string();
        let blocked = goal_run_json(&dir, &id2, &[], Some("do"), false, "test")
            .unwrap();
        assert_eq!(blocked["goal"]["status"], json!("paused_budget"));
        let resumed = goal_run_json(&dir, &id2, &[], Some("do"), true, "test")
            .unwrap();
        assert_eq!(resumed["goal"]["status"], json!("completed"), "{resumed}");
        let plan3 = goal_plan_json(&dir, "research the report totals again",
            Some(workspace.to_str().unwrap()), &[], None).unwrap();
        let id3 = plan3["goal"]["id"].as_str().unwrap().to_string();
        let scheduled = goal_schedule_json(&dir, &id3, 3600, Some(86400)).unwrap();
        assert_eq!(scheduled["goal"]["status"], json!("scheduled"));
        let taken = goal_takeover_json(&dir, &id3).unwrap();
        assert_eq!(taken["goal"]["status"], json!("paused_takeover"));
        assert_eq!(taken["cards"][0]["kind"], json!("takeover"));
        let held = goal_run_json(&dir, &id3, &[], None, false, "test").unwrap();
        assert_eq!(held["goal"]["status"], json!("paused_takeover"));
        let cancelled = goal_cancel_json(&dir, &id3).unwrap();
        assert_eq!(cancelled["goal"]["status"], json!("cancelled"));
        assert!(goal_run_json(&dir, &id3, &[], Some("do"), false, "test").is_err());
        // Inventory/status/timeline agree and stay honest.
        let inv = behavior_inventory_json(&dir).unwrap();
        assert_eq!(inv["counts"]["total"], json!(BEHAVIOR_SURFACE_COUNT));
        assert_eq!(inv["live_proven"], json!(false));
        let status = behavior_status_json(&dir).unwrap();
        assert_eq!(status["goal_counts"]["total"], json!(3));
        assert!(!status["timeline"].as_array().unwrap().is_empty());
        let stopped = behavior_stop_json(&dir, None).unwrap();
        assert_eq!(stopped["budget"]["paused_reason"], json!("stopped"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn wave19_browser_computer_fail_closed_and_mcp_strict() {
        let dir = temp_dir("surfaces");
        let browser_actions = json!([
            {"type": "navigate", "url": "https://example.com/"},
            {"type": "click", "target": {"kind": "role-name",
                "role": "button", "name": "Pay now"}},
            {"type": "wait", "millis": 500},
        ]);
        let plan = browser_plan_json(&dir, "open the shop", &browser_actions)
            .unwrap();
        assert_eq!(plan["steps"][0]["validation"], json!("valid"));
        assert_eq!(plan["steps"][1]["validation"],
            json!("needs_live_perception"));
        assert_eq!(plan["live_proven"], json!(false));
        // Guide dispatches nothing; do without approval pauses; do with
        // approval but no browser fails closed, never simulates.
        let guided = browser_actions_json(&dir, "open the shop",
            &browser_actions, None, false, None).unwrap();
        assert_eq!(guided["executed"], json!(false));
        let paused = browser_actions_json(&dir, "open the shop",
            &browser_actions, None, false, Some("do")).unwrap();
        assert_eq!(paused["status"], json!("paused_sensitive"));
        let err = browser_actions_json(&dir, "open the shop",
            &browser_actions, None, true, Some("do")).unwrap_err();
        assert!(err.contains("BROWSER_UNAVAILABLE"), "{err}");
        assert!(strict_browser_actions(&json!([{"type": "eval"}])).is_err());
        assert!(strict_browser_actions(&json!([
            {"type": "navigate", "url": "javascript:alert(1)"}])).is_ok());
        let bad = browser_plan_json(&dir, "x",
            &json!([{"type": "navigate", "url": "javascript:alert(1)"}]))
            .unwrap();
        assert_eq!(bad["steps"][0]["validation"], json!("invalid"));

        let computer_actions = json!([
            {"type": "click", "x": 100, "y": 100},
            {"type": "type", "text": "hello", "sensitive": false},
            {"type": "screenshot"},
        ]);
        let plan = computer_plan_json(&dir, "fill the form",
            &computer_actions, None, None).unwrap();
        assert_eq!(plan["steps"][0]["validation"], json!("valid"));
        assert_eq!(plan["live_proven"], json!(false));
        let err = computer_actions_json(&dir, "fill the form",
            &computer_actions, false, true, Some("do"), None, None)
            .unwrap_err();
        assert!(err.contains("DESKTOP_UNAVAILABLE"), "{err}");
        let dry = computer_actions_json(&dir, "fill the form",
            &computer_actions, true, true, Some("do"), None, None).unwrap();
        assert_eq!(dry["dry_run"], json!(true));
        assert_eq!(dry["executed"], json!(false));
        assert_eq!(dry["status"], json!("dry_run_only"));

        // MCP: defs match names, strict args, dispatch parity.
        let defs = behavior_mcp_tool_defs();
        assert_eq!(defs.len(), BEHAVIOR_TOOL_NAMES.len());
        for def in &defs {
            assert_eq!(def["inputSchema"]["additionalProperties"], json!(false));
            assert!(is_behavior_tool(def["name"].as_str().unwrap()));
        }
        assert!(behavior_mcp_dispatch("behavior_status",
            &json!({"bogus": 1}), &dir).is_err());
        assert!(behavior_mcp_dispatch("goal_run", &json!({}), &dir).is_err());
        let inv = behavior_mcp_dispatch("behavior_inventory", &json!({}), &dir)
            .unwrap();
        assert_eq!(inv["counts"]["total"], json!(BEHAVIOR_SURFACE_COUNT));
        // CLI strictness: unknown flags are usage errors, never
        // silently ignored; probe flags likewise.
        let argv = |parts: &[&str]| parts.iter()
            .map(|p| p.to_string()).collect::<Vec<_>>();
        assert_eq!(goal_cli(&argv(&["unified", "goal", "plan",
            "--bogus", "do a thing"]), &dir), 2);
        assert_eq!(goal_cli(&argv(&["unified", "goal", "status",
            "a", "b"]), &dir), 2);
        assert_eq!(behavior_cli(&argv(&["unified", "behavior",
            "timeline", "--limit=abc"]), &dir), 2);
        assert_eq!(browser_use_cli(&argv(&["unified", "browser-use",
            "probe", "--bogus"]), &dir), 2);
        assert_eq!(computer_use_cli(&argv(&["unified", "computer-use",
            "probe", "--port=9222"]), &dir), 2);
        // schedule-list defaults to the surface state dir.
        assert_eq!(goal_cli(&argv(&["unified", "goal",
            "schedule-list", "--json"]), &dir), 0);
        // Corrupt store fails closed instead of resetting.
        std::fs::write(surfaces_path(&dir), "{not json").unwrap();
        assert!(behavior_status_json(&dir).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn wave19_cli_counts_and_completions_augment_idempotently() {
        // Base registry shape before wave 19 (goal/browser/computer
        // with probe-only subcommands, no behavior command).
        let base = json!({
            "version": "v0.1", "top_level_commands": 3, "subcommands": 10,
            "commands": [
                { "name": "goal", "summary": "old",
                  "subcommands": ["connectors", "research", "schedule-list"] },
                { "name": "browser-use", "summary": "old",
                  "subcommands": ["probe", "status", "help"] },
                { "name": "computer-use", "summary": "old",
                  "subcommands": ["probe", "status", "capabilities", "help"] },
            ],
        });
        let merged = augment_cli_capabilities(&base);
        assert_eq!(merged["top_level_commands"], json!(4));
        let want_subs: usize = WAVE19_CLI_COMMANDS.iter()
            .map(|(_, _, subs)| subs.len()).sum();
        assert_eq!(merged["subcommands"], json!(want_subs));
        // Idempotent once the base registry catches up.
        assert_eq!(augment_cli_capabilities(&merged), merged);
        let bash = "COMPREPLY=( $(compgen -W \"plan control goal \
            browser-use computer-use --help\" -- \"$cur\") )\n\
            case \"${COMP_WORDS[1]}\" in\n\
            \x20     goal) COMPREPLY=( $(compgen -W \"connectors \
            research schedule-list\" -- \"$cur\") ) ;;\n\
            \x20     *) COMPREPLY=( $(compgen -W \"--json --help\" \
            -- \"$cur\") ) ;;\n    esac\n";
        let bash = augment_completion_script("bash", bash);
        for needle in [" goal behavior browser-use ",
                       "behavior) COMPREPLY=", "plan run status resume",
                       "probe status plan actions help"] {
            assert!(bash.contains(needle), "{needle} missing:\n{bash}");
        }
        assert_eq!(augment_completion_script("bash", &bash), bash);
        for (shell, sample) in [
            ("zsh", "commands=('plan' 'control' 'goal' 'browser-use' 'computer-use')"),
            ("powershell", "@('plan', 'control', 'goal', 'browser-use', 'computer-use')"),
            ("fish", "complete -c unified -n __fish_use_subcommand -a goal -d \"x\"\n"),
        ] {
            let script = augment_completion_script(shell, sample);
            assert!(script.contains("behavior"), "{shell}: {script}");
            assert_eq!(augment_completion_script(shell, &script), script,
                "{shell} not idempotent");
        }
    }

    #[test]
    fn wave20_video_goal_plan_and_approval_pause() {
        assert!(is_video_objective("make a video about Kabul bakery"));
        assert!(is_video_objective("create a short clip for the shop"));
        assert!(!is_video_objective("research video codecs"));
        assert!(!is_video_objective("build the report totals"));
        let dir = temp_dir("video-goal");
        let workspace = dir.join("ws");
        std::fs::create_dir_all(&workspace).unwrap();
        let plan = goal_plan_json(&dir, "make a video about Kabul bakery",
            Some(workspace.to_str().unwrap()), &[], None).unwrap();
        let id = plan["goal"]["id"].as_str().unwrap().to_string();
        let kinds: Vec<&str> = plan["plan"].as_array().unwrap().iter()
            .map(|n| n["id"].as_str().unwrap()).collect();
        assert!(kinds.contains(&"produce_video"), "{plan}");
        // Wave 21: brief is planned, stored and returned — a real
        // title (not a narration fragment), timed script, music.
        assert_eq!(plan["video_brief"]["title"], json!("Kabul Bakery"),
            "{plan}");
        assert!(plan["video_brief"]["script_lines"].as_array()
            .is_some_and(|l| l.len() >= 4), "{plan}");
        assert!(plan["video_brief"]["music_direction"].as_str()
            .is_some_and(|m| m.contains("ducked")), "{plan}");
        // The stored produce_video instruction carries the brief
        // block the media pipeline can also parse from text.
        let store_text = std::fs::read_to_string(
            dir.join("agent-surfaces.json")).unwrap_or_default();
        assert!(store_text.contains("video-brief title="),
            "stored plan must embed the brief block");
        // Guide executes nothing; do without approval pauses and
        // produces no file (never a fake completion).
        let guided = goal_run_json(&dir, &id, &[], None, false, "test").unwrap();
        assert_eq!(guided["executed"], json!(false));
        let paused = goal_run_json(&dir, &id, &[], Some("do"), false, "test")
            .unwrap();
        assert_ne!(paused["goal"]["status"], json!("completed"), "{paused}");
        assert!(!workspace.join("goal-video").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn wave21_brain_predict_is_bounded_and_cached() {
        let dir = temp_dir("w21-brain");
        // A 1 ms budget on a fresh dir errors honestly, fast,
        // instead of hanging (worker continues into the cache).
        let started = Instant::now();
        let err = match trained_brain_with_timeout(
            &dir, Duration::from_millis(1))
        {
            Ok(_) => panic!("1 ms budget must time out on a fresh dir"),
            Err(e) => e,
        };
        assert!(err.contains("timed out"), "{err}");
        assert!(started.elapsed() < Duration::from_secs(5));
        // With a real budget it trains via load_or_train_fast,
        // predicts, persists, and the second call is the cache.
        // (Debug training can exceed the short MCP budget; the CLI
        // budget is the honest one for first-run training.)
        let v = brain_predict_json_with_timeout(
            &dir, "make a spreadsheet for the shop",
            Duration::from_secs(300)).unwrap();
        assert!(v["section"].is_string(), "{v}");
        assert!(v["parameters"].as_u64().unwrap() > 0);
        assert!(dir.join("agent-brain.weights").exists());
        let started = Instant::now();
        let v2 = brain_predict_json(&dir, "scan this host for open ports")
            .unwrap();
        assert!(v2["section"].is_string());
        assert!(started.elapsed() < Duration::from_secs(2),
            "cached predict must be fast");
        // Empty / oversized requests are validation errors.
        assert!(brain_predict_json(&dir, "  ").is_err());
        assert!(brain_predict_json(&dir, &"x".repeat(9000)).is_err());
        // No subcommand is usage, never a silent eval hang.
        let argv = vec!["unified".to_string(), "brain".to_string()];
        assert_eq!(brain_cli(&argv, &dir), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn wave21_limit_validation_and_skills_usage() {
        assert_eq!(parse_limit_offset("", 50, 200).unwrap(), (50, 0));
        assert_eq!(parse_limit_offset("limit=5&offset=2", 50, 200).unwrap(),
                   (5, 2));
        for bad in ["limit=-1", "limit=abc", "limit=0", "limit=201",
                    "offset=-1", "offset=999999999"] {
            assert!(parse_limit_offset(bad, 50, 200).is_err(), "{bad}");
        }
        assert!(skills_admin_json("limit=100000").is_err());
        assert!(skills_admin_json("limit=-5").is_err());
        let v = skills_admin_json("q=database&limit=5").unwrap();
        assert!(v["total"].as_u64().unwrap() > 0,
            "database search must find data skills: {v}");
        assert!(v["registry_totals"]["total"].as_u64().unwrap() > 1000);
        // skills search with no query is a usage error.
        let argv = vec!["unified".into(), "skills".into(), "search".into()];
        assert_eq!(skills_cli(&argv), 2);
    }

    #[test]
    fn wave21_brain_progress_and_skills_page() {
        assert_eq!(brain_progress_line(0, 3, 14),
                   "brain: training stage 1 — epoch 3/14");
        // search_page wiring: totals/has_more come from the registry.
        let v = skills_search_page_json("database", 2, 1);
        assert_eq!(v["returned"], json!(2), "{v}");
        assert_eq!(v["offset"], json!(1), "{v}");
        assert!(v["total"].as_u64().unwrap() > 3, "{v}");
        assert_eq!(v["has_more"], json!(true), "{v}");
        // agent tools CLI list + strict tool call.
        let argv = vec!["unified".into(), "agent".into(), "tools".into()];
        assert_eq!(agent_cli(&argv), 0);
        let argv = vec!["unified".into(), "agent".into(), "tool".into(),
                        "web_robots_check".into(),
                        "{\"robots_txt\":\"User-agent: *\\nDisallow: /x\\n\",\"path\":\"/x\"}".into()];
        assert_eq!(agent_cli(&argv), 0);
        let argv = vec!["unified".into(), "agent".into(), "tool".into(),
                        "nope".into()];
        assert_eq!(agent_cli(&argv), 2);
    }

    #[test]
    fn lane_d_duplicate_switch_flags_rejected() {
        let argv = |parts: &[&str]| -> Vec<String> {
            parts.iter().map(|s| s.to_string()).collect()
        };
        let err = match parse_cli_args(
            &argv(&["unified", "goal", "status", "--json", "--json"]),
            3, &["--limit"]) {
            Ok(_) => panic!("duplicate --json must be rejected"),
            Err(e) => e,
        };
        assert!(err.contains("--json given more than once"), "{err}");
        let ok = parse_cli_args(
            &argv(&["unified", "goal", "status", "--json", "--limit=3",
                    "--", "--json"]),
            3, &["--limit"]).unwrap();
        assert!(ok.switches.contains("--json"));
        assert_eq!(ok.positional, vec!["--json"]);
    }
}
