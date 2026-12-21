//! The scene: Manim's `Scene` with a `construct()` sequence.
//!
//! Workflow shape, re-expressed:
//! 1. `add` mobjects to the scene (validated, and checked renderable).
//! 2. `play` animations and `wait` pauses, in order — the timeline.
//! 3. `review` (bar 8/10, max 3 rounds, as in other Ali Studio shapes).
//! 4. `render_plan` — a Lane A plan: total frames, per-animation frame
//!    ranges, and the exact ffmpeg command as data. Nothing here renders
//!    pixels; the plan is what Lane A executes.
//!
//! A scene is a pure function of frame: `frame_state(frame)` returns the
//! eased state of every animation active at that frame, so a renderer can
//! seek to any frame without playing the scene forward.

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use crate::rust_form::manim::animation::Animation;
use crate::rust_form::manim::config::RenderConfig;
use crate::rust_form::manim::mobject::Mobject;
use crate::rust_form::manim::{Fps, Ms};
use crate::rust_form::{AxisScore, ReviewGate};

/// Where a scene is in its lifecycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SceneStage {
    Empty,
    Constructed,
    Reviewed,
    Planned,
    Delivered,
}

/// One step of the constructed timeline.
#[derive(Debug, Clone, PartialEq)]
pub enum SceneStep {
    /// Play one animation (Manim's `self.play(...)`).
    Play(Animation),
    /// Hold the current frame for `duration_ms` (Manim's `self.wait(...)`).
    Wait(Ms),
}

/// A Manim scene as data.
#[derive(Debug, Clone)]
pub struct ManimScene {
    pub name: String,
    pub mobjects: Vec<Mobject>,
    pub steps: Vec<SceneStep>,
    pub config: RenderConfig,
    pub stage: SceneStage,
    pub gate: ReviewGate,
}

impl ManimScene {
    pub fn new(name: impl Into<String>) -> Result<Self> {
        let name = name.into();
        if name.trim().is_empty() {
            return Err(DriverError::Input("scene name is empty".into()));
        }
        Ok(Self {
            name,
            mobjects: Vec::new(),
            steps: Vec::new(),
            config: RenderConfig::default(),
            stage: SceneStage::Empty,
            gate: ReviewGate::default(),
        })
    }

    pub fn with_config(mut self, config: RenderConfig) -> Result<Self> {
        config.validate()?;
        self.config = config;
        Ok(self)
    }

    /// Add a mobject (Manim's `self.add(...)`). LaTeX and 3-D mobjects
    /// are refused here, at construction, not at render time.
    pub fn add(&mut self, mobject: Mobject) -> Result<usize> {
        if self.stage != SceneStage::Empty {
            return Err(DriverError::Input(
                "cannot add mobjects after construction finished".into(),
            ));
        }
        mobject.validate()?;
        mobject.renderable()?;
        self.mobjects.push(mobject);
        Ok(self.mobjects.len() - 1)
    }

    /// Append a `play` step (Manim's `self.play(...)`).
    pub fn play(&mut self, animation: Animation) -> Result<()> {
        if self.stage != SceneStage::Empty {
            return Err(DriverError::Input(
                "cannot play after construction finished".into(),
            ));
        }
        animation.validate(&self.mobjects)?;
        self.steps.push(SceneStep::Play(animation));
        Ok(())
    }

    /// Append a `wait` step (Manim's `self.wait(...)`).
    pub fn wait(&mut self, duration_ms: Ms) -> Result<()> {
        if self.stage != SceneStage::Empty {
            return Err(DriverError::Input(
                "cannot wait after construction finished".into(),
            ));
        }
        if duration_ms == 0 {
            return Err(DriverError::Input("wait duration must be > 0".into()));
        }
        self.steps.push(SceneStep::Wait(duration_ms));
        Ok(())
    }

    /// Finish construction (Manim's `construct()` returning). After this
    /// the timeline is frozen: no more adds, plays, or waits.
    pub fn finish_construct(&mut self) -> Result<()> {
        if self.steps.is_empty() {
            return Err(DriverError::Input(
                "scene has no steps; construct() played nothing".into(),
            ));
        }
        self.stage = SceneStage::Constructed;
        Ok(())
    }

    /// Total duration of the timeline in milliseconds.
    pub fn duration_ms(&self) -> Ms {
        self.steps
            .iter()
            .map(|s| match s {
                SceneStep::Play(a) => a.run_time_ms,
                SceneStep::Wait(ms) => *ms,
            })
            .sum()
    }

    /// Frame rate from the render config.
    pub fn fps(&self) -> Fps {
        self.config.quality.dimensions().2
    }

    /// Total frames the render will produce.
    pub fn total_frames(&self) -> u64 {
        self.fps().frames_in(self.duration_ms())
    }

    /// The eased state of every animation active at `frame`:
    /// `(step_index, draw_proportion, opacity, rotation_rad)`.
    /// A pure function of frame — seekable, no playback needed.
    pub fn frame_state(&self, frame: u64) -> Vec<(usize, f64, f64, f64)> {
        let fps = self.fps();
        let mut out = Vec::new();
        let mut cursor: u64 = 0;
        for (i, step) in self.steps.iter().enumerate() {
            match step {
                SceneStep::Play(a) => {
                    let n = a.frames(fps);
                    if frame >= cursor && frame < cursor + n {
                        let (d, o, r) = a.frame_state(frame - cursor, fps);
                        out.push((i, d, o, r));
                    }
                    cursor += n;
                }
                SceneStep::Wait(ms) => {
                    cursor += fps.frames_in(*ms);
                }
            }
        }
        out
    }

    /// Record one review round. On pass the scene becomes Reviewed.
    /// DEDUP (Agent AD, round 11): the work dir's single-score
    /// `ReviewGate` (bar f32, max 3 rounds) was dropped for the crate's
    /// shared `rust_form::ReviewGate` (bar 8, max 3 rounds, axis
    /// scores 1..=10). A score of 0 is recorded as axis 1 (round-9
    /// precedent); the 3rd failed round is `Cancelled` (the shared
    /// gate refuses a 4th round as `Unsupported`, mapped back to
    /// `Cancelled`, same precedent).
    pub fn review(&mut self, score: f32) -> Result<bool> {
        if self.stage != SceneStage::Constructed {
            return Err(DriverError::Input(
                "review needs a constructed scene".into(),
            ));
        }
        if !(0.0..=10.0).contains(&score) || !score.is_finite() {
            return Err(DriverError::Input(format!(
                "review score {score} out of 0..=10"
            )));
        }
        let axis = AxisScore::new("overall", score.round().clamp(1.0, 10.0) as u8)?;
        let passed = match self.gate.record_round(vec![axis]) {
            Ok(p) => p,
            Err(e) if e.mcp_kind() == "unsupported" => return Err(DriverError::Cancelled),
            Err(e) => return Err(e),
        };
        if passed {
            self.stage = SceneStage::Reviewed;
        } else if self.gate.rounds_used >= self.gate.max_rounds {
            return Err(DriverError::Cancelled);
        }
        Ok(passed)
    }

    /// Build the Lane A render plan. Needs a reviewed scene.
    pub fn render_plan(&mut self) -> Result<RenderPlan> {
        if self.stage != SceneStage::Reviewed {
            return Err(DriverError::Input(
                "render plan needs a reviewed scene (review bar 8/10)".into(),
            ));
        }
        self.config.validate()?;
        for m in &self.mobjects {
            m.renderable()?;
        }
        let (width, height, fps) = self.config.quality.dimensions();
        let frames = self.total_frames();
        let seconds = self.duration_ms() as f64 / 1000.0;
        let plan = RenderPlan {
            scene: self.name.clone(),
            width,
            height,
            fps: fps.0,
            frames,
            duration_ms: self.duration_ms(),
            // Lane A: one seekable HTML scene rendered frame by frame,
            // then muxed with ffmpeg. The command is data, never executed
            // by this module.
            ffmpeg_command: format!(
                "ffmpeg -framerate {fps} -i frame_%05d.png -c:v libx264 -pix_fmt yuv420p -r {fps} {scene}.mp4",
                fps = fps.0,
                scene = self.name
            ),
            loudness_lufs: self.config.loudness_lufs,
            _seconds: seconds,
        };
        self.stage = SceneStage::Planned;
        Ok(plan)
    }

    /// Mark the scene delivered, verifying only from a caller-supplied
    /// measurement. No measurement → `NotMeasured`, never a guessed pass.
    pub fn deliver(&mut self, measured_duration_ms: Option<Ms>) -> Result<()> {
        if self.stage != SceneStage::Planned {
            return Err(DriverError::Input(
                "deliver needs a render plan first".into(),
            ));
        }
        let measured = measured_duration_ms.ok_or_else(|| {
            DriverError::NotMeasured("no measured output duration supplied".into())
        })?;
        let expected = self.duration_ms();
        let diff = measured.abs_diff(expected);
        if diff > 150 {
            return Err(DriverError::NotMeasured(format!(
                "measured {measured} ms differs from planned {expected} ms by {diff} ms (> 150 ms tolerance)"
            )));
        }
        self.stage = SceneStage::Delivered;
        Ok(())
    }
}

/// A Lane A render plan for one scene: everything a renderer needs,
/// nothing it must guess.
#[derive(Debug, Clone, PartialEq)]
pub struct RenderPlan {
    pub scene: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub frames: u64,
    pub duration_ms: Ms,
    /// Exact ffmpeg mux command as data (never executed by this module).
    pub ffmpeg_command: String,
    pub loudness_lufs: f32,
    _seconds: f64,
}

impl RenderPlan {
    pub fn duration_s(&self) -> f64 {
        self._seconds
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rust_form::manim::animation::AnimationKind;
    use crate::rust_form::manim::mobject::MobjectKind;
    use crate::rust_form::manim::rate::RateFn;

    fn circle_scene() -> ManimScene {
        let mut s = ManimScene::new("SquareToCircle").unwrap();
        s.add(Mobject::new(MobjectKind::Square { side: 2.0 }).unwrap())
            .unwrap();
        s.add(Mobject::new(MobjectKind::Circle { radius: 1.0 }).unwrap())
            .unwrap();
        s
    }

    #[test]
    fn full_flow_delivers() {
        let mut s = circle_scene();
        s.play(Animation::new(AnimationKind::Create, 1000).unwrap())
            .unwrap();
        s.wait(500).unwrap();
        let from = Mobject::new(MobjectKind::Square { side: 2.0 }).unwrap();
        let to = Mobject::new(MobjectKind::Square { side: 3.0 }).unwrap();
        s.play(Animation::new(AnimationKind::Transform { from, to }, 1000).unwrap())
            .unwrap();
        assert_eq!(s.duration_ms(), 2500);
        assert_eq!(s.total_frames(), 150); // 60 fps
        s.finish_construct().unwrap();
        assert!(s.review(9.0).unwrap());
        let plan = s.render_plan().unwrap();
        assert_eq!(plan.width, 1920);
        assert_eq!(plan.height, 1080);
        assert_eq!(plan.fps, 60);
        assert_eq!(plan.frames, 150);
        assert!(plan.ffmpeg_command.contains("libx264"));
        s.deliver(Some(2500)).unwrap();
        assert_eq!(s.stage, SceneStage::Delivered);
    }

    #[test]
    fn tex_mobject_refused_at_add() {
        let mut s = ManimScene::new("TexScene").unwrap();
        let t = Mobject::new(MobjectKind::MathTex { source: "E=mc^2".into() }).unwrap();
        assert!(matches!(s.add(t), Err(DriverError::Unsupported(_))));
    }

    #[test]
    fn empty_scene_cannot_finish() {
        let mut s = ManimScene::new("Empty").unwrap();
        assert!(s.finish_construct().is_err());
    }

    #[test]
    fn render_needs_review() {
        let mut s = circle_scene();
        s.play(Animation::new(AnimationKind::Create, 1000).unwrap())
            .unwrap();
        s.finish_construct().unwrap();
        assert!(s.render_plan().is_err());
    }

    #[test]
    fn review_gate_max_three_rounds() {
        let mut s = circle_scene();
        s.play(Animation::new(AnimationKind::Create, 1000).unwrap())
            .unwrap();
        s.finish_construct().unwrap();
        assert!(!s.review(5.0).unwrap());
        assert!(!s.review(7.0).unwrap());
        assert!(s.review(4.0).is_err()); // 3rd round failed -> cancelled
    }

    #[test]
    fn frame_state_is_seekable() {
        let mut s = circle_scene();
        s.play(
            Animation::with_rate(AnimationKind::FadeIn, 1000, RateFn::Linear)
                .unwrap(),
        )
        .unwrap();
        s.wait(1000).unwrap();
        s.finish_construct().unwrap();
        // Frame 30 is halfway through the 60-frame fade.
        let st = s.frame_state(30);
        assert_eq!(st.len(), 1);
        assert!((st[0].2 - 0.5).abs() < 1e-12);
        // Frame 90 is inside the wait: no animation active.
        assert!(s.frame_state(90).is_empty());
        // Same frame twice gives the same state (pure function).
        assert_eq!(s.frame_state(30), s.frame_state(30));
    }

    #[test]
    fn deliver_needs_measurement() {
        let mut s = circle_scene();
        s.play(Animation::new(AnimationKind::Create, 1000).unwrap())
            .unwrap();
        s.finish_construct().unwrap();
        s.review(9.0).unwrap();
        s.render_plan().unwrap();
        assert!(matches!(
            s.deliver(None),
            Err(DriverError::NotMeasured(_))
        ));
        assert!(s.deliver(Some(5000)).is_err()); // outside tolerance
    }

    #[test]
    fn low_quality_preset_changes_frames() {
        let mut s = ManimScene::new("LowQ").unwrap();
        s.config = crate::rust_form::manim::config::RenderConfig {
            quality: crate::rust_form::manim::config::Quality::Low,
            ..Default::default()
        };
        s.add(Mobject::new(MobjectKind::Circle { radius: 1.0 }).unwrap())
            .unwrap();
        s.play(Animation::new(AnimationKind::Create, 1000).unwrap())
            .unwrap();
        assert_eq!(s.total_frames(), 15); // 15 fps
    }
}
