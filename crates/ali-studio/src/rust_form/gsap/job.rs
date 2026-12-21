//! A GSAP-shaped motion job: brief → plan → scene → frame check →
//! render plan → delivered.
//!
//! The render step produces a *plan* (an ffmpeg command as data) for
//! Ali Studio's Lane A driver; this module executes nothing and never
//! calls the GSAP runtime (see `super::gsap_runtime`).

use super::scene::GsapSceneSpec;
use super::timeline::Timeline;
use crate::driver_common::DriverError;
use crate::rust_form::Result;

/// States of a motion job. Order is enforced: a step in the wrong state
/// is an `Input` error, never silently skipped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobState {
    Briefed,
    Planned,
    SceneBuilt,
    FrameChecked,
    RenderPlanned,
    Delivered,
}

/// A render plan: the exact ffmpeg command Ali Studio's Lane A driver
/// would run, as data. Nothing is executed here.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RenderPlan {
    pub out_path: String,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub frames: u32,
    pub duration_ms: u64,
    pub loudness_lufs: f64,
    /// ffmpeg command as data (frames -> MP4, yuv420p, +faststart).
    pub ffmpeg_cmd: String,
}

/// One GSAP-shaped motion job.
#[derive(Debug)]
pub struct GsapJob {
    pub brief: String,
    pub state: JobState,
    pub scene: Option<GsapSceneSpec>,
    pub frames_checked: u32,
}

impl GsapJob {
    pub fn new(brief: impl Into<String>) -> Self {
        GsapJob {
            brief: brief.into(),
            state: JobState::Briefed,
            scene: None,
            frames_checked: 0,
        }
    }

    fn require(&self, state: JobState, step: &str) -> Result<()> {
        if self.state != state {
            return Err(DriverError::Input(format!(
                "cannot {step} in state {:?} (needs {:?})",
                self.state, state
            )));
        }
        Ok(())
    }

    /// Accept a timeline as the plan. The brief must name the motion;
    /// the timeline is caller-supplied, never invented here.
    pub fn plan(&mut self, timeline: Timeline, fps: f64, width: u32, height: u32) -> Result<()> {
        self.require(JobState::Briefed, "plan")?;
        let scene = GsapSceneSpec::new(timeline, fps, width, height);
        scene.validate()?;
        self.scene = Some(scene);
        self.state = JobState::Planned;
        Ok(())
    }

    /// Build the scene (validate the Lane A contract again at build time).
    pub fn build_scene(&mut self) -> Result<()> {
        self.require(JobState::Planned, "build_scene")?;
        let scene = self
            .scene
            .as_ref()
            .ok_or_else(|| DriverError::NotMeasured("no scene planned".to_string()))?;
        scene.validate()?;
        self.state = JobState::SceneBuilt;
        Ok(())
    }

    /// Record a frame check: `frames` stills were inspected and matched
    /// the seek contract. Zero checked frames is `NotMeasured`.
    pub fn frame_check(&mut self, frames_checked: u32) -> Result<()> {
        self.require(JobState::SceneBuilt, "frame_check")?;
        if frames_checked == 0 {
            return Err(DriverError::NotMeasured(
                "frame check with 0 frames checked proves nothing".to_string(),
            ));
        }
        self.frames_checked = frames_checked;
        self.state = JobState::FrameChecked;
        Ok(())
    }

    /// Produce the render plan for Ali Studio's Lane A driver.
    pub fn render_plan(&mut self, out_path: impl Into<String>) -> Result<RenderPlan> {
        self.require(JobState::FrameChecked, "render_plan")?;
        let scene = self
            .scene
            .as_ref()
            .ok_or_else(|| DriverError::NotMeasured("no scene planned".to_string()))?;
        let frames = scene.total_frames();
        let duration_ms = scene.timeline.total_duration_ms() as u64;
        let out_path = out_path.into();
        let ffmpeg_cmd = format!(
            "ffmpeg -framerate {} -i frame_%04d.png -c:v libx264 -pix_fmt yuv420p \
             -movflags +faststart -r {} {}",
            scene.fps, scene.fps, out_path
        );
        let plan = RenderPlan {
            out_path,
            width: scene.width,
            height: scene.height,
            fps: scene.fps,
            frames,
            duration_ms,
            loudness_lufs: -14.0,
            ffmpeg_cmd,
        };
        self.state = JobState::RenderPlanned;
        Ok(plan)
    }

    /// Deliver. Only after a render plan exists.
    pub fn deliver(&mut self) -> Result<()> {
        self.require(JobState::RenderPlanned, "deliver")?;
        self.state = JobState::Delivered;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::ease::Ease;
    use super::super::timeline::Position;
    use super::super::tween::Tween;
    use super::*;

    fn timeline() -> Timeline {
        let mut tl = Timeline::new();
        tl.add(
            Tween::new("x", 0.0, 100.0, 1000.0, Ease::parse("power2.out").unwrap()).unwrap(),
            Position::At(0.0),
        )
        .unwrap();
        tl
    }

    #[test]
    fn happy_path() {
        let mut job = GsapJob::new("title card slides in");
        job.plan(timeline(), 30.0, 1920, 1080).unwrap();
        job.build_scene().unwrap();
        job.frame_check(3).unwrap();
        let plan = job.render_plan("out.mp4").unwrap();
        assert_eq!(plan.frames, 30);
        assert_eq!(plan.duration_ms, 1000);
        assert_eq!(plan.loudness_lufs, -14.0);
        assert!(plan.ffmpeg_cmd.contains("yuv420p"));
        assert!(plan.ffmpeg_cmd.contains("+faststart"));
        job.deliver().unwrap();
        assert_eq!(job.state, JobState::Delivered);
    }

    #[test]
    fn order_enforced() {
        let mut job = GsapJob::new("brief");
        assert!(job.build_scene().is_err());
        assert!(job.frame_check(1).is_err());
        assert!(job.render_plan("out.mp4").is_err());
        assert!(job.deliver().is_err());
    }

    #[test]
    fn zero_frame_check_is_not_measured() {
        let mut job = GsapJob::new("brief");
        job.plan(timeline(), 30.0, 1920, 1080).unwrap();
        job.build_scene().unwrap();
        assert!(job.frame_check(0).is_err());
    }

    #[test]
    fn gsap_runtime_refused() {
        assert!(super::super::gsap_runtime().is_err());
    }
}
