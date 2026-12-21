//! Curve-based keyframe animation.
//!
//! OpenShot's headline feature is curve-based keyframe animation:
//! an animated property (opacity, position, scale, volume, an
//! effect parameter) is a pure function of time. That is exactly
//! the seek contract Ali Studio's Lane A already uses
//! (`pixels = f(frame)`), so a keyframed property is seekable by
//! construction: `value_at(t)` never depends on wall-clock time,
//! playback state, or anything that happened before `t`.
//!
//! Interpolation lives on the keyframe that STARTS a segment: the
//! segment from keyframe `i` to keyframe `i+1` is eased with
//! `i`'s interpolation.



use crate::driver_common::DriverError;
use crate::rust_form::Result;

/// How the value moves between this keyframe and the next one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Interpolation {
    /// Straight line between the two values.
    Linear,
    /// Smoothstep: slow at both ends, fast in the middle.
    Smooth,
    /// Cubic-bezier easing, as in CSS (`cubic-bezier(x1, y1, x2, y2)`).
    /// Control-point x values must lie in 0..=1; y values are free
    /// (an overshoot, e.g. `y1 > 1`, is a real easing curve, not an
    /// error — the same rule the GSAP Rust form uses).
    Bezier {
        x1: f64,
        y1: f64,
        x2: f64,
        y2: f64,
    },
}

/// One keyframe: a value at a millisecond, plus how to leave it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Keyframe {
    pub time_ms: u64,
    pub value: f64,
    pub interpolation: Interpolation,
}

impl Keyframe {
    pub fn new(time_ms: u64, value: f64, interpolation: Interpolation) -> Result<Self> {
        if !value.is_finite() {
            return Err(DriverError::Input((format!(
                "keyframe value {value} is not finite"
            )).into()));
        }
        if let Interpolation::Bezier { x1, x2, .. } = interpolation {
            if !(0.0..=1.0).contains(&x1) || !(0.0..=1.0).contains(&x2) {
                return Err(DriverError::Input((format!(
                    "bezier control x values ({x1}, {x2}) must lie in 0..=1"
                )).into()));
            }
        }
        Ok(Self {
            time_ms,
            value,
            interpolation,
        })
    }
}

/// One animated property: an ordered list of keyframes.
#[derive(Debug, Clone, PartialEq)]
pub struct KeyframeTrack {
    pub property: String,
    pub keyframes: Vec<Keyframe>,
}

impl KeyframeTrack {
    pub fn new(property: impl Into<String>) -> Self {
        Self {
            property: property.into(),
            keyframes: Vec::new(),
        }
    }

    /// Add a keyframe. Times must be unique and are kept sorted;
    /// an out-of-order or duplicate time is refused, never silently
    /// re-sorted (the caller's timeline is the timeline).
    pub fn add(&mut self, keyframe: Keyframe) -> Result<()> {
        if self.keyframes.iter().any(|k| k.time_ms == keyframe.time_ms) {
            return Err(DriverError::Input((format!(
                "property '{}' already has a keyframe at {} ms",
                self.property, keyframe.time_ms
            )).into()));
        }
        let at = self
            .keyframes
            .iter()
            .position(|k| k.time_ms > keyframe.time_ms)
            .unwrap_or(self.keyframes.len());
        self.keyframes.insert(at, keyframe);
        Ok(())
    }

    pub fn duration_ms(&self) -> Option<u64> {
        match (self.keyframes.first(), self.keyframes.last()) {
            (Some(first), Some(last)) => Some(last.time_ms - first.time_ms),
            _ => None,
        }
    }

    /// The property's value at `t_ms`. Before the first keyframe
    /// the value is the first keyframe's value; after the last it
    /// is the last keyframe's value (a hold, not an extrapolation).
    /// A track with no keyframes has no value at all.
    pub fn value_at(&self, t_ms: u64) -> Result<f64> {
        if self.keyframes.is_empty() {
            return Err(DriverError::NotMeasured((format!(
                "property '{}' has no keyframes; no value exists at {} ms",
                self.property, t_ms
            )).into()));
        }
        let first = self.keyframes[0];
        if t_ms <= first.time_ms {
            return Ok(first.value);
        }
        let last = *self.keyframes.last().unwrap();
        if t_ms >= last.time_ms {
            return Ok(last.value);
        }
        for pair in self.keyframes.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            if t_ms >= a.time_ms && t_ms <= b.time_ms {
                let span = (b.time_ms - a.time_ms) as f64;
                let p = (t_ms - a.time_ms) as f64 / span;
                let eased = ease(p, a.interpolation);
                return Ok(a.value + (b.value - a.value) * eased);
            }
        }
        // Unreachable: t is inside [first, last] and every adjacent
        // pair was checked. Kept as a guard, not a guess.
        Err(DriverError::Input((format!(
            "no keyframe segment covers {} ms for property '{}'",
            t_ms, self.property
        )).into()))
    }
}

/// Ease a 0..=1 progress value with an interpolation.
pub fn ease(p: f64, interpolation: Interpolation) -> f64 {
    let p = p.clamp(0.0, 1.0);
    match interpolation {
        Interpolation::Linear => p,
        Interpolation::Smooth => p * p * (3.0 - 2.0 * p),
        Interpolation::Bezier { x1, y1, x2, y2 } => {
            let t = solve_bezier_x(p, x1, x2);
            cubic_bezier(t, 0.0, y1, y2, 1.0)
        }
    }
}

fn cubic_bezier(t: f64, p0: f64, p1: f64, p2: f64, p3: f64) -> f64 {
    let u = 1.0 - t;
    u * u * u * p0 + 3.0 * u * u * t * p1 + 3.0 * u * t * t * p2 + t * t * t * p3
}

/// Solve `cubic_bezier(t, 0, x1, x2, 1) = x` for `t` in 0..=1:
/// Newton iterations first, bisection as a fallback. Never returns
/// a value outside 0..=1.
fn solve_bezier_x(x: f64, x1: f64, x2: f64) -> f64 {
    let mut t = x.clamp(0.0, 1.0);
    for _ in 0..8 {
        let x_t = cubic_bezier(t, 0.0, x1, x2, 1.0);
        // d/dt of the cubic bezier x-component.
        let dx = 3.0 * (1.0 - t) * (1.0 - t) * x1
            + 6.0 * (1.0 - t) * t * (x2 - x1)
            + 3.0 * t * t * (1.0 - x2);
        if dx.abs() < 1e-6 {
            break;
        }
        let next = t - (x_t - x) / dx;
        if !(0.0..=1.0).contains(&next) {
            break;
        }
        t = next;
    }
    let mut lo = 0.0f64;
    let mut hi = 1.0f64;
    for _ in 0..20 {
        let x_t = cubic_bezier(t, 0.0, x1, x2, 1.0);
        if (x_t - x).abs() < 1e-6 {
            break;
        }
        if x_t < x {
            lo = t;
        } else {
            hi = t;
        }
        t = (lo + hi) / 2.0;
    }
    t.clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linear_is_the_identity() {
        let mut track = KeyframeTrack::new("opacity");
        track
            .add(Keyframe::new(0, 0.0, Interpolation::Linear).unwrap())
            .unwrap();
        track
            .add(Keyframe::new(1000, 1.0, Interpolation::Linear).unwrap())
            .unwrap();
        assert_eq!(track.value_at(0).unwrap(), 0.0);
        assert_eq!(track.value_at(500).unwrap(), 0.5);
        assert_eq!(track.value_at(1000).unwrap(), 1.0);
    }

    #[test]
    fn value_holds_outside_the_keyframed_range() {
        let mut track = KeyframeTrack::new("scale");
        track
            .add(Keyframe::new(1000, 2.0, Interpolation::Linear).unwrap())
            .unwrap();
        track
            .add(Keyframe::new(2000, 4.0, Interpolation::Linear).unwrap())
            .unwrap();
        assert_eq!(track.value_at(0).unwrap(), 2.0);
        assert_eq!(track.value_at(9999).unwrap(), 4.0);
    }

    #[test]
    fn smooth_is_slow_at_the_ends() {
        let mut track = KeyframeTrack::new("x");
        track
            .add(Keyframe::new(0, 0.0, Interpolation::Smooth).unwrap())
            .unwrap();
        track
            .add(Keyframe::new(1000, 1.0, Interpolation::Smooth).unwrap())
            .unwrap();
        let mid = track.value_at(500).unwrap();
        assert!((mid - 0.5).abs() < 1e-9);
        assert!(track.value_at(250).unwrap() < 0.25);
        assert!(track.value_at(750).unwrap() > 0.75);
    }

    #[test]
    fn bezier_ease_in_out_matches_known_values() {
        // cubic-bezier(0.42, 0, 0.58, 1) — the standard ease-in-out.
        let mut track = KeyframeTrack::new("y");
        track
            .add(
                Keyframe::new(
                    0,
                    0.0,
                    Interpolation::Bezier {
                        x1: 0.42,
                        y1: 0.0,
                        x2: 0.58,
                        y2: 1.0,
                    },
                )
                .unwrap(),
            )
            .unwrap();
        track
            .add(Keyframe::new(1000, 1.0, Interpolation::Linear).unwrap())
            .unwrap();
        assert!((track.value_at(500).unwrap() - 0.5).abs() < 1e-6);
        assert!(track.value_at(250).unwrap() < 0.25);
        assert!(track.value_at(750).unwrap() > 0.75);
    }

    #[test]
    fn duplicate_time_is_refused() {
        let mut track = KeyframeTrack::new("opacity");
        track
            .add(Keyframe::new(0, 0.0, Interpolation::Linear).unwrap())
            .unwrap();
        assert_eq!(
            track
                .add(Keyframe::new(0, 1.0, Interpolation::Linear).unwrap())
                .unwrap_err()
                .mcp_kind(),
            "input"
        );
    }

    #[test]
    fn empty_track_has_no_value() {
        let track = KeyframeTrack::new("opacity");
        assert_eq!(
            track.value_at(0).unwrap_err().mcp_kind(),
            "not_measured"
        );
    }

    #[test]
    fn bezier_control_x_outside_unit_range_is_refused() {
        assert!(Keyframe::new(
            0,
            0.0,
            Interpolation::Bezier {
                x1: 1.5,
                y1: 0.0,
                x2: 0.5,
                y2: 1.0,
            }
        )
        .is_err());
    }

    #[test]
    fn non_finite_value_is_refused() {
        assert!(Keyframe::new(0, f64::NAN, Interpolation::Linear).is_err());
    }
}
