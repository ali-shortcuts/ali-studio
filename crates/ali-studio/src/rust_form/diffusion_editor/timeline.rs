//! Time formats, sequences, transitions, and the structural `check`.
//!
//! Diffusion Studio time inputs are seconds (`1.5`), frames at the
//! project rate (`"45f"`), or a clock string (`"1:30"`, `"00:01:30"`).
//! Transitions live on the outgoing clip, centered on the cut, default
//! `dissolve` 1 s. `check` is structural only: it finds spans where
//! nothing is scheduled (likely black frames), children that never become
//! visible, zero-duration nodes, and failed sources — it never renders.

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use crate::rust_form::diffusion_editor::project::{Element, Scene};
use crate::rust_form::diffusion_editor::Outcome;

/// A time value in one of the three accepted spellings.
#[derive(Debug, Clone, PartialEq)]
pub enum TimeSpec {
    Seconds(f64),
    Frames(u64),
    Clock(String),
}

/// Parse a time spec to seconds at the given frame rate.
///
/// Accepts `1.5`, `"45f"`, `"1:30"`, `"00:01:30"`. Anything else is an
/// `Input` error — never guessed.
pub fn parse_time(spec: &TimeSpec, fps: f64) -> Result<f64> {
    match spec {
        TimeSpec::Seconds(s) => {
            if *s < 0.0 || !s.is_finite() {
                Err(DriverError::Input("time must be a finite non-negative number".into()))
            } else {
                Ok(*s)
            }
        }
        TimeSpec::Frames(f) => Ok(*f as f64 / fps),
        TimeSpec::Clock(c) => {
            let parts: Vec<&str> = c.split(':').collect();
            if parts.len() < 2 || parts.len() > 3 {
                return Err(DriverError::Input("clock time must be MM:SS or HH:MM:SS".into()));
            }
            let mut total = 0.0f64;
            for part in &parts {
                let v: f64 = part
                    .parse()
                    .map_err(|_| DriverError::Input("clock time must be numeric".into()))?;
                if v < 0.0 {
                    return Err(DriverError::Input("clock time must be non-negative".into()));
                }
                total = total * 60.0 + v;
            }
            Ok(total)
        }
    }
}

/// Transition types from the editor's transition inspector.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransitionType {
    /// Crossfade between the two clips (the default).
    Dissolve,
    SlideFromRight,
    SlideFromLeft,
    FadeToBlack,
    FadeToWhite,
}

/// A transition into the next clip, set on the outgoing clip and
/// rendered centered on the cut.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Transition {
    pub kind: TransitionType,
    /// Length in seconds, centered on the cut; default 1 s.
    pub duration_s: f64,
}

impl Transition {
    pub fn dissolve() -> Self {
        Transition {
            kind: TransitionType::Dissolve,
            duration_s: 1.0,
        }
    }

    /// Whether Ali Studio can render this transition today: `dissolve`
    /// maps to the crossfade Agent Y merged; fades map to ffmpeg `fade`;
    /// slides need a compositor Ali Studio does not have.
    pub fn renderable_in_ali_studio(&self) -> Result<&'static str> {
        match self.kind {
            TransitionType::Dissolve => Ok("crossfade (xfade + acrossfade)"),
            TransitionType::FadeToBlack | TransitionType::FadeToWhite => {
                Ok("fade to black/white (ffmpeg fade)")
            }
            TransitionType::SlideFromRight | TransitionType::SlideFromLeft => {
                Err(DriverError::Unsupported("slide transitions need a compositor".into()))
            }
        }
    }
}

impl Default for Transition {
    fn default() -> Self {
        Self::dissolve()
    }
}

/// One clip of a `<sequence>`: sequential placement with a transition
/// into the next clip.
#[derive(Debug, Clone, PartialEq)]
pub struct SequenceClip {
    pub src: String,
    pub start_s: f64,
    pub end_s: f64,
    pub transition: Option<Transition>,
}

/// A `<sequence>`: clips placed one after another on the timeline.
#[derive(Debug, Clone, PartialEq)]
pub struct Sequence {
    pub clips: Vec<SequenceClip>,
}

impl Sequence {
    pub fn new() -> Self {
        Sequence { clips: Vec::new() }
    }

    /// Total played duration: end of the last clip.
    pub fn duration_s(&self) -> f64 {
        self.clips.last().map(|c| c.end_s).unwrap_or(0.0)
    }

    /// Validate: clips must be ordered, non-overlapping, and each must
    /// have a positive duration; a transition may not be longer than
    /// either neighbour it joins.
    pub fn validate(&self) -> Outcome {
        let mut prev_end: Option<f64> = None;
        for (i, clip) in self.clips.iter().enumerate() {
            if clip.end_s <= clip.start_s {
                return Outcome::Input("sequence clip must have positive duration");
            }
            if let Some(pe) = prev_end {
                if clip.start_s < pe {
                    return Outcome::Input("sequence clips must not overlap");
                }
            }
            if let Some(t) = clip.transition {
                if t.duration_s <= 0.0 {
                    return Outcome::Input("transition duration must be positive");
                }
                if t.duration_s > clip.end_s - clip.start_s {
                    return Outcome::Input("transition longer than its outgoing clip");
                }
                if let Some(next) = self.clips.get(i + 1) {
                    if t.duration_s > next.end_s - next.start_s {
                        return Outcome::Input("transition longer than its incoming clip");
                    }
                }
            }
            prev_end = Some(clip.end_s);
        }
        Outcome::Ok
    }
}

/// One structural issue found by `check`.
#[derive(Debug, Clone, PartialEq)]
pub struct CheckIssue {
    pub kind: &'static str,
    pub start_s: f64,
    pub end_s: f64,
    pub detail: String,
}

/// Structural report for one scene (the `check` tool's output shape).
#[derive(Debug, Clone, PartialEq)]
pub struct CheckReport {
    pub scene_id: String,
    pub issues: Vec<CheckIssue>,
    pub node_count: usize,
    pub played_duration_s: f64,
}

/// Structural analysis of a scene — no rendering, no credits:
/// spans where no visual is scheduled (likely black frames), children
/// that never become visible, zero-duration nodes, failed sources.
pub fn check_scene(scene: &Scene) -> CheckReport {
    let mut issues = Vec::new();
    let (span_start, span_end) = scene.span_s();

    for el in &scene.elements {
        if el.duration_s() <= 0.0 {
            issues.push(CheckIssue {
                kind: "zero-duration",
                start_s: el.start_s,
                end_s: el.end_s,
                detail: format!("element {} has no duration", el.id),
            });
        }
        if el.source_failed {
            issues.push(CheckIssue {
                kind: "failed-source",
                start_s: el.start_s,
                end_s: el.end_s,
                detail: format!("element {} source failed to load", el.id),
            });
        }
        if el.hidden || el.opacity <= 0.0 {
            if el.kind_is_visual() {
                issues.push(CheckIssue {
                    kind: "never-visible",
                    start_s: el.start_s,
                    end_s: el.end_s,
                    detail: format!("element {} is hidden or fully transparent", el.id),
                });
            }
        }
    }

    // Black-frame gaps: spans inside the scene span where no visual draws.
    let mut covered: Vec<(f64, f64)> = scene
        .elements
        .iter()
        .filter(|e| e.draws_pixels())
        .map(|e| (e.start_s, e.end_s))
        .collect();
    covered.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    let mut cursor = span_start;
    for (s, e) in covered {
        if s > cursor {
            issues.push(CheckIssue {
                kind: "black-gap",
                start_s: cursor,
                end_s: s,
                detail: "no visual scheduled in this span".to_string(),
            });
        }
        if e > cursor {
            cursor = e;
        }
    }
    if cursor < span_end {
        issues.push(CheckIssue {
            kind: "black-gap",
            start_s: cursor,
            end_s: span_end,
            detail: "no visual scheduled in this span".to_string(),
        });
    }

    CheckReport {
        scene_id: scene.id.clone(),
        issues,
        node_count: scene.elements.len(),
        played_duration_s: span_end - span_start,
    }
}

impl Element {
    /// Whether this kind of element is meant to draw pixels (used by
    /// `check` to tell "never visible" from "audio, which never draws").
    pub fn kind_is_visual(&self) -> bool {
        use crate::rust_form::diffusion_editor::project::ElementKind::*;
        matches!(
            self.kind,
            Video | Image | Html | Text | Caption | Rect | Ellipse
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rust_form::diffusion_editor::project::{ElementKind, Scene};

    #[test]
    fn parse_seconds_frames_clock() {
        assert_eq!(parse_time(&TimeSpec::Seconds(1.5), 30.0), Ok(1.5));
        assert_eq!(parse_time(&TimeSpec::Frames(45), 30.0), Ok(1.5));
        assert_eq!(parse_time(&TimeSpec::Clock("1:30".into()), 30.0), Ok(90.0));
        assert_eq!(
            parse_time(&TimeSpec::Clock("00:01:30".into()), 30.0),
            Ok(90.0)
        );
        assert!(parse_time(&TimeSpec::Clock("1".into()), 30.0).is_err());
        assert!(parse_time(&TimeSpec::Seconds(-1.0), 30.0).is_err());
    }

    #[test]
    fn sequence_validate_and_duration() {
        let mut seq = Sequence::new();
        seq.clips.push(SequenceClip {
            src: "a.mp4".into(),
            start_s: 0.0,
            end_s: 12.0,
            transition: Some(Transition {
                kind: TransitionType::FadeToBlack,
                duration_s: 1.0,
            }),
        });
        seq.clips.push(SequenceClip {
            src: "b.mp4".into(),
            start_s: 12.0,
            end_s: 24.0,
            transition: None,
        });
        assert_eq!(seq.validate(), Outcome::Ok);
        assert_eq!(seq.duration_s(), 24.0);
        assert_eq!(
            seq.clips[0].transition.unwrap().renderable_in_ali_studio(),
            Ok("fade to black/white (ffmpeg fade)")
        );
    }

    #[test]
    fn sequence_rejects_overlap_and_long_transition() {
        let mut seq = Sequence::new();
        seq.clips.push(SequenceClip {
            src: "a.mp4".into(),
            start_s: 0.0,
            end_s: 12.0,
            transition: Some(Transition {
                kind: TransitionType::Dissolve,
                duration_s: 20.0,
            }),
        });
        assert_eq!(
            seq.validate(),
            Outcome::Input("transition longer than its outgoing clip")
        );
    }

    #[test]
    fn slide_transition_unsupported_in_ali_studio() {
        let t = Transition {
            kind: TransitionType::SlideFromRight,
            duration_s: 1.0,
        };
        assert_eq!(
            t.renderable_in_ali_studio(),
            Err(DriverError::Unsupported("slide transitions need a compositor".into()))
        );
    }

    #[test]
    fn check_finds_black_gap_and_never_visible() {
        let mut s = Scene::new("intro", "Intro", 1920, 1080);
        let mut v = Element::new("clip1", ElementKind::Video, 0.0, 4.0);
        v.width = 1920.0;
        v.height = 1080.0;
        s.elements.push(v);
        let mut v2 = Element::new("clip2", ElementKind::Video, 6.0, 10.0);
        v2.width = 1920.0;
        v2.height = 1080.0;
        s.elements.push(v2);
        let mut hidden = Element::new("gone", ElementKind::Text, 6.0, 10.0);
        hidden.hidden = true;
        s.elements.push(hidden);
        let report = check_scene(&s);
        assert!(report.issues.iter().any(|i| i.kind == "black-gap"
            && i.start_s == 4.0
            && i.end_s == 6.0));
        assert!(report.issues.iter().any(|i| i.kind == "never-visible"));
        assert_eq!(report.played_duration_s, 10.0);
    }

    #[test]
    fn check_flags_zero_duration_and_failed_source() {
        let mut s = Scene::new("x", "X", 1280, 720);
        let mut e = Element::new("bad", ElementKind::Video, 2.0, 2.0);
        e.source_failed = true;
        s.elements.push(e);
        let report = check_scene(&s);
        assert!(report.issues.iter().any(|i| i.kind == "zero-duration"));
        assert!(report.issues.iter().any(|i| i.kind == "failed-source"));
    }
}
