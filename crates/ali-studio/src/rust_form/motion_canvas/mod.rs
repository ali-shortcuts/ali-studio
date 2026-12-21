//! Rust-form re-expression of the motion-canvas explainer workflow.
//!
//! Source: motion-canvas/motion-canvas, MIT (Copyright (c) 2022 motion-canvas).
//! Motion Canvas is a TypeScript library that programs animations with
//! generators, plus an editor with a real-time preview, designed for
//! informative vector animations synchronised with voice-overs. Its render
//! path is frames piped to FFmpeg (`packages/ffmpeg`: FFmpegExporter client
//! + server, ImageStream, FFmpegBridge).
//!
//! This module is an ORIGINAL Rust re-expression of that workflow's SHAPE
//! only — brief → script → scenes (timed steps, pure function of frame) →
//! voice-over sync → frame check → export plan — built from plain reading
//! of the repo README and package listing. It is NOT a port of the
//! motion-canvas source: no TypeScript is executed, no Node runtime is
//! used, and the real Motion Canvas renderer was never installed or run
//! here (the cloned content failed an execution-risk check, so nothing
//! from the repo was run, built, imported, or sourced).
//!
//! Lane A mapping: a Motion Canvas scene is `pixels = f(frame)` — the
//! generator yields timed steps, each step is a pure function of the frame
//! number. That is exactly Ali Studio's Lane A contract (seek + screenshot
//! per frame → FFmpeg), so a Motion Canvas project maps onto one seekable
//! HTML scene spec per scene, rendered frame by frame.

pub mod export;
pub mod project;
pub mod scene;

pub use super::Result;
/// DEDUP (Agent U merge): the work-dir `ToolError` enum (7 MCP kinds,
/// incl. `Cancelled(String)`) is dropped — errors are the crate's
/// single `driver_common::DriverError` (`Cancelled` is a unit variant,
/// so the cancelled message in `CanvasReviewGate::next_round` is not
/// preserved — the policy is explicit). `ToolError` is kept as an
/// alias so existing constructors and `matches!(...,
/// Err(ToolError::Unsupported(_)))` tests keep working.
/// `TimeRangeMs` is dropped — the shared `rust_form::TimeRangeMs`
/// is used (it gained `contains()` in this merge). The work-dir
/// `ReviewGate` (Copy, `passed(&[u8])`, `next_round`) is a genuinely
/// different shape from the shared `ReviewGate` (AxisScore-based),
/// so it is kept under its own name, `CanvasReviewGate`.
pub use crate::driver_common::DriverError as ToolError;

/// Frames per second. Motion Canvas projects are usually 30 or 60 fps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Fps(pub u32);

impl Fps {
    pub fn new(fps: u32) -> Result<Self> {
        match fps {
            24 | 25 | 30 | 60 => Ok(Self(fps)),
            _ => Err(ToolError::Input(format!(
                "unsupported fps {} (use 24, 25, 30 or 60)",
                fps
            ))),
        }
    }

    /// Frame index at `ms` (floor). Frame 0 is t = 0.
    pub fn frame_at_ms(&self, ms: u64) -> u64 {
        ms * self.0 as u64 / 1000
    }

    /// Total frames for a duration in ms (ceil, so the last frame exists).
    pub fn frames_for_ms(&self, ms: u64) -> u64 {
        (ms * self.0 as u64 + 999) / 1000
    }
}

/// A review gate: every axis must score >= `bar`, at most `max_rounds`.
/// Kept under its own name: unlike the shared `ReviewGate` it scores
/// plain `u8` axes and counts rounds itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CanvasReviewGate {
    pub bar: u8,
    pub max_rounds: u8,
    pub rounds: u8,
}

impl CanvasReviewGate {
    pub fn new(bar: u8, max_rounds: u8) -> Result<Self> {
        if bar > 10 || max_rounds == 0 {
            return Err(ToolError::Input(format!(
                "bad review gate bar={} max_rounds={}",
                bar, max_rounds
            )));
        }
        Ok(Self {
            bar,
            max_rounds,
            rounds: 0,
        })
    }

    /// Computed from measured scores — never asserted without a check.
    pub fn passed(&self, scores: &[u8]) -> bool {
        !scores.is_empty() && scores.iter().all(|s| *s >= self.bar)
    }

    pub fn next_round(&mut self) -> Result<()> {
        if self.rounds >= self.max_rounds {
            // The crate's `DriverError::Cancelled` is a unit variant:
            // the round count is in the message the caller gets from
            // `deliver()`, not in the error itself.
            return Err(ToolError::Cancelled);
        }
        self.rounds += 1;
        Ok(())
    }
}

/// CLI request for one explainer-canvas run. All input is
/// caller-supplied; the constructors validate it (brief duration,
/// cue/step ranges, scene coverage) — nothing is invented.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct ExplainerCanvasRequest {
    pub title: String,
    pub audience: String,
    pub duration_ms: u64,
    pub fps: u32,
    pub width: u32,
    pub height: u32,
    #[serde(default)]
    pub cues: Vec<CueInput>,
    #[serde(default)]
    pub scenes: Vec<SceneInput>,
    /// Measured frame counts per scene, if a render already exists.
    /// Without them the frame check is reported as not measured.
    #[serde(default)]
    pub measured_frames: Option<Vec<u64>>,
    /// Review scores (1..=10 per axis) for delivery, if the caller
    /// has them. Without them the run stops at the render plan.
    #[serde(default)]
    pub review_scores: Option<Vec<u8>>,
    /// Round 4 opt-in real render (default false = plan only).
    /// Caller media: `real_frames` or `real_clips` (+
    /// `real_transitions`) or a single `source_path` rendered
    /// whole; result carries measured `real_output`.
    #[serde(flatten)]
    pub real: crate::rust_form::real_render::RealRenderFields,
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct CueInput {
    pub text: String,
    pub start_ms: u64,
    pub end_ms: u64,
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct SceneInput {
    pub name: String,
    pub duration_ms: u64,
    #[serde(default)]
    pub steps: Vec<StepInput>,
    pub spec: SceneSpecInput,
}

/// A Lane A scene spec as JSON: the shared `SceneSpec` with the
/// scene's own size and element count.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct SceneSpecInput {
    pub width: u32,
    pub height: u32,
    #[serde(default = "default_animated_elements")]
    pub animated_elements: u32,
    #[serde(default = "default_true")]
    pub seekable: bool,
    #[serde(default)]
    pub fetches_at_render: bool,
    #[serde(default = "default_true")]
    pub assets_vendored: bool,
}

fn default_animated_elements() -> u32 {
    1
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct StepInput {
    pub name: String,
    pub start_ms: u64,
    pub end_ms: u64,
    #[serde(flatten)]
    pub kind: StepKindInput,
}

/// One step kind as JSON: `{"kind": "tween", "from": 0, "to": 1}`,
/// `{"kind": "wait"}`, `{"kind": "transition", "duration_frames": 12}`,
/// `{"kind": "call", "label": "ding"}`.
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StepKindInput {
    Tween { from: f64, to: f64 },
    Wait,
    Transition { duration_frames: u64 },
    Call { label: String },
}

/// Result of an explainer-canvas run. `frame_verified` is None when
/// no measured frame counts were supplied — unmeasured, never faked.
/// `total_frames` / `export_plan` are None until the render plan.
#[derive(Debug, Clone, serde::Serialize)]
pub struct ExplainerCanvasResult {
    pub state: String,
    pub total_frames: Option<u64>,
    pub export_plan: Option<export::ExportPlan>,
    pub frame_verified: Option<bool>,
    pub ffmpeg_command: Option<Vec<String>>,
    /// Round 4: measured real render, present only when
    /// `execute_real` rendered caller media.
    #[serde(default)]
    pub real_output: Option<crate::rust_form::real_render::RealOutput>,
}

/// Run the motion-canvas shape end to end: brief -> script -> scenes
/// -> voice-over sync -> frame check (if measured) -> render plan
/// -> deliver (if review scores supplied). The run stops at the first
/// stage it cannot complete and reports the state it reached. The
/// actual render is refused `Unsupported` (no Motion Canvas runtime);
/// voice-over synthesis is refused likewise. Rust-form workflow
/// shape, NOT a port of motion-canvas's TypeScript.
pub fn run_explainer_canvas(req: ExplainerCanvasRequest) -> Result<ExplainerCanvasResult> {
    // Round 4 execute_real: caller media rendered for real;
    // default plan unchanged.
    let real_output = req.real.execute("explainer-canvas")?;
    use crate::rust_form::SceneSpec;
    use project::{Brief, ExplainerProject, NarrationCue, Scene, Step, StepKind};

    let mut p = ExplainerProject::new();
    p.brief(Brief::new(
        &req.title,
        &req.audience,
        req.duration_ms,
        req.fps,
        req.width,
        req.height,
    )?)?;
    let mut cues = Vec::new();
    for c in &req.cues {
        cues.push(NarrationCue::new(&c.text, c.start_ms, c.end_ms)?);
    }
    p.script(cues)?;
    let mut scenes = Vec::new();
    for s in &req.scenes {
        let mut spec = SceneSpec::from_range(&s.name, 0, s.duration_ms, req.fps)?;
        spec.width = Some(s.spec.width);
        spec.height = Some(s.spec.height);
        spec.animated_elements = s.spec.animated_elements;
        spec.seekable = s.spec.seekable;
        spec.fetches_at_render = s.spec.fetches_at_render;
        spec.assets_vendored = s.spec.assets_vendored;
        let mut scene = Scene::new(&s.name, s.duration_ms, spec)?;
        for st in &s.steps {
            let kind = match &st.kind {
                StepKindInput::Tween { from, to } => StepKind::Tween {
                    from: *from,
                    to: *to,
                },
                StepKindInput::Wait => StepKind::Wait,
                StepKindInput::Transition { duration_frames } => StepKind::Transition {
                    duration_frames: *duration_frames,
                },
                StepKindInput::Call { label } => StepKind::Call {
                    label: label.clone(),
                },
            };
            scene.add_step(Step::new(&st.name, st.start_ms, st.end_ms, kind)?)?;
        }
        scenes.push(scene);
    }
    p.build_scenes(scenes)?;
    p.sync_voiceover()?;
    let frame_verified = match &req.measured_frames {
        Some(measured) => {
            let check = p.frame_check(measured)?;
            Some(check.verified())
        }
        None => None,
    };
    // Without measured frames the project cannot leave VoiceoverSynced:
    // the render plan needs a passed frame check.
    if frame_verified != Some(true) {
        return Ok(ExplainerCanvasResult {
            real_output: real_output.clone(),
            state: format!("{:?}", p.state),
            total_frames: None,
            export_plan: None,
            frame_verified,
            ffmpeg_command: None,
        });
    }
    let plan = p.render_plan()?;
    let cmd = plan.ffmpeg_command("frames", "out.mp4");
    let total_frames = plan.total_frames;
    let mut result = ExplainerCanvasResult {
        real_output: real_output.clone(),
        state: format!("{:?}", p.state),
        total_frames: Some(total_frames),
        export_plan: Some(plan),
        frame_verified,
        ffmpeg_command: Some(cmd),
    };
    if let Some(scores) = &req.review_scores {
        p.deliver(scores)?;
        result.state = format!("{:?}", p.state);
    }
    Ok(result)
}
