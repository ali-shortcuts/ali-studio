//! Smart pipeline wrapper (merge round 13).
//!
//! ONE smart pipeline for Ali Studio: a goal plus measured inputs go
//! in, one deterministic stage DAG (Ingest -> Probe -> SceneDetect /
//! SilenceTrim -> Transcript -> EditPlan -> Caption/Overlay/Motion ->
//! ReviewGate -> Loudness -> Export -> Verify -> Deliver) is routed
//! over the existing engine + rust-form shapes + MCP tools, and a
//! verified delivery receipt comes out.
//!
//! Honesty rules, unchanged from the work-dir original
//! (`work/smart-pipeline/PIPELINE.md`):
//! - routing is DETERMINISTIC RULES over measured inputs, every choice
//!   recorded in `decisions[]` with its reason — there is NO fake AI
//!   scoring anywhere in this module;
//! - judgement calls are explicit agent decision requests
//!   (`agent_requests[]`, MCP `tools/call`-shaped); a supplied
//!   `agent_responses[]` entry is validated against the offered
//!   options and anything else is refused, never guessed;
//! - refusals are preserved exactly: transcription without a caller
//!   transcript or local weights refuses `missing_tool` (nothing is
//!   downloaded, no dialogue invented), unknown goals are `input`,
//!   unimplemented export presets are `unsupported`, delivery without
//!   a caller-measured output duration is `not_measured`, and a
//!   review gate that fails all 3 rounds is `cancelled`;
//! - `run_pipeline` executes through `PlanRunner` by default:
//!   plan-only stages report their plan, refused stages refuse, and
//!   no media is claimed that was not measured. With
//!   `execute_real: true` it executes through `EngineRunner`
//!   (`engine_runner.rs`): probe / scene-detect / silence-trim /
//!   caption-from-SRT / overlay / loudness / export / verify run for
//!   real via `VideoEngine` on the caller's media; plan-only stages
//!   stay labelled plan-only in their stage notes.
//!
//! Rust-form workflow shape / orchestrator — NOT a port of any
//! external tool, and it does not turn plan-only shapes into
//! renderers.

pub mod core;
pub mod engine_runner;

use crate::driver_common::DriverError;
use crate::rust_form::{AxisScore, Result};
use crate::tools::export::lookup_preset;

pub use core::{
    is_transient, json_escape, preset_cap_ms, route, AgentDecisionRequest, Capability,
    Checkpoint, CommandPlan, Decision, DecisionSource, DeliveryReceipt, FailurePolicy, Goal,
    MeasuredInputs, PipelinePlan, PipelineRun, PlanRunner, ProgressEvent, RunState, StageId,
    StageOutput, StagePlan, StageRunner,
};
/// Shared review types (dedup: the pipeline's local copies were
/// dropped for these; see `core` module header for the one mapped
/// behavioural difference, review exhaustion -> `Cancelled`).
pub use crate::rust_form::ReviewGate;
pub use engine_runner::{video_to_driver, EngineRunner, EngineRunnerConfig, StageLogCallback};

/// One scored review axis, as written in the CLI/MCP spec (1..=10).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PipelineReviewScore {
    pub axis: String,
    pub score: u8,
}

/// One agent answer to an `agent_requests[]` entry, by request `id`.
/// `chosen` must be one of that request's offered options.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PipelineAgentResponse {
    pub id: String,
    pub chosen: String,
}

/// One smart-pipeline run: goal + measured inputs -> routed plan ->
/// review gate -> verified receipt. Flat spec, as in the other
/// rust-form wrappers; measured fields are caller/ffprobe-supplied
/// and are never guessed by routing.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PipelineRequest {
    /// shorts | talking-head | explainer | promo | long-edit.
    pub goal: String,
    /// reels|shorts|tiktok|youtube|square|portrait|gif|webp|mp3|wav;
    /// absent = the goal's default preset.
    #[serde(default)]
    pub preset: Option<String>,
    pub source_path: String,
    pub duration_ms: u64,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// Speech share of the audio, per-mille 0..=1000 (VAD measurement).
    pub speech_ratio_permille: u16,
    /// Scene count if scene-detect already ran; absent = unmeasured.
    #[serde(default)]
    pub scene_count: Option<u32>,
    #[serde(default)]
    pub has_transcript: bool,
    #[serde(default)]
    pub transcript_words: u32,
    /// Whisper weights present locally (owner-approved download done).
    #[serde(default)]
    pub transcribe_weights_available: bool,
    #[serde(default)]
    pub has_music_track: bool,
    /// Review rounds, each a list of axis scores (bar 8/10, max 3
    /// rounds, then `cancelled`). At least one round is required:
    /// the gate is never skipped or auto-passed.
    #[serde(default)]
    pub review_rounds: Vec<Vec<PipelineReviewScore>>,
    /// Caller-measured output duration in ms, as ffprobe would report
    /// after export (absent: delivery refuses `not_measured`).
    #[serde(default, alias = "measured_output_ms")]
    pub measured_ms: Option<u64>,
    /// Validated answers to the plan's agent decision requests.
    #[serde(default)]
    pub agent_responses: Vec<PipelineAgentResponse>,
    /// Execute real engine stages on the source media via
    /// `EngineRunner` (probe/scene/silence/caption/loudness/export/
    /// verify). Default false = PlanRunner (plan only, measured_ms
    /// is caller-supplied). In real mode `measured_ms` is ignored:
    /// delivery duration is probed from the exported file.
    #[serde(default)]
    pub execute_real: bool,
    /// Scratch dir for real stage artifacts (execute_real only).
    #[serde(default)]
    pub work_dir: Option<String>,
    /// Final export path (execute_real only; default
    /// `<work_dir>/out/<preset>.mp4`).
    #[serde(default)]
    pub output_path: Option<String>,
    /// Caller-supplied SRT (transcript/caption stages, real mode).
    #[serde(default)]
    pub srt_path: Option<String>,
    /// Caller-supplied overlay text (overlay stage, real mode).
    #[serde(default)]
    pub overlay_text: Option<String>,
}

/// One routing decision, as reported (frontend renders these verbatim).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PipelineDecisionOut {
    pub rule_id: String,
    pub stage: String,
    pub chosen_tool: String,
    pub included: bool,
    pub reason: String,
    /// deterministic-rule | agent-decision. Never AI scoring.
    pub source: String,
}

/// One agent decision request, as reported.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PipelineAgentRequestOut {
    pub id: String,
    pub stage: String,
    pub question: String,
    pub options: Vec<String>,
    /// MCP wire name, e.g. `ali-studio/rank-clips`.
    pub evidence_tool: String,
    /// The request as an MCP JSON-RPC `tools/call` envelope.
    pub mcp_json: String,
}

/// One planned stage, as reported.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PipelineStageOut {
    pub stage: String,
    pub included: bool,
    /// CLI/MCP short name, or "" for orchestrator-internal stages.
    pub tool: String,
    /// MCP wire name `ali-studio/<tool>`, or "" when internal.
    pub mcp_tool: String,
    /// real | plan-only | refused.
    pub capability: String,
    pub failure_policy: String,
    pub reason: String,
}

/// One stage command plan, as reported. `executes` is true only
/// where the crate really runs it today.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PipelineCommandOut {
    pub stage: String,
    pub argv: Vec<String>,
    pub executes: bool,
    pub note: String,
}

/// One progress event (the frontend contract; see PIPELINE.md).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PipelineEventOut {
    pub seq: u64,
    pub stage: String,
    pub kind: String,
    pub percent: u8,
    pub message: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PipelineResult {
    /// Run state name; `delivered` on success.
    pub state: String,
    pub goal: String,
    pub preset: String,
    pub target_duration_ms: u64,
    pub artifact: String,
    pub planned_duration_ms: u64,
    pub measured_duration_ms: u64,
    pub tolerance_ms: u64,
    pub verified: bool,
    pub review_rounds_used: u8,
    pub decisions: Vec<PipelineDecisionOut>,
    pub agent_requests: Vec<PipelineAgentRequestOut>,
    pub stages: Vec<PipelineStageOut>,
    pub command_plans: Vec<PipelineCommandOut>,
    pub events: Vec<PipelineEventOut>,
    /// Checkpoint records (`stage|artifact|measured_ms`) for resume.
    pub checkpoints: Vec<String>,
}

pub fn run_pipeline(req: PipelineRequest) -> Result<PipelineResult> {
    run_pipeline_with_log(req, None)
}

/// Same as `run_pipeline`, with a live stage-log callback (GUI worker
/// thread -> mpsc -> inspector log). Real mode only; plan mode emits
/// its structured events in the result as before.
pub fn run_pipeline_with_log(
    req: PipelineRequest,
    on_log: Option<StageLogCallback>,
) -> Result<PipelineResult> {
    run_pipeline_with_log_cancel(req, on_log, None)
}
pub fn run_pipeline_with_log_cancel(
    req: PipelineRequest,
    on_log: Option<StageLogCallback>,
    cancel: Option<crate::CancelFlag>,
) -> Result<PipelineResult> {
    let goal = Goal::parse(&req.goal)?;
    let preset = match &req.preset {
        Some(name) => Some(lookup_preset(name)?),
        None => None,
    };
    let inputs = MeasuredInputs {
        source_path: req.source_path.clone(),
        duration_ms: req.duration_ms,
        width: req.width,
        height: req.height,
        fps: req.fps,
        speech_ratio_permille: req.speech_ratio_permille,
        scene_count: req.scene_count,
        has_transcript: req.has_transcript,
        transcript_words: req.transcript_words,
        transcribe_weights_available: req.transcribe_weights_available,
        has_music_track: req.has_music_track,
    };
    let mut plan = route(goal, preset, inputs)?;

    // Agent answers: validated against the offered options only.
    // An unknown id or an unoffered choice is refused, never guessed.
    for response in &req.agent_responses {
        let request = plan
            .agent_requests
            .iter()
            .find(|r| r.id == response.id)
            .ok_or_else(|| {
                DriverError::Input(format!(
                    "agent response id '{}' matches no agent request in this plan ({:?}); refusing to guess",
                    response.id,
                    plan.agent_requests.iter().map(|r| r.id.as_str()).collect::<Vec<_>>()
                ))
            })?;
        let decision = request.validate_response(&response.chosen)?;
        plan.decisions.push(decision);
    }

    let decisions: Vec<PipelineDecisionOut> = plan
        .decisions
        .iter()
        .map(|d| PipelineDecisionOut {
            rule_id: d.rule_id.to_string(),
            stage: d.stage.name().to_string(),
            chosen_tool: d.chosen_tool.to_string(),
            included: d.included,
            reason: d.reason.clone(),
            source: d.source.name().to_string(),
        })
        .collect();
    let agent_requests: Vec<PipelineAgentRequestOut> = plan
        .agent_requests
        .iter()
        .map(|r| PipelineAgentRequestOut {
            id: r.id.clone(),
            stage: r.stage.name().to_string(),
            question: r.question.clone(),
            options: r.options.clone(),
            evidence_tool: format!("ali-studio/{}", r.evidence_tool),
            mcp_json: r.to_mcp_json(),
        })
        .collect();
    let stages: Vec<PipelineStageOut> = plan
        .stages
        .iter()
        .map(|s| PipelineStageOut {
            stage: s.stage.name().to_string(),
            included: s.included,
            tool: s.tool.to_string(),
            mcp_tool: s.mcp_tool(),
            capability: s.capability.name().to_string(),
            failure_policy: s.failure_policy.name(),
            reason: s.reason.clone(),
        })
        .collect();
    let command_plans: Vec<PipelineCommandOut> = plan
        .command_plans()
        .iter()
        .map(|c| PipelineCommandOut {
            stage: c.stage.name().to_string(),
            argv: c.argv.clone(),
            executes: c.executes,
            note: c.note.clone(),
        })
        .collect();
    let target_duration_ms = plan.target_duration_ms;

    let mut run = PipelineRun::new(plan);
    let mut runner: Box<dyn StageRunner> = if req.execute_real {
        let mut cfg = EngineRunnerConfig::default();
        if let Some(w) = &req.work_dir {
            cfg.work_dir = std::path::PathBuf::from(w);
        }
        cfg.output_path = req.output_path.as_ref().map(std::path::PathBuf::from);
        cfg.srt_path = req.srt_path.as_ref().map(std::path::PathBuf::from);
        cfg.overlay_text = req.overlay_text.clone();
        cfg.cancel = cancel;
        let runner = EngineRunner::new(cfg);
        Box::new(match on_log {
            Some(cb) => runner.with_log_callback(cb),
            None => runner,
        })
    } else {
        Box::new(PlanRunner {
            measured_output_ms: req.measured_ms,
        })
    };
    // First advance pauses at the review gate (or refuses earlier,
    // e.g. transcript missing_tool — that refusal propagates as-is).
    run.advance(&mut *runner)?;
    if req.review_rounds.is_empty() {
        return Err(DriverError::Input(
            "review_rounds is empty; the review gate (bar 8/10, max 3 rounds) is never skipped or auto-passed — supply at least one round of axis scores"
                .to_string(),
        ));
    }
    let mut passed = false;
    for round in &req.review_rounds {
        let scores = round
            .iter()
            .map(|s| AxisScore::new(s.axis.clone(), s.score))
            .collect::<Result<Vec<_>>>()?;
        // Exhaustion (3rd failed round) propagates as Cancelled.
        passed = run.submit_review(scores)?;
        if passed {
            break;
        }
    }
    if !passed {
        return Err(DriverError::Input(format!(
            "review gate not passed after {} round(s) (bar 8/10, max 3); revise and resubmit — delivery is blocked, not auto-passed",
            run.review.rounds_used
        )));
    }
    // Second advance: loudness -> export -> verify -> deliver.
    // Unmeasured or out-of-tolerance delivery refuses NotMeasured.
    let state = run.advance(&mut *runner)?;
    let receipt = run.receipt.clone().ok_or_else(|| {
        DriverError::NotMeasured(
            "pipeline finished without a delivery receipt; delivery is never faked".to_string(),
        )
    })?;
    Ok(PipelineResult {
        state: state.name().to_string(),
        goal: receipt.goal.name().to_string(),
        preset: receipt.preset.name.to_string(),
        target_duration_ms,
        artifact: receipt.artifact.clone(),
        planned_duration_ms: receipt.planned_duration_ms,
        measured_duration_ms: receipt.measured_duration_ms,
        tolerance_ms: receipt.tolerance_ms,
        verified: receipt.verified,
        review_rounds_used: run.review.rounds_used,
        decisions,
        agent_requests,
        stages,
        command_plans,
        events: run
            .events
            .iter()
            .map(|e| PipelineEventOut {
                seq: e.seq,
                stage: e.stage.name().to_string(),
                kind: e.kind.to_string(),
                percent: e.percent,
                message: e.message.clone(),
            })
            .collect(),
        checkpoints: run.checkpoint_records(),
    })
}

#[cfg(test)]
mod wrapper_tests {
    use super::*;

    /// The work dir's demo, as a CLI spec: 240 s landscape talking
    /// head, transcript supplied, reels preset, measured 90,040 ms
    /// vs planned 90,000 ms. Mirrors `merge-ready/demo.json`.
    fn demo_request() -> PipelineRequest {
        PipelineRequest {
            goal: "talking-head".to_string(),
            preset: Some("reels".to_string()),
            source_path: "talk.mp4".to_string(),
            duration_ms: 240_000,
            width: 1920,
            height: 1080,
            fps: 30,
            speech_ratio_permille: 550,
            scene_count: Some(1),
            has_transcript: true,
            transcript_words: 620,
            transcribe_weights_available: false,
            has_music_track: true,
            review_rounds: vec![vec![
                PipelineReviewScore { axis: "hook".to_string(), score: 9 },
                PipelineReviewScore { axis: "captions".to_string(), score: 8 },
                PipelineReviewScore { axis: "audio".to_string(), score: 9 },
            ]],
            measured_ms: Some(90_040),
            agent_responses: Vec::new(),
            execute_real: false,
            work_dir: None,
            output_path: None,
            srt_path: None,
            overlay_text: None,
        }
    }

    #[test]
    fn pipeline_demo_delivers() {
        let r = run_pipeline(demo_request()).unwrap();
        assert_eq!(r.state, "delivered");
        assert_eq!(r.goal, "talking-head");
        assert_eq!(r.preset, "reels");
        assert_eq!(r.target_duration_ms, 90_000);
        assert_eq!(r.planned_duration_ms, 90_000);
        assert_eq!(r.measured_duration_ms, 90_040);
        assert!(r.verified);
        assert_eq!(r.artifact, "out/reels.mp4");
        assert_eq!(r.review_rounds_used, 1);
        assert_eq!(r.stages.len(), 12);
        // Deterministic rules only; no fake AI scoring label anywhere.
        assert!(r.decisions.iter().all(|d| d.source == "deterministic-rule"));
        assert!(r.decisions.iter().all(|d| !d.reason.is_empty()));
        // 1 measured scene + talking-head: scene-detect excluded by rule.
        let scene = r.stages.iter().find(|s| s.stage == "scene-detect").unwrap();
        assert!(!scene.included);
        let probe = r.stages.iter().find(|s| s.stage == "probe").unwrap();
        assert_eq!(probe.mcp_tool, "ali-studio/probe");
        assert_eq!(probe.capability, "real");
        // Events: monotonic percent, 100 only on delivered.
        let percents: Vec<u8> = r.events.iter().map(|e| e.percent).collect();
        assert!(percents.windows(2).all(|w| w[0] <= w[1]));
        assert_eq!(r.events.last().unwrap().kind, "delivered");
        assert_eq!(r.events.last().unwrap().percent, 100);
        assert!(!r.checkpoints.is_empty());
    }

    #[test]
    fn pipeline_transcription_without_transcript_or_weights_refuses() {
        // Mirrors merge-ready/refusal.json.
        let mut req = demo_request();
        req.has_transcript = false;
        req.transcript_words = 0;
        req.transcribe_weights_available = false;
        let e = run_pipeline(req).unwrap_err();
        assert_eq!(e.mcp_kind(), "missing_tool");
    }

    #[test]
    fn pipeline_unmeasured_delivery_is_not_measured() {
        let mut req = demo_request();
        req.measured_ms = None;
        assert_eq!(run_pipeline(req).unwrap_err().mcp_kind(), "not_measured");
    }

    #[test]
    fn pipeline_review_exhaustion_is_cancelled() {
        let mut req = demo_request();
        let fail = vec![PipelineReviewScore { axis: "hook".to_string(), score: 5 }];
        req.review_rounds = vec![fail.clone(), fail.clone(), fail];
        assert_eq!(run_pipeline(req).unwrap_err().mcp_kind(), "cancelled");
    }

    #[test]
    fn pipeline_review_gate_never_skipped() {
        let mut req = demo_request();
        req.review_rounds = Vec::new();
        assert_eq!(run_pipeline(req).unwrap_err().mcp_kind(), "input");
        // One failing round blocks delivery; it is not auto-passed.
        let mut req = demo_request();
        req.review_rounds = vec![vec![PipelineReviewScore {
            axis: "hook".to_string(),
            score: 6,
        }]];
        assert_eq!(run_pipeline(req).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn pipeline_unknown_goal_and_preset_refused() {
        let mut req = demo_request();
        req.goal = "generate-movie".to_string();
        assert_eq!(run_pipeline(req).unwrap_err().mcp_kind(), "input");
        let mut req = demo_request();
        req.preset = Some("prores".to_string());
        assert_eq!(run_pipeline(req).unwrap_err().mcp_kind(), "unsupported");
    }

    #[test]
    fn pipeline_agent_response_validated_not_guessed() {
        // 240 s source, shorts cap 180 s: pick-clips request is raised.
        let mut req = demo_request();
        req.goal = "shorts".to_string();
        req.preset = Some("shorts".to_string());
        req.measured_ms = Some(180_000);
        req.agent_responses = vec![PipelineAgentResponse {
            id: "pick-clips".to_string(),
            chosen: "rank-clips-local".to_string(),
        }];
        let r = run_pipeline(req.clone()).unwrap();
        assert_eq!(r.agent_requests.len(), 1);
        assert_eq!(r.agent_requests[0].evidence_tool, "ali-studio/rank-clips");
        assert!(r.agent_requests[0].mcp_json.contains("ali-studio/pipeline-decision"));
        assert!(r.decisions.iter().any(|d| d.source == "agent-decision"));
        // Unoffered choice and unknown id both refuse.
        req.agent_responses[0].chosen = "whatever".to_string();
        assert_eq!(run_pipeline(req.clone()).unwrap_err().mcp_kind(), "input");
        req.agent_responses[0].id = "nope".to_string();
        req.agent_responses[0].chosen = "rank-clips-local".to_string();
        assert_eq!(run_pipeline(req).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn pipeline_request_serde_round_trip() {
        let json = serde_json::to_string(&demo_request()).unwrap();
        let back: PipelineRequest = serde_json::from_str(&json).unwrap();
        assert_eq!(back.goal, "talking-head");
        assert_eq!(back.measured_ms, Some(90_040));
        // Defaults: optional fields may be omitted in the spec.
        let minimal: PipelineRequest = serde_json::from_str(
            r#"{"goal":"explainer","source_path":"x.mp4","duration_ms":60000,
                "width":1920,"height":1080,"fps":30,"speech_ratio_permille":0}"#,
        )
        .unwrap();
        assert_eq!(minimal.preset, None);
        assert!(!minimal.has_transcript);
        assert!(minimal.review_rounds.is_empty());
    }
}
