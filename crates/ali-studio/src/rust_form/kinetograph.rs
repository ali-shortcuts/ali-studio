//! Kinetograph Rust form — Lane K: the browserless GPU-compositor lane.
//!
//! Original Rust for Ali Studio. Built from ONLY the high-level public
//! facts in the per-tool INSTALL-REPORT.md (README.md, AGENTS.md and
//! `packages/cli/package.json`, read as plain web text on 2026-12-02).
//! No Kinetograph code was executed, imported, sourced, or copied
//! verbatim. This is a re-expression of the workflow's *shape* in
//! Rust — NOT a port of Kinetograph's code.
//!
//! What Kinetograph is (verified facts):
//! - A programmatic video engine, made for agents. You write a video
//!   in TypeScript with Remotion's API, or as a plain HTML page.
//!   Node runs the code; a Rust GPU compositor (wgpu/Skia) draws
//!   every frame — CSS, SVG, Canvas 2D, WebGL shaders, 3D, Web
//!   Audio — with NO browser in the render path. Existing Remotion
//!   projects render as they are, and so do HyperFrames projects.
//! - Beta, version 0.3.0 in the README (the CLI package on main is
//!   0.4.0-rc.1); APIs can still change between versions.
//! - Node 22+ required. Prebuilt packages cover macOS Apple Silicon,
//!   Linux x64 (glibc) and Windows x64; building from source needs
//!   Rust + the FFmpeg libraries and takes 15–30 minutes.
//! - CLI: `init` (TSX or `--html`), `render <entry>` -> `out/renders/<Name>.mp4`,
//!   `doctor` (addon: loaded = works), `skills update`, `mcp`
//!   (MCP server), `studio` (local editor), `track` (motion
//!   tracking, added in 0.2.5 per the docs summaries).
//! - Licence: Apache License 2.0 (LICENSE.md on main, Copyright 2026
//!   Sanat Gupta; `packages/cli/package.json` also says
//!   `"license": "Apache-2.0"`), free for any use including
//!   commercial. NOTE: third-party aggregators (GetToolRank,
//!   createmotion) still list PolyForm Small Business 1.0.0 — that
//!   contradicts the LICENSE file on main and is treated here as
//!   stale; re-verify the licence from the file before any vendoring.
//!
//! Ali Studio mapping — Lane K, the third render lane:
//! - Lane A (headless-Chrome screenshots) and Lane B (Remotion
//!   subprocess, licence-gated) both render one input kind each.
//!   Kinetograph accepts BOTH inputs (Remotion TSX and HyperFrames
//!   HTML) through ONE engine, without a browser. That is the
//!   unification value: one lane for the two project shapes Ali
//!   Studio already supports.
//! - Ali Studio has NO GPU compositor today, and this VM has no GPU.
//!   So this module models the contract and produces render/track/
//!   still PLANS (exact commands as data, never executed). The real
//!   render stays `Unsupported` until the kinetograph binary is
//!   installed AND a GPU compositor is available. A rendered file
//!   enters Ali Studio as one ordinary Timeline v0.2 clip, exactly
//!   like Lane B.
//! - `render()` is therefore never faked: a job reaches `Rendered`
//!   only through `mark_rendered()` with caller-supplied ffprobe
//!   measurements, and `verify()` computes from measurements only.

use std::path::PathBuf;

// DEDUP (Agent W merge, round 5): the local `KinetographError` enum
// (7 MCP kinds, `mcp_kind()` / `message()` / `Display` / `Error`) and the
// local `Result<T>` alias are DROPPED — errors are the crate's single
// `driver_common::DriverError`, and `Result<T>` is the crate's
// `rust_form::Result`. `DriverError` has the same `mcp_kind()` /
// `message()` API, so the moved-in tests are unchanged apart from the
// type name. This module is a re-expression of Kinetograph's workflow
// shape in Rust (Lane K, the third render lane: plan only, no GPU
// here), NOT a port of its code.

use super::Result;
use crate::driver_common::DriverError;
/// The two project shapes Kinetograph accepts. Both go through the
/// same GPU compositor — that is the unification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ProjectKind {
    /// TypeScript with Remotion's API (`src/index.tsx`).
    Tsx,
    /// A plain HTML page, including HyperFrames pages (`html/`).
    Html,
}

/// A Kinetograph project, as created by `kinetograph init`.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct KinetographProject {
    pub name: String,
    pub kind: ProjectKind,
    /// Entry file: `src/index.tsx` for TSX, `html/index.html` for HTML.
    pub entry_path: PathBuf,
    pub width: u32,
    pub height: u32,
    pub fps: i32,
    /// Total length, in frames. Kinetograph's own unit, like Remotion.
    pub duration_frames: i64,
    /// Output codec, e.g. "h264".
    pub codec: String,
    /// Caller-supplied input props (name, value as strings). Rust
    /// never executes the project code; props are data only.
    pub props: Vec<(String, String)>,
}

impl KinetographProject {
    pub fn validate(&self) -> Result<()> {
        if self.name.trim().is_empty() {
            return Err(DriverError::Input("project name is empty".to_string()));
        }
        if self.width == 0 || self.height == 0 {
            return Err(DriverError::Input(format!(
                "project {} has zero size {}x{}",
                self.name, self.width, self.height
            )));
        }
        if self.fps <= 0 {
            return Err(DriverError::Input(format!(
                "project {} has fps {} (must be > 0)",
                self.name, self.fps
            )));
        }
        if self.duration_frames <= 0 {
            return Err(DriverError::Input(format!(
                "project {} has duration_frames {} (must be > 0)",
                self.name, self.duration_frames
            )));
        }
        if self.codec.trim().is_empty() {
            return Err(DriverError::Input(format!(
                "project {} has an empty codec",
                self.name
            )));
        }
        Ok(())
    }

    /// Duration in seconds, derived from frames and fps, never stored.
    pub fn duration_seconds(&self) -> f64 {
        self.duration_frames as f64 / self.fps as f64
    }

    /// The frame at a time in seconds, clamped to the project range.
    pub fn frame_at_seconds(&self, seconds: f64) -> i64 {
        let frame = (seconds * self.fps as f64).round() as i64;
        frame.clamp(0, self.duration_frames - 1)
    }
}

/// A Kinetograph composition: one entry file renders to one video.
/// (Kinetograph's `getCompositions` equivalent is one composition
/// per entry; a project with several entries lists several.)
#[derive(Debug, Clone, PartialEq)]
pub struct Composition {
    pub id: String,
    pub project: KinetographProject,
}

impl Composition {
    pub fn validate(&self) -> Result<()> {
        if self.id.trim().is_empty() {
            return Err(DriverError::Input("composition id is empty".to_string()));
        }
        self.project.validate()
    }

    /// The exact render command for this composition, as DATA.
    /// Never executed by this module.
    pub fn render_command(&self, out_path: &PathBuf) -> String {
        format!(
            "npx kinetograph render {} --out {}",
            self.project.entry_path.display(),
            out_path.display()
        )
    }
}

/// A render plan: frames -> GPU compositor -> MP4. The plan is data;
/// the compositor run itself is `Unsupported` here (no GPU, no
/// kinetograph binary in this VM).
#[derive(Debug, Clone, PartialEq)]
pub struct RenderPlan {
    pub composition_id: String,
    pub command: String,
    pub out_path: PathBuf,
    pub width: u32,
    pub height: u32,
    pub fps: i32,
    pub frames: i64,
    pub codec: String,
}

impl RenderPlan {
    /// Expected output duration in seconds, derived, never stored.
    pub fn expected_seconds(&self) -> f64 {
        self.frames as f64 / self.fps as f64
    }
}

/// A motion-track plan: `kinetograph track` follows a point through
/// footage and returns keyframes. The plan carries caller-supplied
/// tracked points; the engine run itself is `Unsupported` here.
#[derive(Debug, Clone, PartialEq)]
pub struct TrackPoint {
    pub frame: i64,
    /// Normalised x in [0, 1] across the frame width.
    pub x: f64,
    /// Normalised y in [0, 1] across the frame height.
    pub y: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TrackedMotion {
    pub source_clip: PathBuf,
    pub points: Vec<TrackPoint>,
}

impl TrackedMotion {
    /// Validate caller-supplied tracked points: at least 2, frames
    /// strictly increasing, coordinates inside the frame. Anything
    /// else is refused, never guessed.
    pub fn validate(&self) -> Result<()> {
        if self.points.len() < 2 {
            return Err(DriverError::Input(
                "tracked motion needs at least 2 points".to_string(),
            ));
        }
        let mut prev: Option<i64> = None;
        for p in &self.points {
            if !(0.0..=1.0).contains(&p.x) || !(0.0..=1.0).contains(&p.y) {
                return Err(DriverError::Input(format!(
                    "track point at frame {} is outside the frame ({}, {})",
                    p.frame, p.x, p.y
                )));
            }
            if let Some(prev_frame) = prev {
                if p.frame <= prev_frame {
                    return Err(DriverError::Input(format!(
                        "track points must be in strictly increasing frame order ({} after {})",
                        p.frame, prev_frame
                    )));
                }
            }
            prev = Some(p.frame);
        }
        Ok(())
    }

    /// The exact track command, as DATA. Never executed here.
    pub fn track_command(&self) -> String {
        format!("npx kinetograph track {}", self.source_clip.display())
    }
}

/// A still-export plan: one frame -> one image file.
#[derive(Debug, Clone, PartialEq)]
pub struct StillPlan {
    pub composition_id: String,
    pub frame: i64,
    pub out_path: PathBuf,
}

/// `kinetograph doctor` as a pure function of caller-supplied facts.
/// `addon: loaded` is what "it works" means, per AGENTS.md.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DoctorReport {
    /// Node.js 22 or newer present.
    pub node_ok: bool,
    /// The Rust GPU compositor addon loaded.
    pub addon_loaded: bool,
    /// FFmpeg available for the encode step.
    pub ffmpeg_present: bool,
}

impl DoctorReport {
    pub fn healthy(&self) -> bool {
        self.node_ok && self.addon_loaded && self.ffmpeg_present
    }

    /// First failing check, or None when healthy. Never a fake pass.
    pub fn first_failure(&self) -> Option<&'static str> {
        if !self.node_ok {
            Some("node 22+ is required")
        } else if !self.addon_loaded {
            Some("GPU compositor addon did not load")
        } else if !self.ffmpeg_present {
            Some("ffmpeg is missing")
        } else {
            None
        }
    }
}

/// Job states. Order is enforced: a step called out of order is an
/// `Input` error, never silently skipped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub enum JobState {
    Idle,
    Inited,
    CompositionSelected,
    RenderPlanned,
    Rendered,
    Verified,
    Delivered,
}

/// A Kinetograph render job, from `init` to delivery.
#[derive(Debug, Clone)]
pub struct KinetographJob {
    pub project: KinetographProject,
    pub state: JobState,
    pub composition: Option<Composition>,
    pub plan: Option<RenderPlan>,
    /// Measured output duration (seconds) from ffprobe, if rendered.
    pub measured_seconds: Option<f64>,
    /// Measured frame count from ffprobe, if rendered.
    pub measured_frames: Option<i64>,
}

impl KinetographJob {
    pub fn new(project: KinetographProject) -> Result<Self> {
        project.validate()?;
        Ok(Self {
            project,
            state: JobState::Idle,
            composition: None,
            plan: None,
            measured_seconds: None,
            measured_frames: None,
        })
    }

    fn require(&self, state: JobState, step: &str) -> Result<()> {
        if self.state != state {
            return Err(DriverError::Input(format!(
                "{} requires state {:?}, job is {:?}",
                step, state, self.state
            )));
        }
        Ok(())
    }

    /// `kinetograph init`: the project layout is accepted.
    pub fn init(&mut self) -> Result<()> {
        self.require(JobState::Idle, "init")?;
        self.state = JobState::Inited;
        Ok(())
    }

    /// Select the composition to render (one entry -> one composition).
    pub fn select_composition(&mut self, id: &str) -> Result<()> {
        self.require(JobState::Inited, "select_composition")?;
        let composition = Composition {
            id: id.to_string(),
            project: self.project.clone(),
        };
        composition.validate()?;
        self.composition = Some(composition);
        self.state = JobState::CompositionSelected;
        Ok(())
    }

    /// Build the render plan. The command is data; nothing is run.
    pub fn plan_render(&mut self, out_path: PathBuf) -> Result<RenderPlan> {
        self.require(JobState::CompositionSelected, "plan_render")?;
        let composition = self.composition.as_ref().unwrap();
        let plan = RenderPlan {
            composition_id: composition.id.clone(),
            command: composition.render_command(&out_path),
            out_path,
            width: self.project.width,
            height: self.project.height,
            fps: self.project.fps,
            frames: self.project.duration_frames,
            codec: self.project.codec.clone(),
        };
        self.plan = Some(plan.clone());
        self.state = JobState::RenderPlanned;
        Ok(plan)
    }

    /// The actual GPU-compositor render. REFUSED here: this VM has
    /// no GPU and the kinetograph binary is not installed (its
    /// content failed an execution-risk check, so it was not
    /// installed or run). Never faked.
    pub fn render(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "kinetograph render needs the installed kinetograph binary and a GPU compositor; neither is available in this VM (no GPU; the package was not installed)"
                .to_string(),
        ))
    }

    /// Record a render that happened OUTSIDE this module, with
    /// caller-supplied ffprobe measurements. Duration must match the
    /// plan within 150 ms (the multi-clip verify tolerance) and the
    /// frame count must match exactly; otherwise the render is
    /// refused, not recorded.
    pub fn mark_rendered(&mut self, measured_seconds: f64, measured_frames: i64) -> Result<()> {
        self.require(JobState::RenderPlanned, "mark_rendered")?;
        let plan = self.plan.as_ref().unwrap();
        if (measured_seconds - plan.expected_seconds()).abs() > 0.15 {
            return Err(DriverError::Input(format!(
                "rendered duration {}s does not match plan {}s (tolerance 0.15s)",
                measured_seconds,
                plan.expected_seconds()
            )));
        }
        if measured_frames != plan.frames {
            return Err(DriverError::Input(format!(
                "rendered frames {} do not match plan {}",
                measured_frames, plan.frames
            )));
        }
        self.measured_seconds = Some(measured_seconds);
        self.measured_frames = Some(measured_frames);
        self.state = JobState::Rendered;
        Ok(())
    }

    /// Verify the rendered file from caller-supplied measurements
    /// only. `full_decode_ok` must be a measured fact (ffmpeg full
    /// decode exit 0). Unmeasured = `NotMeasured`, never a fake pass.
    pub fn verify(
        &mut self,
        measured_seconds: Option<f64>,
        measured_frames: Option<i64>,
        full_decode_ok: Option<bool>,
    ) -> Result<()> {
        self.require(JobState::Rendered, "verify")?;
        let Some(seconds) = measured_seconds else {
            return Err(DriverError::NotMeasured(
                "no measured duration supplied for verify".to_string(),
            ));
        };
        let Some(frames) = measured_frames else {
            return Err(DriverError::NotMeasured(
                "no measured frame count supplied for verify".to_string(),
            ));
        };
        let Some(decoded) = full_decode_ok else {
            return Err(DriverError::NotMeasured(
                "no full-decode measurement supplied for verify".to_string(),
            ));
        };
        let plan = self.plan.as_ref().unwrap();
        if (seconds - plan.expected_seconds()).abs() > 0.15 {
            return Err(DriverError::Input(format!(
                "verify: duration {}s does not match plan {}s",
                seconds,
                plan.expected_seconds()
            )));
        }
        if frames != plan.frames {
            return Err(DriverError::Input(format!(
                "verify: frames {} do not match plan {}",
                frames, plan.frames
            )));
        }
        if !decoded {
            return Err(DriverError::FfmpegError(
                "verify: full decode failed".to_string(),
            ));
        }
        self.state = JobState::Verified;
        Ok(())
    }

    /// Deliver the verified render.
    pub fn deliver(&mut self) -> Result<PathBuf> {
        self.require(JobState::Verified, "deliver")?;
        self.state = JobState::Delivered;
        Ok(self.plan.as_ref().unwrap().out_path.clone())
    }

    /// Plan a still export for one frame of the selected composition.
    pub fn plan_still(&self, frame: i64, out_path: PathBuf) -> Result<StillPlan> {
        if self.state < JobState::CompositionSelected {
            return Err(DriverError::Input(
                "plan_still requires a selected composition".to_string(),
            ));
        }
        if frame < 0 || frame >= self.project.duration_frames {
            return Err(DriverError::Input(format!(
                "still frame {} is outside the project (0..{})",
                frame, self.project.duration_frames
            )));
        }
        Ok(StillPlan {
            composition_id: self.composition.as_ref().unwrap().id.clone(),
            frame,
            out_path,
        })
    }
}

// JobState ordering: Idle < Inited < CompositionSelected <
// RenderPlanned < Rendered < Verified < Delivered. Used by
// `plan_still` ("at least a selected composition").
impl PartialOrd for JobState {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for JobState {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        fn rank(s: &JobState) -> u8 {
            match s {
                JobState::Idle => 0,
                JobState::Inited => 1,
                JobState::CompositionSelected => 2,
                JobState::RenderPlanned => 3,
                JobState::Rendered => 4,
                JobState::Verified => 5,
                JobState::Delivered => 6,
            }
        }
        rank(self).cmp(&rank(other))
    }
}

/// Kinetograph animation plugins (workspace `packages/plugins/`).
/// Each plugin's own licence governs it — the engine being
/// Apache-2.0 does not make its plugins free.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Plugin {
    /// GSAP — PROPRIETARY. The GSAP repo has no LICENSE file and its
    /// terms live at gsap.com; the plugin is refused until its
    /// licence is read and accepted by the owner.
    Gsap,
    /// Motion (ex-Framer Motion) — MIT, verified in the 33-tool
    /// inventory. Allowed as data.
    Motion,
    /// anime.js — MIT. Allowed as data.
    Anime,
    /// p5-brush — licence NOT verified here; refused until checked.
    P5Brush,
}

impl Plugin {
    pub fn from_name(name: &str) -> Result<Plugin> {
        match name {
            "gsap" => Ok(Plugin::Gsap),
            "motion" => Ok(Plugin::Motion),
            "anime" => Ok(Plugin::Anime),
            "p5-brush" => Ok(Plugin::P5Brush),
            other => Err(DriverError::Input(format!(
                "unknown kinetograph plugin: {}",
                other
            ))),
        }
    }

    /// Refuse what cannot be used yet; never guess a licence.
    pub fn check(&self) -> Result<()> {
        match self {
            Plugin::Gsap => Err(DriverError::Unsupported(
                "gsap plugin refused: GSAP is proprietary (no LICENSE file in its repo); licence must be read and accepted by the owner first"
                    .to_string(),
            )),
            Plugin::P5Brush => Err(DriverError::NotMeasured(
                "p5-brush plugin licence not verified; refusing until it is checked".to_string(),
            )),
            Plugin::Motion | Plugin::Anime => Ok(()),
        }
    }
}

/// Kinetograph CLI/MCP commands mapped onto Ali Studio tools.
/// "unsupported" means Ali Studio has no tool for it yet — it is
/// never silently mapped onto the wrong tool.
pub fn mcp_tool_map() -> [(&'static str, &'static str); 7] {
    [
        ("render", "render"),
        ("still", "probe"),
        (
            "track",
            "unsupported (no face/motion-track driver in Ali Studio)",
        ),
        ("doctor", "doctor"),
        (
            "init",
            "unsupported (project scaffolding, no Ali Studio tool)",
        ),
        ("studio", "unsupported (local editor, no Ali Studio tool)"),
        ("mcp", "unsupported (kinetograph's own MCP server)"),
    ]
}

/// Request for the `kinetograph` CLI / MCP tool.
///
/// Lane K is a PLAN-ONLY lane in this VM: the real render stays
/// `Unsupported` (no kinetograph binary, no GPU compositor), exactly
/// like Lane B. A render that happened elsewhere is recorded through
/// `measured_seconds` / `measured_frames` (+ `full_decode_ok`) and
/// verified from those measurements only — never asserted.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct KinetographRequest {
    pub project: KinetographProject,
    pub composition_id: String,
    pub out_path: String,
    /// Plugin names to check before planning (gsap/p5-brush refuse).
    #[serde(default)]
    pub plugins: Vec<String>,
    /// Caller-supplied ffprobe measurements of a render done outside
    /// this module. All three must be present to record + verify it.
    #[serde(default)]
    pub measured_seconds: Option<f64>,
    #[serde(default)]
    pub measured_frames: Option<i64>,
    #[serde(default)]
    pub full_decode_ok: Option<bool>,
    /// Round 4 opt-in real render (default false = plan only).
    /// Caller media: `real_frames` or `real_clips` (+
    /// `real_transitions`) or a single `source_path` rendered
    /// whole; result carries measured `real_output`.
    #[serde(flatten)]
    pub real: crate::rust_form::real_render::RealRenderFields,
}

/// Result of a kinetograph run: the render plan as data, plus the
/// delivery path when measurements were supplied and verified.
#[derive(Debug, Clone, serde::Serialize)]
pub struct KinetographResult {
    pub state: JobState,
    pub command: String,
    pub frames: i64,
    pub expected_seconds: f64,
    #[serde(default)]
    pub delivered: Option<String>,
    /// Round 4: measured real render, present only when
    /// `execute_real` rendered caller media.
    #[serde(default)]
    pub real_output: Option<crate::rust_form::real_render::RealOutput>,
}

pub fn run_kinetograph(req: KinetographRequest) -> Result<KinetographResult> {
    // Round 4 execute_real: caller media rendered for real;
    // default plan unchanged.
    let real_output = req.real.execute("kinetograph")?;
    for name in &req.plugins {
        Plugin::from_name(name)?.check()?;
    }
    let mut job = KinetographJob::new(req.project)?;
    job.init()?;
    job.select_composition(&req.composition_id)?;
    let plan = job.plan_render(PathBuf::from(&req.out_path))?;
    let expected_seconds = plan.expected_seconds();
    let mut delivered = None;
    if let (Some(seconds), Some(frames)) = (req.measured_seconds, req.measured_frames) {
        job.mark_rendered(seconds, frames)?;
        job.verify(Some(seconds), Some(frames), req.full_decode_ok)?;
        delivered = Some(job.deliver()?.to_string_lossy().into_owned());
    }
    Ok(KinetographResult {
            real_output,
        state: job.state,
        command: plan.command,
        frames: plan.frames,
        expected_seconds,
        delivered,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project() -> KinetographProject {
        KinetographProject {
            name: "Main".to_string(),
            kind: ProjectKind::Tsx,
            entry_path: PathBuf::from("src/index.tsx"),
            width: 1920,
            height: 1080,
            fps: 30,
            duration_frames: 60,
            codec: "h264".to_string(),
            props: vec![],
        }
    }

    fn planned_job() -> KinetographJob {
        let mut job = KinetographJob::new(project()).unwrap();
        job.init().unwrap();
        job.select_composition("Main").unwrap();
        job.plan_render(PathBuf::from("out/renders/Main.mp4"))
            .unwrap();
        job
    }

    #[test]
    fn project_validates() {
        assert!(project().validate().is_ok());
        assert_eq!(project().duration_seconds(), 2.0);
        assert_eq!(project().frame_at_seconds(1.0), 30);
        assert_eq!(project().frame_at_seconds(99.0), 59);
    }

    #[test]
    fn project_rejects_bad_inputs() {
        let mut p = project();
        p.width = 0;
        assert_eq!(p.validate().unwrap_err().mcp_kind(), "input");
        let mut p = project();
        p.fps = 0;
        assert!(p.validate().is_err());
        let mut p = project();
        p.duration_frames = 0;
        assert!(p.validate().is_err());
        let mut p = project();
        p.name = "  ".to_string();
        assert!(p.validate().is_err());
    }

    #[test]
    fn job_enforces_order() {
        let mut job = KinetographJob::new(project()).unwrap();
        assert_eq!(
            job.select_composition("Main").unwrap_err().mcp_kind(),
            "input"
        );
        assert_eq!(
            job.plan_render(PathBuf::from("out.mp4"))
                .unwrap_err()
                .mcp_kind(),
            "input"
        );
        assert_eq!(job.deliver().unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn render_plan_is_data_not_execution() {
        let job = planned_job();
        let plan = job.plan.as_ref().unwrap();
        assert_eq!(plan.frames, 60);
        assert_eq!(plan.expected_seconds(), 2.0);
        assert!(plan.command.contains("npx kinetograph render"));
        assert!(plan.command.contains("src/index.tsx"));
        assert!(plan.command.contains("out/renders/Main.mp4"));
    }

    #[test]
    fn render_is_refused_honestly() {
        let job = planned_job();
        let err = job.render().unwrap_err();
        assert_eq!(err.mcp_kind(), "unsupported");
    }

    #[test]
    fn mark_rendered_checks_measurements() {
        let mut job = planned_job();
        // Wrong duration: refused.
        assert_eq!(job.mark_rendered(2.5, 60).unwrap_err().mcp_kind(), "input");
        // Wrong frames: refused.
        assert_eq!(job.mark_rendered(2.0, 59).unwrap_err().mcp_kind(), "input");
        // Correct: recorded.
        job.mark_rendered(2.0, 60).unwrap();
        assert_eq!(job.state, JobState::Rendered);
    }

    #[test]
    fn verify_needs_measurements() {
        let mut job = planned_job();
        job.mark_rendered(2.0, 60).unwrap();
        assert_eq!(
            job.verify(None, Some(60), Some(true))
                .unwrap_err()
                .mcp_kind(),
            "not_measured"
        );
        assert_eq!(
            job.verify(Some(2.0), Some(60), None)
                .unwrap_err()
                .mcp_kind(),
            "not_measured"
        );
        assert_eq!(
            job.verify(Some(2.0), Some(60), Some(false))
                .unwrap_err()
                .mcp_kind(),
            "ffmpeg_error"
        );
        job.verify(Some(2.0), Some(60), Some(true)).unwrap();
        assert_eq!(job.state, JobState::Verified);
        assert_eq!(
            job.deliver().unwrap(),
            PathBuf::from("out/renders/Main.mp4")
        );
        assert_eq!(job.state, JobState::Delivered);
    }

    #[test]
    fn still_plan_bounds() {
        let mut job = KinetographJob::new(project()).unwrap();
        job.init().unwrap();
        job.select_composition("Main").unwrap();
        assert!(job.plan_still(30, PathBuf::from("out/still.png")).is_ok());
        assert_eq!(
            job.plan_still(60, PathBuf::from("out/still.png"))
                .unwrap_err()
                .mcp_kind(),
            "input"
        );
        assert_eq!(
            job.plan_still(-1, PathBuf::from("out/still.png"))
                .unwrap_err()
                .mcp_kind(),
            "input"
        );
    }

    #[test]
    fn track_validation() {
        let ok = TrackedMotion {
            source_clip: PathBuf::from("clip.mp4"),
            points: vec![
                TrackPoint {
                    frame: 0,
                    x: 0.2,
                    y: 0.3,
                },
                TrackPoint {
                    frame: 30,
                    x: 0.5,
                    y: 0.4,
                },
                TrackPoint {
                    frame: 59,
                    x: 0.8,
                    y: 0.3,
                },
            ],
        };
        assert!(ok.validate().is_ok());
        assert!(ok.track_command().contains("npx kinetograph track"));

        let unsorted = TrackedMotion {
            source_clip: PathBuf::from("clip.mp4"),
            points: vec![
                TrackPoint {
                    frame: 30,
                    x: 0.5,
                    y: 0.4,
                },
                TrackPoint {
                    frame: 0,
                    x: 0.2,
                    y: 0.3,
                },
            ],
        };
        assert_eq!(unsorted.validate().unwrap_err().mcp_kind(), "input");

        let outside = TrackedMotion {
            source_clip: PathBuf::from("clip.mp4"),
            points: vec![
                TrackPoint {
                    frame: 0,
                    x: 0.2,
                    y: 0.3,
                },
                TrackPoint {
                    frame: 30,
                    x: 1.5,
                    y: 0.4,
                },
            ],
        };
        assert_eq!(outside.validate().unwrap_err().mcp_kind(), "input");

        let one = TrackedMotion {
            source_clip: PathBuf::from("clip.mp4"),
            points: vec![TrackPoint {
                frame: 0,
                x: 0.2,
                y: 0.3,
            }],
        };
        assert_eq!(one.validate().unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn doctor_report() {
        let good = DoctorReport {
            node_ok: true,
            addon_loaded: true,
            ffmpeg_present: true,
        };
        assert!(good.healthy());
        assert_eq!(good.first_failure(), None);

        let bad = DoctorReport {
            node_ok: true,
            addon_loaded: false,
            ffmpeg_present: true,
        };
        assert!(!bad.healthy());
        assert_eq!(
            bad.first_failure(),
            Some("GPU compositor addon did not load")
        );
    }

    #[test]
    fn plugins() {
        assert!(Plugin::from_name("motion").unwrap().check().is_ok());
        assert!(Plugin::from_name("anime").unwrap().check().is_ok());
        assert_eq!(
            Plugin::from_name("gsap")
                .unwrap()
                .check()
                .unwrap_err()
                .mcp_kind(),
            "unsupported"
        );
        assert_eq!(
            Plugin::from_name("p5-brush")
                .unwrap()
                .check()
                .unwrap_err()
                .mcp_kind(),
            "not_measured"
        );
        assert_eq!(Plugin::from_name("nope").unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn html_project_shape() {
        let mut p = project();
        p.kind = ProjectKind::Html;
        p.entry_path = PathBuf::from("html/index.html");
        assert!(p.validate().is_ok());
        let comp = Composition {
            id: "Main".to_string(),
            project: p,
        };
        assert!(comp
            .render_command(&PathBuf::from("out.mp4"))
            .contains("html/index.html"));
    }

    #[test]
    fn error_kinds_are_the_seven_mcp_kinds() {
        // DEDUP (Agent W): the local enum is gone; the crate's single
        // DriverError carries the same seven MCP kinds.
        assert_eq!(
            DriverError::MissingTool("x".into()).mcp_kind(),
            "missing_tool"
        );
        assert_eq!(DriverError::Timeout("x".into()).mcp_kind(), "timeout");
        assert_eq!(DriverError::Cancelled.mcp_kind(), "cancelled");
        assert_eq!(
            DriverError::Unsupported("x".into()).mcp_kind(),
            "unsupported"
        );
    }

    #[test]
    fn mcp_map_covers_the_cli() {
        let map = mcp_tool_map();
        assert_eq!(map.len(), 7);
        assert!(map.iter().any(|(k, _)| *k == "render"));
        assert!(map.iter().any(|(k, _)| *k == "track"));
    }
}
