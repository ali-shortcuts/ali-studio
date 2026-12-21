//! Easing functions, re-derived from standard easing mathematics.
//!
//! Names follow the Anime.js public API (`inOutQuint`, `outElastic`,
//! `steps(5)`, `cubicBezier(.5, .05, .1, .3)`, `createSpring(...)`).
//! The curves themselves are the standard polynomial / trigonometric /
//! exponential formulas every animation library shares; no Anime.js
//! source was copied.


use crate::driver_common::DriverError;
use crate::rust_form::Result;
/// An easing curve: a pure function `p in [0,1] -> [0,1]` (springs and
/// back easings may overshoot outside [0,1] — that is the point).
#[derive(Debug, Clone, PartialEq)]
pub enum Ease {
    Linear,
    InQuad,
    OutQuad,
    InOutQuad,
    InCubic,
    OutCubic,
    InOutCubic,
    InQuart,
    OutQuart,
    InOutQuart,
    InQuint,
    OutQuint,
    InOutQuint,
    InSine,
    OutSine,
    InOutSine,
    InExpo,
    OutExpo,
    InOutExpo,
    InCirc,
    OutCirc,
    InOutCirc,
    InBack,
    OutBack,
    InOutBack,
    InElastic,
    OutElastic,
    InOutElastic,
    InBounce,
    OutBounce,
    InOutBounce,
    /// Jump between `steps` discrete levels.
    Steps(u32),
    /// Cubic Bezier with two control points (x1,y1,x2,y2).
    CubicBezier(f64, f64, f64, f64),
    /// Damped spring. `stiffness`, `damping`, `mass` follow the classic
    /// mass-spring-damper model; evaluated in closed form, so it is a pure
    /// function of time and therefore seekable.
    Spring {
        stiffness: f64,
        damping: f64,
        mass: f64,
    },
}

fn clamp01(p: f64) -> f64 {
    p.clamp(0.0, 1.0)
}

impl Ease {
    /// Parse an Anime.js ease name, e.g. `"inOutQuint"`, `"linear"`,
    /// `"steps(5)"`, `"cubicBezier(.5,.05,.1,.3)"`.
    pub fn parse(name: &str) -> Result<Ease> {
        let n = name.trim();
        let e = match n {
            "linear" | "none" => Ease::Linear,
            "inQuad" => Ease::InQuad,
            "outQuad" => Ease::OutQuad,
            "inOutQuad" => Ease::InOutQuad,
            "inCubic" => Ease::InCubic,
            "outCubic" => Ease::OutCubic,
            "inOutCubic" => Ease::InOutCubic,
            "inQuart" => Ease::InQuart,
            "outQuart" => Ease::OutQuart,
            "inOutQuart" => Ease::InOutQuart,
            "inQuint" => Ease::InQuint,
            "outQuint" => Ease::OutQuint,
            "inOutQuint" => Ease::InOutQuint,
            "inSine" => Ease::InSine,
            "outSine" => Ease::OutSine,
            "inOutSine" => Ease::InOutSine,
            "inExpo" => Ease::InExpo,
            "outExpo" => Ease::OutExpo,
            "inOutExpo" => Ease::InOutExpo,
            "inCirc" => Ease::InCirc,
            "outCirc" => Ease::OutCirc,
            "inOutCirc" => Ease::InOutCirc,
            "inBack" => Ease::InBack,
            "outBack" => Ease::OutBack,
            "inOutBack" => Ease::InOutBack,
            "inElastic" => Ease::InElastic,
            "outElastic" => Ease::OutElastic,
            "inOutElastic" => Ease::InOutElastic,
            "inBounce" => Ease::InBounce,
            "outBounce" => Ease::OutBounce,
            "inOutBounce" => Ease::InOutBounce,
            _ => {
                if let Some(inner) = n
                    .strip_prefix("steps(")
                    .and_then(|s| s.strip_suffix(')'))
                {
                    let count: u32 = inner.trim().parse().map_err(|_| {
                        DriverError::Input(format!("bad steps count in ease {name:?}"))
                    })?;
                    if count == 0 {
                        return Err(DriverError::Input(
                            "steps(0) is invalid".to_string(),
                        ));
                    }
                    return Ok(Ease::Steps(count));
                }
                if let Some(inner) = n
                    .strip_prefix("cubicBezier(")
                    .and_then(|s| s.strip_suffix(')'))
                {
                    let parts: Vec<&str> = inner.split(',').collect();
                    if parts.len() != 4 {
                        return Err(DriverError::Input(format!(
                            "cubicBezier needs 4 numbers, got {name:?}"
                        )));
                    }
                    let mut v = [0.0f64; 4];
                    for (i, p) in parts.iter().enumerate() {
                        v[i] = p.trim().parse().map_err(|_| {
                            DriverError::Input(format!("bad number in ease {name:?}"))
                        })?;
                    }
                    return Ok(Ease::CubicBezier(v[0], v[1], v[2], v[3]));
                }
                return Err(DriverError::Input(format!("unknown ease {name:?}")));
            }
        };
        Ok(e)
    }

    /// Apply the easing to progress `p` (clamped to [0,1] first, except
    /// springs which are evaluated on the clamped progress too).
    pub fn apply(&self, p: f64) -> f64 {
        let p = clamp01(p);
        match *self {
            Ease::Linear => p,
            Ease::InQuad => p * p,
            Ease::OutQuad => 1.0 - (1.0 - p) * (1.0 - p),
            Ease::InOutQuad => {
                if p < 0.5 {
                    2.0 * p * p
                } else {
                    1.0 - (-2.0 * p + 2.0).powi(2) / 2.0
                }
            }
            Ease::InCubic => p * p * p,
            Ease::OutCubic => 1.0 - (1.0 - p).powi(3),
            Ease::InOutCubic => {
                if p < 0.5 {
                    4.0 * p * p * p
                } else {
                    1.0 - (-2.0 * p + 2.0).powi(3) / 2.0
                }
            }
            Ease::InQuart => p.powi(4),
            Ease::OutQuart => 1.0 - (1.0 - p).powi(4),
            Ease::InOutQuart => {
                if p < 0.5 {
                    8.0 * p.powi(4)
                } else {
                    1.0 - (-2.0 * p + 2.0).powi(4) / 2.0
                }
            }
            Ease::InQuint => p.powi(5),
            Ease::OutQuint => 1.0 - (1.0 - p).powi(5),
            Ease::InOutQuint => {
                if p < 0.5 {
                    16.0 * p.powi(5)
                } else {
                    1.0 - (-2.0 * p + 2.0).powi(5) / 2.0
                }
            }
            Ease::InSine => 1.0 - (p * std::f64::consts::FRAC_PI_2).cos(),
            Ease::OutSine => (p * std::f64::consts::FRAC_PI_2).sin(),
            Ease::InOutSine => -(std::f64::consts::PI * p).cos() / 2.0 + 0.5,
            Ease::InExpo => {
                if p == 0.0 {
                    0.0
                } else {
                    2f64.powf(10.0 * p - 10.0)
                }
            }
            Ease::OutExpo => {
                if p == 1.0 {
                    1.0
                } else {
                    1.0 - 2f64.powf(-10.0 * p)
                }
            }
            Ease::InOutExpo => {
                if p == 0.0 {
                    0.0
                } else if p == 1.0 {
                    1.0
                } else if p < 0.5 {
                    2f64.powf(20.0 * p - 10.0) / 2.0
                } else {
                    (2.0 - 2f64.powf(-20.0 * p + 10.0)) / 2.0
                }
            }
            Ease::InCirc => 1.0 - (1.0 - p * p).sqrt(),
            Ease::OutCirc => (1.0 - (p - 1.0) * (p - 1.0)).sqrt(),
            Ease::InOutCirc => {
                if p < 0.5 {
                    (1.0 - (1.0 - (2.0 * p) * (2.0 * p)).sqrt()) / 2.0
                } else {
                    ((1.0 - (-2.0 * p + 2.0) * (-2.0 * p + 2.0)).sqrt() + 1.0) / 2.0
                }
            }
            Ease::InBack => {
                let c1 = 1.70158;
                let c3 = c1 + 1.0;
                c3 * p * p * p - c1 * p * p
            }
            Ease::OutBack => {
                let c1 = 1.70158;
                let c3 = c1 + 1.0;
                1.0 + c3 * (p - 1.0).powi(3) + c1 * (p - 1.0).powi(2)
            }
            Ease::InOutBack => {
                let c1 = 1.70158;
                let c2 = c1 * 1.525;
                if p < 0.5 {
                    ((2.0 * p).powi(2) * ((c2 + 1.0) * 2.0 * p - c2)) / 2.0
                } else {
                    ((2.0 * p - 2.0).powi(2) * ((c2 + 1.0) * (p * 2.0 - 2.0) + c2) + 2.0) / 2.0
                }
            }
            Ease::InElastic => {
                if p == 0.0 {
                    0.0
                } else if p == 1.0 {
                    1.0
                } else {
                    -2f64.powf(10.0 * p - 10.0)
                        * ((p * 10.0 - 10.75) * (2.0 * std::f64::consts::PI / 3.0)).sin()
                }
            }
            Ease::OutElastic => {
                if p == 0.0 {
                    0.0
                } else if p == 1.0 {
                    1.0
                } else {
                    2f64.powf(-10.0 * p) * ((p * 10.0 - 0.75) * (2.0 * std::f64::consts::PI / 3.0)).sin() + 1.0
                }
            }
            Ease::InOutElastic => {
                if p == 0.0 {
                    0.0
                } else if p == 1.0 {
                    1.0
                } else if p < 0.5 {
                    -(2f64.powf(20.0 * p - 10.0)
                        * ((20.0 * p - 11.125) * (2.0 * std::f64::consts::PI / 4.5)).sin())
                        / 2.0
                } else {
                    (2f64.powf(-20.0 * p + 10.0)
                        * ((20.0 * p - 11.125) * (2.0 * std::f64::consts::PI / 4.5)).sin())
                        / 2.0
                        + 1.0
                }
            }
            Ease::InBounce => 1.0 - Ease::OutBounce.apply(1.0 - p),
            Ease::OutBounce => {
                let n1 = 7.5625;
                let d1 = 2.75;
                if p < 1.0 / d1 {
                    n1 * p * p
                } else if p < 2.0 / d1 {
                    n1 * (p - 1.5 / d1) * (p - 1.5 / d1) + 0.75
                } else if p < 2.5 / d1 {
                    n1 * (p - 2.25 / d1) * (p - 2.25 / d1) + 0.9375
                } else {
                    n1 * (p - 2.625 / d1) * (p - 2.625 / d1) + 0.984375
                }
            }
            Ease::InOutBounce => {
                if p < 0.5 {
                    (1.0 - Ease::OutBounce.apply(1.0 - 2.0 * p)) / 2.0
                } else {
                    (1.0 + Ease::OutBounce.apply(2.0 * p - 1.0)) / 2.0
                }
            }
            Ease::Steps(n) => (p * n as f64).floor() / n as f64,
            Ease::CubicBezier(x1, y1, x2, y2) => cubic_bezier_y(p, x1, y1, x2, y2),
            Ease::Spring {
                stiffness,
                damping,
                mass,
            } => spring_value(p, stiffness, damping, mass),
        }
    }
}

/// Solve a cubic Bezier for y at progress x by Newton iteration on t.
fn cubic_bezier_y(x: f64, x1: f64, y1: f64, x2: f64, y2: f64) -> f64 {
    // Bezier x(t) and y(t); find t with x(t) = x.
    let bx = |t: f64| {
        let u = 1.0 - t;
        3.0 * u * u * t * x1 + 3.0 * u * t * t * x2 + t * t * t
    };
    let by = |t: f64| {
        let u = 1.0 - t;
        3.0 * u * u * t * y1 + 3.0 * u * t * t * y2 + t * t * t
    };
    let dx = |t: f64| {
        let u = 1.0 - t;
        3.0 * u * u * x1 + 6.0 * u * t * (x2 - x1) + 3.0 * t * t * (1.0 - x2)
    };
    let mut t = x;
    for _ in 0..8 {
        let err = bx(t) - x;
        if err.abs() < 1e-6 {
            break;
        }
        let d = dx(t);
        if d.abs() < 1e-6 {
            break;
        }
        t = (t - err / d).clamp(0.0, 1.0);
    }
    by(t)
}

/// Closed-form underdamped spring from rest to 1 over normalised time p.
/// `p` is progress through the spring's nominal duration; the spring is
/// evaluated as a function of p only, so it stays seekable.
fn spring_value(p: f64, stiffness: f64, damping: f64, mass: f64) -> f64 {
    if stiffness <= 0.0 || mass <= 0.0 {
        return p;
    }
    let w0 = (stiffness / mass).sqrt();
    let zeta = damping / (2.0 * (stiffness * mass).sqrt());
    // Map p in [0,1] to time in [0, T] with T chosen as ~4 time constants
    // (zeta*w0)^-1, so the spring has roughly settled by p = 1.
    let t = p * (4.0 / (zeta * w0)).min(40.0 / w0).max(4.0 / w0);
    if zeta >= 1.0 {
        // Critically/over-damped: 1 - (1 + w0 t) e^(-w0 t)
        1.0 - (1.0 + w0 * t) * (-w0 * t).exp()
    } else {
        let wd = w0 * (1.0 - zeta * zeta).sqrt();
        let e = (-zeta * w0 * t).exp();
        1.0 - e * ((wd * t).cos() + zeta / (1.0 - zeta * zeta).sqrt() * (wd * t).sin())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoints_are_fixed_points() {
        for name in [
            "linear", "inQuad", "outQuint", "inOutCubic", "inSine", "outExpo",
            "inCirc", "outBack", "inElastic", "outBounce", "inOutBounce",
            "steps(4)", "cubicBezier(.5,.05,.1,.3)",
        ] {
            let e = Ease::parse(name).unwrap();
            assert!((e.apply(0.0)).abs() < 1e-9, "{name} at 0");
            assert!((e.apply(1.0) - 1.0).abs() < 1e-9, "{name} at 1");
        }
    }

    #[test]
    fn unknown_ease_is_input_error() {
        assert!(matches!(Ease::parse("wobble"), Err(DriverError::Input(_))));
        assert!(matches!(Ease::parse("steps(0)"), Err(DriverError::Input(_))));
        assert!(matches!(
            Ease::parse("cubicBezier(1,2)"),
            Err(DriverError::Input(_))
        ));
    }

    #[test]
    fn in_out_quint_midpoint() {
        let e = Ease::parse("inOutQuint").unwrap();
        assert!((e.apply(0.5) - 0.5).abs() < 1e-9);
        assert!(e.apply(0.25) < 0.25);
        assert!(e.apply(0.75) > 0.75);
    }

    #[test]
    fn back_ease_overshoots() {
        let e = Ease::parse("outBack").unwrap();
        assert!(e.apply(0.7) > 1.0);
    }

    #[test]
    fn steps_is_discrete() {
        let e = Ease::parse("steps(4)").unwrap();
        assert_eq!(e.apply(0.1), 0.0);
        assert_eq!(e.apply(0.3), 0.25);
        assert_eq!(e.apply(0.9), 0.75);
    }

    #[test]
    fn spring_settles_near_one() {
        let e = Ease::Spring {
            stiffness: 100.0,
            damping: 10.0,
            mass: 1.0,
        };
        let v = e.apply(1.0);
        assert!((v - 1.0).abs() < 0.05, "spring at 1: {v}");
        assert!(e.apply(0.0).abs() < 1e-9);
    }
}
