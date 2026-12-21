//! A tween: one named property animated from `from` to `to` over a
//! duration, with delay, ease, repeat and yoyo — the `gsap.to()` shape.
//!
//! `value_at(time_ms)` is a pure function of time. No wall clock, no DOM,
//! no GSAP runtime. Times are milliseconds; durations must be > 0.

use super::ease::Ease;
use crate::driver_common::DriverError;
use crate::rust_form::Result;

#[derive(Debug, Clone, PartialEq)]
pub struct TweenError(pub String);

/// One property tween.
#[derive(Debug, Clone)]
pub struct Tween {
    /// Property name, e.g. `"x"`, `"opacity"`, `"scale"`, `"rotation"`.
    pub property: String,
    pub from: f64,
    pub to: f64,
    /// Duration of one pass, milliseconds. Must be > 0.
    pub duration_ms: f64,
    /// Delay before the first pass starts, milliseconds. Must be >= 0.
    pub delay_ms: f64,
    pub ease: Ease,
    /// Extra repeats after the first pass (GSAP `repeat`). 0 = play once.
    pub repeat: u32,
    /// Alternate direction on each repeat (GSAP `yoyo`).
    pub yoyo: bool,
    /// Pause between repeats, milliseconds.
    pub repeat_delay_ms: f64,
}

impl Tween {
    pub fn new(
        property: impl Into<String>,
        from: f64,
        to: f64,
        duration_ms: f64,
        ease: Ease,
    ) -> Result<Self> {
        if !(duration_ms > 0.0) || !duration_ms.is_finite() {
            return Err(DriverError::Input(format!(
                "tween {property} duration_ms must be > 0, got {duration_ms}",
                property = property.into()
            )));
        }
        Ok(Tween {
            property: property.into(),
            from,
            to,
            duration_ms,
            delay_ms: 0.0,
            ease,
            repeat: 0,
            yoyo: false,
            repeat_delay_ms: 0.0,
        })
    }

    /// Total wall time of the whole tween including delay and repeats.
    pub fn total_duration_ms(&self) -> f64 {
        let cycle = self.duration_ms + self.repeat_delay_ms;
        self.delay_ms + self.duration_ms + cycle * self.repeat as f64
    }

    /// Value of the property at `time_ms` (absolute, from tween start).
    /// Before the delay it holds `from`; after the last pass it holds the
    /// final value (which is `from` when yoyo ends on an odd pass).
    pub fn value_at(&self, time_ms: f64) -> f64 {
        if time_ms <= self.delay_ms {
            return self.from;
        }
        let t = time_ms - self.delay_ms;
        let cycle_len = self.duration_ms + self.repeat_delay_ms;
        let cycle = (t / cycle_len).floor();
        let cycle = cycle as u32;
        if cycle > self.repeat {
            // Past the end: final value depends on yoyo parity.
            let last_odd = self.yoyo && self.repeat % 2 == 1;
            return if last_odd { self.from } else { self.to };
        }
        let in_cycle = t - cycle as f64 * cycle_len;
        if in_cycle >= self.duration_ms {
            // Inside a repeat delay: hold the end value of that pass.
            let odd = self.yoyo && cycle % 2 == 1;
            return if odd { self.from } else { self.to };
        }
        let mut p = in_cycle / self.duration_ms;
        if self.yoyo && cycle % 2 == 1 {
            p = 1.0 - p;
        }
        self.from + (self.to - self.from) * self.ease.apply(p)
    }

    /// Value at a frame number, given the scene frame rate. Pure function.
    pub fn value_at_frame(&self, frame: u32, fps: f64) -> f64 {
        self.value_at(frame as f64 / fps * 1000.0)
    }
}

#[cfg(test)]
mod tests {
    use super::super::ease::Ease;
    use super::*;

    fn approx(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn linear_midpoint() {
        let t = Tween::new("x", 0.0, 100.0, 1000.0, Ease::None).unwrap();
        assert!(approx(t.value_at(0.0), 0.0));
        assert!(approx(t.value_at(500.0), 50.0));
        assert!(approx(t.value_at(1000.0), 100.0));
        assert!(approx(t.value_at(5000.0), 100.0));
    }

    #[test]
    fn delay_holds_from() {
        let mut t = Tween::new("opacity", 0.0, 1.0, 1000.0, Ease::None).unwrap();
        t.delay_ms = 500.0;
        assert!(approx(t.value_at(250.0), 0.0));
        assert!(approx(t.value_at(1000.0), 0.5));
    }

    #[test]
    fn eased_tween() {
        let t = Tween::new("x", 0.0, 100.0, 1000.0, Ease::parse("power2.in").unwrap()).unwrap();
        assert!(approx(t.value_at(500.0), 25.0));
    }

    #[test]
    fn repeat_replays() {
        let mut t = Tween::new("x", 0.0, 100.0, 1000.0, Ease::None).unwrap();
        t.repeat = 1;
        assert!(approx(t.value_at(1500.0), 50.0));
        assert!(approx(t.value_at(2000.0), 100.0));
        assert!(approx(t.total_duration_ms(), 2000.0));
    }

    #[test]
    fn yoyo_returns() {
        let mut t = Tween::new("x", 0.0, 100.0, 1000.0, Ease::None).unwrap();
        t.repeat = 1;
        t.yoyo = true;
        assert!(approx(t.value_at(1500.0), 50.0));
        assert!(approx(t.value_at(2000.0), 0.0));
    }

    #[test]
    fn repeat_delay_holds_end_value() {
        let mut t = Tween::new("x", 0.0, 100.0, 1000.0, Ease::None).unwrap();
        t.repeat = 1;
        t.repeat_delay_ms = 500.0;
        assert!(approx(t.value_at(1200.0), 100.0));
        assert!(approx(t.value_at(2000.0), 50.0));
        assert!(approx(t.total_duration_ms(), 2500.0));
    }

    #[test]
    fn zero_duration_is_an_error() {
        assert!(Tween::new("x", 0.0, 1.0, 0.0, Ease::None).is_err());
        assert!(Tween::new("x", 0.0, 1.0, -5.0, Ease::None).is_err());
    }

    #[test]
    fn frame_lookup() {
        let t = Tween::new("x", 0.0, 100.0, 1000.0, Ease::None).unwrap();
        assert!(approx(t.value_at_frame(15, 30.0), 50.0));
    }
}
