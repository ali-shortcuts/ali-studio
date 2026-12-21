//! A timeline: ordered tweens (and nested timelines) at positions — the
//! `gsap.timeline()` shape.
//!
//! Positions are absolute seconds, a label name, `AtEnd` (append after the
//! current end), or `AfterEnd(offset)` (relative to the current end, the
//! GSAP `"+=0.5"` / `"-=0.2"` shape). `value_at(property, time_ms)` is a
//! pure function of time: the latest child affecting the property at that
//! time wins; before any child it is `NotMeasured`, never guessed.
//!
//! Stagger (GSAP `stagger`) is a *construction* helper: it builds N tweens
//! offset by a fixed step. Scroll-driven playback, Draggable, and plugins
//! are refused — they are not seekable.

use super::tween::Tween;
use crate::driver_common::DriverError;
use crate::rust_form::Result;

/// Where a child sits on the timeline (seconds).
#[derive(Debug, Clone, PartialEq)]
pub enum Position {
    /// Absolute seconds from timeline start.
    At(f64),
    /// At a named label.
    Label(String),
    /// Appended right after the current end.
    AtEnd,
    /// Relative to the current end (GSAP `"+=0.5"` / `"-=0.2"`).
    AfterEnd(f64),
}

/// One child of a timeline.
#[derive(Debug, Clone)]
pub enum TimelineChild {
    Tween(Tween),
    Nested {
        timeline: Timeline,
        /// Start offset in seconds, resolved at insert time.
        start_s: f64,
    },
    /// A named label (zero duration, marks a time).
    Label {
        name: String,
        at_s: f64,
    },
}

/// A sequence of tweens and nested timelines.
#[derive(Debug, Clone, Default)]
pub struct Timeline {
    pub children: Vec<TimelineChild>,
}

impl Timeline {
    pub fn new() -> Self {
        Timeline { children: vec![] }
    }

    /// Current end of the timeline in seconds (max child end).
    pub fn end_s(&self) -> f64 {
        let mut end: f64 = 0.0;
        for c in &self.children {
            let e = match c {
                // total_duration_ms() already includes delay_ms.
                TimelineChild::Tween(t) => t.total_duration_ms() / 1000.0,
                TimelineChild::Nested { timeline, start_s } => start_s + timeline.end_s(),
                TimelineChild::Label { .. } => 0.0,
            };
            // Top-level tweens carry their start offset in delay_ms, which
            // total_duration_ms() already includes.
            end = end.max(e);
        }
        end
    }

    /// Total duration in milliseconds.
    pub fn total_duration_ms(&self) -> f64 {
        self.end_s() * 1000.0
    }

    fn resolve(&self, pos: &Position) -> Result<f64> {
        match pos {
            Position::At(s) => {
                if *s < 0.0 {
                    Err(DriverError::Input(format!("position {s} must be >= 0")))
                } else {
                    Ok(*s)
                }
            }
            Position::Label(name) => self
                .label_at(name)
                .ok_or_else(|| DriverError::Input(format!("unknown label: {name}"))),
            Position::AtEnd => Ok(self.end_s()),
            Position::AfterEnd(off) => {
                let end = self.end_s() + off;
                if end < 0.0 {
                    Err(DriverError::Input(format!(
                        "relative position {off} goes before timeline start"
                    )))
                } else {
                    Ok(end)
                }
            }
        }
    }

    /// Time of a label in seconds, if it exists.
    pub fn label_at(&self, name: &str) -> Option<f64> {
        for c in &self.children {
            if let TimelineChild::Label { name: n, at_s } = c {
                if n == name {
                    return Some(*at_s);
                }
            }
        }
        None
    }

    /// Add a label at a position.
    pub fn add_label(&mut self, name: impl Into<String>, pos: Position) -> Result<()> {
        let name = name.into();
        if self.label_at(&name).is_some() {
            return Err(DriverError::Input(format!("duplicate label: {name}")));
        }
        let at_s = self.resolve(&pos)?;
        self.children.push(TimelineChild::Label { name, at_s });
        Ok(())
    }

    /// Add a tween at a position. The tween's own `delay_ms` is replaced
    /// by the resolved start offset (delay is a timeline concept here).
    pub fn add(&mut self, mut tween: Tween, pos: Position) -> Result<()> {
        let start_s = self.resolve(&pos)?;
        tween.delay_ms = start_s * 1000.0;
        self.children.push(TimelineChild::Tween(tween));
        Ok(())
    }

    /// Add a nested timeline at a position.
    pub fn add_nested(&mut self, timeline: Timeline, pos: Position) -> Result<()> {
        let start_s = self.resolve(&pos)?;
        self.children
            .push(TimelineChild::Nested { timeline, start_s });
        Ok(())
    }

    /// Build N copies of a tween with a fixed stagger step between starts
    /// (GSAP `stagger`). Each copy animates a different property name
    /// (`"{base}[{i}]"`), starting at `pos + i * step_s`.
    pub fn stagger(
        &mut self,
        base: &Tween,
        base_name: &str,
        count: usize,
        step_s: f64,
        pos: Position,
    ) -> Result<()> {
        if count == 0 {
            return Err(DriverError::Input("stagger count must be > 0".to_string()));
        }
        if step_s < 0.0 {
            return Err(DriverError::Input("stagger step must be >= 0".to_string()));
        }
        let start_s = self.resolve(&pos)?;
        for i in 0..count {
            let mut t = base.clone();
            t.property = format!("{base_name}[{i}]");
            self.add(t, Position::At(start_s + i as f64 * step_s))?;
        }
        Ok(())
    }

    /// Value of a property at `time_ms`. The latest-starting child that
    /// covers the time wins; if no child has started yet, `NotMeasured`
    /// (never guessed from a later child).
    pub fn value_at(&self, property: &str, time_ms: f64) -> Result<f64> {
        let mut best: Option<(f64, f64)> = None; // (start_ms, value)
        for c in &self.children {
            match c {
                TimelineChild::Tween(t) if t.property == property => {
                    let start = t.delay_ms;
                    if time_ms >= start {
                        let v = t.value_at(time_ms);
                        if best.map_or(true, |(s, _)| start >= s) {
                            best = Some((start, v));
                        }
                    }
                }
                TimelineChild::Nested { timeline, start_s } => {
                    let nested_ms = time_ms - start_s * 1000.0;
                    if nested_ms >= 0.0 {
                        if let Ok(v) = timeline.value_at(property, nested_ms) {
                            let start = start_s * 1000.0;
                            if best.map_or(true, |(s, _)| start >= s) {
                                best = Some((start, v));
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        best.map(|(_, v)| v).ok_or_else(|| {
            DriverError::NotMeasured(format!("no tween for '{property}' at {time_ms} ms"))
        })
    }

    /// Value at a frame number, given the scene frame rate.
    pub fn value_at_frame(&self, property: &str, frame: u32, fps: f64) -> Result<f64> {
        self.value_at(property, frame as f64 / fps * 1000.0)
    }

    /// Refuse scroll-driven playback: ScrollTrigger is wall-clock/scroll
    /// driven and cannot be a pure function of frame.
    pub fn scroll_trigger() -> Result<()> {
        Err(DriverError::Unsupported(
            "ScrollTrigger is scroll-driven, not seekable: Lane A requires \
             pixels = f(frame). Use a timeline with absolute positions instead."
                .to_string(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::super::ease::Ease;
    use super::*;

    fn approx(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    fn tween(prop: &str, from: f64, to: f64, dur: f64) -> Tween {
        Tween::new(prop, from, to, dur, Ease::None).unwrap()
    }

    #[test]
    fn sequential_tweens() {
        let mut tl = Timeline::new();
        tl.add(tween("x", 0.0, 100.0, 1000.0), Position::At(0.0))
            .unwrap();
        tl.add(tween("x", 100.0, 200.0, 1000.0), Position::AtEnd)
            .unwrap();
        assert!(approx(tl.total_duration_ms(), 2000.0));
        assert!(approx(tl.value_at("x", 500.0).unwrap(), 50.0));
        assert!(approx(tl.value_at("x", 1500.0).unwrap(), 150.0));
        assert!(approx(tl.value_at("x", 2500.0).unwrap(), 200.0));
    }

    #[test]
    fn relative_position() {
        let mut tl = Timeline::new();
        tl.add(tween("x", 0.0, 100.0, 1000.0), Position::At(0.0))
            .unwrap();
        tl.add(tween("y", 0.0, 10.0, 500.0), Position::AfterEnd(0.5))
            .unwrap();
        assert!(approx(tl.total_duration_ms(), 2000.0));
        assert!(approx(tl.value_at("y", 1750.0).unwrap(), 5.0));
    }

    #[test]
    fn labels_and_nested() {
        let mut tl = Timeline::new();
        tl.add_label("intro", Position::At(0.0)).unwrap();
        tl.add(
            tween("x", 0.0, 100.0, 1000.0),
            Position::Label("intro".to_string()),
        )
        .unwrap();
        let mut inner = Timeline::new();
        inner
            .add(tween("x", 100.0, 300.0, 1000.0), Position::At(0.0))
            .unwrap();
        tl.add_nested(inner, Position::AtEnd).unwrap();
        assert!(approx(tl.total_duration_ms(), 2000.0));
        assert!(approx(tl.value_at("x", 1500.0).unwrap(), 200.0));
        assert!(tl.add_label("intro", Position::At(0.0)).is_err());
        assert!(tl
            .add(
                tween("z", 0.0, 1.0, 100.0),
                Position::Label("nope".to_string())
            )
            .is_err());
    }

    #[test]
    fn stagger_offsets() {
        let mut tl = Timeline::new();
        tl.stagger(
            &tween("x", 0.0, 100.0, 1000.0),
            "x",
            3,
            0.2,
            Position::At(0.0),
        )
        .unwrap();
        assert!(approx(tl.total_duration_ms(), 1400.0));
        assert!(approx(tl.value_at("x[1]", 700.0).unwrap(), 50.0));
        assert!(approx(tl.value_at("x[2]", 700.0).unwrap(), 30.0));
    }

    #[test]
    fn before_first_tween_is_not_measured() {
        let mut tl = Timeline::new();
        tl.add(tween("x", 0.0, 100.0, 1000.0), Position::At(1.0))
            .unwrap();
        assert!(tl.value_at("x", 500.0).is_err());
    }

    #[test]
    fn scroll_trigger_refused() {
        assert!(Timeline::scroll_trigger().is_err());
    }
}
