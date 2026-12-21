//! Smart pipeline core: deterministic routing + stage DAG execution.
//!
//! Adapted for merge round 13 from `work/smart-pipeline/rust-form/`
//! (std-only original, 21 tests) into
//! `crates/ali-studio/src/rust_form/pipeline/core.rs`.
//!
//! Merge dedup (PIPELINE.md merge checklist item 1), semantics kept:
//! - local `PipelineError` dropped -> `crate::driver_common::DriverError`
//!   (String variants, `Cancelled` is a UNIT variant) via
//!   `crate::rust_form::Result`;
//! - local `AxisScore` / `ReviewGate` dropped -> shared
//!   `crate::rust_form::{AxisScore, ReviewGate}` (bar 8/10, max 3
//!   rounds). One behavioural difference is mapped at the pipeline
//!   layer, in `PipelineRun::submit_review`: the shared gate returns
//!   `Ok(false)` on the final failed round (and `Unsupported` if a
//!   further round is attempted), while this pipeline's contract is
//!   `Err(DriverError::Cancelled)` + `RunState::Cancelled` when the
//!   rounds are exhausted. `submit_review` performs that mapping, so
//!   the observable pipeline behaviour is unchanged;
//! - local `ExportPreset` dropped -> `crate::tools::export::Preset`
//!   via `lookup_preset` (reels/shorts/tiktok, 1080x1920, caps
//!   90/180/600 s; unknown preset is `Unsupported`, as before);
//! - local `json_escape` dropped -> `crate::driver_common::json_escape`
//!   (re-exported here so the old path still works).
//!
//! Serde (checklist item 4): owned/input types derive Serialize +
//! Deserialize; plan/run/event types derive Serialize only, because
//! stage/tool/rule names are `&'static str` (no Deserialize without
//! leaking). Resume uses the checkpoint records, not plan JSON.

use crate::driver_common::DriverError;
use crate::rust_form::{AxisScore, Result, ReviewGate};
use crate::tools::export::{lookup_preset, Preset};
use std::collections::BTreeMap;

pub use crate::driver_common::json_escape;

/// Transient failures may be retried; refusals never are. (Was
/// `DriverError::is_transient` in the work-dir original;
/// `DriverError` has no such method, so it lives here.)
pub fn is_transient(e: &DriverError) -> bool {
    matches!(e, DriverError::Timeout(_) | DriverError::FfmpegError(_))
}

/// Preset duration cap in ms (`Preset::duration_cap_s` is f64 seconds;
/// the three implemented presets are whole seconds: 90/180/600).
pub fn preset_cap_ms(preset: &Preset) -> u64 {
    (preset.duration_cap_s * 1000.0) as u64
}

fn input<T>(msg: impl Into<String>) -> Result<T> {
    Err(DriverError::Input(msg.into()))
}

// ------------------------------------------------------------------ goal

/// What the user wants out of the one tool. Presets choose stages/shapes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Goal {
    Shorts,
    TalkingHead,
    Explainer,
    Promo,
    LongEdit,
}

impl Goal {
    pub fn name(&self) -> &'static str {
        match self {
            Goal::Shorts => "shorts",
            Goal::TalkingHead => "talking-head",
            Goal::Explainer => "explainer",
            Goal::Promo => "promo",
            Goal::LongEdit => "long-edit",
        }
    }
    pub fn parse(s: &str) -> Result<Goal> {
        Ok(match s {
            "shorts" => Goal::Shorts,
            "talking-head" => Goal::TalkingHead,
            "explainer" => Goal::Explainer,
            "promo" => Goal::Promo,
            "long-edit" => Goal::LongEdit,
            other => {
                return input(format!(
                    "unknown goal '{other}'; goals: shorts, talking-head, explainer, promo, long-edit"
                ))
            }
        })
    }
    /// Goals whose edit is driven by words need a transcript (or weights).
    pub fn needs_transcript(&self) -> bool {
        matches!(self, Goal::Shorts | Goal::TalkingHead | Goal::LongEdit)
    }
    /// Default export preset per goal (caller may override within caps).
    pub fn default_preset(&self) -> Preset {
        let name = match self {
            Goal::Shorts => "shorts",
            Goal::TalkingHead | Goal::Promo => "reels",
            Goal::Explainer | Goal::LongEdit => "tiktok",
        };
        lookup_preset(name).expect("default preset exists")
    }
}

// ---------------------------------------------------------------- stages

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum StageId {
    Ingest,
    Probe,
    SceneDetect,
    SilenceTrim,
    Transcript,
    EditPlan,
    CaptionOverlayMotion,
    ReviewGate,
    Loudness,
    Export,
    Verify,
    Deliver,
}

impl StageId {
    pub const ALL: [StageId; 12] = [
        StageId::Ingest,
        StageId::Probe,
        StageId::SceneDetect,
        StageId::SilenceTrim,
        StageId::Transcript,
        StageId::EditPlan,
        StageId::CaptionOverlayMotion,
        StageId::ReviewGate,
        StageId::Loudness,
        StageId::Export,
        StageId::Verify,
        StageId::Deliver,
    ];
    pub fn name(&self) -> &'static str {
        match self {
            StageId::Ingest => "ingest",
            StageId::Probe => "probe",
            StageId::SceneDetect => "scene-detect",
            StageId::SilenceTrim => "silence-trim",
            StageId::Transcript => "transcript",
            StageId::EditPlan => "edit-plan",
            StageId::CaptionOverlayMotion => "caption-overlay-motion",
            StageId::ReviewGate => "review-gate",
            StageId::Loudness => "loudness",
            StageId::Export => "export",
            StageId::Verify => "verify",
            StageId::Deliver => "deliver",
        }
    }
    /// DAG edges. SceneDetect and SilenceTrim are parallel branches off
    /// Probe; Transcript joins them; everything after is a chain. The
    /// executor runs a topological order and records checkpoints, so a
    /// parallel runner can be dropped in later without changing plans.
    pub fn depends_on(&self) -> &'static [StageId] {
        match self {
            StageId::Ingest => &[],
            StageId::Probe => &[StageId::Ingest],
            StageId::SceneDetect => &[StageId::Probe],
            StageId::SilenceTrim => &[StageId::Probe],
            StageId::Transcript => &[StageId::SceneDetect, StageId::SilenceTrim],
            StageId::EditPlan => &[StageId::Transcript],
            StageId::CaptionOverlayMotion => &[StageId::EditPlan],
            StageId::ReviewGate => &[StageId::CaptionOverlayMotion],
            StageId::Loudness => &[StageId::ReviewGate],
            StageId::Export => &[StageId::Loudness],
            StageId::Verify => &[StageId::Export],
            StageId::Deliver => &[StageId::Verify],
        }
    }
}

/// What a stage can honestly do today, per STATUS.md (2026-12-02).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Capability {
    /// Real engine work: produces/verifies real media in the crate today.
    Real,
    /// Produces a plan/state-machine result from caller-supplied JSON.
    /// The command plan is data; no MP4 comes out of this stage itself.
    PlanOnly,
    /// Refused today (no weights / no renderer / licence gate).
    Refused,
}

impl Capability {
    pub fn name(&self) -> &'static str {
        match self {
            Capability::Real => "real",
            Capability::PlanOnly => "plan-only",
            Capability::Refused => "refused",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FailurePolicy {
    /// Stop the pipeline; checkpoint stays resumable.
    Refuse,
    /// Record the skip with its reason and continue.
    Skip,
    /// Retry transient failures up to `max_attempts` total tries.
    Retry { max_attempts: u8 },
}

impl FailurePolicy {
    pub fn name(&self) -> String {
        match self {
            FailurePolicy::Refuse => "refuse".into(),
            FailurePolicy::Skip => "skip".into(),
            FailurePolicy::Retry { max_attempts } => format!("retry(max={max_attempts})"),
        }
    }
}

/// One stage of a routed plan: which existing CLI/MCP tool serves it.
/// Serialize only: `tool` is `&'static str`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct StagePlan {
    pub stage: StageId,
    pub included: bool,
    /// Existing CLI command name (also the MCP short name, wire form
    /// `ali-studio/<tool>`), or "" for orchestrator-internal stages.
    pub tool: &'static str,
    pub capability: Capability,
    pub failure_policy: FailurePolicy,
    pub reason: String,
}

impl StagePlan {
    pub fn mcp_tool(&self) -> String {
        if self.tool.is_empty() {
            String::new()
        } else {
            format!("ali-studio/{}", self.tool)
        }
    }
}

// ---------------------------------------------------------------- inputs

/// Measured facts about the source. Every field is a measurement or a
/// caller attestation — routing never guesses these.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MeasuredInputs {
    pub source_path: String,
    pub duration_ms: u64,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// Speech share of the audio, per-mille 0..=1000 (VAD measurement).
    pub speech_ratio_permille: u16,
    /// Scene count if scene-detect already ran; `None` = not measured yet.
    pub scene_count: Option<u32>,
    pub has_transcript: bool,
    pub transcript_words: u32,
    /// Whisper weights present locally (owner-approved download done).
    /// False in this VM today — transcription then refuses honestly.
    pub transcribe_weights_available: bool,
    pub has_music_track: bool,
}

impl MeasuredInputs {
    pub fn validate(&self) -> Result<()> {
        if self.source_path.trim().is_empty() {
            return input("source_path must not be empty");
        }
        if self.duration_ms == 0 {
            return input("duration_ms must be > 0 (probe the source first)");
        }
        if self.width == 0 || self.height == 0 {
            return input("width/height must be > 0 (probe the source first)");
        }
        if !(1..=240).contains(&self.fps) {
            return input(format!("fps {} outside 1..=240", self.fps));
        }
        if self.speech_ratio_permille > 1000 {
            return input(format!(
                "speech_ratio_permille {} outside 0..=1000",
                self.speech_ratio_permille
            ));
        }
        if self.has_transcript && self.transcript_words == 0 {
            return input("has_transcript=true but transcript_words=0; supply the words or drop the claim");
        }
        Ok(())
    }
    pub fn is_vertical(&self) -> bool {
        self.height > self.width
    }
    pub fn is_landscape(&self) -> bool {
        self.width > self.height
    }
}

// ------------------------------------------------------------- decisions

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DecisionSource {
    /// Deterministic rule over measured inputs. NOT AI scoring.
    DeterministicRule,
    /// A judgement call delegated to an agent/LLM via an MCP-shaped
    /// request; the pipeline only proceeds on a validated response.
    AgentDecision,
}

impl DecisionSource {
    pub fn name(&self) -> &'static str {
        match self {
            DecisionSource::DeterministicRule => "deterministic-rule",
            DecisionSource::AgentDecision => "agent-decision",
        }
    }
}

/// Every routing choice, recorded with its reason. The frontend renders
/// these verbatim so the user sees *why* the pipeline chose each stage.
/// Serialize only: `rule_id`/`chosen_tool` are `&'static str`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Decision {
    pub rule_id: &'static str,
    pub stage: StageId,
    pub chosen_tool: &'static str,
    pub included: bool,
    pub reason: String,
    pub source: DecisionSource,
}

/// An explicit agent/LLM decision point, shaped like an MCP tools/call.
/// The pipeline never fabricates the answer.
/// Serialize only: `evidence_tool` is `&'static str`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct AgentDecisionRequest {
    pub id: String,
    pub stage: StageId,
    pub question: String,
    pub options: Vec<String>,
    /// MCP tool the agent may call to gather evidence before answering.
    pub evidence_tool: &'static str,
}

impl AgentDecisionRequest {
    /// JSON-RPC 2.0 envelope as data (std-only hand-rolled JSON).
    pub fn to_mcp_json(&self) -> String {
        let options: Vec<String> = self
            .options
            .iter()
            .map(|o| format!("\"{}\"", json_escape(o)))
            .collect();
        format!(
            "{{\"jsonrpc\":\"2.0\",\"id\":\"{}\",\"method\":\"tools/call\",\"params\":{{\"name\":\"ali-studio/pipeline-decision\",\"arguments\":{{\"stage\":\"{}\",\"question\":\"{}\",\"options\":[{}],\"evidence_tool\":\"ali-studio/{}\"}}}}}}",
            json_escape(&self.id),
            self.stage.name(),
            json_escape(&self.question),
            options.join(","),
            self.evidence_tool,
        )
    }
    /// A response is valid only if it picks one of the offered options.
    pub fn validate_response(&self, chosen: &str) -> Result<Decision> {
        if !self.options.iter().any(|o| o == chosen) {
            return input(format!(
                "agent decision '{}' chose '{chosen}', not one of {:?}; refusing to guess",
                self.id, self.options
            ));
        }
        Ok(Decision {
            rule_id: "agent.choice",
            stage: self.stage,
            chosen_tool: "",
            included: true,
            reason: format!("agent chose '{chosen}' for: {}", self.question),
            source: DecisionSource::AgentDecision,
        })
    }
}

// ------------------------------------------------------------------ plan

/// Serialize only (see `StagePlan`); resume via checkpoint records.
/// No `Eq`: `Preset::duration_cap_s` is f64.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct PipelinePlan {
    pub goal: Goal,
    pub preset: Preset,
    pub inputs: MeasuredInputs,
    /// Planned output duration after edit (≤ preset cap), ms.
    pub target_duration_ms: u64,
    pub stages: Vec<StagePlan>,
    pub decisions: Vec<Decision>,
    pub agent_requests: Vec<AgentDecisionRequest>,
}

impl PipelinePlan {
    pub fn stage(&self, id: StageId) -> &StagePlan {
        self.stages
            .iter()
            .find(|s| s.stage == id)
            .expect("plan always carries all 12 stages")
    }
    pub fn included_stages(&self) -> Vec<StageId> {
        self.stages
            .iter()
            .filter(|s| s.included)
            .map(|s| s.stage)
            .collect()
    }
    /// Topological order of included stages (Kahn). The built-in DAG is
    /// acyclic; this proves it instead of assuming it.
    pub fn execution_order(&self) -> Result<Vec<StageId>> {
        let included: Vec<StageId> = self.included_stages();
        let mut done: Vec<StageId> = Vec::new();
        let mut remaining = included.clone();
        while !remaining.is_empty() {
            let ready: Vec<StageId> = remaining
                .iter()
                .copied()
                .filter(|s| {
                    s.depends_on()
                        .iter()
                        .all(|d| !included.contains(d) || done.contains(d))
                })
                .collect();
            if ready.is_empty() {
                return Err(DriverError::Unsupported(format!(
                    "pipeline DAG cycle among {remaining:?}; refusing to run"
                )));
            }
            for s in ready {
                done.push(s);
                remaining.retain(|r| *r != s);
            }
        }
        Ok(done)
    }
}

fn stage(
    id: StageId,
    included: bool,
    tool: &'static str,
    capability: Capability,
    policy: FailurePolicy,
    reason: impl Into<String>,
) -> StagePlan {
    StagePlan {
        stage: id,
        included,
        tool,
        capability,
        failure_policy: policy,
        reason: reason.into(),
    }
}

/// Route a goal + measured inputs into one pipeline plan.
/// Deterministic: same inputs → same plan, every choice recorded.
pub fn route(goal: Goal, preset: Option<Preset>, inputs: MeasuredInputs) -> Result<PipelinePlan> {
    inputs.validate()?;
    let preset = preset.unwrap_or_else(|| goal.default_preset());
    let cap = preset_cap_ms(&preset);
    let mut decisions: Vec<Decision> = Vec::new();
    let mut agent_requests: Vec<AgentDecisionRequest> = Vec::new();
    let mut decide = |rule_id, stage_id, tool, included, reason: String| {
        decisions.push(Decision {
            rule_id,
            stage: stage_id,
            chosen_tool: tool,
            included,
            reason,
            source: DecisionSource::DeterministicRule,
        });
    };

    // Target duration: fit the preset cap; long sources are cut down by
    // the edit stage, never silently truncated by export.
    let target_duration_ms = inputs.duration_ms.min(cap);
    if inputs.duration_ms > cap {
        decide(
            "export.cap",
            StageId::Export,
            "export",
            true,
            format!(
                "source {} ms exceeds {} cap {} ms; edit stage must select ≤ cap, export never truncates silently",
                inputs.duration_ms,
                preset.name,
                cap
            ),
        );
        if matches!(goal, Goal::Shorts | Goal::LongEdit) {
            agent_requests.push(AgentDecisionRequest {
                id: "pick-clips".into(),
                stage: StageId::EditPlan,
                question: format!(
                    "source is {} ms, {} cap is {} ms: which moments carry the story?",
                    inputs.duration_ms,
                    preset.name,
                    cap
                ),
                options: vec![
                    "rank-clips-local".into(),
                    "transcript-edit-manual".into(),
                    "split-into-parts".into(),
                ],
                evidence_tool: "rank-clips",
            });
        }
    }

    // SceneDetect: needed when scenes are unmeasured and the goal cuts
    // by scene; skippable for a single talking-head take already counted.
    let (scene_included, scene_reason) = match inputs.scene_count {
        None => (true, "scene count not measured yet; scene-detect (PySceneDetect driver, real) measures it".to_string()),
        Some(1) if matches!(goal, Goal::TalkingHead) => {
            (false, "measured 1 scene and goal is talking-head; nothing to detect".to_string())
        }
        Some(n) => (true, format!("measured {n} scenes; boundaries feed the edit plan")),
    };
    decide("scene.measured", StageId::SceneDetect, "scene-detect", scene_included, scene_reason.clone());

    // SilenceTrim: speech ratio decides. Below 70% speech there is dead
    // air worth cutting; at/above it, trimming risks eating pauses.
    let speech = inputs.speech_ratio_permille;
    let (silence_included, silence_reason) = if matches!(goal, Goal::Explainer | Goal::Promo) && speech == 0 {
        (false, "no speech measured and goal is motion-led; silence-trim has nothing to trim".to_string())
    } else if speech < 700 {
        (true, format!("speech ratio {speech}/1000 < 700; silence-trim (VAD + auto-editor keep-list, real) removes dead air"))
    } else {
        (false, format!("speech ratio {speech}/1000 ≥ 700; pauses are content, silence-trim skipped"))
    };
    decide("silence.speech-ratio", StageId::SilenceTrim, "silence-trim", silence_included, silence_reason.clone());

    // Transcript: honest refusal path. Caller transcript > weights > refuse.
    let (transcript_tool, transcript_cap, transcript_reason) = if inputs.has_transcript {
        (
            "autosubs",
            Capability::PlanOnly,
            format!(
                "caller supplied transcript ({} words); autosubs/whisperx shape retimes + exports SRT/VTT, word timing stays rough until alignment is proven",
                inputs.transcript_words
            ),
        )
    } else if inputs.transcribe_weights_available {
        (
            "transcribe-cpp",
            Capability::PlanOnly,
            "weights available locally; transcribe-cpp (whisper.cpp driver) may run, timing draft, fa word timing unproven".to_string(),
        )
    } else if goal.needs_transcript() {
        (
            "transcribe-cpp",
            Capability::Refused,
            "no transcript supplied and no Whisper weights in this VM; transcription refuses MissingTool — supply a transcript or approve the weights download, dialogue is never invented".to_string(),
        )
    } else {
        (
            "autosubs",
            Capability::PlanOnly,
            "goal does not need words; caption stage uses caller text only".to_string(),
        )
    };
    let transcript_included = goal.needs_transcript() || inputs.has_transcript;
    decide(
        "transcript.source",
        StageId::Transcript,
        transcript_tool,
        transcript_included,
        transcript_reason.clone(),
    );

    // EditPlan routing by goal — the heart of the smart pipeline.
    let (edit_tool, edit_reason) = match goal {
        Goal::Shorts => {
            if inputs.duration_ms > cap {
                ("rank-clips", "long source → rank-clips local deterministic ranking (labelled NOT LLM scoring) then shorts shape")
            } else {
                ("shorts", "source already fits the cap → shorts shape directly")
            }
        }
        Goal::TalkingHead => ("talking-head", "talking-head shape: best take per sentence, approval gate, 1080×1920/30/−14 LUFS plan"),
        Goal::Explainer => ("explainer-canvas", "explainer-canvas (motion-canvas shape) + Lane A motion; vawe-render/frame-motion are the real renderers"),
        Goal::Promo => ("promo-film", "promo-film shape: brief → 3 concepts → stills gate → critique ≥8/10 → render plan"),
        Goal::LongEdit => ("transcript-edit", "transcript-edit shape: transcript → EDL → cut → caption → render, self-evaluated against scene cuts"),
    };
    decide("edit.goal", StageId::EditPlan, edit_tool, true, edit_reason.to_string());
    if goal == Goal::Promo {
        agent_requests.push(AgentDecisionRequest {
            id: "pick-concept".into(),
            stage: StageId::EditPlan,
            question: "promo-film produced 3 concepts; which one ships?".into(),
            options: vec!["concept-1".into(), "concept-2".into(), "concept-3".into()],
            evidence_tool: "promo-film",
        });
    }

    // Caption/Overlay/Motion by goal + aspect.
    let (com_tool, com_reason) = match goal {
        Goal::Explainer => ("vawe-render", "Lane A HTML seek(t) render is real (vawe-render/frame-motion/declarative-edit render real media)"),
        Goal::Promo => ("hyperframes", "hyperframes shape (plan-only in crate); Lane A driver renders, wall-clock/CDN refused by lint"),
        _ if inputs.has_transcript || goal.needs_transcript() => {
            ("caption", "caption burn from transcript SRT (real); overlay text-only (real), PiP/chromakey refused")
        }
        _ => ("overlay", "overlay text-only (real); no transcript, so no captions are invented"),
    };
    decide("caption.goal", StageId::CaptionOverlayMotion, com_tool, true, com_reason.to_string());
    if inputs.is_landscape() {
        decide(
            "export.aspect",
            StageId::Export,
            "export",
            true,
            format!(
                "source {}×{} is landscape, preset {} frame is {}; centre-crop/reframe is a plan decision recorded here, face-track reframe is caller-box only (no detector)",
                inputs.width,
                inputs.height,
                preset.name,
                preset.frame_label()
            ),
        );
    } else if inputs.is_vertical() {
        decide(
            "export.aspect",
            StageId::Export,
            "export",
            true,
            format!("source {}×{} already vertical; export scales to {}", inputs.width, inputs.height, preset.frame_label()),
        );
    }

    let stages = vec![
        stage(StageId::Ingest, true, "", Capability::Real, FailurePolicy::Refuse,
              "register source + goal; no media copied, path recorded"),
        stage(StageId::Probe, true, "probe", Capability::Real, FailurePolicy::Retry { max_attempts: 2 },
              "ffprobe measures duration/size/fps; routing inputs must match the probe"),
        stage(StageId::SceneDetect, scene_included, "scene-detect", Capability::Real,
              FailurePolicy::Skip, scene_reason),
        stage(StageId::SilenceTrim, silence_included, "silence-trim", Capability::Real,
              FailurePolicy::Skip, silence_reason),
        stage(StageId::Transcript, transcript_included, transcript_tool, transcript_cap,
              FailurePolicy::Refuse, transcript_reason),
        stage(StageId::EditPlan, true, edit_tool, Capability::PlanOnly,
              FailurePolicy::Refuse, edit_reason),
        stage(StageId::CaptionOverlayMotion, true, com_tool,
              if com_tool == "vawe-render" || com_tool == "caption" || com_tool == "overlay" {
                  Capability::Real
              } else {
                  Capability::PlanOnly
              },
              FailurePolicy::Refuse, com_reason),
        stage(StageId::ReviewGate, true, "", Capability::PlanOnly, FailurePolicy::Refuse,
              "approval gate: every axis ≥ 8/10, max 3 rounds, then Cancelled"),
        stage(StageId::Loudness, true, "loudness", Capability::Real,
              FailurePolicy::Retry { max_attempts: 2 },
              if inputs.has_music_track {
                  "one audio track mixes under voice (amix) + loudnorm to −14 LUFS / −1 dBTP (real, measured −14.0 LUFS)"
              } else {
                  "two-pass EBU R128 loudness to −14 LUFS / −1 dBTP (real)"
              }),
        stage(StageId::Export, true, "export", Capability::Real, FailurePolicy::Refuse,
              format!("export {} {}, cap {} ms (real, native ffmpeg)", preset.name, preset.frame_label(), cap)),
        stage(StageId::Verify, true, "verify", Capability::Real, FailurePolicy::Refuse,
              "ffprobe verifies output duration/size; unmeasured = NotMeasured"),
        stage(StageId::Deliver, true, "", Capability::PlanOnly, FailurePolicy::Refuse,
              "delivery receipt from measured duration only (±150 ms)"),
    ];

    Ok(PipelinePlan {
        goal,
        preset,
        inputs,
        target_duration_ms,
        stages,
        decisions,
        agent_requests,
    })
}

// ---------------------------------------------------------- command plan

/// Exact command for a stage, as data. `executes` is true only where the
/// crate really runs it today; plan-only stages never pretend otherwise.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CommandPlan {
    pub stage: StageId,
    pub argv: Vec<String>,
    pub executes: bool,
    pub note: String,
}

impl PipelinePlan {
    pub fn command_plans(&self) -> Vec<CommandPlan> {
        let src = self.inputs.source_path.clone();
        let mut out = Vec::new();
        for s in self.stages.iter().filter(|s| s.included) {
            let (argv, executes, note): (Vec<String>, bool, &str) = match s.stage {
                StageId::Ingest => (vec![], false, "orchestrator-internal: register inputs"),
                StageId::Probe => (
                    vec!["ffprobe".into(), "-v".into(), "error".into(), "-show_format".into(),
                         "-show_streams".into(), "-of".into(), "json".into(), src.clone()],
                    true, "engine probe (real)"),
                StageId::SceneDetect => (
                    vec!["ali-studio".into(), "scene-detect".into(), src.clone()],
                    true, "PySceneDetect driver (real)"),
                StageId::SilenceTrim => (
                    vec!["ali-studio".into(), "silence-trim".into(), src.clone(),
                         "work/trimmed.mp4".into()],
                    true, "Silero VAD ONNX + auto-editor keep-list (real)"),
                StageId::Transcript => {
                    if s.capability == Capability::Refused {
                        (vec!["ali-studio".into(), s.tool.into(), src.clone()], false,
                         "REFUSED: no transcript, no weights — MissingTool, nothing downloaded")
                    } else {
                        (vec!["ali-studio".into(), s.tool.into(), "spec.json".into()], false,
                         "plan-only shape over caller transcript/weights")
                    }
                }
                StageId::EditPlan => (
                    vec!["ali-studio".into(), s.tool.into(), "spec.json".into()], false,
                    "rust-form shape: plan/state machine, not a port, no MP4 from this stage"),
                StageId::CaptionOverlayMotion => {
                    if s.capability == Capability::Real {
                        (vec!["ali-studio".into(), s.tool.into(), "work/edit.mp4".into(),
                              "work/captioned.mp4".into()], true, "engine tool (real)")
                    } else {
                        (vec!["ali-studio".into(), s.tool.into(), "spec.json".into()], false,
                         "plan-only; Lane A driver renders the seek(t) scene")
                    }
                }
                StageId::ReviewGate => (vec![], false, "orchestrator gate: scores ≥8/10, max 3 rounds"),
                StageId::Loudness => (
                    vec!["ffmpeg".into(), "-i".into(), "work/captioned.mp4".into(),
                         "-af".into(), "loudnorm=I=-14:TP=-1:LRA=11".into(),
                         "work/loud.mp4".into()],
                    true, "two-pass EBU R128 in engine (real); argv shows pass shape"),
                StageId::Export => (
                    vec!["ffmpeg".into(), "-i".into(), "work/loud.mp4".into(),
                         "-vf".into(), "scale=1080:1920:force_original_aspect_ratio=increase,crop=1080:1920".into(),
                         "-c:v".into(), "libx264".into(), "-c:a".into(), "aac".into(),
                         format!("out/{}.mp4", self.preset.name)],
                    true, "engine export preset (real), cap enforced before encode"),
                StageId::Verify => (
                    vec!["ali-studio".into(), "verify".into(),
                         format!("out/{}.mp4", self.preset.name)],
                    true, "ffprobe verify (real)"),
                StageId::Deliver => (vec![], false, "receipt from measured duration only"),
            };
            out.push(CommandPlan {
                stage: s.stage,
                argv,
                executes,
                note: note.to_string(),
            });
        }
        out
    }
}

// ------------------------------------------------------- events/checkpoint

/// Progress event — the frontend contract. `percent` is monotonic
/// 0..=100 across a run; kinds are stable snake_case strings.
/// Serialize only: `kind` is `&'static str` (stable snake_case).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ProgressEvent {
    pub seq: u64,
    pub stage: StageId,
    pub kind: &'static str, // stage_started|stage_completed|stage_skipped|stage_failed|awaiting_review|review_passed|review_failed|delivered
    pub percent: u8,
    pub message: String,
}

impl ProgressEvent {
    pub fn to_json(&self) -> String {
        format!(
            "{{\"seq\":{},\"stage\":\"{}\",\"kind\":\"{}\",\"percent\":{},\"message\":\"{}\"}}",
            self.seq,
            self.stage.name(),
            self.kind,
            self.percent,
            json_escape(&self.message)
        )
    }
}

/// Resumable checkpoint after a completed stage.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Checkpoint {
    pub stage: StageId,
    pub artifact: String,
    pub measured_duration_ms: Option<u64>,
}

impl Checkpoint {
    /// Pipe-delimited record (artifact may not contain '|' or '\n').
    pub fn to_record(&self) -> String {
        format!(
            "{}|{}|{}",
            self.stage.name(),
            self.artifact.replace(['|', '\n'], "_"),
            self.measured_duration_ms.map(|d| d.to_string()).unwrap_or_default()
        )
    }
    pub fn from_record(line: &str) -> Result<Self> {
        let parts: Vec<&str> = line.split('|').collect();
        if parts.len() != 3 {
            return input(format!("bad checkpoint record '{line}'"));
        }
        let stage = StageId::ALL
            .iter()
            .copied()
            .find(|s| s.name() == parts[0])
            .ok_or_else(|| DriverError::Input(format!("unknown stage '{}'", parts[0])))?;
        let measured = if parts[2].is_empty() {
            None
        } else {
            Some(parts[2].parse::<u64>().map_err(|_| {
                DriverError::Input(format!("bad measured duration '{}'", parts[2]))
            })?)
        };
        Ok(Self { stage, artifact: parts[1].to_string(), measured_duration_ms: measured })
    }
}

// ----------------------------------------------------------------- runner

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StageOutput {
    pub artifact: String,
    pub measured_duration_ms: Option<u64>,
    /// Expected final duration as tracked by a real runner through
    /// media-transforming stages (e.g. silence-trim shortens it).
    /// `None` = compare delivery against the plan target (PlanRunner).
    #[serde(default)]
    pub expected_duration_ms: Option<u64>,
    pub note: String,
}

/// Stage execution is injected: the merge round wires this to
/// `VideoEngine`/MCP dispatch; tests and the demo use the plan runner.
pub trait StageRunner {
    fn run(&mut self, plan: &PipelinePlan, stage: &StagePlan) -> Result<StageOutput>;
}

/// Deterministic plan runner: real stages report the artifact they
/// *would* produce in the crate, plan-only stages report their plan,
/// refused stages refuse. It never claims media it did not make —
/// `measured_output_ms` is caller-supplied verification input.
#[derive(Debug, Clone)]
pub struct PlanRunner {
    pub measured_output_ms: Option<u64>,
}

impl StageRunner for PlanRunner {
    fn run(&mut self, plan: &PipelinePlan, stage: &StagePlan) -> Result<StageOutput> {
        if stage.capability == Capability::Refused {
            return Err(DriverError::MissingTool(format!(
                "stage {} refused: {}",
                stage.stage.name(),
                stage.reason
            )));
        }
        let artifact = match stage.stage {
            StageId::Ingest => plan.inputs.source_path.clone(),
            StageId::Probe => "probe.json".into(),
            StageId::SceneDetect => "scenes.json".into(),
            StageId::SilenceTrim => "work/trimmed.mp4".into(),
            StageId::Transcript => "transcript.srt".into(),
            StageId::EditPlan => "edit-plan.json".into(),
            StageId::CaptionOverlayMotion => "work/captioned.mp4".into(),
            StageId::ReviewGate => "review.json".into(),
            StageId::Loudness => "work/loud.mp4".into(),
            StageId::Export => format!("out/{}.mp4", plan.preset.name),
            StageId::Verify => "verify.json".into(),
            StageId::Deliver => "receipt.json".into(),
        };
        let measured = match stage.stage {
            StageId::Probe => Some(plan.inputs.duration_ms),
            StageId::Verify | StageId::Deliver => self.measured_output_ms,
            _ => None,
        };
        Ok(StageOutput {
            artifact,
            measured_duration_ms: measured,
            expected_duration_ms: None,
            note: format!("{} ({})", stage.tool, stage.capability.name()),
        })
    }
}

// -------------------------------------------------------------------- run

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RunState {
    Ready,
    Running,
    AwaitingReview,
    NeedsRevision,
    Failed,
    Cancelled,
    Delivered,
}

impl RunState {
    pub fn name(&self) -> &'static str {
        match self {
            RunState::Ready => "ready",
            RunState::Running => "running",
            RunState::AwaitingReview => "awaiting-review",
            RunState::NeedsRevision => "needs-revision",
            RunState::Failed => "failed",
            RunState::Cancelled => "cancelled",
            RunState::Delivered => "delivered",
        }
    }
}

/// Serialize only: `preset` is `tools::export::Preset` (Serialize).
/// No `Eq`: `Preset::duration_cap_s` is f64.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct DeliveryReceipt {
    pub goal: Goal,
    pub preset: Preset,
    pub artifact: String,
    pub planned_duration_ms: u64,
    pub measured_duration_ms: u64,
    pub tolerance_ms: u64,
    pub verified: bool,
    pub decisions: usize,
    pub checkpoints: usize,
}

/// One pipeline execution: checkpoints, events, attempts, review gate.
/// `advance` runs until it must pause (review), fails, or delivers.
/// Calling `advance` again resumes from checkpoints — completed stages
/// are never re-run.
/// Serialize only (plan inside is Serialize-only).
#[derive(Debug, Clone, serde::Serialize)]
pub struct PipelineRun {
    pub plan: PipelinePlan,
    pub state: RunState,
    pub checkpoints: Vec<Checkpoint>,
    pub events: Vec<ProgressEvent>,
    pub attempts: BTreeMap<StageId, u8>,
    pub skipped: Vec<(StageId, String)>,
    pub review: ReviewGate,
    pub receipt: Option<DeliveryReceipt>,
    seq: u64,
}

impl PipelineRun {
    pub fn new(plan: PipelinePlan) -> Self {
        Self {
            plan,
            state: RunState::Ready,
            checkpoints: Vec::new(),
            events: Vec::new(),
            attempts: BTreeMap::new(),
            skipped: Vec::new(),
            review: ReviewGate::default(),
            receipt: None,
            seq: 0,
        }
    }

    fn percent(&self) -> u8 {
        let total = self.plan.included_stages().len().max(1);
        let done = self.checkpoints.len() + self.skipped.len();
        ((done * 100) / total).min(100) as u8
    }

    fn emit(&mut self, stage: StageId, kind: &'static str, message: String) {
        self.seq += 1;
        let percent = if kind == "delivered" { 100 } else { self.percent() };
        self.events.push(ProgressEvent { seq: self.seq, stage, kind, percent, message });
    }

    fn is_done(&self, stage: StageId) -> bool {
        self.checkpoints.iter().any(|c| c.stage == stage)
            || self.skipped.iter().any(|(s, _)| *s == stage)
    }

    /// Submit review scores while paused at the gate, then `advance`.
    pub fn submit_review(&mut self, scores: Vec<AxisScore>) -> Result<bool> {
        if self.state != RunState::AwaitingReview && self.state != RunState::NeedsRevision {
            return input(format!(
                "review submitted while run is {}; gate is not open",
                self.state.name()
            ));
        }
        // Shared-gate dedup mapping (see module header): the shared
        // `ReviewGate` returns Ok(false) on the final failed round and
        // Unsupported past exhaustion; this pipeline's contract is
        // Cancelled. Map both exhaustion shapes to Cancelled here.
        let exhausted = |gate: &ReviewGate| gate.rounds_used >= gate.max_rounds;
        match self.review.record_round(scores) {
            Ok(false) if exhausted(&self.review) => {
                self.state = RunState::Cancelled;
                self.emit(StageId::ReviewGate, "stage_failed",
                          "review rounds exhausted (max 3); pipeline cancelled".into());
                Err(DriverError::Cancelled)
            }
            Ok(true) => {
                self.emit(StageId::ReviewGate, "review_passed",
                          format!("review passed round {}/{}", self.review.rounds_used, self.review.max_rounds));
                self.checkpoints.push(Checkpoint {
                    stage: StageId::ReviewGate,
                    artifact: "review.json".into(),
                    measured_duration_ms: None,
                });
                self.state = RunState::Running;
                Ok(true)
            }
            Ok(false) => {
                self.emit(StageId::ReviewGate, "review_failed",
                          format!("review failed round {}/{}; revise and resubmit",
                                  self.review.rounds_used, self.review.max_rounds));
                self.state = RunState::NeedsRevision;
                Ok(false)
            }
            // Shared gate: a round attempted past exhaustion is
            // Unsupported; the work-dir original returned Cancelled.
            Err(DriverError::Unsupported(_)) => {
                self.state = RunState::Cancelled;
                self.emit(StageId::ReviewGate, "stage_failed",
                          "review rounds exhausted (max 3); pipeline cancelled".into());
                Err(DriverError::Cancelled)
            }
            Err(e) => Err(e),
        }
    }

    pub fn advance(&mut self, runner: &mut dyn StageRunner) -> Result<RunState> {
        if matches!(self.state, RunState::Delivered | RunState::Cancelled) {
            return Ok(self.state);
        }
        self.state = RunState::Running;
        let order = self.plan.execution_order()?;
        for stage_id in order {
            if self.is_done(stage_id) {
                continue; // resume: never re-run a checkpointed stage
            }
            let stage_plan = self.plan.stage(stage_id).clone();
            if stage_id == StageId::ReviewGate {
                self.state = RunState::AwaitingReview;
                self.emit(stage_id, "awaiting_review",
                          "approval gate open: submit axis scores (bar 8/10, max 3 rounds)".into());
                return Ok(self.state);
            }
            self.emit(stage_id, "stage_started",
                      format!("{} via {} ({})", stage_id.name(), stage_plan.tool, stage_plan.capability.name()));
            // Attempt loop honouring the stage failure policy.
            loop {
                *self.attempts.entry(stage_id).or_insert(0) += 1;
                match runner.run(&self.plan, &stage_plan) {
                    Ok(output) => {
                        // Verify/Deliver honesty: measured or NotMeasured.
                        if matches!(stage_id, StageId::Verify | StageId::Deliver)
                            && output.measured_duration_ms.is_none()
                        {
                            self.state = RunState::Failed;
                            let e = DriverError::NotMeasured(format!(
                                "{} has no measured output duration; delivery is never faked",
                                stage_id.name()
                            ));
                            self.emit(stage_id, "stage_failed", e.to_string());
                            return Err(e);
                        }
                        if stage_id == StageId::Deliver {
                            let measured = output.measured_duration_ms.unwrap();
                            // Real runner: expected duration tracked
                            // through transforming stages (silence-trim
                            // legitimately shortens delivery). Plan
                            // runner: plan target, unchanged.
                            let planned = output
                                .expected_duration_ms
                                .unwrap_or(self.plan.target_duration_ms);
                            let diff = measured.abs_diff(planned);
                            if diff > 150 {
                                self.state = RunState::Failed;
                                let e = DriverError::NotMeasured(format!(
                                    "measured {measured} ms vs planned {planned} ms differs by {diff} ms > 150 ms tolerance"
                                ));
                                self.emit(stage_id, "stage_failed", e.to_string());
                                return Err(e);
                            }
                            self.receipt = Some(DeliveryReceipt {
                                goal: self.plan.goal,
                                preset: self.plan.preset,
                                artifact: if output.artifact.ends_with(".mp4") {
                                    output.artifact.clone()
                                } else {
                                    format!("out/{}.mp4", self.plan.preset.name)
                                },
                                planned_duration_ms: planned,
                                measured_duration_ms: measured,
                                tolerance_ms: 150,
                                verified: true,
                                decisions: self.plan.decisions.len(),
                                checkpoints: self.checkpoints.len() + 1,
                            });
                        }
                        self.checkpoints.push(Checkpoint {
                            stage: stage_id,
                            artifact: output.artifact,
                            measured_duration_ms: output.measured_duration_ms,
                        });
                        self.emit(stage_id, "stage_completed", output.note);
                        break;
                    }
                    Err(e) => {
                        if e == DriverError::Cancelled {
                            self.state = RunState::Cancelled;
                            self.emit(stage_id, "stage_cancelled", e.to_string());
                            return Err(e);
                        }
                        let attempts = self.attempts[&stage_id];
                        match stage_plan.failure_policy {
                            FailurePolicy::Retry { max_attempts }
                                if is_transient(&e) && attempts < max_attempts =>
                            {
                                self.emit(stage_id, "stage_failed",
                                          format!("attempt {attempts} transient failure ({e}); retrying"));
                                continue;
                            }
                            FailurePolicy::Skip => {
                                self.skipped.push((stage_id, e.to_string()));
                                self.emit(stage_id, "stage_skipped",
                                          format!("skipped by policy: {e}"));
                                break;
                            }
                            _ => {
                                self.state = if e == DriverError::Cancelled {
                                    RunState::Cancelled
                                } else {
                                    RunState::Failed
                                };
                                self.emit(stage_id, "stage_failed", e.to_string());
                                return Err(e);
                            }
                        }
                    }
                }
            }
        }
        self.state = RunState::Delivered;
        self.emit(StageId::Deliver, "delivered",
                  format!("delivered {} ({})", self.plan.goal.name(), self.plan.preset.name));
        Ok(self.state)
    }

    /// Checkpoint records for persistence; a fresh run can be rehydrated
    /// with `restore_checkpoints` and resumed without re-running stages.
    pub fn checkpoint_records(&self) -> Vec<String> {
        self.checkpoints.iter().map(|c| c.to_record()).collect()
    }

    pub fn restore_checkpoints(&mut self, records: &[String]) -> Result<()> {
        for line in records {
            let cp = Checkpoint::from_record(line)?;
            if !self.plan.stage(cp.stage).included {
                return input(format!(
                    "checkpoint for stage {} which this plan does not include",
                    cp.stage.name()
                ));
            }
            if !self.checkpoints.iter().any(|c| c.stage == cp.stage) {
                self.checkpoints.push(cp);
            }
        }
        Ok(())
    }
}

// ------------------------------------------------------------------ tests

#[cfg(test)]
mod tests {
    use super::*;

    fn talking_head_inputs() -> MeasuredInputs {
        MeasuredInputs {
            source_path: "talk.mp4".into(),
            duration_ms: 240_000,
            width: 1920,
            height: 1080,
            fps: 30,
            speech_ratio_permille: 550,
            scene_count: Some(1),
            has_transcript: true,
            transcript_words: 620,
            transcribe_weights_available: false,
            has_music_track: false,
        }
    }

    #[test]
    fn goal_and_preset_parse() {
        assert_eq!(Goal::parse("shorts").unwrap(), Goal::Shorts);
        assert!(Goal::parse("movie").is_err());
        assert_eq!(preset_cap_ms(&lookup_preset("reels").unwrap()), 90_000);
        assert_eq!(preset_cap_ms(&lookup_preset("shorts").unwrap()), 180_000);
        assert_eq!(preset_cap_ms(&lookup_preset("tiktok").unwrap()), 600_000);
        let e = lookup_preset("prores").unwrap_err();
        assert_eq!(e.mcp_kind(), "unsupported");
    }

    #[test]
    fn inputs_validate() {
        let mut i = talking_head_inputs();
        assert!(i.validate().is_ok());
        i.speech_ratio_permille = 1001;
        assert!(i.validate().is_err());
        i = talking_head_inputs();
        i.transcript_words = 0;
        assert!(i.validate().is_err());
        i = talking_head_inputs();
        i.duration_ms = 0;
        assert!(i.validate().is_err());
    }

    #[test]
    fn dag_is_acyclic_and_ordered() {
        let plan = route(Goal::TalkingHead, None, talking_head_inputs()).unwrap();
        let order = plan.execution_order().unwrap();
        let pos = |s: StageId| order.iter().position(|x| *x == s).unwrap();
        assert!(pos(StageId::Probe) < pos(StageId::SilenceTrim));
        assert!(pos(StageId::Transcript) < pos(StageId::EditPlan));
        assert!(pos(StageId::ReviewGate) < pos(StageId::Loudness));
        assert_eq!(*order.last().unwrap(), StageId::Deliver);
        // 1 measured scene + talking-head → scene-detect skipped by rule.
        assert!(!plan.stage(StageId::SceneDetect).included);
    }

    #[test]
    fn routing_is_deterministic_with_reasons() {
        let a = route(Goal::Shorts, None, talking_head_inputs()).unwrap();
        let b = route(Goal::Shorts, None, talking_head_inputs()).unwrap();
        assert_eq!(a, b);
        assert!(a.decisions.iter().all(|d| !d.reason.is_empty()));
        assert!(a
            .decisions
            .iter()
            .all(|d| d.source == DecisionSource::DeterministicRule));
        // 240 s > shorts cap 180 s → rank-clips + agent pick-clips request.
        assert_eq!(a.stage(StageId::EditPlan).tool, "rank-clips");
        assert_eq!(a.target_duration_ms, 180_000);
        assert_eq!(a.agent_requests.len(), 1);
        assert_eq!(a.agent_requests[0].id, "pick-clips");
    }

    #[test]
    fn speech_ratio_drives_silence_trim() {
        let mut i = talking_head_inputs();
        i.speech_ratio_permille = 900;
        let plan = route(Goal::TalkingHead, None, i).unwrap();
        assert!(!plan.stage(StageId::SilenceTrim).included);
        let plan = route(Goal::TalkingHead, None, talking_head_inputs()).unwrap();
        assert!(plan.stage(StageId::SilenceTrim).included);
    }

    #[test]
    fn transcript_refuses_without_transcript_or_weights() {
        let mut i = talking_head_inputs();
        i.has_transcript = false;
        i.transcript_words = 0;
        let plan = route(Goal::TalkingHead, None, i).unwrap();
        assert_eq!(plan.stage(StageId::Transcript).capability, Capability::Refused);
        let mut run = PipelineRun::new(plan);
        let mut runner = PlanRunner { measured_output_ms: Some(90_000) };
        let e = run.advance(&mut runner).unwrap_err();
        assert_eq!(e.mcp_kind(), "missing_tool");
        assert_eq!(run.state, RunState::Failed);
        // Checkpoints before the refusal survive for resume.
        assert!(run.checkpoints.iter().any(|c| c.stage == StageId::Probe));
    }

    #[test]
    fn weights_path_uses_transcribe_cpp() {
        let mut i = talking_head_inputs();
        i.has_transcript = false;
        i.transcript_words = 0;
        i.transcribe_weights_available = true;
        let plan = route(Goal::LongEdit, None, i).unwrap();
        assert_eq!(plan.stage(StageId::Transcript).tool, "transcribe-cpp");
        assert_eq!(plan.stage(StageId::EditPlan).tool, "transcript-edit");
    }

    #[test]
    fn explainer_and_promo_routing() {
        let mut i = talking_head_inputs();
        i.speech_ratio_permille = 0;
        i.has_transcript = false;
        i.transcript_words = 0;
        i.duration_ms = 60_000;
        let plan = route(Goal::Explainer, None, i.clone()).unwrap();
        assert_eq!(plan.stage(StageId::EditPlan).tool, "explainer-canvas");
        assert_eq!(plan.stage(StageId::CaptionOverlayMotion).tool, "vawe-render");
        assert_eq!(plan.stage(StageId::CaptionOverlayMotion).capability, Capability::Real);
        assert!(!plan.stage(StageId::Transcript).included);
        let plan = route(Goal::Promo, None, i).unwrap();
        assert_eq!(plan.stage(StageId::EditPlan).tool, "promo-film");
        assert!(plan.agent_requests.iter().any(|r| r.id == "pick-concept"));
    }

    #[test]
    fn agent_decision_request_mcp_shape_and_validation() {
        let plan = route(Goal::Shorts, None, talking_head_inputs()).unwrap();
        let req = &plan.agent_requests[0];
        let json = req.to_mcp_json();
        assert!(json.contains("\"method\":\"tools/call\""));
        assert!(json.contains("ali-studio/pipeline-decision"));
        assert!(json.contains("ali-studio/rank-clips"));
        let d = req.validate_response("rank-clips-local").unwrap();
        assert_eq!(d.source, DecisionSource::AgentDecision);
        assert!(req.validate_response("whatever").is_err());
    }

    #[test]
    fn command_plans_label_real_vs_plan_only() {
        let plan = route(Goal::TalkingHead, None, talking_head_inputs()).unwrap();
        let cmds = plan.command_plans();
        let get = |s: StageId| cmds.iter().find(|c| c.stage == s).unwrap();
        assert!(get(StageId::Probe).executes);
        assert!(get(StageId::Export).executes);
        assert!(get(StageId::Export).argv.iter().any(|a| a.contains("1080:1920")));
        assert!(!get(StageId::EditPlan).executes);
        assert_eq!(get(StageId::EditPlan).argv[1], "talking-head");
    }

    #[test]
    fn review_gate_bar_and_rounds() {
        // Shared rust_form::ReviewGate (dedup): bar 8, max 3 rounds.
        // Its final failed round is Ok(false) -- the Cancelled mapping
        // is the pipeline layer's job, tested just below.
        let mut g = ReviewGate::default();
        assert_eq!((g.bar, g.max_rounds), (8, 3));
        assert!(!g.record_round(vec![AxisScore::new("hook", 6).unwrap()]).unwrap());
        assert!(!g.passed());
        assert!(g.record_round(vec![AxisScore::new("hook", 9).unwrap()]).unwrap());
        assert!(g.passed());
        assert!(AxisScore::new("hook", 0).is_err());
        assert!(AxisScore::new("hook", 11).is_err());
    }

    #[test]
    fn review_exhaustion_is_cancelled_at_pipeline_layer() {
        // Work-dir contract preserved despite the shared gate returning
        // Ok(false) on round 3: submit_review maps it to Cancelled.
        let plan = route(Goal::TalkingHead, None, talking_head_inputs()).unwrap();
        let mut run = PipelineRun::new(plan);
        let mut runner = PlanRunner { measured_output_ms: Some(90_000) };
        assert_eq!(run.advance(&mut runner).unwrap(), RunState::AwaitingReview);
        for _ in 0..2 {
            assert!(!run.submit_review(vec![AxisScore::new("hook", 5).unwrap()]).unwrap());
            assert_eq!(run.state, RunState::NeedsRevision);
        }
        let e = run.submit_review(vec![AxisScore::new("hook", 5).unwrap()]).unwrap_err();
        assert_eq!(e, DriverError::Cancelled);
        assert_eq!(e.mcp_kind(), "cancelled");
        assert_eq!(run.state, RunState::Cancelled);
        assert!(run.receipt.is_none());
    }

    fn run_to_review(measured: Option<u64>) -> (PipelineRun, PlanRunner) {
        let plan = route(Goal::TalkingHead, Some(lookup_preset("reels").unwrap()), talking_head_inputs()).unwrap();
        assert_eq!(plan.target_duration_ms, 90_000);
        let mut run = PipelineRun::new(plan);
        let mut runner = PlanRunner { measured_output_ms: measured };
        assert_eq!(run.advance(&mut runner).unwrap(), RunState::AwaitingReview);
        (run, runner)
    }

    #[test]
    fn end_to_end_talking_head_to_reels_delivers() {
        let (mut run, mut runner) = run_to_review(Some(90_040));
        assert!(run
            .submit_review(vec![
                AxisScore::new("hook", 9).unwrap(),
                AxisScore::new("captions", 8).unwrap(),
            ])
            .unwrap());
        assert_eq!(run.advance(&mut runner).unwrap(), RunState::Delivered);
        let receipt = run.receipt.clone().unwrap();
        assert!(receipt.verified);
        assert_eq!(receipt.measured_duration_ms, 90_040);
        assert_eq!(receipt.artifact, "out/reels.mp4");
        // Events: monotonic percent, ends at 100, JSON-shaped.
        let percents: Vec<u8> = run.events.iter().map(|e| e.percent).collect();
        assert!(percents.windows(2).all(|w| w[0] <= w[1]));
        assert_eq!(*percents.last().unwrap(), 100);
        assert!(run.events.last().unwrap().to_json().contains("\"kind\":\"delivered\""));
    }

    #[test]
    fn failed_review_needs_revision_then_passes() {
        let (mut run, mut runner) = run_to_review(Some(90_000));
        assert!(!run.submit_review(vec![AxisScore::new("hook", 6).unwrap()]).unwrap());
        assert_eq!(run.state, RunState::NeedsRevision);
        assert!(run.submit_review(vec![AxisScore::new("hook", 9).unwrap()]).unwrap());
        assert_eq!(run.advance(&mut runner).unwrap(), RunState::Delivered);
    }

    #[test]
    fn unmeasured_delivery_is_not_measured() {
        let (mut run, mut runner) = run_to_review(None);
        run.submit_review(vec![AxisScore::new("hook", 9).unwrap()]).unwrap();
        let e = run.advance(&mut runner).unwrap_err();
        assert_eq!(e.mcp_kind(), "not_measured");
        assert!(run.receipt.is_none());
    }

    #[test]
    fn out_of_tolerance_delivery_refused() {
        let (mut run, mut runner) = run_to_review(Some(80_000));
        run.submit_review(vec![AxisScore::new("hook", 9).unwrap()]).unwrap();
        let e = run.advance(&mut runner).unwrap_err();
        assert_eq!(e.mcp_kind(), "not_measured");
    }

    struct FlakyRunner {
        probe_failures_left: u8,
        scene_always_fails: bool,
        inner: PlanRunner,
    }
    impl StageRunner for FlakyRunner {
        fn run(&mut self, plan: &PipelinePlan, stage: &StagePlan) -> Result<StageOutput> {
            if stage.stage == StageId::Probe && self.probe_failures_left > 0 {
                self.probe_failures_left -= 1;
                return Err(DriverError::Timeout("ffprobe timed out".into()));
            }
            if stage.stage == StageId::SceneDetect && self.scene_always_fails {
                return Err(DriverError::FfmpegError("scenedetect crashed".into()));
            }
            self.inner.run(plan, stage)
        }
    }

    #[test]
    fn retry_policy_recovers_transient_probe_failure() {
        let mut i = talking_head_inputs();
        i.scene_count = None;
        let plan = route(Goal::TalkingHead, None, i).unwrap();
        let mut run = PipelineRun::new(plan);
        let mut runner = FlakyRunner {
            probe_failures_left: 1,
            scene_always_fails: false,
            inner: PlanRunner { measured_output_ms: Some(90_000) },
        };
        assert_eq!(run.advance(&mut runner).unwrap(), RunState::AwaitingReview);
        assert_eq!(run.attempts[&StageId::Probe], 2);
    }

    #[test]
    fn skip_policy_records_scene_detect_failure() {
        let mut i = talking_head_inputs();
        i.scene_count = None;
        let plan = route(Goal::TalkingHead, None, i).unwrap();
        let mut run = PipelineRun::new(plan);
        let mut runner = FlakyRunner {
            probe_failures_left: 0,
            scene_always_fails: true,
            inner: PlanRunner { measured_output_ms: Some(90_000) },
        };
        assert_eq!(run.advance(&mut runner).unwrap(), RunState::AwaitingReview);
        assert!(run.skipped.iter().any(|(s, _)| *s == StageId::SceneDetect));
        assert!(run.events.iter().any(|e| e.kind == "stage_skipped"));
    }

    #[test]
    fn checkpoint_resume_never_reruns_completed_stages() {
        let (run, _runner) = run_to_review(Some(90_000));
        let records = run.checkpoint_records();
        assert!(!records.is_empty());
        // Fresh run, restore, resume: probe attempt count stays absent.
        let plan = route(Goal::TalkingHead, Some(lookup_preset("reels").unwrap()), talking_head_inputs()).unwrap();
        let mut resumed = PipelineRun::new(plan);
        resumed.restore_checkpoints(&records).unwrap();
        let mut runner = PlanRunner { measured_output_ms: Some(90_000) };
        assert_eq!(resumed.advance(&mut runner).unwrap(), RunState::AwaitingReview);
        assert!(!resumed.attempts.contains_key(&StageId::Probe));
        resumed.submit_review(vec![AxisScore::new("hook", 10).unwrap()]).unwrap();
        assert_eq!(resumed.advance(&mut runner).unwrap(), RunState::Delivered);
    }

    #[test]
    fn checkpoint_record_round_trip_and_rejects_garbage() {
        let cp = Checkpoint {
            stage: StageId::Export,
            artifact: "out/reels.mp4".into(),
            measured_duration_ms: Some(90_040),
        };
        assert_eq!(Checkpoint::from_record(&cp.to_record()).unwrap(), cp);
        assert!(Checkpoint::from_record("nope|x|1").is_err());
        assert!(Checkpoint::from_record("export|x|abc").is_err());
    }

    #[test]
    fn landscape_aspect_decision_recorded() {
        let plan = route(Goal::TalkingHead, None, talking_head_inputs()).unwrap();
        assert!(plan
            .decisions
            .iter()
            .any(|d| d.rule_id == "export.aspect" && d.reason.contains("landscape")));
    }

    #[test]
    fn mcp_tool_names_on_stages() {
        let plan = route(Goal::TalkingHead, None, talking_head_inputs()).unwrap();
        assert_eq!(plan.stage(StageId::Probe).mcp_tool(), "ali-studio/probe");
        assert_eq!(plan.stage(StageId::Ingest).mcp_tool(), "");
    }
}
