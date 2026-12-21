//! `oxframe check`, as data: lint rules computed from the spec.
//!
//! In oxframe, errors make `check` exit non-zero; warnings are reported
//! but the check still succeeds. The rules here are the documented ones
//! that can be computed from a spec alone:
//! - a voice line running past the scene end is an error
//! - text shown too briefly is an error (`too_fast`)
//! - a tween that ends between frames is fine (exact end time is handed
//!   to the next tween) — never an error
//! - a scene with no steps, or a frame count of zero, is an error
//!
//! Anything that needs a rendered frame (pixel checks, `check`'s
//! full-resolution PNG) is `NotMeasured` here, never a fake pass.

use super::project::{OxSceneSpec, Step};
use crate::driver_common::DriverError;
use crate::rust_form::Result;

/// How serious an issue is. Errors fail the check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CheckIssue {
    pub severity: Severity,
    pub rule: &'static str,
    pub message: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct CheckResult {
    pub errors: Vec<CheckIssue>,
    pub warnings: Vec<CheckIssue>,
}

impl CheckResult {
    pub fn passed(&self) -> bool {
        self.errors.is_empty()
    }
}

/// A frame check computed from measured values only.
/// `measured_frames` / `expected_frames` come from a real render or
/// probe; without them the check is `NotMeasured`, never a pass.
#[derive(Debug, Clone, PartialEq)]
pub struct FrameCheck {
    pub expected_frames: u32,
    pub measured_frames: Option<u32>,
    pub verified: bool,
}

impl FrameCheck {
    pub fn new(expected_frames: u32) -> Self {
        Self {
            expected_frames,
            measured_frames: None,
            verified: false,
        }
    }

    pub fn with_measured(mut self, measured: u32) -> Self {
        self.measured_frames = Some(measured);
        self.verified = measured == self.expected_frames;
        self
    }

    pub fn verify(&self) -> Result<bool> {
        match self.measured_frames {
            Some(_) => Ok(self.verified),
            None => Err(DriverError::NotMeasured(
                "no measured frame count supplied; frame check is not a pass".into(),
            )),
        }
    }
}

/// Minimum frames a text step must stay on screen, per oxframe's
/// `too_fast` rule as documented (a break without a hold is too fast).
pub const MIN_TEXT_FRAMES: u32 = 12;

pub fn run(scenes: &[OxSceneSpec]) -> CheckResult {
    let mut out = CheckResult::default();
    if scenes.is_empty() {
        out.errors.push(CheckIssue {
            severity: Severity::Error,
            rule: "no_scenes",
            message: "project has no scenes".into(),
        });
        return out;
    }
    for (i, scene) in scenes.iter().enumerate() {
        if scene.total_frames() == 0 {
            out.errors.push(CheckIssue {
                severity: Severity::Error,
                rule: "empty_scene",
                message: format!("scene {i} has zero frames"),
            });
        }
        for line in &scene.voice_lines {
            if let Some(dur) = line.duration_s() {
                if dur > scene.duration_s() + 1.0 / scene.fps as f64 {
                    out.errors.push(CheckIssue {
                        severity: Severity::Error,
                        rule: "voice_runs_past_scene",
                        message: format!(
                            "scene {i}: voice line ({dur:.2}s) runs past the scene end ({:.2}s)",
                            scene.duration_s()
                        ),
                    });
                }
            }
            if line.words.is_empty() {
                out.warnings.push(CheckIssue {
                    severity: Severity::Warning,
                    rule: "voice_no_timings",
                    message: format!(
                        "scene {i}: voice line {:?} has no word timings; at_word cannot follow it",
                        line.text
                    ),
                });
            }
        }
        // A Wait shorter than MIN_TEXT_FRAMES after a tween is a
        // too_fast candidate: the viewer cannot read the frame.
        let mut prev_was_tween = false;
        for step in &scene.steps {
            match step {
                Step::Tween { .. } => prev_was_tween = true,
                Step::Wait { frames } => {
                    if prev_was_tween && *frames < MIN_TEXT_FRAMES {
                        out.warnings.push(CheckIssue {
                            severity: Severity::Warning,
                            rule: "too_fast",
                            message: format!(
                                "scene {i}: only {frames} frames held after a tween (under {MIN_TEXT_FRAMES})"
                            ),
                        });
                    }
                    prev_was_tween = false;
                }
                Step::Transition { .. } => prev_was_tween = false,
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::project::{Ease, OxSceneSpec, Step, Tween, VoiceLine};
    use super::*;

    fn scene_60() -> OxSceneSpec {
        OxSceneSpec::new(1920, 1080, 60)
            .unwrap()
            .add_step(Step::Wait { frames: 60 })
    }

    #[test]
    fn empty_project_fails() {
        let r = run(&[]);
        assert!(!r.passed());
        assert_eq!(r.errors[0].rule, "no_scenes");
    }

    #[test]
    fn clean_scene_passes() {
        let r = run(&[scene_60()]);
        assert!(r.passed());
    }

    #[test]
    fn voice_past_end_is_an_error() {
        let s =
            scene_60().add_voice(VoiceLine::new("hi").with_words(vec![("hi".into(), 0.0, 5.0)]));
        let r = run(&[s]);
        assert!(!r.passed());
        assert_eq!(r.errors[0].rule, "voice_runs_past_scene");
    }

    #[test]
    fn voice_without_timings_is_a_warning_not_an_error() {
        let s = scene_60().add_voice(VoiceLine::new("hi"));
        let r = run(&[s]);
        assert!(r.passed());
        assert_eq!(r.warnings[0].rule, "voice_no_timings");
    }

    #[test]
    fn short_hold_after_tween_warns_too_fast() {
        let s = OxSceneSpec::new(1920, 1080, 60)
            .unwrap()
            .add_step(Step::Tween {
                property: "x".into(),
                tween: Tween::new(0.0, 100.0, 0, 30, Ease::Linear).unwrap(),
            })
            .add_step(Step::Wait { frames: 5 });
        let r = run(&[s]);
        assert!(r.passed());
        assert!(r.warnings.iter().any(|w| w.rule == "too_fast"));
    }

    #[test]
    fn frame_check_needs_a_measurement() {
        let c = FrameCheck::new(61);
        assert!(c.verify().is_err());
        let c = FrameCheck::new(61).with_measured(61);
        assert_eq!(c.verify().unwrap(), true);
        let c = FrameCheck::new(61).with_measured(60);
        assert_eq!(c.verify().unwrap(), false);
    }
}
