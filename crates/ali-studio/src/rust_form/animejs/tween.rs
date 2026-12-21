//! Tweens: one animated property on one target, as a pure function of time.
//!
//! Shape mirrors `animate(targets, { x: 320, rotate: {...}, duration,
//! delay, ease, loop, alternate })`: a tween animates one property
//! through keyframes over a duration, optionally delayed, looped and/or
//! alternating. Evaluation is `value_at(ms)` — no clock, no DOM.

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use crate::rust_form::animejs::ease::Ease;

/// A value an animation can drive. Numbers cover x/y/opacity/rotate/scale;
/// colours are RGBA so CSS/SVG colour properties stay in the same shape.
#[derive(Debug, Clone, PartialEq)]
pub enum AnimValue {
    Number(f64),
    Color([f64; 4]),
}

impl AnimValue {
    /// Linear interpolation between two values of the same kind.
    pub fn lerp(&self, other: &AnimValue, t: f64) -> Result<AnimValue> {
        match (self, other) {
            (AnimValue::Number(a), AnimValue::Number(b)) => {
                Ok(AnimValue::Number(a + (b - a) * t))
            }
            (AnimValue::Color(a), AnimValue::Color(b)) => {
                let mut out = [0.0; 4];
                for i in 0..4 {
                    out[i] = a[i] + (b[i] - a[i]) * t;
                }
                Ok(AnimValue::Color(out))
            }
            _ => Err(DriverError::Input(
                "cannot interpolate values of different kinds".to_string(),
            )),
        }
    }
}

/// One keyframe: the value at a normalised offset in [0,1] of the tween.
#[derive(Debug, Clone, PartialEq)]
pub struct Keyframe {
    /// Normalised offset in [0,1].
    pub offset: f64,
    pub value: AnimValue,
    /// Ease used to travel *from the previous keyframe to this one*.
    pub ease: Ease,
}

impl Keyframe {
    pub fn new(offset: f64, value: AnimValue) -> Result<Keyframe> {
        if !(0.0..=1.0).contains(&offset) || !offset.is_finite() {
            return Err(DriverError::Input(format!(
                "keyframe offset must be in [0,1], got {offset}"
            )));
        }
        Ok(Keyframe {
            offset,
            value,
            ease: Ease::Linear,
        })
    }

    pub fn with_ease(mut self, ease: Ease) -> Keyframe {
        self.ease = ease;
        self
    }
}

/// How a tween repeats after its duration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LoopMode {
    /// Play once.
    #[default]
    Once,
    /// Repeat `count` extra times (total `count + 1` plays).
    Repeat(u32),
    /// Repeat forever — only meaningful inside a timeline render plan,
    /// where the caller bounds the total frames.
    Infinite,
}

/// A tween: one property of one target, keyframed over a duration.
#[derive(Debug, Clone)]
pub struct Tween {
    pub target: String,
    pub property: String,
    /// Sorted by offset, first offset 0.0, last offset 1.0.
    pub keyframes: Vec<Keyframe>,
    /// Duration in ms (must be > 0).
    pub duration_ms: f64,
    /// Delay before the tween starts, in ms (>= 0).
    pub delay_ms: f64,
    pub loop_mode: LoopMode,
    /// When true, each repeat runs backwards (alternate direction).
    pub alternate: bool,
}

impl Tween {
    /// Build a tween from a `from` value and a `to` value with one ease.
    pub fn from_to(
        target: &str,
        property: &str,
        from: AnimValue,
        to: AnimValue,
        duration_ms: f64,
        ease: Ease,
    ) -> Result<Tween> {
        let keyframes = vec![
            Keyframe::new(0.0, from)?,
            Keyframe::new(1.0, to)?.with_ease(ease),
        ];
        Tween::new(target, property, keyframes, duration_ms)
    }

    pub fn new(
        target: &str,
        property: &str,
        mut keyframes: Vec<Keyframe>,
        duration_ms: f64,
    ) -> Result<Tween> {
        if target.is_empty() {
            return Err(DriverError::Input("target must not be empty".to_string()));
        }
        if property.is_empty() {
            return Err(DriverError::Input(
                "property must not be empty".to_string(),
            ));
        }
        if duration_ms <= 0.0 || !duration_ms.is_finite() {
            return Err(DriverError::Input(format!(
                "duration_ms must be > 0, got {duration_ms}"
            )));
        }
        if keyframes.len() < 2 {
            return Err(DriverError::Input(
                "a tween needs at least 2 keyframes".to_string(),
            ));
        }
        keyframes.sort_by(|a, b| a.offset.partial_cmp(&b.offset).unwrap());
        if (keyframes.first().unwrap().offset - 0.0).abs() > 1e-9
            || (keyframes.last().unwrap().offset - 1.0).abs() > 1e-9
        {
            return Err(DriverError::Input(
                "keyframes must start at offset 0.0 and end at 1.0".to_string(),
            ));
        }
        for w in keyframes.windows(2) {
            if w[0].offset == w[1].offset {
                return Err(DriverError::Input(
                    "duplicate keyframe offsets".to_string(),
                ));
            }
            if std::mem::discriminant(&w[0].value) != std::mem::discriminant(&w[1].value) {
                return Err(DriverError::Input(
                    "all keyframes of one tween must be the same value kind".to_string(),
                ));
            }
        }
        Ok(Tween {
            target: target.to_string(),
            property: property.to_string(),
            keyframes,
            duration_ms,
            delay_ms: 0.0,
            loop_mode: LoopMode::Once,
            alternate: false,
        })
    }

    pub fn with_delay(mut self, delay_ms: f64) -> Result<Tween> {
        if delay_ms < 0.0 || !delay_ms.is_finite() {
            return Err(DriverError::Input(format!(
                "delay_ms must be >= 0, got {delay_ms}"
            )));
        }
        self.delay_ms = delay_ms;
        Ok(self)
    }

    pub fn with_loop(mut self, mode: LoopMode, alternate: bool) -> Tween {
        self.loop_mode = mode;
        self.alternate = alternate;
        self
    }

    /// Total wall time of one full play including delay, in ms.
    /// Infinite loops have no finite total; the caller must bound frames.
    pub fn total_ms(&self) -> Option<f64> {
        let plays = match self.loop_mode {
            LoopMode::Once => 1.0,
            LoopMode::Repeat(n) => (n as f64) + 1.0,
            LoopMode::Infinite => return None,
        };
        Some(self.delay_ms + self.duration_ms * plays)
    }

    /// Value at absolute time `ms` (measured from the tween's creation).
    /// Before the delay, returns the first keyframe; after the end, the
    /// last keyframe. Pure function of `ms`.
    pub fn value_at(&self, ms: f64) -> Result<AnimValue> {
        if ms <= self.delay_ms {
            return Ok(self.keyframes.first().unwrap().value.clone());
        }
        let local = ms - self.delay_ms;
        let cycle = match self.loop_mode {
            LoopMode::Once => {
                if local >= self.duration_ms {
                    return Ok(self.keyframes.last().unwrap().value.clone());
                }
                local
            }
            LoopMode::Repeat(n) => {
                let total = self.duration_ms * ((n as f64) + 1.0);
                if local >= total {
                    return Ok(self.keyframes.last().unwrap().value.clone());
                }
                local % self.duration_ms
            }
            LoopMode::Infinite => local % self.duration_ms,
        };
        let mut progress = cycle / self.duration_ms;
        // Alternate: odd cycles run backwards.
        if self.alternate {
            let cycle_index = (local / self.duration_ms).floor() as u64;
            if cycle_index % 2 == 1 {
                progress = 1.0 - progress;
            }
        }
        self.value_at_progress(progress)
    }

    /// Value at normalised progress in [0,1] through the keyframes.
    pub fn value_at_progress(&self, progress: f64) -> Result<AnimValue> {
        let p = progress.clamp(0.0, 1.0);
        if p <= 0.0 {
            return Ok(self.keyframes.first().unwrap().value.clone());
        }
        if p >= 1.0 {
            return Ok(self.keyframes.last().unwrap().value.clone());
        }
        for w in self.keyframes.windows(2) {
            let (a, b) = (&w[0], &w[1]);
            if p >= a.offset && p <= b.offset {
                let span = b.offset - a.offset;
                let local = if span <= 0.0 { 0.0 } else { (p - a.offset) / span };
                let eased = b.ease.apply(local);
                return a.value.lerp(&b.value, eased);
            }
        }
        Ok(self.keyframes.last().unwrap().value.clone())
    }

    /// Value at a frame index for a given fps.
    pub fn value_at_frame(&self, frame: u64, fps: f64) -> Result<AnimValue> {
        let ms = frame as f64 * crate::rust_form::animejs::frame_ms(fps)?;
        self.value_at(ms)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rust_form::animejs::ease::Ease;

    fn simple() -> Tween {
        Tween::from_to(
            ".square",
            "x",
            AnimValue::Number(0.0),
            AnimValue::Number(320.0),
            1250.0,
            Ease::parse("inOutQuint").unwrap(),
        )
        .unwrap()
    }

    #[test]
    fn endpoints() {
        let t = simple();
        assert_eq!(t.value_at(0.0).unwrap(), AnimValue::Number(0.0));
        assert_eq!(t.value_at(1250.0).unwrap(), AnimValue::Number(320.0));
        assert_eq!(t.value_at(9999.0).unwrap(), AnimValue::Number(320.0));
    }

    #[test]
    fn midpoint_is_eased() {
        let t = simple();
        let v = t.value_at(625.0).unwrap();
        assert_eq!(v, AnimValue::Number(160.0));
        let early = t.value_at(312.5).unwrap();
        assert!(matches!(early, AnimValue::Number(v) if v < 80.0));
    }

    #[test]
    fn delay_holds_first_value() {
        let t = simple().with_delay(500.0).unwrap();
        assert_eq!(t.value_at(250.0).unwrap(), AnimValue::Number(0.0));
        assert_eq!(t.value_at(500.0).unwrap(), AnimValue::Number(0.0));
    }

    #[test]
    fn alternate_loop_reverses() {
        let t = simple()
            .with_loop(LoopMode::Repeat(1), true);
        // Second cycle at the same local progress returns the mirrored value.
        let first = t.value_at(312.5).unwrap();
        let second = t.value_at(1250.0 + 312.5).unwrap();
        assert!(matches!((first, second), (AnimValue::Number(a), AnimValue::Number(b)) if (a + b - 320.0).abs() < 1e-6));
    }

    #[test]
    fn keyframes_must_span_zero_to_one() {
        let bad = vec![
            Keyframe::new(0.2, AnimValue::Number(0.0)).unwrap(),
            Keyframe::new(1.0, AnimValue::Number(1.0)).unwrap(),
        ];
        assert!(Tween::new(".a", "x", bad, 100.0).is_err());
    }

    #[test]
    fn color_lerp() {
        let t = Tween::from_to(
            ".a",
            "fill",
            AnimValue::Color([0.0, 0.0, 0.0, 1.0]),
            AnimValue::Color([1.0, 0.0, 0.0, 1.0]),
            1000.0,
            Ease::Linear,
        )
        .unwrap();
        assert_eq!(
            t.value_at(500.0).unwrap(),
            AnimValue::Color([0.5, 0.0, 0.0, 1.0])
        );
    }

    #[test]
    fn value_at_frame_matches_ms() {
        let t = simple();
        let a = t.value_at_frame(30, 30.0).unwrap();
        let b = t.value_at(1000.0).unwrap();
        assert_eq!(a, b);
    }
}
