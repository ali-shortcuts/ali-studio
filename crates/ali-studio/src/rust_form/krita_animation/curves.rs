//! Transform-mask scalar curve: value is a pure function of frame
//! (Lane A `seek(t)` contract). Applying it to pixels is refused.
//!
//! Rust-form workflow shape only — NOT a port of Krita's code
//! (GPL-3.0-only, reference only).
//!
//! DEDUP at merge: the work dir's local `Error` / `Result` are
//! dropped for `driver_common::DriverError` via
//! `crate::rust_form::Result`. `ScalarCurve` stays module-local:
//! it is frame-indexed `f32` diamond keys (Hold/Linear/Bezier),
//! a different shape from gsap's millisecond `f64` tweens and
//! oxframe's easing, so there is no shared type to reuse.

use crate::driver_common::DriverError;
use crate::rust_form::Result;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransformProperty {
    TranslateX,
    TranslateY,
    Scale,
    Rotate,
    Opacity,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Interp {
    Hold,
    Linear,
    /// Ease-in/ease-out (smoothstep cubic), pure function of frame.
    Bezier,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScalarKey {
    pub frame: u32,
    pub value: f32,
}

/// Transform-mask scalar curve: value is a pure function of frame
/// (Lane A `seek(t)` contract). Applying it to pixels is refused elsewhere.
#[derive(Debug, Clone, PartialEq)]
pub struct ScalarCurve {
    pub property: TransformProperty,
    pub keys: Vec<ScalarKey>,
    pub interpolation: Interp,
}

impl ScalarCurve {
    pub fn new(
        property: TransformProperty,
        keys: Vec<ScalarKey>,
        interpolation: Interp,
    ) -> Result<Self> {
        if keys.len() < 2 {
            return Err(DriverError::Input(
                "scalar curve needs at least 2 keys for a moving transform".to_string(),
            ));
        }
        for w in keys.windows(2) {
            if w[1].frame <= w[0].frame {
                return Err(DriverError::Input(
                    "scalar keys must be strictly increasing by frame".to_string(),
                ));
            }
        }
        if keys.iter().any(|k| !k.value.is_finite()) {
            return Err(DriverError::Input(
                "scalar key values must be finite".to_string(),
            ));
        }
        Ok(Self {
            property,
            keys,
            interpolation,
        })
    }

    pub fn value_at(&self, frame: u32) -> f32 {
        let first = self.keys[0];
        let last = *self.keys.last().unwrap();
        if frame <= first.frame {
            return first.value;
        }
        if frame >= last.frame {
            return last.value;
        }
        for w in self.keys.windows(2) {
            let (a, b) = (w[0], w[1]);
            if frame >= a.frame && frame < b.frame {
                return match self.interpolation {
                    Interp::Hold => a.value,
                    Interp::Linear => {
                        let t = (frame - a.frame) as f32 / (b.frame - a.frame) as f32;
                        a.value + (b.value - a.value) * t
                    }
                    Interp::Bezier => {
                        let t = (frame - a.frame) as f32 / (b.frame - a.frame) as f32;
                        let e = t * t * (3.0 - 2.0 * t);
                        a.value + (b.value - a.value) * e
                    }
                };
            }
        }
        last.value
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn curve(interp: Interp) -> ScalarCurve {
        ScalarCurve::new(
            TransformProperty::TranslateX,
            vec![
                ScalarKey {
                    frame: 0,
                    value: 0.0,
                },
                ScalarKey {
                    frame: 10,
                    value: 100.0,
                },
            ],
            interp,
        )
        .unwrap()
    }

    #[test]
    fn linear_midpoint_and_clamps() {
        let c = curve(Interp::Linear);
        assert_eq!(c.value_at(0), 0.0);
        assert_eq!(c.value_at(5), 50.0);
        assert_eq!(c.value_at(10), 100.0);
        assert_eq!(c.value_at(99), 100.0);
    }

    #[test]
    fn hold_and_bezier() {
        assert_eq!(curve(Interp::Hold).value_at(9), 0.0);
        assert_eq!(curve(Interp::Bezier).value_at(5), 50.0);
        assert!(curve(Interp::Bezier).value_at(2) < 20.0); // ease-in
    }

    #[test]
    fn rejects_single_key_and_unsorted() {
        assert!(ScalarCurve::new(
            TransformProperty::Scale,
            vec![ScalarKey {
                frame: 0,
                value: 1.0
            }],
            Interp::Linear
        )
        .is_err());
        assert!(ScalarCurve::new(
            TransformProperty::Scale,
            vec![
                ScalarKey {
                    frame: 5,
                    value: 1.0
                },
                ScalarKey {
                    frame: 5,
                    value: 2.0
                }
            ],
            Interp::Linear
        )
        .is_err());
    }
}
