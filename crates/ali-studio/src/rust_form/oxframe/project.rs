//! The oxframe project shape: a deterministic, seekable scene.
//!
//! oxframe's core guarantee is determinism: the same code and `meta.json`
//! give byte-identical frames, because time advances by a fixed
//! `dt = 1/fps` and nothing reads a wall clock. A `Tween` here is a pure
//! function of the frame number, so any frame can be computed without
//! playing the scene — exactly the Lane A seek contract, in Rust code
//! instead of an HTML page.

use crate::driver_common::DriverError;
use crate::rust_form::Result;

/// Named eases, as oxframe documents them (`ease!` in `meta.json`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Ease {
    Linear,
    EaseIn,
    EaseOut,
    EaseInOut,
    BounceOut,
    ElasticOut,
}

impl Ease {
    /// Evaluate the easing at progress `t` in [0, 1]. Values are clamped;
    /// bounce/elastic are the standard textbook curves, not oxframe's code.
    pub fn at(&self, t: f64) -> f64 {
        let t = t.clamp(0.0, 1.0);
        match self {
            Ease::Linear => t,
            Ease::EaseIn => t * t,
            Ease::EaseOut => 1.0 - (1.0 - t) * (1.0 - t),
            Ease::EaseInOut => {
                if t < 0.5 {
                    2.0 * t * t
                } else {
                    1.0 - (-2.0 * t + 2.0).powi(2) / 2.0
                }
            }
            Ease::BounceOut => {
                let n = 7.5625;
                let d = 2.75;
                if t < 1.0 / d {
                    n * t * t
                } else if t < 2.0 / d {
                    n * (t - 1.5 / d) * (t - 1.5 / d) + 0.75
                } else if t < 2.5 / d {
                    n * (t - 2.25 / d) * (t - 2.25 / d) + 0.9375
                } else {
                    n * (t - 2.625 / d) * (t - 2.625 / d) + 0.984375
                }
            }
            Ease::ElasticOut => {
                if t == 0.0 || t == 1.0 {
                    t
                } else {
                    2.0_f64.powf(-10.0 * t)
                        * ((t * 10.0 - 0.75) * (2.0 * std::f64::consts::PI / 3.0)).sin()
                        + 1.0
                }
            }
        }
    }
}

/// One tween: a value moving from `from` to `to` over a frame range.
/// Pure function of the frame — deterministic and seekable.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Tween {
    pub from: f64,
    pub to: f64,
    pub start_frame: u32,
    pub end_frame: u32,
    pub ease: Ease,
}

impl Tween {
    pub fn new(from: f64, to: f64, start_frame: u32, end_frame: u32, ease: Ease) -> Result<Self> {
        if end_frame <= start_frame {
            return Err(DriverError::Input(format!(
                "tween end_frame {end_frame} must be after start_frame {start_frame}"
            )));
        }
        Ok(Self {
            from,
            to,
            start_frame,
            end_frame,
            ease,
        })
    }

    /// Value at a frame. Before the range: `from`. After: `to`. Inside:
    /// eased interpolation. No state, no clock.
    pub fn value_at_frame(&self, frame: u32) -> f64 {
        if frame <= self.start_frame {
            return self.from;
        }
        if frame >= self.end_frame {
            return self.to;
        }
        let t = (frame - self.start_frame) as f64 / (self.end_frame - self.start_frame) as f64;
        self.from + (self.to - self.from) * self.ease.at(t)
    }

    pub fn duration_frames(&self) -> u32 {
        self.end_frame - self.start_frame
    }
}

/// One step in a scene: a tween, a wait, or a transition.
/// Mirrors oxframe's `all` / `sequence` / `wait_for` flow combinators
/// as data, in timeline order.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Step {
    /// Animate a named property.
    Tween { property: String, tween: Tween },
    /// Hold still for N frames.
    Wait { frames: u32 },
    /// A transition into the next scene (name only; the effect is not
    /// executed here).
    Transition { name: String, frames: u32 },
}

impl Step {
    pub fn frames(&self) -> u32 {
        match self {
            Step::Tween { tween, .. } => tween.duration_frames(),
            Step::Wait { frames } => *frames,
            Step::Transition { frames, .. } => *frames,
        }
    }
}

/// A voice line, as oxframe documents it: text plus word timings.
/// oxframe calls no speech service; timings must be supplied by the
/// caller (a TTS provider, a recording's word file, or an estimate
/// explicitly labelled as one — never invented here).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct VoiceLine {
    pub text: String,
    /// (word, start_s, end_s). Empty means: no timings supplied.
    pub words: Vec<(String, f64, f64)>,
}

impl VoiceLine {
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            words: Vec::new(),
        }
    }

    pub fn with_words(mut self, words: Vec<(String, f64, f64)>) -> Self {
        self.words = words;
        self
    }

    /// Duration in seconds from the last word's end, if timings exist.
    pub fn duration_s(&self) -> Option<f64> {
        self.words.last().map(|(_, _, end)| *end)
    }
}

/// The scene spec: size, fps, steps, optional voice lines, and the
/// `meta.json` tunables as caller-supplied key/value defaults.
/// Code supplies defaults; `meta.json` (not modelled here) is the
/// source of truth and wins on first run.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct OxSceneSpec {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub steps: Vec<Step>,
    pub voice_lines: Vec<VoiceLine>,
    /// Tunable defaults, e.g. ("ease", "easeOut"). Sorted, like meta.json.
    pub tunables: Vec<(String, String)>,
}

impl OxSceneSpec {
    pub fn new(width: u32, height: u32, fps: u32) -> Result<Self> {
        if width == 0 || height == 0 {
            return Err(DriverError::Input("scene size must be non-zero".into()));
        }
        if fps == 0 || fps > 240 {
            return Err(DriverError::Input(format!(
                "fps {fps} out of range 1..=240"
            )));
        }
        Ok(Self {
            width,
            height,
            fps,
            steps: Vec::new(),
            voice_lines: Vec::new(),
            tunables: Vec::new(),
        })
    }

    pub fn add_step(mut self, step: Step) -> Self {
        self.steps.push(step);
        self
    }

    pub fn add_voice(mut self, line: VoiceLine) -> Self {
        self.voice_lines.push(line);
        self
    }

    /// Total frames of the scene: the sum of the step lengths.
    /// Positions are derived, never stored.
    pub fn total_frames(&self) -> u32 {
        self.steps.iter().map(Step::frames).sum()
    }

    pub fn duration_s(&self) -> f64 {
        self.total_frames() as f64 / self.fps as f64
    }

    /// A voice line that runs past the end of the scene is a check
    /// error in oxframe (`check` reports it); refuse the spec here
    /// instead of silently trimming it.
    pub fn validate(&self) -> Result<()> {
        for line in &self.voice_lines {
            if let Some(dur) = line.duration_s() {
                if dur > self.duration_s() + 1.0 / self.fps as f64 {
                    return Err(DriverError::Input(format!(
                        "voice line runs past the scene end ({dur:.2}s > {:.2}s)",
                        self.duration_s()
                    )));
                }
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectState {
    Idle,
    Briefed,
    Scripted,
    ScenesBuilt,
    Checked,
    Rendered,
    Delivered,
}

/// An oxframe project: brief → script → scenes → check → render → deliver.
/// Steps never run out of order; `check` must pass before `render`.
#[derive(Debug)]
pub struct OxframeProject {
    pub name: String,
    pub state: ProjectState,
    pub scenes: Vec<OxSceneSpec>,
    pub checked: bool,
}

impl OxframeProject {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            state: ProjectState::Idle,
            scenes: Vec::new(),
            checked: false,
        }
    }

    pub fn brief(mut self) -> Self {
        self.state = ProjectState::Briefed;
        self
    }

    pub fn script(mut self) -> Result<Self> {
        if self.state != ProjectState::Briefed {
            return Err(DriverError::Input("script needs a brief first".into()));
        }
        self.state = ProjectState::Scripted;
        Ok(self)
    }

    pub fn add_scene(mut self, scene: OxSceneSpec) -> Result<Self> {
        if self.state != ProjectState::Scripted && self.state != ProjectState::ScenesBuilt {
            return Err(DriverError::Input(
                "scenes are built after the script".into(),
            ));
        }
        scene.validate()?;
        self.scenes.push(scene);
        self.state = ProjectState::ScenesBuilt;
        Ok(self)
    }

    /// Run the check. Returns the issues; errors fail the check.
    /// Mirrors `oxframe check`: errors make it exit non-zero.
    pub fn check(&mut self) -> super::check::CheckResult {
        let result = super::check::run(&self.scenes);
        self.checked = result.errors.is_empty();
        if self.checked {
            self.state = ProjectState::Checked;
        }
        result
    }

    /// Render plan: frames → ffmpeg MP4. Refuses unless the check passed.
    /// This is a plan, not a render — the actual render needs the
    /// oxframe runtime (or the Lane A driver); it is not faked here.
    pub fn render_plan(&self) -> Result<super::export::ExportPlan> {
        if !self.checked {
            return Err(DriverError::Input(
                "render needs a passing check first".into(),
            ));
        }
        super::export::ExportPlan::from_scenes(&self.name, &self.scenes)
    }

    pub fn deliver(mut self) -> Result<Self> {
        if self.state != ProjectState::Rendered {
            return Err(DriverError::Input("deliver needs a render first".into()));
        }
        self.state = ProjectState::Delivered;
        Ok(self)
    }

    pub fn mark_rendered(mut self) -> Result<Self> {
        if self.state != ProjectState::Checked {
            return Err(DriverError::Input(
                "render needs a passing check first".into(),
            ));
        }
        self.state = ProjectState::Rendered;
        Ok(self)
    }

    pub fn total_frames(&self) -> u32 {
        self.scenes.iter().map(OxSceneSpec::total_frames).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec() -> OxSceneSpec {
        OxSceneSpec::new(1920, 1080, 60)
            .unwrap()
            .add_step(Step::Tween {
                property: "x".into(),
                tween: Tween::new(-300.0, 300.0, 0, 60, Ease::EaseOut).unwrap(),
            })
            .add_step(Step::Wait { frames: 30 })
    }

    #[test]
    fn tween_is_a_pure_function_of_frame() {
        let t = Tween::new(0.0, 100.0, 10, 20, Ease::Linear).unwrap();
        assert_eq!(t.value_at_frame(0), 0.0);
        assert_eq!(t.value_at_frame(10), 0.0);
        assert_eq!(t.value_at_frame(15), 50.0);
        assert_eq!(t.value_at_frame(20), 100.0);
        assert_eq!(t.value_at_frame(99), 100.0);
        // Same input, same output — deterministic, no clock.
        assert_eq!(t.value_at_frame(15), t.value_at_frame(15));
    }

    #[test]
    fn tween_bad_range_is_an_input_error() {
        assert!(Tween::new(0.0, 1.0, 20, 20, Ease::Linear).is_err());
    }

    #[test]
    fn scene_duration_is_derived() {
        let s = spec();
        assert_eq!(s.total_frames(), 90);
        assert!((s.duration_s() - 1.5).abs() < 1e-9);
    }

    #[test]
    fn voice_line_past_scene_end_is_refused() {
        let s = OxSceneSpec::new(1920, 1080, 60)
            .unwrap()
            .add_step(Step::Wait { frames: 60 })
            .add_voice(
                VoiceLine::new("hello world")
                    .with_words(vec![("hello".into(), 0.0, 0.5), ("world".into(), 0.5, 2.0)]),
            );
        assert!(s.validate().is_err());
    }

    #[test]
    fn state_order_is_enforced() {
        let p = OxframeProject::new("demo").brief();
        assert!(p.script().is_ok());
        let p = OxframeProject::new("demo");
        assert!(p.script().is_err());
    }

    #[test]
    fn render_plan_needs_a_passing_check() {
        let p = OxframeProject::new("demo")
            .brief()
            .script()
            .unwrap()
            .add_scene(spec())
            .unwrap();
        assert!(p.render_plan().is_err());
    }

    #[test]
    fn full_flow_reaches_checked() {
        let mut p = OxframeProject::new("demo")
            .brief()
            .script()
            .unwrap()
            .add_scene(spec())
            .unwrap();
        let r = p.check();
        assert!(r.errors.is_empty());
        assert_eq!(p.state, ProjectState::Checked);
        assert!(p.render_plan().is_ok());
    }
}
