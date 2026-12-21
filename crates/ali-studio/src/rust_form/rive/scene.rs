//! Input schedules and the Lane A scene contract.
//!
//! Rive's interactivity is live: pointer, hover, click, scroll, live
//! data. A video render has none of those. The bridge is an *input
//! schedule*: the caller writes, ahead of time, what every input does at
//! every moment — keyframes of input values over the clip. With the
//! schedule fixed, the state machine becomes a pure function of frame:
//! `inputs_at(frame)` then `advance` then the current state. That is
//! exactly Ali Studio Lane A's `seek(t)` contract.
//!
//! Anything that cannot be written ahead of time — a live pointer, a
//! scroll position, an API response, a user's click — is refused
//! `Unsupported`. Data binding to live data is refused the same way.

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use crate::rust_form::rive::inputs::InputValue;
use crate::rust_form::TimeRangeMs;

/// One keyframe of one input's value.
#[derive(Debug, Clone, PartialEq)]
pub struct InputKeyframe {
    pub input_name: String,
    pub at_ms: u64,
    pub value: InputValue,
}

/// A trigger fire at a moment in time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TriggerFire {
    pub input_name: String,
    pub at_ms: u64,
}

/// The full input schedule for one render: value keyframes plus trigger
/// fires, all sorted by time. Between keyframes a number/boolean holds
/// its last value; numbers interpolate linearly between two keyframes.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct InputSchedule {
    pub keyframes: Vec<InputKeyframe>,
    pub fires: Vec<TriggerFire>,
}

impl InputSchedule {
    pub fn new() -> Self {
        Self::default()
    }

    /// Add a value keyframe. Keyframes for one input must be added in
    /// non-decreasing time order.
    pub fn keyframe(&mut self, input_name: &str, at_ms: u64, value: InputValue) -> Result<()> {
        if let Some(last) = self
            .keyframes
            .iter()
            .rev()
            .find(|k| k.input_name == input_name)
        {
            if at_ms < last.at_ms {
                return Err(DriverError::Input(format!(
                    "keyframes for {input_name} out of order: {at_ms} after {}",
                    last.at_ms
                )));
            }
        }
        self.keyframes.push(InputKeyframe {
            input_name: input_name.to_string(),
            at_ms,
            value,
        });
        Ok(())
    }

    /// Schedule a trigger fire at a moment.
    pub fn fire_at(&mut self, input_name: &str, at_ms: u64) {
        self.fires.push(TriggerFire {
            input_name: input_name.to_string(),
            at_ms,
        });
    }

    /// Value of a number input at `at_ms`, linearly interpolated between
    /// its surrounding keyframes. `None` when the input has no keyframes.
    pub fn number_at(&self, input_name: &str, at_ms: u64) -> Option<f64> {
        let frames: Vec<&InputKeyframe> = self
            .keyframes
            .iter()
            .filter(|k| k.input_name == input_name)
            .collect();
        let mut prev: Option<&InputKeyframe> = None;
        let mut next: Option<&InputKeyframe> = None;
        for k in frames {
            match k.value {
                InputValue::Number(_) => {
                    if k.at_ms <= at_ms {
                        prev = Some(k);
                    } else {
                        next = Some(k);
                        break;
                    }
                }
                _ => return None,
            }
        }
        match (prev, next) {
            (None, None) => None,
            (Some(p), None) => p.number(),
            (None, Some(n)) => n.number(),
            (Some(p), Some(n)) => {
                let (pv, nv) = (p.number()?, n.number()?);
                if n.at_ms == p.at_ms {
                    return Some(pv);
                }
                let t = (at_ms - p.at_ms) as f64 / (n.at_ms - p.at_ms) as f64;
                Some(pv + (nv - pv) * t)
            }
        }
    }

    /// Value of a boolean input at `at_ms` (holds its last keyframe).
    pub fn boolean_at(&self, input_name: &str, at_ms: u64) -> Option<bool> {
        self.keyframes
            .iter()
            .filter(|k| k.input_name == input_name && k.at_ms <= at_ms)
            .last()
            .and_then(|k| match k.value {
                InputValue::Boolean(b) => Some(b),
                _ => None,
            })
    }

    /// Trigger fires scheduled in the half-open window `(after_ms, up_to_ms]`.
    /// Frames sit at 33 ms steps, so a fire at 500 ms must be caught by
    /// the frame that covers it — exact-ms matching would silently drop
    /// it. The caller passes the previous frame's time as `after_ms`.
    pub fn fires_in_window(&self, after_ms: u64, up_to_ms: u64) -> Vec<&str> {
        self.fires
            .iter()
            .filter(|f| f.at_ms > after_ms && f.at_ms <= up_to_ms)
            .map(|f| f.input_name.as_str())
            .collect()
    }
}

impl InputKeyframe {
    fn number(&self) -> Option<f64> {
        match self.value {
            InputValue::Number(v) => Some(v),
            _ => None,
        }
    }
}

/// A seekable Rive scene for Lane A: which artboard and state machine,
/// over which time range, at which frame rate, driven by an input
/// schedule written ahead of time.
#[derive(Debug, Clone, PartialEq)]
pub struct SceneSpec {
    pub artboard: String,
    pub state_machine: String,
    pub range: TimeRangeMs,
    pub fps: crate::rust_form::rive::Fps,
    pub schedule: InputSchedule,
    /// Width/height of the render surface, in pixels.
    pub width: u32,
    pub height: u32,
}

impl SceneSpec {
    pub fn new(
        artboard: &str,
        state_machine: &str,
        range: TimeRangeMs,
        fps: crate::rust_form::rive::Fps,
        width: u32,
        height: u32,
    ) -> Result<Self> {
        if artboard.is_empty() || state_machine.is_empty() {
            return Err(DriverError::Input(
                "artboard and state machine names must not be empty".into(),
            ));
        }
        if width == 0 || height == 0 {
            return Err(DriverError::Input(format!(
                "render surface {width}x{height} has a zero side"
            )));
        }
        Ok(Self {
            artboard: artboard.to_string(),
            state_machine: state_machine.to_string(),
            range,
            fps,
            schedule: InputSchedule::new(),
            width,
            height,
        })
    }

    /// Number of frames the scene renders.
    pub fn frame_count(&self) -> u64 {
        let ms = self.range.duration_ms();
        (ms + self.fps.frame_ms() - 1) / self.fps.frame_ms()
    }

    /// Time of a frame, in ms from the range start.
    pub fn frame_time_ms(&self, frame: u64) -> u64 {
        self.range.start_ms + frame * self.fps.frame_ms()
    }

    /// Refuse live inputs: a pointer position, a scroll offset, a click,
    /// an API response — none of these can be written ahead of time, so
    /// none of them can be rendered to video.
    pub fn live_input(_kind: &str) -> Result<()> {
        Err(DriverError::Unsupported(
            "live inputs (pointer, hover, click, scroll, live data binding) \
             cannot be rendered to video; write the input schedule ahead of time"
                .into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn schedule() -> InputSchedule {
        let mut s = InputSchedule::new();
        s.keyframe("progress", 0, InputValue::Number(0.0)).unwrap();
        s.keyframe("progress", 1000, InputValue::Number(100.0))
            .unwrap();
        s.keyframe("hovered", 0, InputValue::Boolean(false))
            .unwrap();
        s.keyframe("hovered", 500, InputValue::Boolean(true))
            .unwrap();
        s.fire_at("bump", 250);
        s
    }

    #[test]
    fn number_interpolates_linearly() {
        let s = schedule();
        assert!((s.number_at("progress", 500).unwrap() - 50.0).abs() < 1e-9);
        assert!((s.number_at("progress", 0).unwrap() - 0.0).abs() < 1e-9);
        assert!((s.number_at("progress", 2000).unwrap() - 100.0).abs() < 1e-9);
        assert!(s.number_at("missing", 500).is_none());
    }

    #[test]
    fn boolean_holds_last_keyframe() {
        let s = schedule();
        assert_eq!(s.boolean_at("hovered", 499), Some(false));
        assert_eq!(s.boolean_at("hovered", 500), Some(true));
        assert_eq!(s.boolean_at("hovered", 0), Some(false));
    }

    #[test]
    fn fires_in_window_catches_frame_boundaries() {
        let s = schedule();
        // Fire at 250 ms is caught by the frame covering (231, 264].
        assert_eq!(s.fires_in_window(231, 264), vec!["bump"]);
        // And not by an earlier window.
        assert!(s.fires_in_window(0, 231).is_empty());
        // A fire is caught exactly once: the next window excludes it.
        assert!(s.fires_in_window(264, 297).is_empty());
    }

    #[test]
    fn out_of_order_keyframes_refused() {
        let mut s = InputSchedule::new();
        s.keyframe("progress", 1000, InputValue::Number(1.0))
            .unwrap();
        assert!(s
            .keyframe("progress", 500, InputValue::Number(0.0))
            .is_err());
    }

    #[test]
    fn scene_frame_count_rounds_up() {
        let spec = SceneSpec::new(
            "Main",
            "SM",
            TimeRangeMs::new(0, 2000).unwrap(),
            crate::rust_form::rive::Fps::new(30).unwrap(),
            640,
            360,
        )
        .unwrap();
        assert_eq!(spec.frame_count(), 61);
        assert_eq!(spec.frame_time_ms(30), 990);
    }

    #[test]
    fn live_input_refused() {
        assert!(SceneSpec::live_input("pointer").is_err());
    }
}
