//! The Rive job: brief → spec → frame check → render plan → deliver.
//!
//! Mirrors the review-gated job shape used by the other Rust-form
//! modules: a review bar of 8/10, at most 3 review rounds, and verify
//! only from caller-supplied measurements (missing → `NotMeasured`).
//! The render plan is data — the exact ffmpeg command Lane A would run
//! after a real renderer draws each frame — never executed here: there
//! is no Rive runtime in this VM and no GPU vector renderer.

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use crate::rust_form::rive::scene::SceneSpec;
use crate::rust_form::{AxisScore, ReviewGate};

/// Stages of a Rive render job.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RiveJobStage {
    Briefed,
    SpecLoaded,
    FrameChecked,
    RenderPlanned,
    Delivered,
}

/// A Lane A render plan for one Rive scene: which frames, at what rate,
/// and the ffmpeg command that would mux the drawn frames — as data.
#[derive(Debug, Clone, PartialEq)]
pub struct RenderPlan {
    pub scene: SceneSpec,
    pub frame_count: u64,
    pub duration_ms: u64,
    /// Frames per second of the output video.
    pub fps: u32,
    /// The ffmpeg command that muxes frame images into the MP4, as data.
    /// Never executed by this module.
    pub ffmpeg_command: String,
    /// Target loudness of the finished clip, LUFS (Ali Studio default).
    pub loudness_lufs: f32,
}

impl RenderPlan {
    pub fn for_scene(scene: &SceneSpec) -> Self {
        let frame_count = scene.frame_count();
        let fps = scene.fps.0;
        let duration_ms = scene.range.duration_ms();
        let ffmpeg_command = format!(
            "ffmpeg -framerate {fps} -i frame_%04d.png -c:v libx264 -pix_fmt yuv420p \
             -r {fps} -c:a aac -b:a 128k -shortest out.mp4"
        );
        Self {
            scene: scene.clone(),
            frame_count,
            duration_ms,
            fps,
            ffmpeg_command,
            loudness_lufs: -14.0,
        }
    }
}

/// One Rive render job.
#[derive(Debug, Clone)]
pub struct RiveJob {
    pub stage: RiveJobStage,
    pub scene: Option<SceneSpec>,
    pub plan: Option<RenderPlan>,
    pub review: ReviewGate,
    /// Caller-supplied measured output duration, ms. None = unmeasured.
    pub measured_duration_ms: Option<u64>,
}

impl RiveJob {
    pub fn new() -> Self {
        Self {
            stage: RiveJobStage::Briefed,
            scene: None,
            plan: None,
            review: ReviewGate::default(),
            measured_duration_ms: None,
        }
    }

    pub fn load_spec(&mut self, scene: SceneSpec) -> Result<()> {
        if self.stage != RiveJobStage::Briefed {
            return Err(DriverError::Input(format!(
                "load_spec needs stage Briefed, now {:?}",
                self.stage
            )));
        }
        self.scene = Some(scene);
        self.stage = RiveJobStage::SpecLoaded;
        Ok(())
    }

    /// Frame check: the caller reports how many frames were actually
    /// drawn and whether they differ. A check with no measurement is
    /// `NotMeasured`, never passed.
    pub fn frame_check(&mut self, frames_drawn: Option<u64>, frames_differ: bool) -> Result<()> {
        if self.stage != RiveJobStage::SpecLoaded {
            return Err(DriverError::Input(format!(
                "frame_check needs stage SpecLoaded, now {:?}",
                self.stage
            )));
        }
        let expected = self
            .scene
            .as_ref()
            .ok_or_else(|| DriverError::Input("no scene loaded".into()))?
            .frame_count();
        match frames_drawn {
            None => {
                return Err(DriverError::NotMeasured(
                    "frame check needs a measured frame count".into(),
                ))
            }
            Some(drawn) if drawn != expected => {
                return Err(DriverError::Input(format!(
                    "frame check: drew {drawn} frames, expected {expected}"
                )))
            }
            _ => {}
        }
        if !frames_differ {
            return Err(DriverError::Input(
                "frame check: frames do not differ; the scene is static or seek failed".into(),
            ));
        }
        self.stage = RiveJobStage::FrameChecked;
        Ok(())
    }

    pub fn plan_render(&mut self) -> Result<RenderPlan> {
        if self.stage != RiveJobStage::FrameChecked {
            return Err(DriverError::Input(format!(
                "plan_render needs stage FrameChecked, now {:?}",
                self.stage
            )));
        }
        let scene = self
            .scene
            .as_ref()
            .ok_or_else(|| DriverError::Input("no scene loaded".into()))?;
        let plan = RenderPlan::for_scene(scene);
        self.plan = Some(plan.clone());
        self.stage = RiveJobStage::RenderPlanned;
        Ok(plan)
    }

    /// Score one review round on the shared gate (bar 8, max 3
    /// rounds). DEDUP (Agent AD, round 11): the work dir's own
    /// single-score `ReviewGate` was dropped for the crate's shared
    /// `rust_form::ReviewGate`. A score of 0 is recorded as axis 1
    /// (round-9 precedent); a 4th round is refused `Unsupported` by
    /// the shared gate and is mapped back to `Cancelled` here.
    fn review_round(&mut self, score: u8) -> Result<bool> {
        let axis = AxisScore::new("overall", score.max(1))?;
        match self.review.record_round(vec![axis]) {
            Ok(p) => Ok(p),
            Err(e) if e.mcp_kind() == "unsupported" => Err(DriverError::Cancelled),
            Err(e) => Err(e),
        }
    }

    /// Deliver after a passing review. `measured_duration_ms` must be
    /// supplied by the caller; the plan is verified against it (±150 ms,
    /// the same tolerance Ali Studio uses for multi-clip verify).
    pub fn deliver(&mut self, review_score: u8, measured_duration_ms: Option<u64>) -> Result<()> {
        if self.stage != RiveJobStage::RenderPlanned {
            return Err(DriverError::Input(format!(
                "deliver needs stage RenderPlanned, now {:?}",
                self.stage
            )));
        }
        if !self.review_round(review_score)? {
            return Err(DriverError::Input(format!(
                "review score {review_score} below bar {}",
                self.review.bar
            )));
        }
        let expected = self
            .plan
            .as_ref()
            .ok_or_else(|| DriverError::Input("no render plan".into()))?
            .duration_ms;
        match measured_duration_ms {
            None => {
                return Err(DriverError::NotMeasured(
                    "deliver needs a measured output duration".into(),
                ))
            }
            Some(measured) => {
                let diff = measured.abs_diff(expected);
                if diff > 150 {
                    return Err(DriverError::Input(format!(
                        "deliver: measured {measured} ms, expected {expected} ms (diff {diff} ms > 150 ms)"
                    )));
                }
                self.measured_duration_ms = Some(measured);
            }
        }
        self.stage = RiveJobStage::Delivered;
        Ok(())
    }

    /// GPU vector rendering is not available here: no Rive runtime, no
    /// GPU. Refused, honestly.
    pub fn render_now() -> Result<()> {
        Err(DriverError::Unsupported(
            "GPU vector rendering needs the Rive runtime and a GPU; \
             this form only produces the render plan"
                .into(),
        ))
    }
}

impl Default for RiveJob {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rust_form::TimeRangeMs;
    use crate::rust_form::rive::{Fps};

    fn spec() -> SceneSpec {
        SceneSpec::new(
            "Main",
            "SM",
            TimeRangeMs::new(0, 2000).unwrap(),
            Fps::new(30).unwrap(),
            640,
            360,
        )
        .unwrap()
    }

    #[test]
    fn full_job_flow_delivers() {
        let mut job = RiveJob::new();
        let s = spec();
        job.load_spec(s.clone()).unwrap();
        job.frame_check(Some(s.frame_count()), true).unwrap();
        let plan = job.plan_render().unwrap();
        assert_eq!(plan.frame_count, s.frame_count());
        assert!(plan.ffmpeg_command.contains("libx264"));
        job.deliver(9, Some(2000)).unwrap();
        assert_eq!(job.stage, RiveJobStage::Delivered);
    }

    #[test]
    fn frame_check_without_measurement_is_not_measured() {
        let mut job = RiveJob::new();
        job.load_spec(spec()).unwrap();
        assert!(matches!(
            job.frame_check(None, true),
            Err(DriverError::NotMeasured(_))
        ));
    }

    #[test]
    fn frame_check_wrong_count_refused() {
        let mut job = RiveJob::new();
        job.load_spec(spec()).unwrap();
        assert!(job.frame_check(Some(3), true).is_err());
    }

    #[test]
    fn static_frames_refused() {
        let mut job = RiveJob::new();
        let s = spec();
        job.load_spec(s.clone()).unwrap();
        assert!(job.frame_check(Some(s.frame_count()), false).is_err());
    }

    #[test]
    fn review_below_bar_blocks_delivery() {
        let mut job = RiveJob::new();
        job.load_spec(spec()).unwrap();
        let s = spec();
        job.frame_check(Some(s.frame_count()), true).unwrap();
        job.plan_render().unwrap();
        assert!(job.deliver(5, Some(2000)).is_err());
        assert_eq!(job.stage, RiveJobStage::RenderPlanned);
    }

    #[test]
    fn three_failed_reviews_exhaust_rounds() {
        // Shared gate (round-11 dedup): 3 failed rounds record
        // Ok(false); a 4th round is refused Unsupported, mapped to
        // Cancelled by RiveJob::review_round. Exercised here through
        // the shared gate directly.
        let mut gate = ReviewGate::default();
        for score in [5u8, 6, 7] {
            let axis = AxisScore::new("overall", score).unwrap();
            assert!(!gate.record_round(vec![axis]).unwrap());
        }
        let axis = AxisScore::new("overall", 9).unwrap();
        assert_eq!(
            gate.record_round(vec![axis]).unwrap_err().mcp_kind(),
            "unsupported"
        );
    }

    #[test]
    fn deliver_without_measurement_is_not_measured() {
        let mut job = RiveJob::new();
        job.load_spec(spec()).unwrap();
        let s = spec();
        job.frame_check(Some(s.frame_count()), true).unwrap();
        job.plan_render().unwrap();
        assert!(matches!(
            job.deliver(9, None),
            Err(DriverError::NotMeasured(_))
        ));
    }

    #[test]
    fn render_now_is_unsupported() {
        assert!(RiveJob::render_now().is_err());
    }

    #[test]
    fn out_of_order_stage_refused() {
        let mut job = RiveJob::new();
        assert!(job.plan_render().is_err());
        assert!(job.deliver(9, Some(2000)).is_err());
    }
}
