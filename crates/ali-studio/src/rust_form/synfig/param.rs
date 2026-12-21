//! Parameters as values over time: waypoints + interpolation,
//! evaluated as a pure function of frame (the Lane A `seek(t)`
//! contract). Before the first waypoint the first value holds,
//! after the last waypoint the last value holds, and between
//! waypoints the earlier waypoint's interpolation mode applies.
//! Empty waypoints = static (the default), recorded as static,
//! never as animation.
//!
//! Rust-form workflow shape only — NOT a port of Synfig Studio's
//! code (Synfig is GPL-3.0, reference only; no Synfig code, format
//! parser, asset, or documentation text is used here).
//!
//! DEDUP at merge: the work dir's `SynfigError` / `ErrorKind` are
//! dropped; the crate's single `driver_common::DriverError` is
//! used, via the crate's `rust_form::Result` alias. The
//! interpolation set (Linear / Clamped / Constant / EaseInOut
//! smoothstep) stays module-local: it is the waypoint contract of
//! this shape, not the gsap-timeline / animejs easing catalogues
//! (those are named easings over milliseconds, this is a per-
//! waypoint mode over frames).

use crate::driver_common::DriverError;
use crate::rust_form::Result;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Interpolation {
    Linear,
    Clamped,
    Constant,
    EaseInOut,
}
impl Interpolation {
    pub fn label(self) -> &'static str {
        match self {
            Self::Linear => "linear",
            Self::Clamped => "clamped",
            Self::Constant => "constant",
            Self::EaseInOut => "ease_in_out",
        }
    }

    pub fn from_label(label: &str) -> Result<Self> {
        match label {
            "linear" | "Linear" => Ok(Self::Linear),
            "clamped" | "Clamped" => Ok(Self::Clamped),
            "constant" | "Constant" => Ok(Self::Constant),
            "ease_in_out" | "ease-in-out" | "EaseInOut" => Ok(Self::EaseInOut),
            other => Err(DriverError::Input(format!(
                "unknown interpolation {other:?} (linear | clamped | constant | ease_in_out)"
            ))),
        }
    }

    fn apply(self, t: f64) -> f64 {
        let t = t.clamp(0.0, 1.0);
        match self {
            Self::Linear | Self::Clamped => t,
            Self::Constant => 0.0,
            // Smoothstep; original easing math, pure function of t.
            Self::EaseInOut => t * t * (3.0 - 2.0 * t),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Waypoint {
    pub frame: u32,
    pub value: f64,
    pub interpolation: Interpolation,
}
impl Waypoint {
    pub fn new(frame: u32, value: f64, interpolation: Interpolation) -> Self {
        Self {
            frame,
            value,
            interpolation,
        }
    }
}

/// A named parameter as a value over time. Empty waypoints = static
/// (uses `default`), recorded as such, never as animation.
#[derive(Debug, Clone, PartialEq)]
pub struct Param {
    pub name: String,
    pub waypoints: Vec<Waypoint>,
    pub default: f64,
}
impl Param {
    pub fn static_value(name: impl Into<String>, default: f64) -> Self {
        Self {
            name: name.into(),
            waypoints: Vec::new(),
            default,
        }
    }
    pub fn animated(name: impl Into<String>, default: f64, waypoints: Vec<Waypoint>) -> Self {
        Self {
            name: name.into(),
            waypoints,
            default,
        }
    }
    pub fn is_static(&self) -> bool {
        self.waypoints.is_empty()
    }

    pub fn validate(&self, duration_frames: u32) -> Result<()> {
        if self.name.trim().is_empty() {
            return Err(DriverError::Input(
                "parameter name must not be empty".to_string(),
            ));
        }
        if !self.default.is_finite() {
            return Err(DriverError::Input(format!(
                "parameter '{}' default must be finite",
                self.name
            )));
        }
        let mut prev: Option<u32> = None;
        for w in &self.waypoints {
            if !w.value.is_finite() {
                return Err(DriverError::Input(format!(
                    "parameter '{}' waypoint value must be finite",
                    self.name
                )));
            }
            if w.frame >= duration_frames {
                return Err(DriverError::Input(format!(
                    "parameter '{}' waypoint frame {} outside 0..{}",
                    self.name, w.frame, duration_frames
                )));
            }
            match prev {
                Some(p) if w.frame == p => {
                    return Err(DriverError::Input(format!(
                        "parameter '{}' duplicate waypoint frame {}",
                        self.name, w.frame
                    )));
                }
                Some(p) if w.frame < p => {
                    return Err(DriverError::Input(format!(
                        "parameter '{}' waypoints must be sorted by frame",
                        self.name
                    )));
                }
                _ => {}
            }
            prev = Some(w.frame);
        }
        Ok(())
    }

    /// Pure function of frame. Before first waypoint: first value;
    /// after last: last value; between: earlier waypoint's mode.
    /// `Clamped` additionally clamps the result to the endpoint range.
    pub fn value_at(&self, frame: u32) -> f64 {
        if self.waypoints.is_empty() {
            return self.default;
        }
        let first = &self.waypoints[0];
        if frame <= first.frame {
            return first.value;
        }
        let last = self.waypoints.last().unwrap();
        if frame >= last.frame {
            return last.value;
        }
        for pair in self.waypoints.windows(2) {
            let (a, b) = (&pair[0], &pair[1]);
            if frame >= a.frame && frame < b.frame {
                if a.interpolation == Interpolation::Constant {
                    return a.value;
                }
                let t = (frame - a.frame) as f64 / (b.frame - a.frame) as f64;
                let v = a.value + (b.value - a.value) * a.interpolation.apply(t);
                if a.interpolation == Interpolation::Clamped {
                    let (lo, hi) = if a.value <= b.value {
                        (a.value, b.value)
                    } else {
                        (b.value, a.value)
                    };
                    return v.clamp(lo, hi);
                }
                return v;
            }
        }
        last.value
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waypoint_interpolation_modes() {
        let lin = Param::animated(
            "x",
            0.0,
            vec![
                Waypoint::new(0, 0.0, Interpolation::Linear),
                Waypoint::new(10, 100.0, Interpolation::Linear),
            ],
        );
        assert_eq!(lin.value_at(0), 0.0);
        assert_eq!(lin.value_at(5), 50.0);
        assert_eq!(lin.value_at(10), 100.0);
        assert_eq!(lin.value_at(99), 100.0); // after last holds

        let konst = Param::animated(
            "x",
            0.0,
            vec![
                Waypoint::new(0, 7.0, Interpolation::Constant),
                Waypoint::new(10, 9.0, Interpolation::Constant),
            ],
        );
        assert_eq!(konst.value_at(9), 7.0);
        assert_eq!(konst.value_at(10), 9.0);

        let ease = Param::animated(
            "x",
            0.0,
            vec![
                Waypoint::new(0, 0.0, Interpolation::EaseInOut),
                Waypoint::new(10, 100.0, Interpolation::Linear),
            ],
        );
        assert_eq!(ease.value_at(5), 50.0); // smoothstep midpoint
        assert!(ease.value_at(2) < 20.0); // slow start
        assert!(ease.value_at(8) > 80.0); // slow end

        let clamped = Param::animated(
            "x",
            0.0,
            vec![
                Waypoint::new(0, 10.0, Interpolation::Clamped),
                Waypoint::new(10, 20.0, Interpolation::Linear),
            ],
        );
        assert_eq!(clamped.value_at(5), 15.0);
    }

    #[test]
    fn static_param_uses_default() {
        let p = Param::static_value("opacity", 0.5);
        assert!(p.is_static());
        assert_eq!(p.value_at(0), 0.5);
        assert_eq!(p.value_at(47), 0.5);
    }

    #[test]
    fn waypoint_validation() {
        let dup = Param::animated(
            "x",
            0.0,
            vec![
                Waypoint::new(4, 1.0, Interpolation::Linear),
                Waypoint::new(4, 2.0, Interpolation::Linear),
            ],
        );
        assert_eq!(dup.validate(48).unwrap_err().mcp_kind(), "input");
        let unsorted = Param::animated(
            "x",
            0.0,
            vec![
                Waypoint::new(9, 1.0, Interpolation::Linear),
                Waypoint::new(4, 2.0, Interpolation::Linear),
            ],
        );
        assert_eq!(unsorted.validate(48).unwrap_err().mcp_kind(), "input");
        let outside = Param::animated(
            "x",
            0.0,
            vec![Waypoint::new(48, 1.0, Interpolation::Linear)],
        );
        assert_eq!(outside.validate(48).unwrap_err().mcp_kind(), "input");
        let nan = Param::animated(
            "x",
            0.0,
            vec![Waypoint::new(0, f64::NAN, Interpolation::Linear)],
        );
        assert_eq!(nan.validate(48).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn interpolation_labels_round_trip() {
        for mode in [
            Interpolation::Linear,
            Interpolation::Clamped,
            Interpolation::Constant,
            Interpolation::EaseInOut,
        ] {
            assert_eq!(Interpolation::from_label(mode.label()).unwrap(), mode);
        }
        assert_eq!(
            Interpolation::from_label("bounce").unwrap_err().mcp_kind(),
            "input"
        );
    }
}
