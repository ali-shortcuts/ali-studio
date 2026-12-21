//! Keyframe tracks, easing, colour, and motion paths.
//!
//! Tweening is the core rule: every animatable property is a
//! `KeyTrack<f64>` and `value_at(frame)` is a pure function of
//! frame (Lane A seek contract) — in-betweens are computed, never
//! drawn frame-by-frame.

use crate::driver_common::DriverError;
use crate::rust_form::Result;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Ease {
    Linear,
    Hold,
    /// Cubic-bezier timing curve; x control points must lie in 0..=1.
    Bezier {
        x1: f64,
        y1: f64,
        x2: f64,
        y2: f64,
    },
}

impl Ease {
    pub fn validate(&self) -> Result<()> {
        if let Ease::Bezier { x1, y1, x2, y2 } = *self {
            if ![x1, y1, x2, y2].iter().all(|v| v.is_finite())
                || !(0.0..=1.0).contains(&x1)
                || !(0.0..=1.0).contains(&x2)
            {
                return Err(DriverError::Input(
                    "bezier ease x control points must be finite and in 0..=1".into(),
                ));
            }
        }
        Ok(())
    }

    /// Map linear progress `t` (0..=1) through the easing.
    pub fn apply(&self, t: f64) -> f64 {
        let t = t.clamp(0.0, 1.0);
        match *self {
            Ease::Linear => t,
            Ease::Hold => 0.0,
            Ease::Bezier { x1, y1, x2, y2 } => {
                // Solve x(u) = t by bisection, then return y(u).
                let (mut lo, mut hi) = (0.0f64, 1.0f64);
                for _ in 0..48 {
                    let u = (lo + hi) / 2.0;
                    if cubic(u, x1, x2) < t {
                        lo = u;
                    } else {
                        hi = u;
                    }
                }
                cubic((lo + hi) / 2.0, y1, y2)
            }
        }
    }
}

fn cubic(u: f64, c1: f64, c2: f64) -> f64 {
    let v = 1.0 - u;
    3.0 * v * v * u * c1 + 3.0 * v * u * u * c2 + u * u * u
}

#[derive(Debug, Clone, PartialEq)]
pub struct Keyframe<T> {
    pub frame: u32,
    pub value: T,
    /// Easing from this key to the next.
    pub ease: Ease,
}

#[derive(Debug, Clone, PartialEq)]
pub struct KeyTrack<T> {
    pub keys: Vec<Keyframe<T>>,
}

impl<T> KeyTrack<T> {
    pub fn new(keys: Vec<Keyframe<T>>) -> Result<Self> {
        let track = Self { keys };
        track.validate()?;
        Ok(track)
    }

    pub fn validate(&self) -> Result<()> {
        for w in self.keys.windows(2) {
            if w[1].frame <= w[0].frame {
                return Err(DriverError::Input(
                    "keyframes must be sorted by unique frame".into(),
                ));
            }
        }
        for k in &self.keys {
            k.ease.validate()?;
        }
        Ok(())
    }

    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }
}

impl KeyTrack<f64> {
    pub fn constant(value: f64) -> Self {
        Self {
            keys: vec![Keyframe {
                frame: 0,
                value,
                ease: Ease::Hold,
            }],
        }
    }

    /// Tweening: pure function of frame. Holds before the first key
    /// and after the last; interpolates between keys via the easing
    /// stored on the earlier key. Empty track yields `fallback`.
    pub fn value_at(&self, frame: u32, fallback: f64) -> f64 {
        let Some(first) = self.keys.first() else {
            return fallback;
        };
        if frame <= first.frame {
            return first.value;
        }
        let last = self.keys.last().unwrap();
        if frame >= last.frame {
            return last.value;
        }
        for w in self.keys.windows(2) {
            let (a, b) = (&w[0], &w[1]);
            if frame >= a.frame && frame < b.frame {
                if a.ease == Ease::Hold {
                    return a.value;
                }
                let t = (frame - a.frame) as f64 / (b.frame - a.frame) as f64;
                return a.value + (b.value - a.value) * a.ease.apply(t);
            }
        }
        last.value
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    fn lerp(self, other: Color, t: f64) -> Color {
        let m = |x: u8, y: u8| {
            (x as f64 + (y as f64 - x as f64) * t)
                .round()
                .clamp(0.0, 255.0) as u8
        };
        Color {
            r: m(self.r, other.r),
            g: m(self.g, other.g),
            b: m(self.b, other.b),
            a: m(self.a, other.a),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GradientStop {
    pub offset: f64, // 0..=1
    pub color: Color,
}

/// Solid colour stops as data only; animated gradients are keyframed
/// stop colours (out of scope here beyond validation).
#[derive(Debug, Clone, PartialEq)]
pub struct Gradient {
    pub stops: Vec<GradientStop>,
}

impl Gradient {
    pub fn validate(&self) -> Result<()> {
        if self.stops.len() < 2 {
            return Err(DriverError::Input("gradient needs at least 2 stops".into()));
        }
        for w in self.stops.windows(2) {
            if w[1].offset <= w[0].offset {
                return Err(DriverError::Input(
                    "gradient stops must be sorted by unique offset".into(),
                ));
            }
        }
        if self
            .stops
            .iter()
            .any(|s| !s.offset.is_finite() || !(0.0..=1.0).contains(&s.offset))
        {
            return Err(DriverError::Input(
                "gradient stop offsets must be in 0..=1".into(),
            ));
        }
        Ok(())
    }

    pub fn color_at(&self, offset: f64) -> Color {
        let o = offset.clamp(0.0, 1.0);
        let first = self.stops.first().unwrap();
        let last = self.stops.last().unwrap();
        if o <= first.offset {
            return first.color;
        }
        if o >= last.offset {
            return last.color;
        }
        for w in self.stops.windows(2) {
            if o >= w[0].offset && o <= w[1].offset {
                let t = (o - w[0].offset) / (w[1].offset - w[0].offset);
                return w[0].color.lerp(w[1].color, t);
            }
        }
        last.color
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Fill {
    Solid(Color),
    Gradient(Gradient),
    None,
}

impl Fill {
    pub fn validate(&self) -> Result<()> {
        if let Fill::Gradient(g) = self {
            g.validate()
        } else {
            Ok(())
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

/// Motion along a cubic-bezier path: position is a pure function of frame.
#[derive(Debug, Clone, PartialEq)]
pub struct MotionPath {
    pub p0: Point,
    pub p1: Point,
    pub p2: Point,
    pub p3: Point,
    /// Progress 0..=1 over time.
    pub progress: KeyTrack<f64>,
}

impl MotionPath {
    pub fn point_at(&self, frame: u32) -> Point {
        let u = self.progress.value_at(frame, 0.0).clamp(0.0, 1.0);
        let v = 1.0 - u;
        let w = [v * v * v, 3.0 * v * v * u, 3.0 * v * u * u, u * u * u];
        let pts = [self.p0, self.p1, self.p2, self.p3];
        Point {
            x: w.iter().zip(&pts).map(|(w, p)| w * p.x).sum(),
            y: w.iter().zip(&pts).map(|(w, p)| w * p.y).sum(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(keys: &[(u32, f64, Ease)]) -> KeyTrack<f64> {
        KeyTrack::new(
            keys.iter()
                .map(|&(frame, value, ease)| Keyframe { frame, value, ease })
                .collect(),
        )
        .unwrap()
    }

    #[test]
    fn linear_tween_is_pure_function_of_frame() {
        let t = track(&[(0, 0.0, Ease::Linear), (60, 600.0, Ease::Linear)]);
        assert_eq!(t.value_at(0, -1.0), 0.0);
        assert_eq!(t.value_at(30, -1.0), 300.0);
        assert_eq!(t.value_at(60, -1.0), 600.0);
        assert_eq!(t.value_at(999, -1.0), 600.0);
        assert_eq!(
            KeyTrack::<f64>::new(vec![]).unwrap().value_at(5, -1.0),
            -1.0
        );
    }

    #[test]
    fn hold_ease_freezes_previous_value() {
        let t = track(&[
            (0, 1.0, Ease::Hold),
            (10, 2.0, Ease::Linear),
            (20, 4.0, Ease::Linear),
        ]);
        assert_eq!(t.value_at(9, 0.0), 1.0);
        assert_eq!(t.value_at(15, 0.0), 3.0);
    }

    #[test]
    fn bezier_ease_endpoints_and_midpoint() {
        let e = Ease::Bezier {
            x1: 0.42,
            y1: 0.0,
            x2: 0.58,
            y2: 1.0,
        }; // ease-in-out
        assert!(e.apply(0.0).abs() < 1e-9);
        assert!((e.apply(0.5) - 0.5).abs() < 1e-6);
        assert!((e.apply(1.0) - 1.0).abs() < 1e-9);
        assert!(e.apply(0.25) < 0.25); // slow start
        assert_eq!(
            Ease::Bezier {
                x1: 2.0,
                y1: 0.0,
                x2: 0.5,
                y2: 1.0
            }
            .validate()
            .unwrap_err()
            .mcp_kind(),
            "input"
        );
    }

    #[test]
    fn unsorted_or_duplicate_keys_refused() {
        assert!(KeyTrack::new(vec![
            Keyframe {
                frame: 10,
                value: 0.0,
                ease: Ease::Linear
            },
            Keyframe {
                frame: 10,
                value: 1.0,
                ease: Ease::Linear
            },
        ])
        .is_err());
    }

    #[test]
    fn gradient_validation_and_colour() {
        let g = Gradient {
            stops: vec![
                GradientStop {
                    offset: 0.0,
                    color: Color::rgb(0, 0, 0),
                },
                GradientStop {
                    offset: 1.0,
                    color: Color::rgb(255, 255, 255),
                },
            ],
        };
        g.validate().unwrap();
        assert_eq!(g.color_at(0.5), Color::rgb(128, 128, 128));
        assert!(Gradient {
            stops: vec![g.stops[0]]
        }
        .validate()
        .is_err());
    }
}
