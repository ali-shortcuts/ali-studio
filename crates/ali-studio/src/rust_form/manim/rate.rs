//! Rate functions: the easing curves Manim applies to an animation's
//! local progress `t in [0, 1]`. Re-expressed from the standard
//! mathematics of these curves (sigmoid / polynomial), NOT copied from
//! Manim's `rate_functions.py` — the shapes match, the code is original.
//!
//! Every variant is a pure function of `t`: the same frame always gives
//! the same value, which is exactly the Lane A seekability contract.

/// A named easing curve.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RateFn {
    /// No easing: `t`.
    Linear,
    /// Smooth sigmoid (Manim's default `smooth`).
    Smooth,
    /// Cubic Hermite: `3t^2 - 2t^3`.
    Smoothstep,
    /// Quintic Hermite: `6t^5 - 15t^4 + 10t^3`.
    Smootherstep,
    /// Fast start, slow finish (sigmoid shifted left).
    RushInto,
    /// Slow start, fast finish (sigmoid shifted right).
    SlowInto,
    /// Out and back: rises to 1 at t=0.5, returns to 0 at t=1.
    ThereAndBack,
    /// `sin(t * pi / 2)` — accelerate from rest.
    EaseInSine,
    /// `1 - cos(t * pi / 2)` — decelerate to rest.
    EaseOutSine,
    /// Sine in-out.
    EaseInOutSine,
    /// `t^2` / `1 - (1-t)^2` / quadratic in-out.
    EaseInQuad,
    EaseOutQuad,
    EaseInOutQuad,
    /// Cubic variants.
    EaseInCubic,
    EaseOutCubic,
    EaseInOutCubic,
    /// Quartic variants.
    EaseInQuart,
    EaseOutQuart,
    EaseInOutQuart,
}

fn clamp01(t: f64) -> f64 {
    if t.is_nan() {
        0.0
    } else {
        t.clamp(0.0, 1.0)
    }
}

/// Normalised sigmoid centred at 0.5 with steepness `k`, so
/// `sigmoid(0) = 0` and `sigmoid(1) = 1` exactly.
fn sigmoid01(t: f64, k: f64) -> f64 {
    let s = |x: f64| 1.0 / (1.0 + (-k * (x - 0.5)).exp());
    let (s0, s1) = (s(0.0), s(1.0));
    (s(t) - s0) / (s1 - s0)
}

impl RateFn {
    /// Parse a Manim rate-function name (as written in a scene spec).
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "linear" => RateFn::Linear,
            "smooth" => RateFn::Smooth,
            "smoothstep" => RateFn::Smoothstep,
            "smootherstep" => RateFn::Smootherstep,
            "rush_into" => RateFn::RushInto,
            "slow_into" => RateFn::SlowInto,
            "there_and_back" => RateFn::ThereAndBack,
            "ease_in_sine" => RateFn::EaseInSine,
            "ease_out_sine" => RateFn::EaseOutSine,
            "ease_in_out_sine" => RateFn::EaseInOutSine,
            "ease_in_quad" => RateFn::EaseInQuad,
            "ease_out_quad" => RateFn::EaseOutQuad,
            "ease_in_out_quad" => RateFn::EaseInOutQuad,
            "ease_in_cubic" => RateFn::EaseInCubic,
            "ease_out_cubic" => RateFn::EaseOutCubic,
            "ease_in_out_cubic" => RateFn::EaseInOutCubic,
            "ease_in_quart" => RateFn::EaseInQuart,
            "ease_out_quart" => RateFn::EaseOutQuart,
            "ease_in_out_quart" => RateFn::EaseInOutQuart,
            _ => return None,
        })
    }

    /// Apply the curve to local progress `t`. Always in [0, 1] for
    /// `t in [0, 1]`; inputs are clamped, never panicking.
    pub fn apply(&self, t: f64) -> f64 {
        let t = clamp01(t);
        match self {
            RateFn::Linear => t,
            RateFn::Smooth => sigmoid01(t, 10.0),
            RateFn::Smoothstep => t * t * (3.0 - 2.0 * t),
            RateFn::Smootherstep => t * t * t * (t * (t * 6.0 - 15.0) + 10.0),
            RateFn::RushInto => sigmoid01(t, 10.0).powf(0.5),
            RateFn::SlowInto => sigmoid01(t, 10.0).powf(2.0),
            RateFn::ThereAndBack => {
                if t < 0.5 {
                    sigmoid01(t * 2.0, 10.0)
                } else {
                    1.0 - sigmoid01((t - 0.5) * 2.0, 10.0)
                }
            }
            RateFn::EaseInSine => 1.0 - (t * std::f64::consts::FRAC_PI_2).cos(),
            RateFn::EaseOutSine => (t * std::f64::consts::FRAC_PI_2).sin(),
            RateFn::EaseInOutSine => -( (std::f64::consts::PI * t).cos() - 1.0) / 2.0,
            RateFn::EaseInQuad => t * t,
            RateFn::EaseOutQuad => 1.0 - (1.0 - t) * (1.0 - t),
            RateFn::EaseInOutQuad => {
                if t < 0.5 { 2.0 * t * t } else { 1.0 - (-2.0 * t + 2.0).powi(2) / 2.0 }
            }
            RateFn::EaseInCubic => t * t * t,
            RateFn::EaseOutCubic => 1.0 - (1.0 - t).powi(3),
            RateFn::EaseInOutCubic => {
                if t < 0.5 { 4.0 * t * t * t } else { 1.0 - (-2.0 * t + 2.0).powi(3) / 2.0 }
            }
            RateFn::EaseInQuart => t.powi(4),
            RateFn::EaseOutQuart => 1.0 - (1.0 - t).powi(4),
            RateFn::EaseInOutQuart => {
                if t < 0.5 { 8.0 * t.powi(4) } else { 1.0 - (-2.0 * t + 2.0).powi(4) / 2.0 }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoints_are_exact() {
        for name in [
            "linear", "smooth", "smoothstep", "smootherstep", "rush_into",
            "slow_into", "ease_in_sine", "ease_out_sine", "ease_in_out_sine",
            "ease_in_quad", "ease_out_quad", "ease_in_out_quad",
            "ease_in_cubic", "ease_out_cubic", "ease_in_out_cubic",
            "ease_in_quart", "ease_out_quart", "ease_in_out_quart",
        ] {
            let r = RateFn::parse(name).unwrap();
            assert_eq!(r.apply(0.0), 0.0, "{name} at 0");
            assert!((r.apply(1.0) - 1.0).abs() < 1e-12, "{name} at 1");
        }
        // there_and_back returns to 0.
        assert_eq!(RateFn::ThereAndBack.apply(0.0), 0.0);
        assert!((RateFn::ThereAndBack.apply(1.0)).abs() < 1e-12);
        assert!((RateFn::ThereAndBack.apply(0.5) - 1.0).abs() < 1e-9);
    }

    #[test]
    fn monotone_and_bounded() {
        for name in [
            "linear", "smooth", "smoothstep", "smootherstep", "rush_into",
            "slow_into", "ease_in_sine", "ease_out_sine", "ease_in_out_sine",
            "ease_in_quad", "ease_out_quad", "ease_in_out_quad",
            "ease_in_cubic", "ease_out_cubic", "ease_in_out_cubic",
            "ease_in_quart", "ease_out_quart", "ease_in_out_quart",
        ] {
            let r = RateFn::parse(name).unwrap();
            let mut prev = 0.0f64;
            for i in 0..=100 {
                let v = r.apply(i as f64 / 100.0);
                assert!((0.0..=1.0).contains(&v), "{name} out of range at {i}");
                assert!(v >= prev - 1e-12, "{name} not monotone at {i}");
                prev = v;
            }
        }
    }

    #[test]
    fn unknown_name_is_none() {
        assert_eq!(RateFn::parse("wiggle"), None);
        assert_eq!(RateFn::parse(""), None);
    }

    #[test]
    fn smooth_is_symmetric() {
        let r = RateFn::Smooth;
        assert!((r.apply(0.25) + r.apply(0.75) - 1.0).abs() < 1e-9);
        assert!((r.apply(0.5) - 0.5).abs() < 1e-9);
    }

    #[test]
    fn rush_is_faster_than_slow_early() {
        assert!(RateFn::RushInto.apply(0.25) > RateFn::SlowInto.apply(0.25));
    }
}
