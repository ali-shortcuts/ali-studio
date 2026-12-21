//! Timeline: ordered animations with positions, mirroring
//! `createTimeline()` / `.add()` / `.label()` / `.set()`.
//!
//! A timeline is a list of (tween, start_ms) pairs plus labels. Positions
//! are `At(ms)` (absolute), `AfterEnd` (right after the previous entry),
//! `Label(name)` (jump to a label) or `After(label)` (right after a
//! label). Evaluation is `values_at(frame, fps)` — a pure function of
//! frame, which is exactly the Lane A seek contract.

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use crate::rust_form::animejs::tween::{AnimValue, Tween};
use crate::rust_form::animejs::{FrameValue};

/// Where an entry is placed on the timeline.
#[derive(Debug, Clone, PartialEq)]
pub enum Position {
    /// Absolute offset in ms from the timeline start.
    At(f64),
    /// Immediately after the previous entry ends.
    AfterEnd,
    /// At the ms of a named label.
    Label(String),
    /// Immediately after the end of the entry that carries a label.
    After(String),
}

/// One entry: a tween plus where it starts.
#[derive(Debug, Clone)]
pub struct TimelineEntry {
    pub tween: Tween,
    pub start_ms: f64,
}

impl TimelineEntry {
    /// End of this entry (start + tween total, or None for infinite loops).
    pub fn end_ms(&self) -> Option<f64> {
        self.tween.total_ms().map(|t| self.start_ms + t)
    }
}

/// A seekable timeline of tweens.
#[derive(Debug, Clone, Default)]
pub struct Timeline {
    pub entries: Vec<TimelineEntry>,
    /// label -> ms
    pub labels: Vec<(String, f64)>,
}

impl Timeline {
    pub fn new() -> Timeline {
        Timeline::default()
    }

    /// Add a tween at a position. Returns the entry's start ms.
    pub fn add(&mut self, tween: Tween, position: Position) -> Result<f64> {
        let start = match position {
            Position::At(ms) => {
                if ms < 0.0 || !ms.is_finite() {
                    return Err(DriverError::Input(format!(
                        "timeline position must be >= 0, got {ms}"
                    )));
                }
                ms
            }
            Position::AfterEnd => self
                .entries
                .iter()
                .filter_map(|e| e.end_ms())
                .fold(0.0f64, f64::max),
            Position::Label(name) => self
                .labels
                .iter()
                .find(|(n, _)| *n == name)
                .map(|(_, ms)| *ms)
                .ok_or_else(|| DriverError::Input(format!("unknown label {name:?}")))?,
            Position::After(name) => {
                // End of the entry that starts at the label, or the label
                // itself if no entry starts there.
                let label_ms = self
                    .labels
                    .iter()
                    .find(|(n, _)| *n == name)
                    .map(|(_, ms)| *ms)
                    .ok_or_else(|| DriverError::Input(format!("unknown label {name:?}")))?;
                self.entries
                    .iter()
                    .filter(|e| (e.start_ms - label_ms).abs() < 1e-9)
                    .filter_map(|e| e.end_ms())
                    .fold(label_ms, f64::max)
            }
        };
        self.entries.push(TimelineEntry { tween, start_ms: start });
        Ok(start)
    }

    /// Add a label at an absolute ms.
    pub fn label(&mut self, name: &str, ms: f64) -> Result<()> {
        if name.is_empty() {
            return Err(DriverError::Input("label must not be empty".to_string()));
        }
        if ms < 0.0 || !ms.is_finite() {
            return Err(DriverError::Input(format!(
                "label ms must be >= 0, got {ms}"
            )));
        }
        if self.labels.iter().any(|(n, _)| n == name) {
            return Err(DriverError::Input(format!("duplicate label {name:?}")));
        }
        self.labels.push((name.to_string(), ms));
        Ok(())
    }

    /// Total duration in ms, or None if any entry loops infinitely.
    pub fn total_ms(&self) -> Option<f64> {
        let mut total = 0.0f64;
        for e in &self.entries {
            total = total.max(e.end_ms()?);
        }
        Some(total)
    }

    /// All animated values at absolute time `ms`. Later entries win when
    /// two tweens drive the same target+property at the same time.
    pub fn values_at(&self, ms: f64) -> Result<Vec<FrameValue>> {
        let mut out: Vec<FrameValue> = Vec::new();
        for entry in &self.entries {
            let local = ms - entry.start_ms;
            if local < 0.0 {
                continue;
            }
            let value = entry.tween.value_at(local)?;
            let fv = FrameValue {
                target: entry.tween.target.clone(),
                property: entry.tween.property.clone(),
                value,
            };
            if let Some(existing) = out.iter_mut().find(|v| {
                v.target == fv.target && v.property == fv.property
            }) {
                *existing = fv;
            } else {
                out.push(fv);
            }
        }
        Ok(out)
    }

    /// Values at a frame index for a given fps.
    pub fn values_at_frame(&self, frame: u64, fps: f64) -> Result<Vec<FrameValue>> {
        let ms = frame as f64 * crate::rust_form::animejs::frame_ms(fps)?;
        self.values_at(ms)
    }

    /// Number of frames needed to cover the whole timeline at `fps`.
    pub fn frame_count(&self, fps: f64) -> Result<u64> {
        let total = self
            .total_ms()
            .ok_or_else(|| DriverError::Unsupported(
                "infinite loop in timeline: bound the frame count explicitly".to_string(),
            ))?;
        Ok((total / crate::rust_form::animejs::frame_ms(fps)?).ceil() as u64)
    }
}

/// Convenience: read one property's value out of a `values_at` result.
pub fn find_value<'a>(
    values: &'a [FrameValue],
    target: &str,
    property: &str,
) -> Option<&'a AnimValue> {
    values
        .iter()
        .find(|v| v.target == target && v.property == property)
        .map(|v| &v.value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rust_form::animejs::ease::Ease;
    use crate::rust_form::animejs::tween::AnimValue;

    fn tween(target: &str, prop: &str, to: f64, dur: f64) -> Tween {
        Tween::from_to(
            target,
            prop,
            AnimValue::Number(0.0),
            AnimValue::Number(to),
            dur,
            Ease::Linear,
        )
        .unwrap()
    }

    #[test]
    fn after_end_chains() {
        let mut tl = Timeline::new();
        tl.add(tween(".a", "x", 100.0, 1000.0), Position::At(0.0))
            .unwrap();
        let start = tl
            .add(tween(".b", "x", 200.0, 500.0), Position::AfterEnd)
            .unwrap();
        assert_eq!(start, 1000.0);
        assert_eq!(tl.total_ms().unwrap(), 1500.0);
    }

    #[test]
    fn labels_and_after_label() {
        let mut tl = Timeline::new();
        tl.label("intro", 0.0).unwrap();
        tl.add(tween(".a", "x", 100.0, 1000.0), Position::Label("intro".into()))
            .unwrap();
        let start = tl
            .add(tween(".b", "y", 50.0, 500.0), Position::After("intro".into()))
            .unwrap();
        assert_eq!(start, 1000.0);
        assert!(tl
            .add(tween(".c", "x", 1.0, 100.0), Position::Label("nope".into()))
            .is_err());
    }

    #[test]
    fn values_at_frame_is_seekable() {
        let mut tl = Timeline::new();
        tl.add(tween(".a", "x", 320.0, 1000.0), Position::At(0.0))
            .unwrap();
        let v0 = tl.values_at_frame(0, 30.0).unwrap();
        let v15 = tl.values_at_frame(15, 30.0).unwrap();
        let v30 = tl.values_at_frame(30, 30.0).unwrap();
        assert_eq!(
            find_value(&v0, ".a", "x"),
            Some(&AnimValue::Number(0.0))
        );
        assert!(matches!(
            find_value(&v15, ".a", "x"),
            Some(AnimValue::Number(v)) if (v - 160.0).abs() < 1e-9
        ));
        assert_eq!(
            find_value(&v30, ".a", "x"),
            Some(&AnimValue::Number(320.0))
        );
        // Seeking backwards gives the same values again (deterministic).
        assert_eq!(tl.values_at_frame(15, 30.0).unwrap(), v15);
    }

    #[test]
    fn later_entry_wins_on_conflict() {
        let mut tl = Timeline::new();
        tl.add(tween(".a", "x", 100.0, 1000.0), Position::At(0.0))
            .unwrap();
        tl.add(tween(".a", "x", 200.0, 1000.0), Position::At(500.0))
            .unwrap();
        let v = tl.values_at(750.0).unwrap();
        // Second tween at local 250ms -> 50.
        assert_eq!(
            find_value(&v, ".a", "x"),
            Some(&AnimValue::Number(50.0))
        );
    }

    #[test]
    fn frame_count_and_infinite_refusal() {
        let mut tl = Timeline::new();
        tl.add(tween(".a", "x", 100.0, 1000.0), Position::At(0.0))
            .unwrap();
        assert_eq!(tl.frame_count(30.0).unwrap(), 30);
        let mut tl2 = Timeline::new();
        let inf = tween(".a", "x", 100.0, 1000.0)
            .with_loop(crate::rust_form::animejs::tween::LoopMode::Infinite, false);
        tl2.add(inf, Position::At(0.0)).unwrap();
        assert!(tl2.frame_count(30.0).is_err());
    }
}
