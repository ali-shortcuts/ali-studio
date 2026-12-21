//! Keyframeable effects and transitions: Kdenlive's effect shape.
//!
//! Kdenlive ships hundreds of frei0r video effects and LADSPA audio
//! effects, all animatable with keyframes (linear or smooth curves), plus
//! transitions as compositions between tracks and custom effects saved
//! from a set of parameters. This module keeps the parameter/curve shape
//! as pure functions of time; it does NOT render anything — real grading,
//! scopes, and GPU effects stay `Unsupported`.

use crate::driver_common::DriverError;
use crate::rust_form::Result;

/// Curve between two keyframes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Curve {
    /// Straight interpolation.
    Linear,
    /// Smoothstep interpolation (Kdenlive's smooth curve).
    Smooth,
}

/// One keyframe: a parameter value at a timeline position.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Keyframe {
    pub at_ms: u32,
    pub value: f64,
}

/// A parameter animated over time by keyframes. `value_at` is a pure
/// function of time — deterministic and seekable, like Ali Studio Lane A.
#[derive(Debug, Clone)]
pub struct KeyframeTrack {
    pub name: String,
    pub keyframes: Vec<Keyframe>,
}

impl KeyframeTrack {
    pub fn new(name: &str) -> Self {
        Self { name: name.to_string(), keyframes: Vec::new() }
    }

    /// Add a keyframe; positions must be unique and increasing is kept
    /// by sorting. Values must be finite.
    pub fn add(&mut self, at_ms: u32, value: f64) -> Result<()> {
        if !value.is_finite() {
            return Err(DriverError::Input("keyframe value must be finite".to_string()));
        }
        if self.keyframes.iter().any(|k| k.at_ms == at_ms) {
            return Err(DriverError::Input(format!("duplicate keyframe at {at_ms} ms")));
        }
        self.keyframes.push(Keyframe { at_ms, value });
        self.keyframes.sort_by_key(|k| k.at_ms);
        Ok(())
    }

    /// Value at a time. Before the first keyframe: the first value; after
    /// the last: the last value (Kdenlive holds the edge values).
    pub fn value_at(&self, at_ms: u32, curve: Curve) -> Result<f64> {
        if self.keyframes.is_empty() {
            return Err(DriverError::NotMeasured(format!(
                "keyframe track '{}' has no keyframes",
                self.name
            )));
        }
        let first = self.keyframes[0];
        let last = *self.keyframes.last().unwrap();
        if at_ms <= first.at_ms {
            return Ok(first.value);
        }
        if at_ms >= last.at_ms {
            return Ok(last.value);
        }
        for w in self.keyframes.windows(2) {
            let (a, b) = (w[0], w[1]);
            if at_ms >= a.at_ms && at_ms <= b.at_ms {
                let span = (b.at_ms - a.at_ms) as f64;
                let t = (at_ms - a.at_ms) as f64 / span;
                let t = match curve {
                    Curve::Linear => t,
                    Curve::Smooth => t * t * (3.0 - 2.0 * t),
                };
                return Ok(a.value + (b.value - a.value) * t);
            }
        }
        Ok(last.value)
    }
}

/// Families of effects, by the library they come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EffectKind {
    /// frei0r video effect (colour, blur, transform, ...).
    Video,
    /// LADSPA audio effect (EQ, compressor, ...).
    Audio,
    /// Colour correction (lift/gamma/gain, curves, LUT) — plan only.
    Color,
    /// Transform (position/scale/rotation) — the only family whose
    /// parameters map onto a renderable Lane A scene.
    Transform,
}

/// One effect instance on a clip, with its parameters as keyframe tracks.
#[derive(Debug, Clone)]
pub struct Effect {
    /// Effect id as shown in Kdenlive, e.g. "frei0r.colorize" or "brightness".
    pub id: String,
    pub kind: EffectKind,
    /// Effect enabled (Kdenlive lets an effect be toggled off).
    pub enabled: bool,
    pub params: Vec<KeyframeTrack>,
}

impl Effect {
    pub fn new(id: &str, kind: EffectKind) -> Result<Self> {
        if id.is_empty() {
            return Err(DriverError::Input("effect id must not be empty".to_string()));
        }
        Ok(Self { id: id.to_string(), kind, enabled: true, params: Vec::new() })
    }

    pub fn param(&mut self, name: &str) -> &mut KeyframeTrack {
        if !self.params.iter().any(|p| p.name == name) {
            self.params.push(KeyframeTrack::new(name));
        }
        self.params.iter_mut().find(|p| p.name == name).unwrap()
    }

    /// Whether this effect can be expressed in an Ali Studio render plan.
    /// Only Transform effects are renderable today; everything else is a
    /// plan that the render step must refuse or approximate honestly.
    pub fn renderable(&self) -> bool {
        self.enabled && self.kind == EffectKind::Transform
    }
}

/// Transition kinds. Kdenlive has dozens; Ali Studio's render path only
/// implements `CrossDissolve` (Agent Y), so the rest are data + refusal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TransitionKind {
    CrossDissolve,
    Wipe,
    Slide,
    /// Luma/gradient wipe.
    LumaWipe,
    /// Composite: one track over another (PiP, blend).
    Composite,
}

impl TransitionKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            TransitionKind::CrossDissolve => "cross_dissolve",
            TransitionKind::Wipe => "wipe",
            TransitionKind::Slide => "slide",
            TransitionKind::LumaWipe => "luma_wipe",
            TransitionKind::Composite => "composite",
        }
    }
}

/// A transition between two clips on neighbouring tracks.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Transition {
    pub kind: TransitionKind,
    /// Timeline start of the transition.
    pub start_ms: u32,
    pub duration_ms: u32,
}

impl Transition {
    pub fn new(kind: TransitionKind, start_ms: u32, duration_ms: u32) -> Result<Self> {
        if duration_ms == 0 {
            return Err(DriverError::Input("transition duration must be > 0".to_string()));
        }
        Ok(Self { kind, start_ms, duration_ms })
    }

    /// Only cross-dissolve is renderable by Ali Studio today.
    pub fn renderable(&self) -> bool {
        self.kind == TransitionKind::CrossDissolve
    }

    pub fn end_ms(&self) -> u32 {
        self.start_ms + self.duration_ms
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyframe_linear_midpoint() {
        let mut t = KeyframeTrack::new("opacity");
        t.add(0, 0.0).unwrap();
        t.add(1000, 1.0).unwrap();
        assert!((t.value_at(500, Curve::Linear).unwrap() - 0.5).abs() < 1e-9);
    }

    #[test]
    fn keyframe_smooth_is_slow_at_edges() {
        let mut t = KeyframeTrack::new("opacity");
        t.add(0, 0.0).unwrap();
        t.add(1000, 1.0).unwrap();
        let v = t.value_at(250, Curve::Smooth).unwrap();
        assert!(v < 0.25, "smooth curve lags linear early: {v}");
        assert!((t.value_at(500, Curve::Smooth).unwrap() - 0.5).abs() < 1e-9);
    }

    #[test]
    fn keyframe_holds_edge_values() {
        let mut t = KeyframeTrack::new("x");
        t.add(1000, 5.0).unwrap();
        t.add(2000, 9.0).unwrap();
        assert_eq!(t.value_at(0, Curve::Linear).unwrap(), 5.0);
        assert_eq!(t.value_at(9999, Curve::Linear).unwrap(), 9.0);
    }

    #[test]
    fn keyframe_empty_is_not_measured() {
        let t = KeyframeTrack::new("x");
        assert!(matches!(t.value_at(0, Curve::Linear), Err(DriverError::NotMeasured(_))));
    }

    #[test]
    fn duplicate_keyframe_refused() {
        let mut t = KeyframeTrack::new("x");
        t.add(100, 1.0).unwrap();
        assert!(t.add(100, 2.0).is_err());
    }

    #[test]
    fn only_transform_is_renderable() {
        let mut e = Effect::new("transform", EffectKind::Transform).unwrap();
        assert!(e.renderable());
        e.enabled = false;
        assert!(!e.renderable());
        let c = Effect::new("frei0r.colorize", EffectKind::Video).unwrap();
        assert!(!c.renderable());
    }

    #[test]
    fn transition_renderability() {
        let d = Transition::new(TransitionKind::CrossDissolve, 1000, 500).unwrap();
        assert!(d.renderable());
        assert_eq!(d.end_ms(), 1500);
        let w = Transition::new(TransitionKind::Wipe, 1000, 500).unwrap();
        assert!(!w.renderable());
        assert!(Transition::new(TransitionKind::Wipe, 0, 0).is_err());
    }
}
