//! Wave-11 "go make a video" agent end-to-end proof (Lane 18).
//!
//! One natural-language request -> planner -> skills pipeline -> real
//! video out, with a complete monitor timeline.
//!
//! Real paths under test, all native Rust from this repository:
//!   orchestration agent loop (`run_agent_loop`, exactly-once tool
//!   dispatch, provider retry, verifier gate, checkpoint)
//!     -> `GatewayProvider` (OpenAI-compatible HTTP client)
//!     -> gateway HTTP API (`Gateway::handle_http`, real routing /
//!        tool-call translation / guardrails / upstream timeout),
//!        served by a minimal loopback HTTP shim that mirrors the
//!        unified binary's monitor wrapper (`openai_chat` op)
//!     -> deterministic FIXTURE model: local mock provider that reads
//!        the request, derives the plan (template/preset/script) and
//!        drives the tools. Scripted state machine, NOT a live
//!        website/API model; no browser in this lane.
//!   Tools dispatch into the real shipped studio modules
//!   (`crates/media/src/studio_*.rs` by #[path], as in the wave-10
//!   studio proof): template application, voiceover planning,
//!   subtitle generation/validation, ffmpeg render to a real MP4,
//!   ffprobe verification, delivery note.
//!   One shared `bugs.jsonl` (gateway + orchestration) is parsed and
//!   verified for a complete, ordered timeline.
//!
//! Exactly-once proof: after the expensive render finishes, the mock
//! upstream stalls once past the gateway timeout; the loop retries and
//! the fixture model re-emits the already-dispatched render call id
//! together with probe. The duplicate must be a cache hit and the MP4
//! must not be re-rendered (same sha256 + mtime after the run).
//!
//! Honest gaps (see docs/agent-video-wave11.md): no agent tool entry
//! in the shipped binary exposes the renderer yet, voiceover speech
//! is robotic ffmpeg flite here, and the live website-model brain
//! needs Ali's sign-in/browser.

mod fixture_model;
mod http_util;
mod video_tools;

// The exact shipped studio modules, compiled standalone (serde-only),
// as in tests-live/wave10-studio. They also build inside unified-media.
#[path = "../../../../crates/media/src/studio_project.rs"]
pub mod studio_project;
#[path = "../../../../crates/media/src/studio_subtitle.rs"]
pub mod studio_subtitle;
#[path = "../../../../crates/media/src/studio_native.rs"]
pub mod studio_native;
#[path = "../../../../crates/media/src/studio_tts.rs"]
pub mod studio_tts;
#[path = "../../../../crates/media/src/studio_render.rs"]
pub mod studio_render;

use fixture_model::{derive_plan, serve_mock_upstream, MockState, MODEL};
use http_util::{read_http_request, write_http_response};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use unified_core::bug_monitor::{
    audit_events, summarize_file, Cause, EventKind, Outcome, Section, SummaryFilter,
};
use unified_core::{BugMonitor, Config, ProviderConfig};
use unified_gateway::Gateway;
use unified_orchestration::agent_loop::{
    run_agent_loop, AgentLoopConfig, CancellationToken, GatewayProvider, LoopStatus, PlanStep,
};
use unified_orchestration::MonitorSink;
use video_tools::VideoTools;

const REQUEST: &str = "Make me a short vertical promo video about our new bakery \
    opening in Kabul this Friday. Three scenes, English subtitles, \
    ready to post as a Short.";

// ---------------------------------------------------------------------------
// Gateway HTTP API: real `Gateway::handle_http` behind a loopback shim
// mirroring the unified binary's monitor wrapper (openai_chat op pair).
// ---------------------------------------------------------------------------

#[derive(Default)]
struct GatewayStats {
    requests: AtomicUsize,
    statuses: Mutex<Vec<u16>>,
}

fn serve_gateway(gateway: Arc<Gateway>, bugs: BugMonitor, stats: Arc<GatewayStats>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind gateway shim");
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let gateway = Arc::clone(&gateway);
            let bugs = bugs.clone();
            let stats = Arc::clone(&stats);
            std::thread::spawn(move || {
                let Some(req) = read_http_request(&mut stream) else { return };
                stats.requests.fetch_add(1, Ordering::SeqCst);
                let body: Value = serde_json::from_str(&req.body).unwrap_or(Value::Null);
                let operation = match (req.method.as_str(), req.path.as_str()) {
                    ("POST", "/v1/chat/completions") => "openai_chat",
                    ("GET", "/v1/models") => "http_models",
                    ("GET", "/health") => "http_health",
                    _ => "http_unknown_route",
                };
                let mut op = bugs.begin(Section::Gateway, None, EventKind::Gateway, operation);
                if let Some(model) = body["model"].as_str() {
                    op = op.model(model.to_string());
                }
                let resp = gateway.handle_http(&req.method, &req.path, &req.headers, &body);
                stats.statuses.lock().unwrap().push(resp.status);
                if resp.status >= 400 {
                    let code = resp.status;
                    op.error_with(Cause::new(format!("GATEWAY_HTTP_{code}")), move |e| {
                        e.detail_int("http_status", code as i64)
                    });
                } else {
                    let code = resp.status;
                    op.finish_with(Outcome::Ok, move |e| {
                        e.detail_int("http_status", code as i64)
                    });
                }
                write_http_response(&mut stream, resp.status, &resp.content_type, &resp.body);
            });
        }
    });
    format!("http://{addr}")
}

// ---------------------------------------------------------------------------
// Checks + evidence
// ---------------------------------------------------------------------------

#[derive(Default)]
struct Checks {
    list: Vec<Value>,
}

impl Checks {
    fn check(&mut self, name: &str, pass: bool, detail: impl Into<String>) {
        let detail = detail.into();
        println!("[{}] {} — {}", if pass { "PASS" } else { "FAIL" }, name, detail);
        self.list.push(json!({"name": name, "pass": pass, "detail": detail}));
    }
    fn all_pass(&self) -> bool {
        self.list.iter().all(|c| c["pass"].as_bool() == Some(true))
    }
}

fn sha256_of(path: &Path) -> String {
    match std::fs::read(path) {
        Ok(bytes) => unified_core::bug_monitor::sha256_hex(&bytes),
        Err(_) => "missing".to_string(),
    }
}

fn mtime_ms(path: &Path) -> u128 {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

fn read_json(path: &Path) -> Value {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(Value::Null)
}

fn main() {
    let started = Instant::now();
    let root = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    let root = std::fs::canonicalize(&root).expect("canonicalize lane root");
    // Evidence lives in the lane-owned evidence dir, two levels up:
    // tests-live/wave11-agent-video -> ../../evidence/wave11-agent-video
    let evidence_dir = root
        .join("../../evidence/wave11-agent-video")
        .canonicalize()
        .unwrap_or_else(|_| root.join("../../evidence/wave11-agent-video"));
    let work = root.join("work");
    let bugs_path = work.join("bugs.jsonl");
    let checkpoint_path = work.join("checkpoint.json");

    for var in [
        "UNIFIED_CONFIG", "UNIFIED_HOME", "UNIFIED_GATEWAY_CACHE",
        "UNIFIED_GATEWAY_GUARDRAILS", "UNIFIED_GATEWAY_GUARDRAILS_JSON",
        "UNIFIED_GATEWAY_VIRTUAL_KEYS_FILE", "UNIFIED_GATEWAY_REQUIRE_VIRTUAL_KEY",
        "UNIFIED_GATEWAY_ADMIN_TOKEN", "UNIFIED_ADMIN_TOKEN",
        "UNIFIED_GATEWAY_ROUTING_STRATEGY", "UNIFIED_GATEWAY_ROUTING_JSON",
        "UNIFIED_GATEWAY_EMBEDDING_MODELS", "UNIFIED_GATEWAY_EMBEDDING_UPSTREAM",
        "UNIFIED_GATEWAY_EMBEDDING_MODEL", "UNIFIED_PRICES_FILE",
    ] {
        std::env::remove_var(var);
    }
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work).expect("create work dir");
    std::fs::create_dir_all(&evidence_dir).expect("create evidence dir");
    // Fresh evidence artifacts for this run (lane-owned directory).
    for name in [
        "bakery-opening-promo.mp4", "bakery-opening-promo.srt",
        "bakery-opening-promo.ass", "plan.json", "project.json",
        "voiceover-plan.json", "render-report.json", "ffprobe.json",
        "ffprobe.txt", "frame.jpg", "DELIVERY.md", "evidence.json",
        "bugs.jsonl",
    ] {
        let _ = std::fs::remove_file(evidence_dir.join(name));
    }
    std::env::set_var("UNIFIED_BUG_FILE", &bugs_path);

    println!("== wave11 agent video (fixture model, real gateway+orchestration+studio) ==");
    println!("request: {REQUEST}");
    println!("root={} evidence={} bugs={}", root.display(), evidence_dir.display(), bugs_path.display());

    // 1) Fixture mock upstream + real gateway (800 ms upstream timeout
    //    so the one injected stall becomes a real gateway 504).
    let mock = Arc::new(MockState::default());
    let mock_base = serve_mock_upstream(Arc::clone(&mock));
    let config = Config {
        providers: vec![ProviderConfig {
            id: "fixture-upstream".to_string(),
            kind: "openai".to_string(),
            base_url: mock_base.clone(),
            api_key_env: None,
            models: vec![MODEL.to_string()],
            priority: 1,
            enabled: true,
        }],
        ..Config::default()
    };
    let gateway = Arc::new(
        Gateway::new(config).with_upstream_timeout(Duration::from_millis(800)),
    );
    let bugs = BugMonitor::with_path(&bugs_path);
    let gw_stats = Arc::new(GatewayStats::default());
    let gateway_base = serve_gateway(gateway, bugs.clone(), Arc::clone(&gw_stats));
    println!("mock_upstream={mock_base} gateway={gateway_base} model={MODEL} (fixture)");

    // 2) Agent loop: one step carrying the natural-language request.
    //    The planner (fixture model) derives template/preset/script and
    //    drives plan -> voiceover -> subtitles -> render -> probe ->
    //    delivery through the real tools.
    let tools = VideoTools::new(evidence_dir.clone(), work.clone());
    let mut provider = GatewayProvider::new(&gateway_base, MODEL);
    provider.timeout = Duration::from_secs(30);
    let plan = vec![PlanStep::new(
        "make-video",
        "Make the requested video",
        &format!(
            "User request: {REQUEST}\n\
             Plan the video from the request (template, preset, script), then use \
             the tools in order: plan_video, plan_voiceover, make_subtitles, \
             render_video, probe_video, write_delivery_note. Finish only when \
             the probe has verified the rendered MP4."
        ),
    )
    .criteria(&["contains:VIDEO_COMPLETE", "contains:bakery-opening-promo.mp4"])];
    let loop_config = AgentLoopConfig {
        max_model_calls: 32,
        max_repairs_per_step: 1,
        max_tool_rounds_per_step: 16,
        max_provider_retries: 2,
        checkpoint_path: Some(checkpoint_path.clone()),
        system_prompt: "You are a video production agent. Turn the user's request \
                        into a finished, probe-verified video using the studio \
                        tools, checking each tool result before the next step."
            .to_string(),
        bug_monitor: MonitorSink::handle(bugs.clone()),
        model_label: Some(MODEL.to_string()),
        ..AgentLoopConfig::default()
    };
    let outcome = run_agent_loop(
        &plan,
        &provider,
        &tools,
        &loop_config,
        &CancellationToken::new(),
    )
    .expect("agent loop returns an outcome");
    println!(
        "loop status={:?} model_calls={} tool_dispatches={} cache_hits={} repairs={}",
        outcome.status, outcome.model_calls, outcome.tool_dispatches,
        outcome.tool_cache_hits, outcome.repairs
    );
    println!("final: {}", outcome.final_text.as_deref().unwrap_or("<none>"));

    // Let the stalled mock thread finish writing into the closed socket.
    std::thread::sleep(Duration::from_millis(2_000));

    // 3) Verify everything from primary evidence.
    let mut checks = Checks::default();
    let executions = tools.executions.lock().unwrap().clone();
    let exec_ids: Vec<&str> =
        executions.iter().filter_map(|e| e["call_id"].as_str()).collect();
    let mut per_id: BTreeMap<&str, usize> = BTreeMap::new();
    for id in &exec_ids {
        *per_id.entry(id).or_default() += 1;
    }
    let upstream_sends = mock.sends.load(Ordering::SeqCst);
    let gateway_requests = gw_stats.requests.load(Ordering::SeqCst);
    let gateway_statuses = gw_stats.statuses.lock().unwrap().clone();
    let mock_log = mock.log.lock().unwrap().clone();

    let derived = derive_plan(REQUEST);
    let plan_json = read_json(&evidence_dir.join("plan.json"));
    let report_json = read_json(&evidence_dir.join("render-report.json"));
    let probe_json = read_json(&evidence_dir.join("ffprobe.json"));
    let vo_json = read_json(&evidence_dir.join("voiceover-plan.json"));
    let mp4 = evidence_dir.join(derived.output_file);
    let mp4_sha_now = sha256_of(&mp4);
    let render_summary = executions
        .iter()
        .find(|e| e["call_id"].as_str() == Some("call-render"))
        .and_then(|e| e["summary"].as_str())
        .unwrap_or("")
        .to_string();
    let render_sha_recorded = render_summary
        .split("sha256=")
        .nth(1)
        .unwrap_or("")
        .trim()
        .to_string();

    checks.check("loop_completed", outcome.status == LoopStatus::Completed,
        format!("status={:?}", outcome.status));
    checks.check("final_text_video_complete",
        outcome.final_text.as_deref().is_some_and(|t| t.contains("VIDEO_COMPLETE")),
        outcome.final_text.clone().unwrap_or_default());
    checks.check("planner_derived_plan",
        derived.template == "promo" && derived.preset == "shorts-1080"
            && plan_json["template"].as_str() == Some("promo")
            && plan_json["preset"].as_str() == Some("shorts-1080")
            && plan_json["width"].as_u64() == Some(1080)
            && plan_json["height"].as_u64() == Some(1920),
        format!("keywords={:?} template={} preset={} {}x{}",
            derived.keywords, derived.template, derived.preset,
            plan_json["width"], plan_json["height"]));
    checks.check("plan_scenes_intro_script_outro",
        plan_json["scene_count"].as_u64() == Some(5),
        format!("scene_count={} (intro + 3 script scenes + outro) planned={}s",
            plan_json["scene_count"], plan_json["planned_duration_secs"]));
    checks.check("tool_sequence",
        exec_ids == ["call-plan", "call-voiceover", "call-subtitles",
                     "call-render", "call-probe", "call-delivery"],
        format!("executed={exec_ids:?}"));
    checks.check("exactly_once_per_call_id",
        per_id.values().all(|n| *n == 1) && per_id.len() == 6,
        format!("executions_per_id={per_id:?}"));
    checks.check("duplicate_render_after_retry_cache_hit",
        outcome.tool_cache_hits == 1 && outcome.tool_dispatches == 6,
        format!("dispatches={} cache_hits={} (7 tool calls emitted, 6 executed)",
            outcome.tool_dispatches, outcome.tool_cache_hits));
    checks.check("mp4_not_rerendered",
        !render_sha_recorded.is_empty() && render_sha_recorded == mp4_sha_now,
        format!("sha256 at render={} after run={} mtime_ms={}",
            render_sha_recorded, mp4_sha_now, mtime_ms(&mp4)));
    checks.check("timeout_injected_and_retried",
        mock.timeout_injected.load(Ordering::SeqCst)
            && outcome.evidence.iter().any(|e| e.kind == "provider_retry"),
        format!("upstream_sends={upstream_sends} gateway_requests={gateway_requests} \
                 model_calls={}", outcome.model_calls));
    checks.check("send_counts_agree",
        upstream_sends == gateway_requests
            && gateway_requests == outcome.model_calls
            && upstream_sends == 8,
        format!("sends={upstream_sends} gateway={gateway_requests} \
                 model_calls={} (7 served + 1 timed-out attempt)",
            outcome.model_calls));
    checks.check("gateway_statuses",
        gateway_statuses.iter().filter(|s| **s == 200).count() == 7
            && gateway_statuses.iter().filter(|s| **s == 504).count() == 1,
        format!("statuses={gateway_statuses:?}"));

    // Video evidence: real MP4, streams, dimensions, duration, sidecars.
    let streams = probe_json["streams"].as_array().cloned().unwrap_or_default();
    let stream_of = |kind: &str| {
        streams.iter().find(|s| s["codec_type"].as_str() == Some(kind)).cloned()
    };
    let (video, audio, subtitle) = (stream_of("video"), stream_of("audio"), stream_of("subtitle"));
    let probe_duration: f64 = probe_json["format"]["duration"]
        .as_str().and_then(|s| s.parse().ok()).unwrap_or(0.0);
    let planned_duration = report_json["planned_duration_secs"].as_f64().unwrap_or(0.0);
    let mp4_size = std::fs::metadata(&mp4).map(|m| m.len()).unwrap_or(0);
    checks.check("mp4_exists_real_size", mp4.is_file() && mp4_size > 50_000,
        format!("{} size_bytes={mp4_size}", mp4.display()));
    checks.check("mp4_streams_h264_aac_movtext",
        video.as_ref().and_then(|s| s["codec_name"].as_str()) == Some("h264")
            && audio.as_ref().and_then(|s| s["codec_name"].as_str()) == Some("aac")
            && subtitle.as_ref().and_then(|s| s["codec_name"].as_str()) == Some("mov_text"),
        format!("streams={:?}",
            streams.iter().map(|s| format!("{}:{}",
                s["codec_type"].as_str().unwrap_or("?"),
                s["codec_name"].as_str().unwrap_or("?"))).collect::<Vec<_>>()));
    checks.check("mp4_vertical_1080x1920",
        video.as_ref().and_then(|s| s["width"].as_u64()) == Some(1080)
            && video.as_ref().and_then(|s| s["height"].as_u64()) == Some(1920),
        format!("{}x{}",
            video.as_ref().map(|s| s["width"].clone()).unwrap_or(Value::Null),
            video.as_ref().map(|s| s["height"].clone()).unwrap_or(Value::Null)));
    checks.check("mp4_duration_matches_plan",
        planned_duration > 0.0 && (probe_duration - planned_duration).abs() < 1.0,
        format!("planned={planned_duration:.2}s probe={probe_duration:.2}s"));
    let srt = std::fs::read_to_string(evidence_dir.join("bakery-opening-promo.srt"))
        .unwrap_or_default();
    let ass_exists = evidence_dir.join("bakery-opening-promo.ass").is_file();
    checks.check("subtitle_sidecars_with_script",
        ass_exists && srt.contains("bakery") && srt.contains("Friday"),
        format!("srt_bytes={} ass_exists={ass_exists}", srt.len()));
    checks.check("voiceover_honestly_labelled",
        vo_json["segments"].as_array().map(|a| a.len()) == Some(5)
            && vo_json["provider_label"].as_str().is_some(),
        format!("provider={} is_speech={} segments={}",
            vo_json["provider_label"], vo_json["is_speech"],
            vo_json["segments"].as_array().map(|a| a.len()).unwrap_or(0)));
    let frame_bytes = probe_json["frame_grab"]["size_bytes"].as_u64().unwrap_or(0);
    let max_yavg = probe_json["max_frame_yavg"].as_f64().unwrap_or(0.0);
    let mean_vol = probe_json["audio_mean_volume_db"].as_f64().unwrap_or(-999.0);
    checks.check("frame_grab_nontrivial", frame_bytes > 5_000,
        format!("frame.jpg bytes={frame_bytes} at {}s",
            probe_json["frame_grab"]["at_secs"]));
    checks.check("video_not_black", max_yavg > 20.0,
        format!("max frame YAVG={max_yavg:.1}"));
    checks.check("audio_not_silent", mean_vol > -60.0,
        format!("mean_volume={mean_vol:.1} dB"));
    checks.check("delivery_note_written",
        evidence_dir.join("DELIVERY.md").is_file(),
        "evidence DELIVERY.md exists");
    checks.check("checkpoint_written", checkpoint_path.is_file(),
        format!("checkpoint={}", checkpoint_path.display()));

    // 4) Monitor timeline: parse the one bugs.jsonl.
    let bugs_text = std::fs::read_to_string(&bugs_path).unwrap_or_default();
    let events: Vec<Value> = bugs_text
        .lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    let seqs: Vec<u64> = events.iter().filter_map(|e| e["seq"].as_u64()).collect();
    let contiguous = seqs.len() == events.len()
        && seqs.iter().enumerate().all(|(i, s)| *s == i as u64 + 1);
    let summary = summarize_file(&bugs_path, &SummaryFilter::default());
    let audit = audit_events(&bugs_text, None, 60_000);
    let count_op = |section: &str, operation: &str, phase: &str| {
        events.iter().filter(|e| {
            e["section"].as_str() == Some(section)
                && e["operation"].as_str() == Some(operation)
                && e["phase"].as_str() == Some(phase)
        }).count()
    };
    let cache_hit_points = events.iter().filter(|e| {
        e["operation"].as_str() == Some("tool-dispatch")
            && e["details"]["cache_hit"].as_bool() == Some(true)
            && e["details"]["redispatched"].as_bool() == Some(false)
    }).count();
    let dispatch_starts_for_render = events.iter().filter(|e| {
        e["operation"].as_str() == Some("tool-dispatch")
            && e["phase"].as_str() == Some("start")
            && e["details"]["call_id"].as_str() == Some("call-render")
    }).count();
    let dispatched_finishes = events.iter().filter(|e| {
        e["operation"].as_str() == Some("tool-dispatch")
            && e["phase"].as_str() == Some("finish")
            && e["details"]["dispatched"].as_bool() == Some(true)
    }).count();
    checks.check("monitor_seq_contiguous_ordered", contiguous,
        format!("events={} seq 1..={}", events.len(), seqs.last().copied().unwrap_or(0)));
    checks.check("monitor_summary_clean",
        summary.malformed_lines == 0 && summary.seq_gap_count == 0
            && summary.duplicate_seqs.is_empty()
            && summary.out_of_order_events == 0
            && summary.orphan_closes.is_empty()
            && summary.open_operations.is_empty()
            && summary.taxonomy_violations.is_empty(),
        format!("malformed={} gaps={} dup={:?} ooo={} orphan={:?} open={:?} taxonomy={:?}",
            summary.malformed_lines, summary.seq_gap_count, summary.duplicate_seqs,
            summary.out_of_order_events, summary.orphan_closes,
            summary.open_operations, summary.taxonomy_violations));
    checks.check("monitor_agent_run_pair",
        count_op("orchestration", "agent-run", "start") == 1
            && count_op("orchestration", "agent-run", "finish") == 1,
        "one agent-run start/finish pair");
    checks.check("monitor_model_call_pairs",
        count_op("orchestration", "model-call", "start") == 8
            && count_op("orchestration", "model-call", "finish") == 7
            && count_op("orchestration", "model-call", "error") == 1,
        format!("model-call start={} finish={} error={}",
            count_op("orchestration", "model-call", "start"),
            count_op("orchestration", "model-call", "finish"),
            count_op("orchestration", "model-call", "error")));
    checks.check("monitor_gateway_pairs",
        count_op("gateway", "openai_chat", "start") == 8
            && count_op("gateway", "openai_chat", "finish") == 7
            && count_op("gateway", "openai_chat", "error") == 1,
        format!("openai_chat start={} finish={} error={}",
            count_op("gateway", "openai_chat", "start"),
            count_op("gateway", "openai_chat", "finish"),
            count_op("gateway", "openai_chat", "error")));
    // 6 dispatched calls = 6 start + 6 dispatched finishes; the
    // duplicate render after retry adds exactly one cache-hit finish
    // point (redispatched=false) with no start, so finish total is 7.
    checks.check("monitor_tool_dispatch_timeline",
        count_op("orchestration", "tool-dispatch", "start") == 6
            && count_op("orchestration", "tool-dispatch", "finish") == 7
            && dispatched_finishes == 6
            && cache_hit_points == 1 && dispatch_starts_for_render == 1,
        format!("dispatch start={} finish={} dispatched_finishes={} cache_hit_points={} render_starts={}",
            count_op("orchestration", "tool-dispatch", "start"),
            count_op("orchestration", "tool-dispatch", "finish"),
            dispatched_finishes, cache_hit_points, dispatch_starts_for_render));
    checks.check("monitor_verifier_gate",
        count_op("orchestration", "verifier-gate", "start") >= 1
            && count_op("orchestration", "verifier-gate", "finish") >= 1,
        format!("verifier-gate start={} finish={}",
            count_op("orchestration", "verifier-gate", "start"),
            count_op("orchestration", "verifier-gate", "finish")));
    // Timeline order by monitor seq: plan < render < cache-hit < probe
    // < delivery dispatch starts.
    let seq_of = |pred: &dyn Fn(&Value) -> bool| {
        events.iter().find(|e| pred(e)).and_then(|e| e["seq"].as_u64())
    };
    let is_dispatch_start = |id: &'static str| {
        move |e: &Value| {
            e["operation"].as_str() == Some("tool-dispatch")
                && e["phase"].as_str() == Some("start")
                && e["details"]["call_id"].as_str() == Some(id)
        }
    };
    let (s_plan, s_render, s_cache, s_probe, s_delivery) = (
        seq_of(&is_dispatch_start("call-plan")),
        seq_of(&is_dispatch_start("call-render")),
        seq_of(&|e: &Value| {
            e["operation"].as_str() == Some("tool-dispatch")
                && e["details"]["cache_hit"].as_bool() == Some(true)
        }),
        seq_of(&is_dispatch_start("call-probe")),
        seq_of(&is_dispatch_start("call-delivery")),
    );
    checks.check("monitor_timeline_order",
        matches!((s_plan, s_render, s_cache, s_probe, s_delivery),
            (Some(a), Some(b), Some(c), Some(d), Some(e))
                if a < b && b < c && c < d && d < e),
        format!("seq plan={s_plan:?} render={s_render:?} cache_hit={s_cache:?} probe={s_probe:?} delivery={s_delivery:?}"));
    checks.check("monitor_no_request_text",
        !bugs_text.to_ascii_lowercase().contains("bakery")
            && !bugs_text.contains("VIDEO_COMPLETE")
            && !bugs_text.contains("Kabul"),
        "bugs.jsonl carries ids/counts/fingerprints only");

    // Copy the monitor file into evidence so the timeline ships with
    // the video.
    let _ = std::fs::copy(&bugs_path, evidence_dir.join("bugs.jsonl"));

    let timeline: Vec<Value> = events
        .iter()
        .map(|e| json!({
            "seq": e["seq"], "section": e["section"], "kind": e["kind"],
            "operation": e["operation"], "phase": e["phase"],
            "outcome": e["outcome"],
            "cause_code": e["cause"]["code"],
            "call_id": e["details"]["call_id"],
            "tool_name": e["details"]["tool_name"],
            "cache_hit": e["details"]["cache_hit"],
            "http_status": e["details"]["http_status"]
        }))
        .collect();

    let evidence = json!({
        "lane": "wave11-agent-video",
        "version": "v0.1",
        "label": "fixture model (deterministic local mock planner, OpenAI-compatible); \
                  real gateway crate + orchestration agent loop + studio render \
                  modules + ffmpeg; NOT a live website/API model, no browser",
        "request": REQUEST,
        "derived_plan": {
            "keywords": derived.keywords,
            "template": derived.template,
            "preset": derived.preset,
            "title": derived.title,
            "language": derived.language,
            "script": derived.script,
            "output_file": derived.output_file,
            "plan_json": plan_json,
        },
        "paths": {
            "agent_loop": "unified-orchestration run_agent_loop + GatewayProvider",
            "gateway": "unified-gateway Gateway::handle_http behind loopback HTTP shim \
                        mirroring the unified binary openai_chat monitor wrapper",
            "upstream": "fixture mock provider (this harness), OpenAI chat-completions + tool_calls",
            "tools": "plan_video/plan_voiceover/make_subtitles/render_video/probe_video/\
                      write_delivery_note bridging crates/media/src/studio_*.rs \
                      (apply_template, plan_voiceover, cues_from_project, \
                      render_project via ffmpeg, ffprobe)",
            "monitor": "one shared work/bugs.jsonl (gateway + orchestration), copied to evidence",
            "video": mp4.to_string_lossy(),
        },
        "counts": {
            "upstream_sends": upstream_sends,
            "gateway_requests": gateway_requests,
            "gateway_statuses": gateway_statuses,
            "model_calls": outcome.model_calls,
            "tool_calls_emitted": 7,
            "tool_dispatches": outcome.tool_dispatches,
            "tool_cache_hits": outcome.tool_cache_hits,
            "executions_per_call_id": per_id,
            "monitor_events": events.len(),
            "duration_ms": started.elapsed().as_millis() as u64
        },
        "loop": {
            "status": format!("{:?}", outcome.status),
            "final_text": outcome.final_text,
            "repairs": outcome.repairs,
            "budget_tokens": outcome.budget.total_tokens,
            "evidence": outcome.evidence.iter().map(|e| json!({
                "seq": e.seq, "kind": e.kind, "step_id": e.step_id, "detail": e.detail
            })).collect::<Vec<_>>()
        },
        "mock_send_log": mock_log,
        "tool_executions": executions,
        "video_evidence": {
            "mp4": mp4.to_string_lossy(),
            "mp4_sha256": mp4_sha_now,
            "mp4_size_bytes": mp4_size,
            "render_report": report_json,
            "voiceover_plan": vo_json,
            "ffprobe": probe_json,
        },
        "monitor": {
            "summary": {
                "total_events": summary.total_events,
                "malformed_lines": summary.malformed_lines,
                "errors": summary.errors,
                "by_section": summary.by_section,
                "by_phase": summary.by_phase,
                "seq_gap_count": summary.seq_gap_count,
                "duplicate_seqs": summary.duplicate_seqs,
                "out_of_order_events": summary.out_of_order_events,
                "orphan_closes": summary.orphan_closes,
                "open_operations": summary.open_operations,
                "taxonomy_violations": summary.taxonomy_violations
            },
            "audit_healthy": audit.healthy,
            "audit_verdict_en": audit.verdict_en,
            "timeline": timeline
        },
        "checks": checks.list,
        "all_checks_pass": checks.all_pass(),
        "gaps": [
            "no agent tool-registry entry exposes plan/voiceover/subtitles/render/probe: \
             wave-11 unified API exposes studio projects/templates/queue read surfaces, \
             but the shipped binary's agent still cannot call the renderer; this harness \
             registers the bridge the coordinator must integrate (video_tools.rs)",
            "voiceover speech is ffmpeg flite (voice=slt) in this environment: real \
             synthesized speech, robotic quality; no espeak/neural TTS proven",
            "visuals are colour title cards from the template palette; no image/video \
             asset generation or stock footage step exists in the studio pipeline yet",
            "gateway crate does not declare tokio macros feature (harness enables it); \
             fix belongs in crates/gateway, same finding as wave-10 lane 2"
        ],
        "unproven": [
            "live website model (Duck.ai/Gemma/Arena/...) as the agent brain/planner: \
             not run, needs Ali sign-in in a browser; fixture planner is deterministic \
             keyword rules, proving plumbing not reasoning quality",
            "live API provider model: fixture mock only, by design",
            "unified binary serve socket code: gateway crate exercised via mirroring shim, \
             binary not rebuilt/run here",
            "natural speech voiceover quality, real footage/images, music mixing: \
             not present in this environment/pipeline (see gaps)"
        ]
    });
    let evidence_path = evidence_dir.join("evidence.json");
    std::fs::write(
        &evidence_path,
        serde_json::to_string_pretty(&evidence).unwrap(),
    )
    .expect("write evidence.json");
    println!(
        "evidence={} checks={}/{} monitor_events={} audit_healthy={}",
        evidence_path.display(),
        checks.list.iter().filter(|c| c["pass"].as_bool() == Some(true)).count(),
        checks.list.len(),
        events.len(),
        audit.healthy
    );
    if checks.all_pass() {
        println!("[wave11-agent-video] ALL CHECKS PASS");
    } else {
        println!("[wave11-agent-video] FAILURES PRESENT");
        std::process::exit(1);
    }
}
