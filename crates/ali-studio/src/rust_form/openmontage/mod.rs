//! Rust-form re-expression of OpenMontage's pipeline-orchestration shape.
//!
//! OpenMontage (OpenMontageInc/OpenMontage) is the first open-source agentic
//! video production system: 12 pipelines, 100+ tools, 60+ providers, 700+
//! skill files. A pipeline is a YAML manifest (stages, tools, review
//! criteria, success gates); an agent reads the manifest, then stage
//! director skills, then calls tools, self-reviews, checkpoints state,
//! and asks for human approval at creative decision points.
//!
//! This module is an ORIGINAL re-expression of that orchestration SHAPE in
//! Rust. It is NOT a port of OpenMontage's code: no OpenMontage source,
//! manifest text, or skill text is copied here, and nothing from the repo
//! was executed, installed, or imported. OpenMontage is licensed under the
//! GNU AGPLv3 — its code cannot be vendored, copied, or re-licensed into
//! Ali Studio, and invoking it as a subprocess would itself be AGPL use,
//! so this module deliberately does not do either.
//!
//! What maps onto Ali Studio, and what refuses:
//! - Pipeline selection, stage order, approval gates, budget caps, the
//!   decision log, the 7-dimension provider score, pre-compose validation
//!   and post-render self-review are all implemented here as pure Rust.
//! - Stages that need LLM calls, paid cloud generation (Veo/Kling/Suno/
//!   ElevenLabs/GPT Image/...), TTS/music generation, avatar/lip-sync,
//!   or upscaling refuse as `Unsupported` — never called, never faked.
//! - Stages Ali Studio already covers (probe, cut, caption, render,
//!   export, scene-detect, silence-trim, loudness, overlay, verify) run
//!   through the crate's existing `VideoEngine` at merge time; here they
//!   are recorded as planned `AliStudioOp`s.
//! - Clip-factory and documentary-montage map closest to existing tools;
//!   animated-explainer/animation need generation and stay refused.

pub mod orchestration;
pub mod pipelines;
pub mod providers;

/// The seven MCP error kinds, mirroring Ali Studio's `driver_common::DriverError`.
/// At merge time this type is deleted in favour of that single type.
// DEDUP (Agent W merge, round 5): the local `MontageError` enum
// (+ `mcp_kind` / `message` / `report` / `paid_refusal`) is
// DROPPED. Errors are the crate's single
// `driver_common::DriverError`, which already has `mcp_kind()` and
// `message()`; `paid_refusal` becomes an inline `Unsupported`
// message at its call sites. The local `TimeRangeMs` (with
// `overlaps`), the local `AxisScore` and the local `ReviewGate`
// (bar + max rounds, `record_round` over axis scores) are also
// dropped for the shared `rust_form` types of the same shape and
// rules. What stays here: the orchestration types (`RenderRuntime`,
// `Budget`, `DecisionEntry`, `Production`, `PreComposeCheck`,
// `PostRenderReview`) — they are the module's own production shape.
// This module is an ORIGINAL re-expression of OpenMontage's
// orchestration shape in Rust, NOT a port of its code. OpenMontage
// is AGPLv3: no code, text, manifest or skill from it is copied
// here, and it is never invoked as a subprocess.
use crate::rust_form::Result;

#[cfg(test)]
mod tests {
    use crate::driver_common::DriverError;
    use crate::rust_form::{AxisScore, ReviewGate, TimeRangeMs};

    #[test]
    fn error_kinds_match_mcp_strings() {
        assert_eq!(
            DriverError::MissingTool("x".into()).mcp_kind(),
            "missing_tool"
        );
        assert_eq!(DriverError::Input("x".into()).mcp_kind(), "input");
        assert_eq!(DriverError::Timeout("x".into()).mcp_kind(), "timeout");
        assert_eq!(
            DriverError::FfmpegError("x".into()).mcp_kind(),
            "ffmpeg_error"
        );
        assert_eq!(DriverError::Cancelled.mcp_kind(), "cancelled");
        assert_eq!(
            DriverError::NotMeasured("x".into()).mcp_kind(),
            "not_measured"
        );
        assert_eq!(
            DriverError::Unsupported("x".into()).mcp_kind(),
            "unsupported"
        );
    }

    #[test]
    fn time_range_rejects_empty() {
        assert!(TimeRangeMs::new(1000, 1000).is_err());
        assert!(TimeRangeMs::new(2000, 1000).is_err());
        assert_eq!(TimeRangeMs::new(0, 1500).unwrap().duration_ms(), 1500);
    }

    #[test]
    fn review_gate_bar_and_rounds() {
        let mut g = ReviewGate::new(8, 3).unwrap();
        assert!(!g.passed());
        assert!(!g
            .record_round(vec![
                AxisScore::new("story", 9).unwrap(),
                AxisScore::new("audio", 7).unwrap()
            ])
            .unwrap());
        assert_eq!(g.worst(), Some(("audio", 7)));
        assert!(g
            .record_round(vec![
                AxisScore::new("story", 9).unwrap(),
                AxisScore::new("audio", 8).unwrap()
            ])
            .unwrap());
        assert!(g.passed());
    }

    #[test]
    fn review_gate_exhausted_is_error_not_pass() {
        let mut g = ReviewGate::new(8, 1).unwrap();
        g.record_round(vec![AxisScore::new("a", 5).unwrap()])
            .unwrap();
        assert!(g
            .record_round(vec![AxisScore::new("a", 9).unwrap()])
            .is_err());
        assert!(!g.passed());
    }
}

/// One stage step in the request: an optional approval vote, then
/// completion with the list of produced artefacts.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct StageStep {
    pub stage: pipelines::Stage,
    #[serde(default)]
    pub approve: Option<bool>,
    #[serde(default)]
    pub produced: Vec<String>,
}

/// One provider candidate for deterministic local scoring.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ProviderCandidate {
    pub name: String,
    pub score: providers::ProviderScore,
}

/// Request for the `montage` CLI / MCP tool.
///
/// Mirrors the work-dir demo: one pipeline, a locked render
/// runtime, a budget, deterministic provider selection, a decision
/// log, stage-by-stage completion with human approvals, tool
/// routing, a pre-compose check and a post-render review. Paid /
/// generation / cloud / avatar tools are refused (`Unsupported`);
/// unknown tools are `Input`. OpenMontage is AGPLv3: this is an
/// original re-expression of its orchestration shape only.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct MontageRequest {
    pub pipeline: String,
    pub runtime: String,
    #[serde(default)]
    pub budget_estimate_usd: f64,
    #[serde(default)]
    pub budget_reserve_usd: f64,
    #[serde(default)]
    pub budget_actual_usd: f64,
    #[serde(default)]
    pub provider_candidates: Vec<ProviderCandidate>,
    #[serde(default)]
    pub provider_reason: String,
    #[serde(default)]
    pub decisions: Vec<orchestration::DecisionEntry>,
    #[serde(default)]
    pub stages_before_compose: Vec<StageStep>,
    #[serde(default)]
    pub route_tools: Vec<String>,
    #[serde(default)]
    pub stages_after_compose: Vec<StageStep>,
    pub pre_compose: orchestration::PreComposeCheck,
    pub post_render: orchestration::PostRenderReview,
    /// Caller clips for execute_real compose render.
    #[serde(default)]
    pub real_clips: Vec<crate::rust_form::real_render::RealClip>,
    #[serde(default)]
    pub overlay_text: Option<String>,
    #[serde(default)]
    pub vertical: bool,

    #[serde(default)]
    pub execute_real: bool,
    #[serde(default)]
    pub source_path: Option<String>,
    #[serde(default)]
    pub output_path: Option<String>,
    #[serde(default)]
    pub work_dir: Option<String>,
}

/// Result of a montage run.
#[derive(Debug, Clone, serde::Serialize)]
pub struct MontageResult {
    pub pipeline: String,
    pub stages_completed: Vec<pipelines::Stage>,
    pub routed: Vec<providers::AliStudioOp>,
    pub refused: Vec<String>,
    pub spent_usd: f64,
    pub delivered: bool,
    #[serde(default)]
    pub real_output: Option<crate::rust_form::real_render::RealOutput>,
}

pub fn run_montage(req: MontageRequest) -> Result<MontageResult> {
    use orchestration::{Budget, Production, RenderRuntime};
    use pipelines::PipelineId;
    let pipeline = PipelineId::from_name(&req.pipeline)?;
    let mut production = Production::new(pipeline)?;
    let runtime = RenderRuntime::from_name(&req.runtime)?;
    production.lock_runtime(runtime)?;
    let mut budget = Budget::default_budget();
    budget.estimate(req.budget_estimate_usd)?;
    budget.reserve(req.budget_reserve_usd)?;
    if !req.provider_candidates.is_empty() {
        let candidates: Vec<(String, providers::ProviderScore)> = req
            .provider_candidates
            .iter()
            .map(|c| (c.name.clone(), c.score.clone()))
            .collect();
        let (winner, _score) = providers::select_best(&candidates)?;
        production.decide(
            "provider",
            candidates[winner].0.clone(),
            candidates
                .iter()
                .enumerate()
                .filter(|(i, _)| *i != winner)
                .map(|(_, (name, _))| name.clone())
                .collect(),
            if req.provider_reason.is_empty() {
                "highest deterministic provider score".to_string()
            } else {
                req.provider_reason.clone()
            },
        )?;
    }
    for decision in &req.decisions {
        production.decide(
            &decision.category,
            &decision.chosen,
            decision.alternatives.clone(),
            &decision.reason,
        )?;
    }
    for step in &req.stages_before_compose {
        if let Some(approved) = step.approve {
            production.approve(step.stage, approved)?;
        }
        production.complete_stage(step.stage, step.produced.clone())?;
    }
    let mut routed = Vec::new();
    let mut refused = Vec::new();
    for tool in &req.route_tools {
        match providers::route_tool(tool) {
            Ok(op) => routed.push(op),
            Err(e) if e.mcp_kind() == "unsupported" => refused.push(tool.clone()),
            Err(e) => return Err(e),
        }
    }
    // The demo order: Compose completes, then the pre-compose
    // check and the post-render review run, then the remaining
    // stages (Publish) complete. If no Compose step is supplied,
    // the checks run after the last stage instead.
    let mut checked = false;
    for step in &req.stages_after_compose {
        if let Some(approved) = step.approve {
            production.approve(step.stage, approved)?;
        }
        production.complete_stage(step.stage, step.produced.clone())?;
        if step.stage == pipelines::Stage::Compose && !checked {
            req.pre_compose.validate()?;
            req.post_render.verify()?;
            checked = true;
        }
    }
    if !checked {
        req.pre_compose.validate()?;
        req.post_render.verify()?;
    }
    budget.reconcile(req.budget_actual_usd)?;
    // execute_real: compose caller clips for real (overlay+loudnorm).
    let real_output = if req.execute_real {
        use crate::rust_form::real_render::*;
        if req.real_clips.is_empty() {
            return Err(crate::driver_common::DriverError::Input(
                "montage: execute_real needs real_clips [{source,start_ms,end_ms}]".into()));
        }
        let out = output_file(&req.output_path, &req.work_dir, "montage.mp4")?;
        Some(render_clips(&req.real_clips, &[], &RenderOpts { vertical: req.vertical,
            overlay_text: req.overlay_text.clone(), ..Default::default() },
            &out, "montage")?)
    } else { None };
    Ok(MontageResult {
        pipeline: production.pipeline.name.to_string(),
        stages_completed: production.completed.clone(),
        routed,
        refused,
        spent_usd: budget.spent_usd,
        delivered: production.is_done(),
        real_output,
    })
}
