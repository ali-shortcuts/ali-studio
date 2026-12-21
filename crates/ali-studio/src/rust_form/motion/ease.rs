//! Easing curves and springs as pure functions of time.
//!
//! Every function here is deterministic: same input, same output, no
//! wall-clock time, no unseeded randomness. That is what makes a scene
//! seekable: `value = f(t)` for any `t`, so Lane A can screenshot frame
//! `n` by seeking to `t = n / fps`.
//!
//! Springs are time-integrated with a fixed step (semi-implicit Euler at
//! 240 Hz) starting from `t = 0` with zero velocity. Seeking a spring
//! therefore means integrating from the start up to the requested time —
//! the paused timeline's own time — never re-running wall-clock playback.

/// An easing curve. `apply(p)` maps progress `p in [0, 1]` to eased progress.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Ease {
    Linear,
    EaseIn,
    EaseOut,
    EaseInOut,
    CubicBezier(f64, f64, f64, f64),
    /// Discrete steps. `Steps(n)` holds each of `n` steps for `1/n` of the time.
    Steps(u32),
}

impl Ease {
    /// Parse the easing names Motion accepts: `linear`, `easeIn`,
    /// `easeOut`, `easeInOut`, `cubic-bezier(x1, y1, x2, y2)`,
    /// `steps(n)`. A `spring(...)` string is NOT an ease — it is a
    /// `Spring` transition; parsing one here is an `Err`.
    pub fn parse(s: &str) -> Result<Ease, String> {
        let s = s.trim();
        match s {
            "linear" => Ok(Ease::Linear),
            "easeIn" => Ok(Ease::EaseIn),
            "easeOut" => Ok(Ease::EaseOut),
            "easeInOut" => Ok(Ease::EaseInOut),
            _ => {
                if let Some(inner) = s
                    .strip_prefix("cubic-bezier(")
                    .and_then(|r| r.strip_suffix(')'))
                {
                    let parts: Vec<&str> = inner.split(',').collect();
                    if parts.len() != 4 {
                        return Err(format!("cubic-bezier needs 4 numbers: {s}"));
                    }
                    let mut n = [0.0f64; 4];
                    for (i, p) in parts.iter().enumerate() {
                        n[i] = p
                            .trim()
                            .parse::<f64>()
                            .map_err(|_| format!("bad cubic-bezier number: {p}"))?;
                    }
                    if !(0.0..=1.0).contains(&n[0]) || !(0.0..=1.0).contains(&n[2]) {
                        return Err("cubic-bezier x1 and x2 must be in [0, 1]".to_string());
                    }
                    return Ok(Ease::CubicBezier(n[0], n[1], n[2], n[3]));
                }
                if let Some(inner) = s
                    .strip_prefix("steps(")
                    .and_then(|r| r.strip_suffix(')'))
                {
                    let n: u32 = inner
                        .trim()
                        .parse()
                        .map_err(|_| format!("bad steps count: {inner}"))?;
                    if n == 0 {
                        return Err("steps(0) is not an easing".to_string());
                    }
                    return Ok(Ease::Steps(n));
                }
                if s.starts_with("spring(") {
                    return Err(
                        "spring(...) is a Spring transition, not an Ease; use Spring::parse"
                            .to_string(),
                    );
                }
                Err(format!("unknown easing: {s}"))
            }
        }
    }

    /// Eased progress for input progress `p`. Input is clamped to [0, 1].
    pub fn apply(&self, p: f64) -> f64 {
        let p = p.clamp(0.0, 1.0);
        match *self {
            Ease::Linear => p,
            Ease::EaseIn => cubic_bezier_y(0.42, 0.0, 1.0, 1.0, p),
            Ease::EaseOut => cubic_bezier_y(0.0, 0.0, 0.58, 1.0, p),
            Ease::EaseInOut => cubic_bezier_y(0.42, 0.0, 0.58, 1.0, p),
            Ease::CubicBezier(x1, y1, x2, y2) => cubic_bezier_y(x1, y1, x2, y2, p),
            Ease::Steps(n) => ((p * n as f64).floor() / n as f64).min(1.0),
        }
    }
}

fn bezier_coord(a: f64, b: f64, t: f64) -> f64 {
    // Cubic Bezier from (0,0) to (1,1) with control points a, b.
    let u = 1.0 - t;
    3.0 * u * u * t * a + 3.0 * u * t * t * b + t * t * t
}

fn bezier_deriv(a: f64, b: f64, t: f64) -> f64 {
    let u = 1.0 - t;
    3.0 * u * u * a + 6.0 * u * t * (b - a) + 3.0 * t * t * (1.0 - b)
}

/// Solve a cubic-bezier easing for input `x` (progress) -> `y` (eased progress).
fn cubic_bezier_y(x1: f64, y1: f64, x2: f64, y2: f64, x: f64) -> f64 {
    if x <= 0.0 {
        return 0.0;
    }
    if x >= 1.0 {
        return 1.0;
    }
    // Newton iterations on x(t) = x, then fall back to bisection.
    let mut t = x;
    for _ in 0..8 {
        let err = bezier_coord(x1, x2, t) - x;
        if err.abs() < 1e-7 {
            return bezier_coord(y1, y2, t);
        }
        let d = bezier_deriv(x1, x2, t);
        if d.abs() < 1e-7 {
            break;
        }
        t = (t - err / d).clamp(0.0, 1.0);
    }
    let (mut lo, mut hi) = (0.0f64, 1.0f64);
    for _ in 0..24 {
        let mid = (lo + hi) / 2.0;
        if bezier_coord(x1, x2, mid) < x {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    bezier_coord(y1, y2, (lo + hi) / 2.0)
}

/// A spring transition: stiffness / damping / mass, as in Motion's
/// `type: "spring"` and `ease: "spring(stiffness, damping)"` forms.
///
/// Value is a pure function of time: the spring is integrated from `t = 0`
/// with zero initial velocity at a fixed 240 Hz step, so seeking to any `t`
/// reproduces the same value every run.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Spring {
    pub stiffness: f64,
    pub damping: f64,
    pub mass: f64,
}

impl Spring {
    pub fn new(stiffness: f64, damping: f64, mass: f64) -> Result<Spring, String> {
        if stiffness <= 0.0 {
            return Err("spring stiffness must be > 0".to_string());
        }
        if damping < 0.0 {
            return Err("spring damping must be >= 0".to_string());
        }
        if mass <= 0.0 {
            return Err("spring mass must be > 0".to_string());
        }
        Ok(Spring {
            stiffness,
            damping,
            mass,
        })
    }

    /// Parse `spring(stiffness, damping)` / `spring(stiffness, damping, mass)`.
    pub fn parse(s: &str) -> Result<Spring, String> {
        let inner = s
            .trim()
            .strip_prefix("spring(")
            .and_then(|r| r.strip_suffix(')'))
            .ok_or_else(|| format!("not a spring(...) string: {s}"))?;
        let parts: Vec<&str> = inner.split(',').collect();
        if parts.len() < 2 || parts.len() > 3 {
            return Err("spring(...) needs stiffness, damping and optional mass".to_string());
        }
        let mut n = [0.0f64; 3];
        n[2] = 1.0;
        for (i, p) in parts.iter().enumerate() {
            n[i] = p
                .trim()
                .parse::<f64>()
                .map_err(|_| format!("bad spring number: {p}"))?;
        }
        Spring::new(n[0], n[1], n[2])
    }

    /// Spring value at time `t_s` (seconds), moving from `from` to `to`.
    /// Deterministic: integrates from 0 with a fixed step every call.
    pub fn value_at(&self, from: f64, to: f64, t_s: f64) -> f64 {
        if t_s <= 0.0 {
            return from;
        }
        let dt = 1.0 / 240.0;
        let steps = (t_s / dt).round() as usize;
        let mut x = from;
        let mut v = 0.0f64;
        for _ in 0..steps {
            let a = (-self.stiffness * (x - to) - self.damping * v) / self.mass;
            v += a * dt;
            x += v * dt;
        }
        x
    }

    /// Settle time estimate: time until the spring is within 0.5% of target.
    /// Used to bound a spring segment's duration; a spring never "ends" on
    /// its own, so a timeline segment using one must declare a duration.
    pub fn settle_time_s(&self, from: f64, to: f64) -> f64 {
        let span = (to - from).abs().max(1e-9);
        let mut t = 0.0f64;
        loop {
            let v = self.value_at(from, to, t);
            if (v - to).abs() / span < 0.005 || t > 10.0 {
                return t;
            }
            t += 1.0 / 60.0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ease_endpoints() {
        for e in [
            Ease::Linear,
            Ease::EaseIn,
            Ease::EaseOut,
            Ease::EaseInOut,
            Ease::CubicBezier(0.25, 0.1, 0.25, 1.0),
            Ease::Steps(4),
        ] {
            assert_eq!(e.apply(0.0), 0.0);
            assert_eq!(e.apply(1.0), 1.0);
        }
    }

    #[test]
    fn ease_out_is_fast_first() {
        // easeOut covers more than half the distance in the first half.
        assert!(Ease::EaseOut.apply(0.5) > 0.5);
        assert!(Ease::EaseIn.apply(0.5) < 0.5);
        assert!((Ease::EaseInOut.apply(0.5) - 0.5).abs() < 1e-6);
    }

    #[test]
    fn ease_parse_forms() {
        assert_eq!(Ease::parse("linear").unwrap(), Ease::Linear);
        assert_eq!(
            Ease::parse("cubic-bezier(0.25, 0.1, 0.25, 1)").unwrap(),
            Ease::CubicBezier(0.25, 0.1, 0.25, 1.0)
        );
        assert_eq!(Ease::parse("steps(4)").unwrap(), Ease::Steps(4));
        assert!(Ease::parse("spring(100, 10)").is_err());
        assert!(Ease::parse("bounce").is_err());
        assert!(Ease::parse("cubic-bezier(2, 0, 0.5, 1)").is_err());
    }

    #[test]
    fn spring_is_deterministic_and_settles() {
        let s = Spring::new(100.0, 10.0, 1.0).unwrap();
        let a = s.value_at(0.0, 100.0, 0.5);
        let b = s.value_at(0.0, 100.0, 0.5);
        assert_eq!(a, b, "same t must give the same value every call");
        assert!(a > 0.0 && a < 200.0);
        let settled = s.value_at(0.0, 100.0, s.settle_time_s(0.0, 100.0));
        assert!((settled - 100.0).abs() < 0.5);
        assert_eq!(s.value_at(0.0, 100.0, 0.0), 0.0);
        assert_eq!(s.value_at(0.0, 100.0, -1.0), 0.0);
    }

    #[test]
    fn spring_parse_and_validation() {
        assert_eq!(
            Spring::parse("spring(1, 80, 10)").unwrap(),
            Spring {
                stiffness: 1.0,
                damping: 80.0,
                mass: 10.0
            }
        );
        assert!(Spring::new(0.0, 10.0, 1.0).is_err());
        assert!(Spring::new(100.0, -1.0, 1.0).is_err());
        assert!(Spring::new(100.0, 10.0, 0.0).is_err());
    }
}
