//! Free-placement scene: canvas, placed objects, keyframe tracks,
//! and the effect routing table.
//!
//! Rust-form workflow shape, NOT a port of VSDC (proprietary,
//! Flash-Integro LLC EULA): original re-expression of the publicly
//! described workflow shape only; no VSDC code, preset, template,
//! effect, or documentation text was copied or reused.
//!
//! DEDUP at merge: the work dir's local `VsdcError` / `VsdcErrorKind`
//! are dropped; the crate's single `driver_common::DriverError` and
//! `rust_form::Result` are used. The frame-boundary rule
//! (`ms * fps % 1000 == 0`) was checked against shared types: there
//! is no shared frame-boundary helper in `rust_form/mod.rs` (the
//! merged `shotcut` shape keeps its own), so `Canvas::
//! on_frame_boundary` stays local rather than coupling to `shotcut`.

use crate::driver_common::DriverError;
use crate::rust_form::Result;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Canvas {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
}

impl Canvas {
    pub fn new(width: u32, height: u32, fps: u32) -> Result<Self> {
        if width == 0 || height == 0 {
            return Err(DriverError::Input(
                "canvas width and height must be > 0".into(),
            ));
        }
        if !(1..=120).contains(&fps) {
            return Err(DriverError::Input("canvas fps must be in 1..=120".into()));
        }
        Ok(Self { width, height, fps })
    }

    /// Frame-boundary rule (same as the merged `shotcut` shape):
    /// a position is on a frame boundary iff `ms * fps % 1000 == 0`.
    pub fn on_frame_boundary(&self, ms: u64) -> bool {
        ms.saturating_mul(self.fps as u64) % 1000 == 0
    }

    pub fn frame_to_ms(&self, frame: u64) -> u64 {
        frame.saturating_mul(1000) / self.fps as u64
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObjectKind {
    Video,
    Image,
    Audio,
    Text,
    Shape,
    Chart,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MaskKind {
    Hide,
    Blur,
    Highlight,
}

/// An animated parameter as a pure function of frame (Lane A contract):
/// sorted, unique keyframes, linear interpolation, clamped at both ends.
/// No wall-clock, no unseeded random.
#[derive(Debug, Clone, PartialEq)]
pub struct KeyframeTrack {
    keys: Vec<(u64, f32)>,
}

impl KeyframeTrack {
    pub fn constant(value: f32) -> Self {
        Self {
            keys: vec![(0, value)],
        }
    }

    pub fn new(mut keys: Vec<(u64, f32)>) -> Result<Self> {
        if keys.is_empty() {
            return Err(DriverError::Input(
                "keyframe track needs at least one key".into(),
            ));
        }
        if keys.iter().any(|(_, v)| !v.is_finite()) {
            return Err(DriverError::Input("keyframe values must be finite".into()));
        }
        keys.sort_by_key(|(f, _)| *f);
        if keys.windows(2).any(|w| w[0].0 == w[1].0) {
            return Err(DriverError::Input("duplicate keyframe frame".into()));
        }
        Ok(Self { keys })
    }

    pub fn value_at(&self, frame: u64) -> f32 {
        let keys = &self.keys;
        if frame <= keys[0].0 {
            return keys[0].1;
        }
        let last = keys[keys.len() - 1];
        if frame >= last.0 {
            return last.1;
        }
        for w in keys.windows(2) {
            let (f0, v0) = w[0];
            let (f1, v1) = w[1];
            if frame >= f0 && frame <= f1 {
                let t = (frame - f0) as f32 / (f1 - f0) as f32;
                return v0 + (v1 - v0) * t;
            }
        }
        last.1
    }

    pub fn values(&self) -> impl Iterator<Item = f32> + '_ {
        self.keys.iter().map(|(_, v)| *v)
    }
}

/// One freely placed object: arbitrary (x, y, start, duration), subpixel
/// position, keyframed opacity, ordered effect stack as data.
#[derive(Debug, Clone, PartialEq)]
pub struct PlacedObject {
    pub kind: ObjectKind,
    pub start_ms: u64,
    pub duration_ms: u64,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub opacity: KeyframeTrack,
    pub effects: Vec<String>,
    pub mask: Option<MaskKind>,
}

impl PlacedObject {
    pub fn new(kind: ObjectKind, start_ms: u64, duration_ms: u64) -> Self {
        Self {
            kind,
            start_ms,
            duration_ms,
            x: 0.0,
            y: 0.0,
            width: 0.0,
            height: 0.0,
            opacity: KeyframeTrack::constant(1.0),
            effects: Vec::new(),
            mask: None,
        }
    }

    pub fn end_ms(&self) -> u64 {
        self.start_ms.saturating_add(self.duration_ms)
    }

    pub fn validate(&self, canvas: &Canvas) -> Result<()> {
        if self.duration_ms == 0 {
            return Err(DriverError::Input("object duration_ms must be > 0".into()));
        }
        if !canvas.on_frame_boundary(self.start_ms) || !canvas.on_frame_boundary(self.duration_ms) {
            return Err(DriverError::Input(
                "object start/duration must be on a frame boundary (ms * fps % 1000 == 0)".into(),
            ));
        }
        if !self.x.is_finite() || !self.y.is_finite() {
            return Err(DriverError::Input("object position must be finite".into()));
        }
        if self.kind != ObjectKind::Audio
            && (!self.width.is_finite()
                || !self.height.is_finite()
                || self.width <= 0.0
                || self.height <= 0.0)
        {
            return Err(DriverError::Input(
                "visual object width and height must be finite and > 0".into(),
            ));
        }
        if self.opacity.values().any(|v| !(0.0..=1.0).contains(&v)) {
            return Err(DriverError::Input(
                "opacity keyframes must be in 0.0..=1.0".into(),
            ));
        }
        if self.kind == ObjectKind::Chart {
            return Err(DriverError::Unsupported(
                "charts are a gap: no chart shape exists in Ali Studio yet".into(),
            ));
        }
        if self.mask.is_some() {
            return Err(DriverError::Unsupported(
                "masking (hide/blur/highlight) does not exist in Ali Studio".into(),
            ));
        }
        Ok(())
    }
}

/// Snapshot of one active object at one frame — pure function of frame.
#[derive(Debug, Clone, PartialEq)]
pub struct ObjectState {
    pub index: usize,
    pub kind: ObjectKind,
    pub x: f32,
    pub y: f32,
    pub opacity: f32,
}

/// Where a VSDC-style effect category routes inside Ali Studio.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EffectRoute {
    /// Validated plan data only; nothing renders it.
    PlanOnly,
    /// Real crossfade (Agent Y); only cross-dissolve renders.
    Crossfade,
    /// Known category, honestly refused with a named reason.
    Refused(&'static str),
}

/// Route one effect id. Unknown ids are `Input`; known-but-unavailable
/// categories are `Refused` here and become `Unsupported` when applied.
pub fn route_effect(id: &str) -> Result<EffectRoute> {
    Ok(match id {
        "color-correction" | "object-transformation" | "object-filter" => EffectRoute::PlanOnly,
        "transition-cross-dissolve" => EffectRoute::Crossfade,
        "chroma-key-basic" | "chroma-key-advanced" => {
            EffectRoute::Refused("chroma key does not exist in Ali Studio")
        }
        "masking" => EffectRoute::Refused("masking does not exist in Ali Studio"),
        "motion-tracking" => EffectRoute::Refused("motion tracking does not exist in Ali Studio"),
        "stabilisation" => EffectRoute::Refused("video stabilisation does not exist in Ali Studio"),
        "special-fx" => EffectRoute::Refused("special FX do not exist in Ali Studio"),
        "hardware-acceleration"
        | "audio-waveform"
        | "voiceover"
        | "gpx-telemetry"
        | "360-editing" => {
            EffectRoute::Refused("Pro-only VSDC feature; not available in Ali Studio")
        }
        "screen-capture" | "dvd-burning" | "file-converter" => {
            EffectRoute::Refused("capture/converter tools are out of scope")
        }
        "youtube-upload" => {
            EffectRoute::Refused("direct upload needs an account and credentials; never automated")
        }
        "transcribe" => EffectRoute::Refused("transcribe needs speech weights; none downloaded"),
        other if other.starts_with("transition-") => {
            EffectRoute::Refused("only cross-dissolve transitions render in Ali Studio")
        }
        other => {
            return Err(DriverError::Input(format!("unknown effect id: {other}")));
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn canvas() -> Canvas {
        Canvas::new(1920, 1080, 30).unwrap()
    }

    #[test]
    fn canvas_validation() {
        assert!(Canvas::new(0, 1080, 30).is_err());
        assert!(Canvas::new(1920, 1080, 0).is_err());
        assert!(Canvas::new(1920, 1080, 121).is_err());
        assert!(Canvas::new(1920, 1080, 120).is_ok());
    }

    #[test]
    fn frame_boundary_rule() {
        let c = canvas();
        assert!(c.on_frame_boundary(0));
        assert!(c.on_frame_boundary(1000));
        assert!(!c.on_frame_boundary(33)); // 33*30=990
        assert_eq!(c.frame_to_ms(30), 1000);
    }

    #[test]
    fn keyframe_track_interpolates_and_clamps() {
        let t = KeyframeTrack::new(vec![(10, 0.0), (20, 1.0)]).unwrap();
        assert_eq!(t.value_at(0), 0.0);
        assert_eq!(t.value_at(10), 0.0);
        assert_eq!(t.value_at(15), 0.5);
        assert_eq!(t.value_at(20), 1.0);
        assert_eq!(t.value_at(99), 1.0);
        // Pure function: same frame, same value, every time.
        assert_eq!(t.value_at(15), t.value_at(15));
    }

    #[test]
    fn keyframe_track_rejects_empty_duplicate_nonfinite() {
        assert!(KeyframeTrack::new(vec![]).is_err());
        assert!(KeyframeTrack::new(vec![(1, 0.0), (1, 1.0)]).is_err());
        assert!(KeyframeTrack::new(vec![(1, f32::NAN)]).is_err());
    }

    #[test]
    fn object_validation_happy_and_refusals() {
        let c = canvas();
        let mut o = PlacedObject::new(ObjectKind::Video, 0, 2000);
        o.width = 1920.0;
        o.height = 1080.0;
        assert!(o.validate(&c).is_ok());

        let mut bad = o.clone();
        bad.duration_ms = 0;
        assert_eq!(bad.validate(&c).unwrap_err().mcp_kind(), "input");

        let mut bad = o.clone();
        bad.start_ms = 33;
        assert_eq!(bad.validate(&c).unwrap_err().mcp_kind(), "input");

        let mut bad = o.clone();
        bad.opacity = KeyframeTrack::constant(1.5);
        assert_eq!(bad.validate(&c).unwrap_err().mcp_kind(), "input");

        let mut chart = PlacedObject::new(ObjectKind::Chart, 0, 1000);
        chart.width = 100.0;
        chart.height = 100.0;
        assert_eq!(chart.validate(&c).unwrap_err().mcp_kind(), "unsupported");

        let mut masked = o.clone();
        masked.mask = Some(MaskKind::Blur);
        assert_eq!(masked.validate(&c).unwrap_err().mcp_kind(), "unsupported");

        // Audio needs no visual size.
        let audio = PlacedObject::new(ObjectKind::Audio, 0, 1000);
        assert!(audio.validate(&c).is_ok());
    }

    #[test]
    fn effect_routing_table() {
        assert_eq!(
            route_effect("color-correction").unwrap(),
            EffectRoute::PlanOnly
        );
        assert_eq!(
            route_effect("object-transformation").unwrap(),
            EffectRoute::PlanOnly
        );
        assert_eq!(
            route_effect("transition-cross-dissolve").unwrap(),
            EffectRoute::Crossfade
        );
        for id in [
            "transition-wipe",
            "chroma-key-basic",
            "chroma-key-advanced",
            "masking",
            "motion-tracking",
            "stabilisation",
            "special-fx",
            "hardware-acceleration",
            "voiceover",
            "gpx-telemetry",
            "360-editing",
            "screen-capture",
            "youtube-upload",
            "transcribe",
        ] {
            assert!(
                matches!(route_effect(id).unwrap(), EffectRoute::Refused(_)),
                "{id} must be refused"
            );
        }
        assert_eq!(
            route_effect("no-such-effect").unwrap_err().mcp_kind(),
            "input"
        );
    }
}
