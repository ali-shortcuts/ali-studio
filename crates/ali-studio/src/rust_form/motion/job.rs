//! `MotionJob` — the project state machine that turns a brief into a
//! Lane A render plan, plus the honest refusals.
//!
//! Flow: brief -> scene built (one paused timeline, validated) -> frame
//! check (from caller-supplied measurements only) -> review gate
//! (bar 8/10, max 3 rounds) -> render plan -> deliver. The render plan is
//! DATA (seek times + an ffmpeg command string); nothing is executed here.
//!
//! Refused as `Unsupported`, never faked:
//! * Motion+ APIs: Cursor, Ticker, Transition editor, AI Kit, MotionScore,
//!   CSS spring generation, Motion UI source, the 450+ examples.
//! * Motion Studio (separate paid product).
//! * `transcribe()` — no speech model here.
//! * scroll / inView / gestures / wall-clock playback (see `scene`).
//! * Layout animations that depend on live layout measurement.

use super::controls::AnimationControls;
use super::scene::SceneSpec;
use super::timeline::Timeline;
use crate::driver_common::DriverError;
use crate::rust_form::{AxisScore, Result, ReviewGate};

/// Job stages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobStage {
    Idle,
    SceneBuilt,
    FrameChecked,
    Reviewed,
    RenderPlanned,
    Delivered,
}

/// A Lane A render plan: seek times + ffmpeg command as DATA.
/// Nothing here executes anything; the merge agent wires this to the real
/// headless-Chrome + ffmpeg driver.
#[derive(Debug, Clone)]
pub struct RenderPlan {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub duration_ms: f64,
    /// Frame count to screenshot.
    pub frames: u64,
    /// Seek time (seconds) per frame: `controls.time = frame / fps`.
    pub seek_times_s: Vec<f64>,
    /// Exact ffmpeg command as data (frames -> MP4), never executed here.
    pub ffmpeg_cmd: String,
}

/// One Motion scene job.
#[derive(Debug)]
pub struct MotionJob {
    pub brief: String,
    pub stage: JobStage,
    pub scene: Option<SceneSpec>,
    pub timeline: Option<Timeline>,
    pub review: ReviewGate,
    pub render_plan: Option<RenderPlan>,
    /// Frames actually screenshotted, from caller-supplied measurements.
    pub frames_checked: Option<u64>,
    /// Frames that differ from the reference run, from measurements only.
    pub frames_differing: Option<u64>,
}

impl MotionJob {
    pub fn new(brief: &str) -> Result<MotionJob> {
        if brief.trim().is_empty() {
            return Err(DriverError::Input("brief must not be empty".to_string()));
        }
        Ok(MotionJob {
            brief: brief.to_string(),
            stage: JobStage::Idle,
            scene: None,
            timeline: None,
            review: ReviewGate::new(8, 3).unwrap(),
            render_plan: None,
            frames_checked: None,
            frames_differing: None,
        })
    }

    /// Build the scene: one paused timeline + a validated SceneSpec.
    /// The scene must pass `SceneSpec::validate()` or the job refuses.
    pub fn build_scene(
        &mut self,
        scene: SceneSpec,
        timeline: Timeline,
    ) -> Result<()> {
        if self.stage != JobStage::Idle {
            return Err(DriverError::Input("scene can only be built from Idle".to_string()));
        }
        let problems = scene.validate();
        if !problems.is_empty() {
            return Err(DriverError::Input(format!("scene fails Lane A validation: {}", problems.join("; ")),
            ));
        }
        if (timeline.total_ms() - scene.duration_ms).abs() > 1.0 {
            return Err(DriverError::Input(
                "timeline duration must match the scene duration (±1 ms)".to_string(),
            ));
        }
        self.scene = Some(scene);
        self.timeline = Some(timeline);
        self.stage = JobStage::SceneBuilt;
        Ok(())
    }

    /// Frame check from caller-supplied measurements only. `frames_checked`
    /// is how many frames were screenshotted; `frames_differing` is how
    /// many differ from the reference run (determinism check). Missing
    /// measurements are `NotMeasured`, never guessed.
    pub fn frame_check(
        &mut self,
        frames_checked: u64,
        frames_differing: u64,
    ) -> Result<bool> {
        if self.stage != JobStage::SceneBuilt {
            return Err(DriverError::Input(
                "frame check needs a built scene".to_string(),
            ));
        }
        let scene = self.scene.as_ref().unwrap();
        if frames_checked != scene.frame_count() {
            return Err(DriverError::NotMeasured(format!(
                "frame check needs {} frames, got {}",
                scene.frame_count(),
                frames_checked
            )));
        }
        self.frames_checked = Some(frames_checked);
        self.frames_differing = Some(frames_differing);
        self.stage = JobStage::FrameChecked;
        Ok(frames_differing == 0)
    }

    /// Review round (bar 8/10, max 3). Needs a passed frame check first.
    ///
    /// The shared `rust_form::ReviewGate` stores the rounds; motion's own
    /// rule is preserved on top of it: a passing score rescues the job
    /// even after 3 failed rounds, and the 3rd failed round cancels it
    /// (`Cancelled`, as the work dir's gate did). A score of 0 is recorded
    /// as axis 1 (still below the bar of 8, so pass/fail is unchanged —
    /// the shared gate scores axes 1..=10).
    pub fn review(&mut self, score: u8) -> Result<bool> {
        if self.stage != JobStage::FrameChecked {
            return Err(DriverError::Input(
                "review needs a passed frame check".to_string(),
            ));
        }
        if self.frames_differing != Some(0) {
            return Err(DriverError::Input(
                "review needs a deterministic frame check (0 differing frames)"
                    .to_string(),
            ));
        }
        if score > 10 {
            return Err(DriverError::Input(
                "review score must be 0..=10".to_string(),
            ));
        }
        if score >= 8 {
            if self.review.rounds_used < self.review.max_rounds {
                let axis = AxisScore::new("review", score)?;
                let _ = self.review.record_round(vec![axis])?;
            }
            self.stage = JobStage::Reviewed;
            return Ok(true);
        }
        if self.review.rounds_used >= self.review.max_rounds {
            return Err(DriverError::Cancelled);
        }
        let axis = AxisScore::new("review", score.max(1))?;
        let passed = self.review.record_round(vec![axis])?;
        debug_assert!(!passed);
        if self.review.rounds_used >= self.review.max_rounds {
            return Err(DriverError::Cancelled);
        }
        Ok(false)
    }

    /// Build the render plan: one seek per frame, ffmpeg command as data.
    pub fn render_plan(&mut self) -> Result<&RenderPlan> {
        if self.stage != JobStage::Reviewed {
            return Err(DriverError::Input("render plan needs a passed review".to_string()));
        }
        let scene = self.scene.as_ref().unwrap();
        let frames = scene.frame_count();
        let seek_times_s: Vec<f64> = (0..frames).map(|f| scene.seek_s(f)).collect();
        let ffmpeg_cmd = format!(
            "ffmpeg -framerate {} -i frame_%04d.png -c:v libx264 -pix_fmt yuv420p -r {} -s {}x{} out.mp4",
            scene.fps, scene.fps, scene.width, scene.height
        );
        self.render_plan = Some(RenderPlan {
            width: scene.width,
            height: scene.height,
            fps: scene.fps,
            duration_ms: scene.duration_ms,
            frames,
            seek_times_s,
            ffmpeg_cmd,
        });
        self.stage = JobStage::RenderPlanned;
        Ok(self.render_plan.as_ref().unwrap())
    }

    /// Deliver: only from a render plan, and only if the plan's frame
    /// count matches the measured frame check.
    pub fn deliver(&mut self) -> Result<()> {
        if self.stage != JobStage::RenderPlanned {
            return Err(DriverError::Input("deliver needs a render plan".to_string()));
        }
        let plan = self.render_plan.as_ref().unwrap();
        if self.frames_checked != Some(plan.frames) {
            return Err(DriverError::NotMeasured(
                "deliver needs the measured frame count to match the plan".to_string(),
            ));
        }
        self.stage = JobStage::Delivered;
        Ok(())
    }

    /// Seek helper for a render driver: `controls.time = frame / fps`.
    /// Returns the seek time in seconds for frame `n`.
    pub fn seek_for_frame(&self, frame: u64) -> Result<f64> {
        let scene = self
            .scene
            .as_ref()
            .ok_or_else(|| DriverError::Input("no scene built yet".to_string()))?;
        if frame >= scene.frame_count() {
            return Err(DriverError::Input(format!(
                "frame {frame} is past the end ({} frames)",
                scene.frame_count()
            )));
        }
        Ok(scene.seek_s(frame))
    }

    /// Drive a controls handle to a frame (the Lane A seek contract).
    pub fn seek_controls(
        &self,
        controls: &mut AnimationControls,
        frame: u64,
    ) -> Result<()> {
        let t = self.seek_for_frame(frame)?;
        controls
            .set_time_s(t)
            .map_err(DriverError::Input)
    }
}

/// Motion+ (paid) and Motion Studio are refused, never bundled.
/// `name` is the Motion+ feature asked for.
pub fn motion_plus_api(name: &str) -> Result<()> {
    Err(DriverError::Unsupported(format!(
        "Motion+ feature `{name}` is paid and never bundled in Ali Studio \
         (Cursor / Ticker premium APIs, Transition editor, AI Kit, MotionScore, \
         CSS spring generation, Motion UI source, examples). Use the MIT core only."
    )))
}

/// Motion Studio is a separate paid product, not the MIT library.
pub fn motion_studio() -> Result<()> {
    Err(DriverError::Unsupported(
        "Motion Studio is a separate paid product, not part of the MIT core".to_string(),
    ))
}

/// `transcribe()` is Unsupported here: no speech model is installed.
pub fn transcribe() -> Result<()> {
    Err(DriverError::Unsupported(
        "transcribe needs a Whisper/WhisperX model; none is installed".to_string(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::ease::Ease;
    use super::super::timeline::{Keyframe, Segment, Transition};

    fn good_scene() -> SceneSpec {
        SceneSpec::new(
            1920,
            1080,
            30,
            2000.0,
            "const controls = timeline([[\"#box\", { x: [0, 100] }, { duration: 1 }]]); controls.pause(); controls.time = frame / 30;",
            &[],
        )
        .unwrap()
    }

    fn good_timeline() -> Timeline {
        let seg = Segment::new(
            "#box",
            "x",
            vec![Keyframe::new(0.0, 0.0), Keyframe::new(2000.0, 100.0)],
            Transition::Keyframes(Ease::EaseOut),
        )
        .unwrap();
        Timeline::new(vec![seg], &[], None).unwrap()
    }

    fn reviewed_job() -> MotionJob {
        let mut job = MotionJob::new("Badge slides in, then a spring scale").unwrap();
        job.build_scene(good_scene(), good_timeline()).unwrap();
        assert!(job.frame_check(60, 0).unwrap());
        assert!(job.review(9).unwrap());
        job
    }

    #[test]
    fn full_flow_delivers() {
        let mut job = reviewed_job();
        let plan = job.render_plan().unwrap();
        assert_eq!(plan.frames, 60);
        assert_eq!(plan.seek_times_s[0], 0.0);
        assert_eq!(plan.seek_times_s[30], 1.0);
        assert!(plan.ffmpeg_cmd.contains("libx264"));
        assert!(plan.ffmpeg_cmd.contains("1920x1080"));
        job.deliver().unwrap();
        assert_eq!(job.stage, JobStage::Delivered);
    }

    #[test]
    fn bad_scene_refuses_build() {
        let mut job = MotionJob::new("x").unwrap();
        let bad = SceneSpec::new(
            640,
            360,
            30,
            1000.0,
            "inView('#box', () => {}); controls.pause();",
            &[],
        )
        .unwrap();
        assert!(job.build_scene(bad, good_timeline()).is_err());
        assert_eq!(job.stage, JobStage::Idle);
    }

    #[test]
    fn duration_mismatch_refuses_build() {
        let mut job = MotionJob::new("x").unwrap();
        let short = Segment::new(
            "#box",
            "x",
            vec![Keyframe::new(0.0, 0.0), Keyframe::new(500.0, 100.0)],
            Transition::Keyframes(Ease::Linear),
        )
        .unwrap();
        let tl = Timeline::new(vec![short], &[], None).unwrap();
        assert!(job.build_scene(good_scene(), tl).is_err());
    }

    #[test]
    fn frame_check_needs_all_frames() {
        let mut job = MotionJob::new("x").unwrap();
        job.build_scene(good_scene(), good_timeline()).unwrap();
        assert!(job.frame_check(59, 0).is_err());
        assert_eq!(job.stage, JobStage::SceneBuilt);
    }

    #[test]
    fn differing_frames_block_review() {
        let mut job = MotionJob::new("x").unwrap();
        job.build_scene(good_scene(), good_timeline()).unwrap();
        assert!(!job.frame_check(60, 3).unwrap());
        assert!(job.review(9).is_err());
    }

    #[test]
    fn review_gate_three_strikes() {
        // The local gate is gone (shared rust_form::ReviewGate stores the
        // rounds); the job-level rule is tested instead: 3rd failure
        // cancels, and a later pass still rescues the job (motion's rule).
        let mut job = MotionJob::new("x").unwrap();
        job.build_scene(good_scene(), good_timeline()).unwrap();
        assert!(job.frame_check(60, 0).unwrap());
        assert!(!job.review(5).unwrap());
        assert!(!job.review(7).unwrap());
        assert_eq!(job.review(6).unwrap_err().mcp_kind(), "cancelled");
        assert!(job.review(9).unwrap(), "a pass still passes");
    }

    #[test]
    fn seek_controls_contract() {
        let job = reviewed_job();
        let mut controls = AnimationControls::new(2000.0).unwrap();
        job.seek_controls(&mut controls, 45).unwrap();
        assert_eq!(controls.time_s(), 1.5);
        assert!(job.seek_for_frame(60).is_err());
    }

    #[test]
    fn motion_plus_and_studio_refused() {
        for name in ["Cursor", "Ticker", "MotionScore", "AI Kit", "examples"] {
            let err = motion_plus_api(name).unwrap_err();
            assert_eq!(err.mcp_kind(), "unsupported");
        }
        assert_eq!(motion_studio().unwrap_err().mcp_kind(), "unsupported");
        assert_eq!(transcribe().unwrap_err().mcp_kind(), "unsupported");
    }
}
