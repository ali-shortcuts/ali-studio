//! Keyframe tracks: every animatable property is a pure function of
//! frame (the Lane A `seek(t)` contract — no wall-clock, no unseeded
//! random).
//!
//! Rust-form workflow shape only — NOT a port of Enve's code (Enve is
//! GPL-3.0, reference only; see `mod.rs`).
//!
//! DEDUP at merge: kept module-local. This track is frame-indexed
//! with per-key easing (`Hold`/`Linear`/`EaseIn`/`EaseOut`/
//! `EaseInOut`) — a different shape from gsap's millisecond tweens
//! and motion/animejs controls, so it is not merged into them
//! (shotcut/kdenlive `KeyframeTrack` precedent, round 9).

use crate::driver_common::DriverError;
use crate::rust_form::Result;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ease {
    Hold,
    Linear,
    EaseIn,
    EaseOut,
    EaseInOut,
}

impl Ease {
    pub fn parse(name: &str) -> Result<Self> {
        Ok(match name {
            "hold" | "Hold" => Ease::Hold,
            "linear" | "Linear" => Ease::Linear,
            "ease_in" | "ease-in" | "EaseIn" => Ease::EaseIn,
            "ease_out" | "ease-out" | "EaseOut" => Ease::EaseOut,
            "ease_in_out" | "ease-in-out" | "EaseInOut" => Ease::EaseInOut,
            other => {
                return Err(DriverError::Input(format!(
                    "unknown easing {other:?} (hold | linear | ease_in | ease_out | ease_in_out)"
                )))
            }
        })
    }

    /// Pure function of normalised segment progress `t` in 0..=1.
    pub fn apply(self, t: f64) -> f64 {
        let t = t.clamp(0.0, 1.0);
        match self {
            Ease::Hold => 0.0,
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
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Keyframe {
    pub frame: u64,
    pub value: f64,
    /// Easing applied on the segment starting at this key.
    pub ease: Ease,
}

impl Keyframe {
    pub fn new(frame: u64, value: f64, ease: Ease) -> Self {
        Self { frame, value, ease }
    }
}

/// One animatable property. `value_at(frame)` is a pure function of
/// frame: before the first key it holds the first value, after the
/// last key it holds the last value, between keys it interpolates
/// with the starting key's easing.
#[derive(Debug, Clone, PartialEq)]
pub struct KeyframeTrack {
    keys: Vec<Keyframe>,
}

impl KeyframeTrack {
    pub fn new(keys: Vec<Keyframe>) -> Result<Self> {
        if keys.is_empty() {
            return Err(DriverError::Input(
                "keyframe track must not be empty".to_string(),
            ));
        }
        for k in &keys {
            if !k.value.is_finite() {
                return Err(DriverError::Input(
                    "keyframe value must be finite".to_string(),
                ));
            }
        }
        for w in keys.windows(2) {
            if w[1].frame <= w[0].frame {
                return Err(DriverError::Input(
                    "keyframes must be sorted by frame and unique per track".to_string(),
                ));
            }
        }
        Ok(Self { keys })
    }

    pub fn constant(value: f64) -> Result<Self> {
        Self::new(vec![Keyframe::new(0, value, Ease::Hold)])
    }

    pub fn keys(&self) -> &[Keyframe] {
        &self.keys
    }

    pub fn last_frame(&self) -> u64 {
        self.keys.last().map(|k| k.frame).unwrap_or(0)
    }

    pub fn value_at(&self, frame: u64) -> f64 {
        let first = self.keys[0];
        if frame <= first.frame {
            return first.value;
        }
        let last = *self.keys.last().expect("non-empty");
        if frame >= last.frame {
            return last.value;
        }
        for w in self.keys.windows(2) {
            let (a, b) = (w[0], w[1]);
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

#[cfg(test)]
mod tests {
    use super::*;

    fn track(keys: &[(u64, f64, Ease)]) -> KeyframeTrack {
        KeyframeTrack::new(
            keys.iter()
                .map(|&(f, v, e)| Keyframe::new(f, v, e))
                .collect(),
        )
        .unwrap()
    }

    #[test]
    fn value_at_holds_and_interpolates() {
        let t = track(&[(10, 5.0, Ease::Linear), (20, 15.0, Ease::Hold)]);
        assert_eq!(t.value_at(0), 5.0);
        assert_eq!(t.value_at(10), 5.0);
        assert_eq!(t.value_at(15), 10.0);
        assert_eq!(t.value_at(99), 15.0);
    }

    #[test]
    fn hold_ease_keeps_start_value() {
        let t = track(&[(0, 1.0, Ease::Hold), (10, 9.0, Ease::Hold)]);
        assert_eq!(t.value_at(9), 1.0);
        assert_eq!(t.value_at(10), 9.0);
    }

    #[test]
    fn ease_out_is_ahead_of_linear() {
        let t = track(&[(0, 0.0, Ease::EaseOut), (24, 100.0, Ease::Hold)]);
        assert_eq!(t.value_at(12), 75.0);
        assert_eq!(t.value_at(24), 100.0);
    }

    #[test]
    fn track_validation_is_input() {
        assert_eq!(KeyframeTrack::new(vec![]).unwrap_err().mcp_kind(), "input");
        let dup = KeyframeTrack::new(vec![
            Keyframe::new(0, 0.0, Ease::Linear),
            Keyframe::new(0, 1.0, Ease::Linear),
        ]);
        assert_eq!(dup.unwrap_err().mcp_kind(), "input");
        let unsorted = KeyframeTrack::new(vec![
            Keyframe::new(10, 0.0, Ease::Linear),
            Keyframe::new(5, 1.0, Ease::Linear),
        ]);
        assert_eq!(unsorted.unwrap_err().mcp_kind(), "input");
        assert!(KeyframeTrack::new(vec![Keyframe::new(0, f64::NAN, Ease::Hold)]).is_err());
        assert_eq!(Ease::parse("bounce").unwrap_err().mcp_kind(), "input");
        assert_eq!(Ease::parse("ease_out").unwrap(), Ease::EaseOut);
    }
}
