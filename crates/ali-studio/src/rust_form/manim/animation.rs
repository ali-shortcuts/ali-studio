//! Animations: the `play(...)` steps of a scene. Each animation is a
//! pure function of its local progress — given a frame index, the state
//! is fully determined, which is the Lane A contract. Re-expressed shape
//! only; no Manim animation code is copied.
//!
//! An animation runs for `run_time_ms` at a frame rate, with a rate
//! function easing its local progress. `progress_at(frame)` returns the
//! eased alpha in [0, 1]; `state_at` turns that alpha into the visible
//! effect for the animations whose effect is numeric (Create draws a
//! proportion of the outline, Fade scales opacity, Transform lerps
//! between two mobjects, Rotate turns by an angle).

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use crate::rust_form::manim::mobject::Mobject;
use crate::rust_form::manim::rate::RateFn;
use crate::rust_form::manim::{Fps, Ms};

/// Which animation this is. The `target` fields carry the data the
/// animation needs; anything that needs a live Python callable
/// (`UpdateFromFunc`, custom updaters) is represented by
/// `ValueTracker`-driven `Transform` instead — a callable cannot be
/// serialised into a plan, so it is not modelled here.
#[derive(Debug, Clone, PartialEq)]
pub enum AnimationKind {
    /// Draw the outline progressively (0 → full at alpha = 1).
    Create,
    /// Morph `from` into `to` (same kind required; see `Mobject::lerp`).
    Transform { from: Mobject, to: Mobject },
    /// Fade in from opacity 0.
    FadeIn,
    /// Fade out to opacity 0.
    FadeOut,
    /// Draw text/border progressively, like `Create` for text.
    Write,
    /// Grow from a point (scale 0 → 1 around `centre`).
    GrowFromPoint,
    /// Grow from the object's own centre.
    GrowFromCenter,
    /// Briefly scale up and back (Manim's `Indicate`).
    Indicate,
    /// Flashing outline rings (Manim's `Flash`).
    Flash,
    /// Rotate by `angle_rad` around the object's centre.
    Rotate { angle_rad: f64 },
    /// Move along a polyline path of points.
    MoveAlongPath { path: Vec<crate::rust_form::manim::mobject::Point> },
    /// Play several animations at once.
    AnimationGroup { children: Vec<Animation> },
    /// Play several animations one after another.
    Succession { children: Vec<Animation> },
    /// Like `AnimationGroup`, but children start staggered by `lag_ratio`
    /// of each child's run time.
    LaggedStart { children: Vec<Animation>, lag_ratio: f64 },
}

/// One animation step in a scene.
#[derive(Debug, Clone, PartialEq)]
pub struct Animation {
    pub kind: AnimationKind,
    /// Duration in milliseconds (Manim's `run_time`, default 1000 ms).
    pub run_time_ms: Ms,
    /// Easing applied to local progress (Manim default: `smooth`).
    pub rate: RateFn,
    /// Which mobjects this animation acts on, by index into the scene's
    /// mobject list. Empty for group kinds (children carry their own).
    pub targets: Vec<usize>,
}

impl Animation {
    pub fn new(kind: AnimationKind, run_time_ms: Ms) -> Result<Self> {
        Self::with_rate(kind, run_time_ms, RateFn::Smooth)
    }

    pub fn with_rate(kind: AnimationKind, run_time_ms: Ms, rate: RateFn) -> Result<Self> {
        if run_time_ms == 0 {
            return Err(DriverError::Input("run_time_ms must be > 0".into()));
        }
        match &kind {
            AnimationKind::LaggedStart { lag_ratio, children } => {
                if !(0.0..=1.0).contains(lag_ratio) {
                    return Err(DriverError::Input(format!(
                        "lag_ratio {lag_ratio} out of 0..=1"
                    )));
                }
                if children.is_empty() {
                    return Err(DriverError::Input("LaggedStart needs children".into()));
                }
            }
            AnimationKind::AnimationGroup { children }
            | AnimationKind::Succession { children } => {
                if children.is_empty() {
                    return Err(DriverError::Input("group animation needs children".into()));
                }
            }
            AnimationKind::MoveAlongPath { path } => {
                if path.len() < 2 {
                    return Err(DriverError::Input(
                        "MoveAlongPath needs at least 2 points".into(),
                    ));
                }
            }
            _ => {}
        }
        Ok(Self { kind, run_time_ms, rate, targets: Vec::new() })
    }

    pub fn with_targets(mut self, targets: Vec<usize>) -> Self {
        self.targets = targets;
        self
    }

    /// Whole frames this animation occupies at `fps`.
    pub fn frames(&self, fps: Fps) -> u64 {
        fps.frames_in(self.run_time_ms)
    }

    /// Eased local progress at `frame` (0-based) within this animation.
    /// Before the first frame: 0. After the last frame: 1.
    pub fn progress_at(&self, frame: u64, fps: Fps) -> f64 {
        let total = self.frames(fps);
        if total == 0 {
            return 1.0;
        }
        let local = (frame as f64) / (total as f64);
        self.rate.apply(local.clamp(0.0, 1.0))
    }

    /// The visible state of a single-target numeric effect at `frame`.
    /// Returns `(draw_proportion, opacity, rotation_rad)` — the three
    /// numbers Lane A needs to draw one frame of this animation.
    /// Group kinds delegate to their first child (a group is expanded
    /// into its children by the scene timeline, not drawn as one).
    pub fn frame_state(&self, frame: u64, fps: Fps) -> (f64, f64, f64) {
        let a = self.progress_at(frame, fps);
        match &self.kind {
            AnimationKind::Create | AnimationKind::Write => (a, 1.0, 0.0),
            AnimationKind::FadeIn => (1.0, a, 0.0),
            AnimationKind::FadeOut => (1.0, 1.0 - a, 0.0),
            AnimationKind::GrowFromPoint | AnimationKind::GrowFromCenter => (a, 1.0, 0.0),
            AnimationKind::Indicate => {
                // Scale pulse: 1 -> 1.2 -> 1; draw proportion stays full.
                let pulse = 1.0 + 0.2 * (std::f64::consts::PI * a).sin();
                (pulse, 1.0, 0.0)
            }
            AnimationKind::Flash => (a, 1.0 - a, 0.0),
            AnimationKind::Rotate { angle_rad } => (1.0, 1.0, angle_rad * a),
            AnimationKind::MoveAlongPath { .. } => (1.0, 1.0, 0.0),
            AnimationKind::Transform { .. } => (1.0, 1.0, 0.0),
            AnimationKind::AnimationGroup { children }
            | AnimationKind::Succession { children }
            | AnimationKind::LaggedStart { children, .. } => children
                .first()
                .map(|c| c.frame_state(frame, fps))
                .unwrap_or((1.0, 1.0, 0.0)),
        }
    }

    /// Validate the animation against a scene's mobject list: every
    /// target index must exist, and a Transform's endpoints must be
    /// renderable mobjects of the same kind.
    pub fn validate(&self, mobjects: &[Mobject]) -> Result<()> {
        for &i in &self.targets {
            if i >= mobjects.len() {
                return Err(DriverError::Input(format!(
                    "animation target index {i} out of range ({} mobjects)",
                    mobjects.len()
                )));
            }
        }
        match &self.kind {
            AnimationKind::Transform { from, to } => {
                from.renderable()?;
                to.renderable()?;
                // Same-kind check happens in Mobject::lerp at plan time;
                // here we only require both endpoints to exist as data.
                let _ = Mobject::lerp(from, to, 0.0)?;
            }
            AnimationKind::AnimationGroup { children }
            | AnimationKind::Succession { children }
            | AnimationKind::LaggedStart { children, .. } => {
                for c in children {
                    c.validate(mobjects)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rust_form::manim::mobject::MobjectKind;

    fn fps60() -> Fps {
        Fps::new(60).unwrap()
    }

    #[test]
    fn create_progress_is_eased_and_bounded() {
        let a = Animation::new(AnimationKind::Create, 1000).unwrap();
        assert_eq!(a.frames(fps60()), 60);
        assert_eq!(a.progress_at(0, fps60()), 0.0);
        assert!((a.progress_at(60, fps60()) - 1.0).abs() < 1e-9);
        let mid = a.progress_at(30, fps60());
        assert!((0.4..0.6).contains(&mid), "smooth midpoint {mid}");
    }

    #[test]
    fn linear_progress_is_exact() {
        let a = Animation::with_rate(AnimationKind::FadeIn, 1000, RateFn::Linear).unwrap();
        assert!((a.progress_at(15, fps60()) - 0.25).abs() < 1e-12);
    }

    #[test]
    fn zero_runtime_refused() {
        assert!(Animation::new(AnimationKind::Create, 0).is_err());
    }

    #[test]
    fn fade_frame_state() {
        let a = Animation::with_rate(AnimationKind::FadeOut, 1000, RateFn::Linear).unwrap();
        let (draw, opacity, _rot) = a.frame_state(30, fps60());
        assert_eq!(draw, 1.0);
        assert!((opacity - 0.5).abs() < 1e-12);
    }

    #[test]
    fn rotate_frame_state() {
        let a = Animation::with_rate(
            AnimationKind::Rotate { angle_rad: std::f64::consts::PI },
            1000,
            RateFn::Linear,
        )
        .unwrap();
        let (_, _, rot) = a.frame_state(30, fps60());
        assert!((rot - std::f64::consts::FRAC_PI_2).abs() < 1e-12);
    }

    #[test]
    fn group_needs_children() {
        assert!(Animation::new(AnimationKind::AnimationGroup { children: vec![] }, 1000).is_err());
    }

    #[test]
    fn lag_ratio_validated() {
        let child = Animation::new(AnimationKind::Create, 500).unwrap();
        assert!(Animation::new(
            AnimationKind::LaggedStart { children: vec![child.clone()], lag_ratio: 1.5 },
            1000
        )
        .is_err());
        assert!(Animation::new(
            AnimationKind::LaggedStart { children: vec![child], lag_ratio: 0.2 },
            1000
        )
        .is_ok());
    }

    #[test]
    fn target_index_out_of_range() {
        let m = Mobject::new(MobjectKind::Circle { radius: 1.0 }).unwrap();
        let a = Animation::new(AnimationKind::Create, 1000)
            .unwrap()
            .with_targets(vec![3]);
        assert!(a.validate(std::slice::from_ref(&m)).is_err());
    }

    #[test]
    fn transform_validates_endpoints() {
        let from = Mobject::new(MobjectKind::Circle { radius: 1.0 }).unwrap();
        let to = Mobject::new(MobjectKind::Square { side: 2.0 }).unwrap();
        let a = Animation::new(AnimationKind::Transform { from, to }, 1000).unwrap();
        // Different kinds cannot interpolate: honest Input error.
        assert!(a.validate(&[]).is_err());
    }
}
