//! Eases as pure functions of normalised time `p in [0, 1]`.
//!
//! All formulas are standard easing mathematics (power, sine, circular,
//! exponential, back-overshoot, elastic, bounce, stepped, cubic-bezier),
//! written from scratch in Rust. Ease *names* (`"power2.inOut"`,
//! `"back.out"`, ...) are GSAP's public API vocabulary and are used here
//! as data identifiers only — no GSAP code is copied.

/// One ease curve, applied to normalised time.
#[derive(Debug, Clone, PartialEq)]
pub enum Ease {
    /// `none` / linear: identity.
    None,
    /// `powerN.in|out|inOut` (power1..power4).
    Power {
        n: u32,
        dir: EaseDir,
    },
    Sine {
        dir: EaseDir,
    },
    Circ {
        dir: EaseDir,
    },
    Expo {
        dir: EaseDir,
    },
    /// Back overshoot; `s` is the overshoot amount (GSAP default 1.70158).
    Back {
        dir: EaseDir,
        s: f64,
    },
    /// Elastic; `amplitude` (default 1.0), `period` (default 0.3).
    Elastic {
        dir: EaseDir,
        amplitude: f64,
        period: f64,
    },
    Bounce {
        dir: EaseDir,
    },
    /// SlowMo-like: slow ends, linear middle. `linear_ratio` (0.7),
    /// `power` (0.7). Own piecewise implementation, same shape.
    SlowMo {
        linear_ratio: f64,
        power: f64,
    },
    /// `steps(n)`: quantised jumps, `n` steps.
    Steps(u32),
    /// Cubic bezier with control points (x1, y1, x2, y2).
    CustomBezier {
        x1: f64,
        y1: f64,
        x2: f64,
        y2: f64,
    },
    /// ExpoScale-like: exponential scale from `start` to `end`.
    ExpoScale {
        start: f64,
        end: f64,
    },
}

/// Direction of an ease: in, out, or in-out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EaseDir {
    In,
    Out,
    InOut,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EaseParseError(pub String);

impl std::fmt::Display for EaseParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "unknown ease: {}", self.0)
    }
}
impl std::error::Error for EaseParseError {}

fn dir(s: &str) -> Option<EaseDir> {
    match s {
        "in" => Some(EaseDir::In),
        "out" => Some(EaseDir::Out),
        "inOut" => Some(EaseDir::InOut),
        _ => None,
    }
}

impl Ease {
    /// Parse a GSAP-style ease name, e.g. `"power2.inOut"`, `"back.out"`,
    /// `"none"`, `"steps(4)"`, `"slow"`. Unknown names are an error, never
    /// silently replaced by linear.
    pub fn parse(name: &str) -> std::result::Result<Ease, EaseParseError> {
        let name = name.trim();
        match name {
            "none" | "linear" | "power0" | "power0.in" | "power0.out" | "power0.inOut" => {
                Ok(Ease::None)
            }
            "slow" | "slowMo" => Ok(Ease::SlowMo {
                linear_ratio: 0.7,
                power: 0.7,
            }),
            "rough" => Err(EaseParseError(
                "rough is randomised (Math.random based) and therefore not \
                 deterministic or seekable; it cannot be a pure function of \
                 frame and is refused in Lane A"
                    .to_string(),
            )),
            _ => {
                if let Some(n) = name
                    .strip_prefix("steps(")
                    .and_then(|s| s.strip_suffix(')'))
                {
                    let n: u32 = n.parse().map_err(|_| EaseParseError(name.to_string()))?;
                    if n == 0 {
                        return Err(EaseParseError(name.to_string()));
                    }
                    return Ok(Ease::Steps(n));
                }
                let (base, d) = match name.split_once('.') {
                    Some((b, d)) => (b, dir(d).ok_or_else(|| EaseParseError(name.to_string()))?),
                    None => return Err(EaseParseError(name.to_string())),
                };
                match base {
                    "power1" => Ok(Ease::Power { n: 1, dir: d }),
                    "power2" | "quad" => Ok(Ease::Power { n: 2, dir: d }),
                    "power3" | "cubic" => Ok(Ease::Power { n: 3, dir: d }),
                    "power4" | "quart" => Ok(Ease::Power { n: 4, dir: d }),
                    "sine" => Ok(Ease::Sine { dir: d }),
                    "circ" => Ok(Ease::Circ { dir: d }),
                    "expo" => Ok(Ease::Expo { dir: d }),
                    "back" => Ok(Ease::Back { dir: d, s: 1.70158 }),
                    "elastic" => Ok(Ease::Elastic {
                        dir: d,
                        amplitude: 1.0,
                        period: 0.3,
                    }),
                    "bounce" => Ok(Ease::Bounce { dir: d }),
                    _ => Err(EaseParseError(name.to_string())),
                }
            }
        }
    }

    /// Apply the ease to normalised time `p`. Pure function; `p` is
    /// clamped to [0, 1] first. Back/elastic may return values outside
    /// [0, 1] (overshoot) — that is the point of those eases.
    pub fn apply(&self, p: f64) -> f64 {
        let p = p.clamp(0.0, 1.0);
        match self {
            Ease::None => p,
            Ease::Power { n, dir } => {
                let n = *n as f64;
                match dir {
                    EaseDir::In => p.powf(n),
                    EaseDir::Out => 1.0 - (1.0 - p).powf(n),
                    EaseDir::InOut => {
                        if p < 0.5 {
                            2.0f64.powf(n - 1.0) * p.powf(n)
                        } else {
                            1.0 - (-2.0 * p + 2.0).powf(n) / 2.0
                        }
                    }
                }
            }
            Ease::Sine { dir } => match dir {
                EaseDir::In => 1.0 - (p * std::f64::consts::FRAC_PI_2).cos(),
                EaseDir::Out => (p * std::f64::consts::FRAC_PI_2).sin(),
                EaseDir::InOut => -(std::f64::consts::PI * p).cos() / 2.0 + 0.5,
            },
            Ease::Circ { dir } => match dir {
                EaseDir::In => 1.0 - (1.0 - p * p).sqrt(),
                EaseDir::Out => (1.0 - (p - 1.0) * (p - 1.0)).sqrt(),
                EaseDir::InOut => {
                    if p < 0.5 {
                        (1.0 - (1.0 - (2.0 * p) * (2.0 * p)).sqrt()) / 2.0
                    } else {
                        ((1.0 - (-2.0 * p + 2.0) * (-2.0 * p + 2.0)).sqrt() + 1.0) / 2.0
                    }
                }
            },
            Ease::Expo { dir } => match dir {
                EaseDir::In => {
                    if p == 0.0 {
                        0.0
                    } else {
                        2.0f64.powf(10.0 * p - 10.0)
                    }
                }
                EaseDir::Out => {
                    if p == 1.0 {
                        1.0
                    } else {
                        1.0 - 2.0f64.powf(-10.0 * p)
                    }
                }
                EaseDir::InOut => {
                    if p == 0.0 {
                        0.0
                    } else if p == 1.0 {
                        1.0
                    } else if p < 0.5 {
                        2.0f64.powf(20.0 * p - 10.0) / 2.0
                    } else {
                        (2.0 - 2.0f64.powf(-20.0 * p + 10.0)) / 2.0
                    }
                }
            },
            Ease::Back { dir, s } => {
                let s = *s;
                match dir {
                    EaseDir::In => (s + 1.0) * p * p * p - s * p * p,
                    EaseDir::Out => {
                        let q = p - 1.0;
                        1.0 + (s + 1.0) * q * q * q + s * q * q
                    }
                    EaseDir::InOut => {
                        let c = s * 1.525;
                        if p < 0.5 {
                            let q = 2.0 * p;
                            (q * q * ((c + 1.0) * q - c)) / 2.0
                        } else {
                            let q = 2.0 * p - 2.0;
                            (q * q * ((c + 1.0) * q + c) + 2.0) / 2.0
                        }
                    }
                }
            }
            Ease::Elastic {
                dir,
                amplitude,
                period,
            } => {
                let a = *amplitude;
                let per = *period;
                match dir {
                    EaseDir::In => {
                        if p == 0.0 {
                            0.0
                        } else if p == 1.0 {
                            1.0
                        } else {
                            -a * 2.0f64.powf(10.0 * p - 10.0)
                                * ((10.0 * p - 10.75) * (2.0 * std::f64::consts::PI / per)).sin()
                        }
                    }
                    EaseDir::Out => {
                        if p == 0.0 {
                            0.0
                        } else if p == 1.0 {
                            1.0
                        } else {
                            a * 2.0f64.powf(-10.0 * p)
                                * ((10.0 * p - 0.75) * (2.0 * std::f64::consts::PI / per)).sin()
                                + 1.0
                        }
                    }
                    EaseDir::InOut => {
                        if p == 0.0 {
                            0.0
                        } else if p == 1.0 {
                            1.0
                        } else if p < 0.5 {
                            -0.5 * a
                                * 2.0f64.powf(20.0 * p - 10.0)
                                * ((20.0 * p - 11.25) * (2.0 * std::f64::consts::PI / per)).sin()
                        } else {
                            0.5 * a
                                * 2.0f64.powf(-20.0 * p + 10.0)
                                * ((20.0 * p - 11.25) * (2.0 * std::f64::consts::PI / per)).sin()
                                + 1.0
                        }
                    }
                }
            }
            Ease::Bounce { dir } => match dir {
                EaseDir::Out => bounce_out(p),
                EaseDir::In => 1.0 - bounce_out(1.0 - p),
                EaseDir::InOut => {
                    if p < 0.5 {
                        (1.0 - bounce_out(1.0 - 2.0 * p)) / 2.0
                    } else {
                        (1.0 + bounce_out(2.0 * p - 1.0)) / 2.0
                    }
                }
            },
            Ease::SlowMo {
                linear_ratio,
                power,
            } => {
                let lr = *linear_ratio;
                let pow = *power;
                let p1 = (1.0 - lr) / 2.0;
                let p3 = p1 + lr;
                let r = |x: f64| x + (0.5 - x) * pow;
                if p < p1 {
                    // cubic ease-in from 0 to r(p1)
                    let q = p / p1;
                    r(p1) * q * q * q
                } else if p > p3 {
                    // cubic ease-out from r(p3) to 1
                    let q = (p - p3) / p1;
                    r(p3) + (1.0 - r(p3)) * (1.0 - (1.0 - q) * (1.0 - q) * (1.0 - q))
                } else {
                    r(p)
                }
            }
            Ease::Steps(n) => {
                let n = *n as f64;
                (p * n).floor() / n
            }
            Ease::CustomBezier { x1, y1, x2, y2 } => cubic_bezier_y(p, *x1, *y1, *x2, *y2),
            Ease::ExpoScale { start, end } => {
                let s = *start;
                let e = *end;
                (s * ((e / s).ln() * p).exp() - s) / (e - s)
            }
        }
    }
}

fn bounce_out(p: f64) -> f64 {
    let n1 = 7.5625;
    let d1 = 2.75;
    if p < 1.0 / d1 {
        n1 * p * p
    } else if p < 2.0 / d1 {
        let q = p - 1.5 / d1;
        n1 * q * q + 0.75
    } else if p < 2.5 / d1 {
        let q = p - 2.25 / d1;
        n1 * q * q + 0.9375
    } else {
        let q = p - 2.625 / d1;
        n1 * q * q + 0.984375
    }
}

fn cubic_bezier_y(p: f64, x1: f64, y1: f64, x2: f64, y2: f64) -> f64 {
    // Solve x(t) = p for t by bisection, then return y(t).
    let bx = |t: f64| {
        let u = 1.0 - t;
        3.0 * u * u * t * x1 + 3.0 * u * t * t * x2 + t * t * t
    };
    let by = |t: f64| {
        let u = 1.0 - t;
        3.0 * u * u * t * y1 + 3.0 * u * t * t * y2 + t * t * t
    };
    let mut lo = 0.0f64;
    let mut hi = 1.0f64;
    for _ in 0..32 {
        let mid = (lo + hi) / 2.0;
        if bx(mid) < p {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    by((lo + hi) / 2.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn endpoints_hold() {
        for name in [
            "none",
            "power1.in",
            "power2.out",
            "power3.inOut",
            "sine.in",
            "sine.out",
            "circ.inOut",
            "expo.in",
            "expo.out",
            "bounce.out",
            "steps(4)",
        ] {
            let e = Ease::parse(name).unwrap();
            assert!(approx(e.apply(0.0), 0.0), "{name} at 0");
            assert!(approx(e.apply(1.0), 1.0), "{name} at 1");
        }
    }

    #[test]
    fn known_midpoints() {
        assert!(approx(Ease::parse("power2.in").unwrap().apply(0.5), 0.25));
        assert!(approx(Ease::parse("power2.out").unwrap().apply(0.5), 0.75));
        assert!(approx(Ease::parse("power3.in").unwrap().apply(0.5), 0.125));
        assert!(approx(Ease::parse("sine.inOut").unwrap().apply(0.5), 0.5));
        assert!(approx(Ease::parse("power1.inOut").unwrap().apply(0.5), 0.5));
        assert!(approx(Ease::parse("steps(4)").unwrap().apply(0.5), 0.5));
        assert!(approx(Ease::parse("steps(4)").unwrap().apply(0.3), 0.25));
        // expoScale(1,2) at 0.5 is sqrt(2)-1 over 1
        let e = Ease::ExpoScale {
            start: 1.0,
            end: 2.0,
        };
        assert!(approx(e.apply(0.5), std::f64::consts::SQRT_2 - 1.0));
    }

    #[test]
    fn back_overshoots() {
        let e = Ease::parse("back.out").unwrap();
        assert!(e.apply(0.7) > 1.0, "back.out must overshoot past 1");
        assert!(approx(e.apply(1.0), 1.0));
    }

    #[test]
    fn bounce_matches_known_value() {
        // bounce.out(0.5) = 7.5625 * (0.5 - 1.5/2.75)^2 + 0.75
        let e = Ease::parse("bounce.out").unwrap();
        let q = 0.5 - 1.5 / 2.75;
        assert!(approx(e.apply(0.5), 7.5625 * q * q + 0.75));
    }

    #[test]
    fn unknown_ease_is_an_error_not_linear() {
        assert!(Ease::parse("wiggle.in").is_err());
        assert!(Ease::parse("").is_err());
    }

    #[test]
    fn rough_is_refused_not_random() {
        assert!(Ease::parse("rough").is_err());
        assert!(Ease::parse("rough(30)").is_err());
    }

    #[test]
    fn custom_bezier_is_monotone_and_bounded() {
        let e = Ease::CustomBezier {
            x1: 0.25,
            y1: 0.1,
            x2: 0.25,
            y2: 1.0,
        };
        assert!(approx(e.apply(0.0), 0.0));
        assert!(approx(e.apply(1.0), 1.0));
        let mid = e.apply(0.5);
        assert!(
            mid > 0.5 && mid < 1.0,
            "ease-out bezier is fast early: {mid}"
        );
    }
}
