//! Compositor workflow shape.
//!
//! Two compositing workflows in Flowblade (README):
//! * Standard track compositing — fades, transitions and alpha
//!   manipulation via filters, blend mode settable per clip.
//! * Compositor-based workflow — compositor objects that Mix, Zoom,
//!   Move and Rotate source video with keyframed animation tools;
//!   19 blend modes; 40+ pattern wipes (user-created patterns too).



use crate::driver_common::DriverError;
use crate::rust_form::Result;

/// The 19 blend modes Flowblade lists (standard image blend modes
/// like Add, Hardlight and Overlay among them). Kept as data: the
/// actual pixel blending is MLT's job, refused here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlendMode {
    Normal,
    Add,
    Subtract,
    Multiply,
    Screen,
    Overlay,
    HardLight,
    SoftLight,
    Darken,
    Lighten,
    Difference,
    Exclusion,
    ColorDodge,
    ColorBurn,
    LinearDodge,
    LinearBurn,
    VividLight,
    PinLight,
    Luminosity,
}

impl BlendMode {
    /// All 19 modes.
    pub fn all() -> [BlendMode; 19] {
        [
            BlendMode::Normal,
            BlendMode::Add,
            BlendMode::Subtract,
            BlendMode::Multiply,
            BlendMode::Screen,
            BlendMode::Overlay,
            BlendMode::HardLight,
            BlendMode::SoftLight,
            BlendMode::Darken,
            BlendMode::Lighten,
            BlendMode::Difference,
            BlendMode::Exclusion,
            BlendMode::ColorDodge,
            BlendMode::ColorBurn,
            BlendMode::LinearDodge,
            BlendMode::LinearBurn,
            BlendMode::VividLight,
            BlendMode::PinLight,
            BlendMode::Luminosity,
        ]
    }

    pub fn parse(name: &str) -> Result<BlendMode> {
        match name.to_ascii_lowercase().as_str() {
            "normal" => Ok(BlendMode::Normal),
            "add" => Ok(BlendMode::Add),
            "subtract" => Ok(BlendMode::Subtract),
            "multiply" => Ok(BlendMode::Multiply),
            "screen" => Ok(BlendMode::Screen),
            "overlay" => Ok(BlendMode::Overlay),
            "hardlight" | "hard_light" => Ok(BlendMode::HardLight),
            "softlight" | "soft_light" => Ok(BlendMode::SoftLight),
            "darken" => Ok(BlendMode::Darken),
            "lighten" => Ok(BlendMode::Lighten),
            "difference" => Ok(BlendMode::Difference),
            "exclusion" => Ok(BlendMode::Exclusion),
            "colordodge" | "color_dodge" => Ok(BlendMode::ColorDodge),
            "colorburn" | "color_burn" => Ok(BlendMode::ColorBurn),
            "lineardodge" | "linear_dodge" => Ok(BlendMode::LinearDodge),
            "linearburn" | "linear_burn" => Ok(BlendMode::LinearBurn),
            "vividlight" | "vivid_light" => Ok(BlendMode::VividLight),
            "pinlight" | "pin_light" => Ok(BlendMode::PinLight),
            "luminosity" => Ok(BlendMode::Luminosity),
            other => Err(DriverError::Input((format!("unknown blend mode '{other}'")).into())),
        }
    }
}

/// One keyframe: a value at a timeline time. Values between
/// keyframes are linearly interpolated — a pure function of time,
/// so the animation is seekable and deterministic.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Keyframe {
    pub time_ms: u64,
    pub value: f64,
}

impl Keyframe {
    pub fn new(time_ms: u64, value: f64) -> Self {
        Self { time_ms, value }
    }
}

/// A keyframed parameter: sorted keyframes, linear interpolation,
/// clamped to the first/last value outside the range.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct KeyframedParam {
    pub keyframes: Vec<Keyframe>,
}

impl KeyframedParam {
    pub fn new(mut keyframes: Vec<Keyframe>) -> Result<Self> {
        keyframes.sort_by_key(|k| k.time_ms);
        for w in keyframes.windows(2) {
            if w[0].time_ms == w[1].time_ms {
                return Err(DriverError::Input(("duplicate keyframe time").into()));
            }
        }
        Ok(Self { keyframes })
    }

    /// Value at `time_ms`: pure function of time, no wall clock.
    pub fn value_at(&self, time_ms: u64) -> Option<f64> {
        let kfs = &self.keyframes;
        if kfs.is_empty() {
            return None;
        }
        if time_ms <= kfs[0].time_ms {
            return Some(kfs[0].value);
        }
        if time_ms >= kfs[kfs.len() - 1].time_ms {
            return Some(kfs[kfs.len() - 1].value);
        }
        for w in kfs.windows(2) {
            if time_ms >= w[0].time_ms && time_ms <= w[1].time_ms {
                let t = (time_ms - w[0].time_ms) as f64 / (w[1].time_ms - w[0].time_ms) as f64;
                return Some(w[0].value + t * (w[1].value - w[0].value));
            }
        }
        None
    }
}

/// What a compositor object does to its source video.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompositorKind {
    /// Mix two tracks with a blend mode and opacity.
    Mix,
    /// Scale the source, keyframed.
    Zoom,
    /// Translate the source, keyframed.
    Move,
    /// Rotate the source, keyframed (degrees).
    Rotate,
}

/// A compositor object: a source track composited over a target
/// track over a time range, with keyframed transform parameters.
#[derive(Debug, Clone)]
pub struct Compositor {
    pub kind: CompositorKind,
    pub source_track: String,
    pub target_track: String,
    pub start_ms: u64,
    pub end_ms: u64,
    pub blend: BlendMode,
    /// Opacity 0.0..=1.0, keyframed.
    pub opacity: KeyframedParam,
    /// Scale factor, keyframed (Zoom; 1.0 = no zoom).
    pub scale: KeyframedParam,
    /// X offset in pixels, keyframed (Move).
    pub x: KeyframedParam,
    /// Y offset in pixels, keyframed (Move).
    pub y: KeyframedParam,
    /// Rotation in degrees, keyframed (Rotate).
    pub rotation_deg: KeyframedParam,
}

impl Compositor {
    pub fn mix(source: impl Into<String>, target: impl Into<String>, start_ms: u64, end_ms: u64) -> Result<Self> {
        if end_ms <= start_ms {
            return Err(DriverError::Input(("compositor end_ms must be after start_ms").into()));
        }
        Ok(Self {
            kind: CompositorKind::Mix,
            source_track: source.into(),
            target_track: target.into(),
            start_ms,
            end_ms,
            blend: BlendMode::Normal,
            opacity: KeyframedParam::new(vec![
                Keyframe::new(start_ms, 1.0),
                Keyframe::new(end_ms, 1.0),
            ])?,
            scale: KeyframedParam::new(vec![Keyframe::new(start_ms, 1.0)])?,
            x: KeyframedParam::new(vec![Keyframe::new(start_ms, 0.0)])?,
            y: KeyframedParam::new(vec![Keyframe::new(start_ms, 0.0)])?,
            rotation_deg: KeyframedParam::new(vec![Keyframe::new(start_ms, 0.0)])?,
        })
    }

    /// Is this compositor active at `time_ms`?
    pub fn active_at(&self, time_ms: u64) -> bool {
        time_ms >= self.start_ms && time_ms < self.end_ms
    }
}

/// A pattern wipe: one of the 40+ built-in patterns, or a
/// user-created pattern file. The wipe itself is a transition
/// between two clips over `duration_ms`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wipe {
    /// Built-in pattern id (0..40+) or a user pattern path.
    pub pattern: String,
    pub duration_ms: u64,
    /// true = wipe runs forward, false = reversed.
    pub forward: bool,
}

impl Wipe {
    /// Flowblade ships 40+ built-in patterns; ids are `wipe_00` ..
    /// `wipe_39` at minimum. User patterns are paths, not ids.
    pub fn builtin(id: u32, duration_ms: u64) -> Result<Self> {
        if id >= 40 {
            return Err(DriverError::Input((format!(
                "built-in wipe id {id} out of range (0..40); use a user pattern path instead"
            )).into()));
        }
        if duration_ms == 0 {
            return Err(DriverError::Input(("wipe duration must be > 0").into()));
        }
        Ok(Self {
            pattern: format!("wipe_{id:02}"),
            duration_ms,
            forward: true,
        })
    }

    pub fn user_pattern(path: impl Into<String>, duration_ms: u64) -> Result<Self> {
        if duration_ms == 0 {
            return Err(DriverError::Input(("wipe duration must be > 0").into()));
        }
        Ok(Self {
            pattern: path.into(),
            duration_ms,
            forward: true,
        })
    }
}

/// A fade: opacity ramp on a clip, in or out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fade {
    pub duration_ms: u64,
    pub fade_in: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nineteen_blend_modes() {
        assert_eq!(BlendMode::all().len(), 19);
        assert_eq!(BlendMode::parse("hardlight").unwrap(), BlendMode::HardLight);
        assert_eq!(BlendMode::parse("nope").unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn keyframe_interpolation_is_pure() {
        let p = KeyframedParam::new(vec![
            Keyframe::new(0, 0.0),
            Keyframe::new(1000, 1.0),
        ])
        .unwrap();
        assert_eq!(p.value_at(0), Some(0.0));
        assert_eq!(p.value_at(500), Some(0.5));
        assert_eq!(p.value_at(2000), Some(1.0)); // clamped
        assert_eq!(p.value_at(500), p.value_at(500)); // deterministic
    }

    #[test]
    fn duplicate_keyframe_time_refused() {
        let err = KeyframedParam::new(vec![
            Keyframe::new(100, 0.0),
            Keyframe::new(100, 1.0),
        ])
        .unwrap_err();
        assert_eq!(err.mcp_kind(), "input");
    }

    #[test]
    fn mix_compositor_defaults() {
        let c = Compositor::mix("V2", "V1", 1000, 3000).unwrap();
        assert_eq!(c.kind, CompositorKind::Mix);
        assert!(c.active_at(2000));
        assert!(!c.active_at(3000));
        assert_eq!(c.opacity.value_at(1500), Some(1.0));
    }

    #[test]
    fn compositor_end_before_start_refused() {
        assert_eq!(
            Compositor::mix("V2", "V1", 3000, 1000)
                .unwrap_err()
                .mcp_kind(),
            "input"
        );
    }

    #[test]
    fn wipe_ids() {
        assert_eq!(Wipe::builtin(0, 500).unwrap().pattern, "wipe_00");
        assert_eq!(Wipe::builtin(39, 500).unwrap().pattern, "wipe_39");
        assert_eq!(Wipe::builtin(40, 500).unwrap_err().mcp_kind(), "input");
        assert_eq!(Wipe::builtin(5, 0).unwrap_err().mcp_kind(), "input");
    }
}
