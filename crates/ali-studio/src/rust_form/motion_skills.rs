//! motion-skills, in Rust form.
//!
//! Original state machine, written from the high-level workflow
//! summary in `~/workspace/ali-studio/work/per-tool/motion-skills/
//! INSTALL-REPORT.md` only. No SKILL.md text is copied, no repo
//! script is run.
//!
//! What the hub actually is (from that report): an index, not the
//! skills — 19 packs, 56 skills, each pack its own repo. This
//! module therefore does NOT pretend to port 56 skills. It ports
//! the hub's *shape*: the deliver-and-verify loop, and the
//! seekable-scene contract that the web packs share.
//!
//! Shape:
//!   motion brief -> seekable HTML scene spec -> frame check -> render
//!
//! Ali Studio mapping:
//!   brief            -> data only (this module)
//!   seekable scene   -> the shared `rust_form::SceneSpec`: HTML+JS,
//!                       pure function of time, `seek(t)`, no
//!                       render-time network, no wall-clock animation
//!                       (Lane A contract from Agent D). Vendored
//!                       assets only.
//!   frame check      -> Ali Studio `verify` (probe-mp4) + contact
//!                       sheet / `look` (frame screenshots at
//!                       start | mid | end) — as data here, checked
//!                       by the caller against real ffprobe output.
//!   render           -> Ali Studio multi-clip `render` (FFmpeg)
//!                       for the HTML lane; Remotion-rendered packs
//!                       are gated Lane B (source-available licence);
//!                       Manim packs need a Python runtime (not
//!                       present); talking-head packs need photo-to-
//!                       video/voice generation (outside scope).
//!
//! Pack routing (from the report's 19-pack table, as data):
//!   HTML lane first: web-animation, motion-design,
//!   kinetic-typography, tiktok-video, explainer-video.
//!   Gated / separate runtime: Remotion packs (Lane B), Manim,
//!   talking-head (generation — out of scope), iArt MCP (paid).
//!
//! DEDUP (Agent S merge): Q's `paid::ToolError` is gone — errors are
//! the crate's single `driver_common::DriverError`; `SceneSpec` is
//! the shared type in `rust_form/mod.rs`. This module is a
//! re-expression of the hub's shape in Rust, NOT a port of any
//! tool's code.

use crate::driver_common::DriverError;
use crate::rust_form::{Result, SceneSpec};

/// Which render lane a motion pack belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub enum MotionLane {
    /// Seekable HTML -> headless Chrome -> FFmpeg (Lane A, default).
    HtmlLaneA,
    /// Remotion React render — source-available licence, gated.
    RemotionLaneB,
    /// Needs a Manim/Python runtime — separate, not in v0.1.
    ManimSeparate,
    /// Needs photo-to-video / voice generation — out of scope.
    GenerationOutOfScope,
    /// Paid remote MCP — refused, never called.
    PaidMcp,
}

/// One of the hub's packs, routed to a lane by name. Unknown pack
/// names are refused, never guessed into a lane.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct MotionPack {
    pub name: &'static str,
    pub lane: MotionLane,
}

pub const MOTION_PACKS: &[MotionPack] = &[
    MotionPack {
        name: "web-animation",
        lane: MotionLane::HtmlLaneA,
    },
    MotionPack {
        name: "motion-design",
        lane: MotionLane::HtmlLaneA,
    },
    MotionPack {
        name: "kinetic-typography",
        lane: MotionLane::HtmlLaneA,
    },
    MotionPack {
        name: "tiktok-video",
        lane: MotionLane::HtmlLaneA,
    },
    MotionPack {
        name: "explainer-video",
        lane: MotionLane::HtmlLaneA,
    },
    MotionPack {
        name: "text-message-video",
        lane: MotionLane::HtmlLaneA,
    },
    MotionPack {
        name: "youtube-video",
        lane: MotionLane::HtmlLaneA,
    },
    MotionPack {
        name: "ecommerce-video",
        lane: MotionLane::HtmlLaneA,
    },
    MotionPack {
        name: "ad-video",
        lane: MotionLane::HtmlLaneA,
    },
    MotionPack {
        name: "data-animation",
        lane: MotionLane::HtmlLaneA,
    },
    MotionPack {
        name: "map-animation",
        lane: MotionLane::HtmlLaneA,
    },
    MotionPack {
        name: "webgl-animation",
        lane: MotionLane::HtmlLaneA,
    },
    MotionPack {
        name: "javascript-animation",
        lane: MotionLane::HtmlLaneA,
    },
    MotionPack {
        name: "lower-thirds",
        lane: MotionLane::HtmlLaneA,
    },
    MotionPack {
        name: "b-roll",
        lane: MotionLane::HtmlLaneA,
    },
    MotionPack {
        name: "freelance-motion",
        lane: MotionLane::HtmlLaneA,
    },
    MotionPack {
        name: "generative-illustration",
        lane: MotionLane::HtmlLaneA,
    },
    MotionPack {
        name: "manim",
        lane: MotionLane::ManimSeparate,
    },
    MotionPack {
        name: "talking-head",
        lane: MotionLane::GenerationOutOfScope,
    },
];

pub fn route_pack(name: &str) -> Result<MotionLane> {
    MOTION_PACKS
        .iter()
        .find(|p| p.name == name)
        .map(|p| p.lane)
        .ok_or_else(|| {
            DriverError::Input(format!(
                "unknown motion pack '{name}'; refusing to guess a lane"
            ))
        })
}

/// Frame-check result, as data: the caller fills it from real
/// ffprobe / screenshot output. `verified` is computed, never
/// asserted — the check fails unless the measured values match.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct FrameCheck {
    pub scene_name: String,
    /// Frames sampled: start | mid | end.
    pub sampled_frames: Vec<u64>,
    /// Measured duration (ms) from ffprobe, if measured.
    pub measured_duration_ms: Option<u64>,
    /// Expected duration (ms).
    pub expected_duration_ms: u64,
    /// Tolerance in ms.
    pub tolerance_ms: u64,
}

impl FrameCheck {
    pub fn verified(&self) -> bool {
        if self.sampled_frames.len() < 3 {
            return false;
        }
        match self.measured_duration_ms {
            Some(m) => m.abs_diff(self.expected_duration_ms) <= self.tolerance_ms,
            None => false,
        }
    }
}

/// The motion-skills state machine: brief -> scene spec ->
/// frame check -> render.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub enum MotionState {
    Start,
    Briefed,
    SceneReady,
    Checked,
    Rendered,
}

#[derive(Debug)]
pub struct MotionJob {
    pub brief: Option<String>,
    pub pack: Option<MotionPack>,
    pub scene: Option<SceneSpec>,
    pub check: Option<FrameCheck>,
    pub state: MotionState,
}

impl MotionJob {
    pub fn new() -> Self {
        Self {
            brief: None,
            pack: None,
            scene: None,
            check: None,
            state: MotionState::Start,
        }
    }

    /// Brief: what motion, for whom, in which pack's lane.
    /// Gated lanes are refused here, with the reason — the job
    /// does not silently fall back to another lane.
    pub fn brief(&mut self, brief: &str, pack_name: &str) -> Result<()> {
        if self.state != MotionState::Start {
            return Err(DriverError::Input("brief is only valid from Start".into()));
        }
        if brief.trim().is_empty() {
            return Err(DriverError::Input("motion brief must not be empty".into()));
        }
        let lane = route_pack(pack_name)?;
        match lane {
            MotionLane::HtmlLaneA => {}
            MotionLane::RemotionLaneB => {
                return Err(DriverError::Unsupported(
                    "Remotion packs render in gated Lane B only (source-available licence); use an HTML-lane pack or get the Lane B decision first".into(),
                ));
            }
            MotionLane::ManimSeparate => {
                return Err(DriverError::Unsupported(
                    "Manim packs need a Python/Manim runtime, not present here".into(),
                ));
            }
            MotionLane::GenerationOutOfScope => {
                return Err(DriverError::Unsupported(
                    "talking-head packs need photo-to-video/voice generation, outside Ali Studio scope".into(),
                ));
            }
            MotionLane::PaidMcp => {
                return Err(DriverError::Unsupported("paid iArt MCP is refused".into()));
            }
        }
        let pack = *MOTION_PACKS.iter().find(|p| p.name == pack_name).unwrap();
        self.brief = Some(brief.to_string());
        self.pack = Some(pack);
        self.state = MotionState::Briefed;
        Ok(())
    }

    pub fn specify_scene(&mut self, scene: SceneSpec) -> Result<()> {
        if self.state != MotionState::Briefed {
            return Err(DriverError::Input(
                "scene spec is only valid after the brief".into(),
            ));
        }
        scene.validate()?;
        self.scene = Some(scene);
        self.state = MotionState::SceneReady;
        Ok(())
    }

    /// Frame check: the caller supplies measured values; the job
    /// only passes when `verified()` is true.
    pub fn frame_check(&mut self, check: FrameCheck) -> Result<()> {
        if self.state != MotionState::SceneReady {
            return Err(DriverError::Input(
                "frame check is only valid after the scene spec".into(),
            ));
        }
        if !check.verified() {
            return Err(DriverError::NotMeasured(format!(
                "frame check for scene '{}' did not verify: measured {:?} ms vs expected {} ms (tol {} ms), {} frames sampled",
                check.scene_name,
                check.measured_duration_ms,
                check.expected_duration_ms,
                check.tolerance_ms,
                check.sampled_frames.len()
            )));
        }
        self.check = Some(check);
        self.state = MotionState::Checked;
        Ok(())
    }

    /// Render: only after a verified frame check. The MP4 itself
    /// is produced by Ali Studio's HTML lane / FFmpeg render.
    pub fn render(&mut self) -> Result<()> {
        if self.state != MotionState::Checked {
            return Err(DriverError::Input(
                "render is only valid after a verified frame check".into(),
            ));
        }
        self.state = MotionState::Rendered;
        Ok(())
    }
}

/// Request for a one-shot motion-skills run (CLI / VideoEngine wrapper).
#[derive(Debug, Clone, serde::Deserialize)]
pub struct MotionSkillsRequest {
    pub brief: String,
    pub pack: String,
    pub scene: SceneSpec,
    pub check: FrameCheck,
    /// Round 4 opt-in real render (default false = plan only).
    /// Caller media: `real_frames` or `real_clips` (+
    /// `real_transitions`) or a single `source_path` rendered
    /// whole; result carries measured `real_output`.
    #[serde(flatten)]
    pub real: crate::rust_form::real_render::RealRenderFields,
}

/// Result of a motion-skills run.
#[derive(Debug, Clone, serde::Serialize)]
pub struct MotionSkillsResult {
    pub state: MotionState,
    pub pack: String,
    pub lane: MotionLane,
    pub scene_frames: u64,
    pub duration_ms: u64,
    /// Round 4: measured real render, present only when
    /// `execute_real` rendered caller media.
    #[serde(default)]
    pub real_output: Option<crate::rust_form::real_render::RealOutput>,
}

/// Run the whole motion-skills pipeline in order.
pub fn run_motion_skills(req: MotionSkillsRequest) -> Result<MotionSkillsResult> {
    // Round 4 execute_real: caller media rendered for real;
    // default plan unchanged.
    let real_output = req.real.execute("motion-skills")?;
    let mut job = MotionJob::new();
    job.brief(&req.brief, &req.pack)?;
    let scene_frames = req.scene.frame_count();
    let duration_ms = req.scene.duration_ms();
    job.specify_scene(req.scene)?;
    job.frame_check(req.check)?;
    job.render()?;
    let pack = job.pack.unwrap();
    Ok(MotionSkillsResult {
            real_output,
        state: job.state,
        pack: pack.name.to_string(),
        lane: pack.lane,
        scene_frames,
        duration_ms,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn happy_path_html_lane() {
        let mut job = MotionJob::new();
        job.brief("kinetic title", "kinetic-typography").unwrap();
        let scene = SceneSpec::new("title", 2000, 30).unwrap();
        assert_eq!(scene.frame_count(), 60);
        job.specify_scene(scene).unwrap();
        job.frame_check(FrameCheck {
            scene_name: "title".into(),
            sampled_frames: vec![0, 30, 59],
            measured_duration_ms: Some(2000),
            expected_duration_ms: 2000,
            tolerance_ms: 150,
        })
        .unwrap();
        job.render().unwrap();
        assert_eq!(job.state, MotionState::Rendered);
    }

    #[test]
    fn manim_pack_is_refused_not_silently_fallback() {
        let mut job = MotionJob::new();
        // No hub pack routes to RemotionLaneB here: the hub's packs
        // are HTML-lane first, and Remotion rendering is entered
        // through remotion-skills (Lane B, gated), not this hub.
        let err = job.brief("math film", "manim").unwrap_err();
        assert_eq!(err.mcp_kind(), "unsupported");
        assert_eq!(job.state, MotionState::Start);
    }

    #[test]
    fn talking_head_pack_is_out_of_scope() {
        let mut job = MotionJob::new();
        assert!(job.brief("talking head", "talking-head").is_err());
    }

    #[test]
    fn unknown_pack_is_refused_not_guessed() {
        assert!(route_pack("not-a-pack").is_err());
    }

    #[test]
    fn wall_clock_scene_is_refused() {
        let mut scene = SceneSpec::new("s", 1000, 30).unwrap();
        scene.seekable = false;
        assert_eq!(scene.validate().unwrap_err().mcp_kind(), "unsupported");
    }

    #[test]
    fn render_time_fetch_is_refused() {
        let mut scene = SceneSpec::new("s", 1000, 30).unwrap();
        scene.fetches_at_render = true;
        assert_eq!(scene.validate().unwrap_err().mcp_kind(), "unsupported");
    }

    #[test]
    fn frame_check_needs_measurement() {
        let mut job = MotionJob::new();
        job.brief("b", "web-animation").unwrap();
        job.specify_scene(SceneSpec::new("s", 2000, 30).unwrap())
            .unwrap();
        let err = job
            .frame_check(FrameCheck {
                scene_name: "s".into(),
                sampled_frames: vec![0, 30, 59],
                measured_duration_ms: None,
                expected_duration_ms: 2000,
                tolerance_ms: 150,
            })
            .unwrap_err();
        assert_eq!(err.mcp_kind(), "not_measured");
    }
}
