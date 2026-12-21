//! The OpenShot effect catalog, as data.
//!
//! The README lists digital video effects including brightness,
//! gamma, hue, greyscale, chroma key, and many more. Each effect
//! here is a validated plan: a kind, named parameters with ranges,
//! and — for the effects Ali Studio can express with ffmpeg — the
//! exact filter string as data. Nothing is executed by this module;
//! the filter string is a plan for the engine, the same pattern
//! the concat Rust form uses for its `render_plan`.
//!
//! Chroma key is the honest exception: it needs a measured key
//! colour from the actual footage, and Ali Studio has no
//! colour-key driver, so it is refused `Unsupported` rather than
//! planned with an invented colour. `Wave` (a distortion effect)
//! has no driver either.


use crate::driver_common::DriverError;
use crate::rust_form::Result;

use super::keyframe::KeyframeTrack;

/// One effect kind from OpenShot's catalog (a subset: the kinds
/// this module can validate and plan).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EffectKind {
    Brightness,
    Contrast,
    Gamma,
    Hue,
    Saturation,
    Greyscale,
    ChromaKey,
    Blur,
    Sharpen,
    Pixelate,
    Wave,
}

/// One effect instance: a kind, its parameters, and optionally a
/// keyframe track animating one parameter over time.
#[derive(Debug, Clone)]
pub struct Effect {
    pub kind: EffectKind,
    /// (name, value) pairs. Names and ranges are fixed per kind;
    /// see `Effect::param_spec`.
    pub params: Vec<(String, f64)>,
    /// Optional keyframed animation of one numeric parameter.
    /// The track's `property` must name one of this effect's
    /// parameters.
    pub keyframes: Option<KeyframeTrack>,
}

impl Effect {
    /// A new effect with its default parameters.
    pub fn new(kind: EffectKind) -> Self {
        let params = Self::param_spec(kind)
            .iter()
            .map(|(name, _, default)| (name.to_string(), *default))
            .collect();
        Self {
            kind,
            params,
            keyframes: None,
        }
    }

    /// (name, (min, max), default) for each parameter of a kind.
    pub fn param_spec(kind: EffectKind) -> &'static [(&'static str, (f64, f64), f64)] {
        match kind {
            EffectKind::Brightness => &[("brightness", (-1.0, 1.0), 0.0)],
            EffectKind::Contrast => &[("contrast", (0.0, 2.0), 1.0)],
            EffectKind::Gamma => &[("gamma", (0.1, 10.0), 1.0)],
            EffectKind::Hue => &[
                ("hue", (-180.0, 180.0), 0.0),
                ("saturation", (0.0, 3.0), 1.0),
            ],
            EffectKind::Saturation => &[("saturation", (0.0, 3.0), 1.0)],
            EffectKind::Greyscale => &[],
            EffectKind::ChromaKey => &[
                ("similarity", (0.0, 1.0), 0.1),
                ("blend", (0.0, 1.0), 0.0),
            ],
            EffectKind::Blur => &[("radius", (0.0, 20.0), 0.0)],
            EffectKind::Sharpen => &[("amount", (0.0, 5.0), 0.0)],
            EffectKind::Pixelate => &[("size", (1.0, 64.0), 1.0)],
            EffectKind::Wave => &[("amplitude", (0.0, 100.0), 0.0)],
        }
    }

    pub fn param(&self, name: &str) -> Option<f64> {
        self.params
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| *v)
    }

    /// Set one parameter, validating the name and the range.
    pub fn set_param(&mut self, name: &str, value: f64) -> Result<()> {
        let spec = Self::param_spec(self.kind)
            .iter()
            .find(|(n, _, _)| *n == name)
            .ok_or_else(|| {
                DriverError::Input((format!(
                    "effect {:?} has no parameter '{name}'",
                    self.kind
                )).into())
            })?;
        let (min, max) = spec.1;
        if !value.is_finite() || value < min || value > max {
            return Err(DriverError::Input((format!(
                "effect {:?} parameter '{name}' value {value} is outside {min}..={max}",
                self.kind
            )).into()));
        }
        if let Some(slot) = self.params.iter_mut().find(|(n, _)| n == name) {
            slot.1 = value;
        }
        Ok(())
    }

    /// Attach a keyframe track animating one of this effect's
    /// parameters. The track must name a real parameter.
    pub fn attach_keyframes(&mut self, track: KeyframeTrack) -> Result<()> {
        if Self::param_spec(self.kind)
            .iter()
            .all(|(n, _, _)| *n != track.property)
        {
            return Err(DriverError::Input((format!(
                "effect {:?} has no parameter '{}' to keyframe",
                self.kind, track.property
            )).into()));
        }
        self.keyframes = Some(track);
        Ok(())
    }

    /// The ffmpeg filter string for this effect, as data — or an
    /// honest refusal when no driver exists. The string is a plan
    /// for the engine; this module never runs ffmpeg.
    pub fn filter_string(&self) -> Result<String> {
        match self.kind {
            EffectKind::Brightness => Ok(format!("eq=brightness={}", self.param("brightness").unwrap())),
            EffectKind::Contrast => Ok(format!("eq=contrast={}", self.param("contrast").unwrap())),
            EffectKind::Gamma => Ok(format!("eq=gamma={}", self.param("gamma").unwrap())),
            EffectKind::Hue => Ok(format!(
                "hue=h={}:s={}",
                self.param("hue").unwrap(),
                self.param("saturation").unwrap()
            )),
            EffectKind::Saturation => {
                Ok(format!("eq=saturation={}", self.param("saturation").unwrap()))
            }
            EffectKind::Greyscale => Ok("format=gray".to_string()),
            EffectKind::Blur => {
                let r = self.param("radius").unwrap();
                Ok(format!("boxblur={r}:{r}"))
            }
            EffectKind::Sharpen => Ok(format!(
                "unsharp=5:5:{}",
                self.param("amount").unwrap()
            )),
            EffectKind::Pixelate => {
                let s = self.param("size").unwrap() as u32;
                Ok(format!("pixelize=w={s}:h={s}"))
            }
            EffectKind::ChromaKey => Err(DriverError::Unsupported((
                "chroma key is unsupported: it needs a measured key colour from the actual footage and Ali Studio has no colour-key driver; no colour was invented"
                    .to_string()).into())),
            EffectKind::Wave => Err(DriverError::Unsupported((
                "wave distortion is unsupported: no driver exists in Ali Studio".to_string()).into())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rust_form::openshot::keyframe::{Interpolation, Keyframe};

    #[test]
    fn defaults_are_neutral() {
        assert_eq!(Effect::new(EffectKind::Brightness).param("brightness"), Some(0.0));
        assert_eq!(Effect::new(EffectKind::Contrast).param("contrast"), Some(1.0));
        assert_eq!(Effect::new(EffectKind::Greyscale).params.len(), 0);
    }

    #[test]
    fn param_range_is_enforced() {
        let mut e = Effect::new(EffectKind::Brightness);
        assert!(e.set_param("brightness", 0.5).is_ok());
        assert!(e.set_param("brightness", 2.0).is_err());
        assert!(e.set_param("contrast", 1.0).is_err());
    }

    #[test]
    fn filter_strings_are_real_ffmpeg_filters() {
        let mut b = Effect::new(EffectKind::Brightness);
        b.set_param("brightness", 0.2).unwrap();
        assert_eq!(b.filter_string().unwrap(), "eq=brightness=0.2");
        assert_eq!(
            Effect::new(EffectKind::Greyscale).filter_string().unwrap(),
            "format=gray"
        );
        let mut h = Effect::new(EffectKind::Hue);
        h.set_param("hue", 30.0).unwrap();
        assert_eq!(h.filter_string().unwrap(), "hue=h=30:s=1");
    }

    #[test]
    fn chroma_key_and_wave_are_refused_not_planned() {
        assert_eq!(
            Effect::new(EffectKind::ChromaKey)
                .filter_string()
                .unwrap_err()
                .mcp_kind(),
            "unsupported"
        );
        assert_eq!(
            Effect::new(EffectKind::Wave)
                .filter_string()
                .unwrap_err()
                .mcp_kind(),
            "unsupported"
        );
    }

    #[test]
    fn keyframes_attach_only_to_a_real_parameter() {
        let mut e = Effect::new(EffectKind::Brightness);
        let mut track = KeyframeTrack::new("brightness");
        track
            .add(Keyframe::new(0, 0.0, Interpolation::Linear).unwrap())
            .unwrap();
        track
            .add(Keyframe::new(1000, 0.5, Interpolation::Linear).unwrap())
            .unwrap();
        assert!(e.attach_keyframes(track).is_ok());
        let bad = KeyframeTrack::new("contrast");
        assert!(e.attach_keyframes(bad).is_err());
    }
}
