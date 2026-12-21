//! Keyframed parameters: Natron's Curve Editor and Dope Sheet, as data.
//!
//! A parameter (e.g. a Transform's x position, a Grade's gain) is a
//! function of frame: a sorted list of keyframes, evaluated by
//! interpolation. This is the same "pure function of frame" rule Ali
//! Studio's Lane A uses — a seekable, deterministic value, never a
//! wall-clock loop.

use crate::driver_common::DriverError;
use crate::rust_form::Result;

use super::Frame;

/// How the value moves between two keyframes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Interp {
    /// Straight line between keyframes.
    Linear,
    /// Smoothstep (ease in-out) between keyframes.
    Smooth,
    /// Hold the left keyframe's value until the next keyframe.
    Constant,
}

/// One keyframe: a value at a frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Keyframe {
    pub frame: Frame,
    pub value: f64,
}

/// A sorted keyframe curve for one animated parameter.
#[derive(Debug, Clone, PartialEq)]
pub struct KeyframeCurve {
    pub name: String,
    pub interp: Interp,
    pub keys: Vec<Keyframe>,
}

impl KeyframeCurve {
    /// Build from keyframes; they are sorted, duplicates refused.
    pub fn new(name: &str, interp: Interp, mut keys: Vec<Keyframe>) -> Result<Self> {
        if keys.is_empty() {
            return Err(DriverError::Input(format!(
                "curve '{name}' has no keyframes"
            )));
        }
        keys.sort_by_key(|k| k.frame);
        for w in keys.windows(2) {
            if w[0].frame == w[1].frame {
                return Err(DriverError::Input(format!(
                    "curve '{name}' has two keyframes at frame {}",
                    w[0].frame
                )));
            }
        }
        Ok(KeyframeCurve {
            name: name.to_string(),
            interp,
            keys,
        })
    }

    /// Value at a frame. Before the first keyframe the first value holds;
    /// after the last, the last value holds (Natron holds end values).
    pub fn value_at(&self, frame: Frame) -> f64 {
        if frame <= self.keys[0].frame {
            return self.keys[0].value;
        }
        let last = self.keys.len() - 1;
        if frame >= self.keys[last].frame {
            return self.keys[last].value;
        }
        let i = self
            .keys
            .windows(2)
            .position(|w| frame >= w[0].frame && frame < w[1].frame)
            .expect("frame is inside the curve range");
        let (a, b) = (self.keys[i], self.keys[i + 1]);
        let t = (frame - a.frame) as f64 / (b.frame - a.frame) as f64;
        match self.interp {
            Interp::Linear => a.value + (b.value - a.value) * t,
            Interp::Smooth => {
                let s = t * t * (3.0 - 2.0 * t);
                a.value + (b.value - a.value) * s
            }
            Interp::Constant => a.value,
        }
    }

    /// Frame range the curve covers.
    pub fn range(&self) -> (Frame, Frame) {
        (
            self.keys.first().unwrap().frame,
            self.keys.last().unwrap().frame,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn curve() -> KeyframeCurve {
        KeyframeCurve::new(
            "x",
            Interp::Linear,
            vec![
                Keyframe { frame: 0, value: 0.0 },
                Keyframe { frame: 30, value: 100.0 },
            ],
        )
        .unwrap()
    }

    #[test]
    fn linear_midpoint() {
        assert_eq!(curve().value_at(15), 50.0);
    }

    #[test]
    fn ends_hold_outside_range() {
        let c = curve();
        assert_eq!(c.value_at(0), 0.0);
        assert_eq!(c.value_at(90), 100.0);
    }

    #[test]
    fn smooth_eases_midpoint_same_but_slower_early() {
        let c = KeyframeCurve::new(
            "x",
            Interp::Smooth,
            vec![
                Keyframe { frame: 0, value: 0.0 },
                Keyframe { frame: 30, value: 100.0 },
            ],
        )
        .unwrap();
        // smoothstep at t=0.25 is 0.15625, below linear 0.25
        let early = c.value_at(7);
        assert!(early < 25.0 && early > 0.0);
        assert_eq!(c.value_at(15), 50.0);
    }

    #[test]
    fn constant_holds_left_value() {
        let c = KeyframeCurve::new(
            "x",
            Interp::Constant,
            vec![
                Keyframe { frame: 0, value: 10.0 },
                Keyframe { frame: 30, value: 20.0 },
            ],
        )
        .unwrap();
        assert_eq!(c.value_at(29), 10.0);
        assert_eq!(c.value_at(30), 20.0);
    }

    #[test]
    fn duplicate_frame_refused() {
        assert!(matches!(
            KeyframeCurve::new(
                "x",
                Interp::Linear,
                vec![
                    Keyframe { frame: 5, value: 1.0 },
                    Keyframe { frame: 5, value: 2.0 },
                ]
            ),
            Err(DriverError::Input(_))
        ));
    }

    #[test]
    fn empty_curve_refused() {
        assert!(matches!(
            KeyframeCurve::new("x", Interp::Linear, vec![]),
            Err(DriverError::Input(_))
        ));
    }

    #[test]
    fn unsorted_keys_are_sorted() {
        let c = KeyframeCurve::new(
            "x",
            Interp::Linear,
            vec![
                Keyframe { frame: 30, value: 100.0 },
                Keyframe { frame: 0, value: 0.0 },
            ],
        )
        .unwrap();
        assert_eq!(c.range(), (0, 30));
        assert_eq!(c.value_at(15), 50.0);
    }
}
