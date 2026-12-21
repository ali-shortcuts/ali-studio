//! Filter catalog shape.
//!
//! Flowblade (README) ships 50+ image filters — color correction,
//! image effects, distorts, alpha manipulation, blur, edge
//! detection, motion effects, freeze frame, etc. — and 30+ audio
//! filters — keyframed volume mixing, echo, reverb, distort, etc.
//!
//! The catalog is data: filter names and categories are recorded so
//! a project can name the filters it wants; the actual pixel/audio
//! processing is MLT's job and is refused here. Keyframed filter
//! parameters reuse `compositor::KeyframedParam` (pure functions of
//! time, seekable, deterministic).

use crate::driver_common::DriverError;
use crate::rust_form::Result;

use super::compositor::KeyframedParam;


/// Filter family.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterFamily {
    Image,
    Audio,
}

/// One catalog entry: a filter name, its family, and its category.
/// Names are the well-known MLT filter service names Flowblade
/// exposes (e.g. `brightness`, `frei0r` effects) — recorded as data
/// only; no MLT service is ever loaded here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilterSpec {
    pub name: String,
    pub family: FilterFamily,
    pub category: String,
}

impl FilterSpec {
    pub fn image(name: impl Into<String>, category: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            family: FilterFamily::Image,
            category: category.into(),
        }
    }

    pub fn audio(name: impl Into<String>, category: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            family: FilterFamily::Audio,
            category: category.into(),
        }
    }
}

/// The catalog: image-filter categories and audio-filter categories
/// as named in the README, with representative entries. The counts
/// (50+ image, 30+ audio) are the README's; the entries below are
/// the documented categories, not an exhaustive MLT service list.
pub fn image_categories() -> [&'static str; 9] {
    [
        "color correction",
        "image effects",
        "distorts",
        "alpha manipulation",
        "blur",
        "edge detection",
        "motion effects",
        "freeze frame",
        "compositing",
    ]
}

pub fn audio_categories() -> [&'static str; 6] {
    [
        "volume mixing",
        "echo",
        "reverb",
        "distort",
        "dynamics",
        "pitch",
    ]
}

/// A filter applied to a clip, with keyframed parameters.
/// `params` maps parameter name -> keyframed values; an empty map
/// means the filter runs at its defaults.
#[derive(Debug, Clone)]
pub struct AppliedFilter {
    pub spec: FilterSpec,
    pub start_ms: u64,
    pub end_ms: u64,
    pub params: Vec<(String, KeyframedParam)>,
}

impl AppliedFilter {
    pub fn new(spec: FilterSpec, start_ms: u64, end_ms: u64) -> Result<Self> {
        if end_ms <= start_ms {
            return Err(DriverError::Input(("filter end_ms must be after start_ms").into()));
        }
        Ok(Self {
            spec,
            start_ms,
            end_ms,
            params: Vec::new(),
        })
    }

    /// Keyframed volume (audio) or opacity-like (image) value at a
    /// time. Flowblade's keyframed volume mixing is the canonical
    /// example: a `volume` param ramped over the clip.
    pub fn param_at(&self, name: &str, time_ms: u64) -> Option<f64> {
        self.params
            .iter()
            .find(|(n, _)| n == name)
            .and_then(|(_, p)| p.value_at(time_ms))
    }
}

/// Validate a filter list for one clip: no duplicate (name, range)
/// pairs, all ranges inside the clip.
pub fn validate_filters(filters: &[AppliedFilter], clip_start_ms: u64, clip_end_ms: u64) -> Result<()> {
    for f in filters {
        if f.start_ms < clip_start_ms || f.end_ms > clip_end_ms {
            return Err(DriverError::Input((format!(
                "filter '{}' range {}..{} ms is outside clip {}..{} ms",
                f.spec.name, f.start_ms, f.end_ms, clip_start_ms, clip_end_ms
            )).into()));
        }
    }
    for i in 0..filters.len() {
        for j in i + 1..filters.len() {
            if filters[i].spec.name == filters[j].spec.name
                && filters[i].start_ms == filters[j].start_ms
                && filters[i].end_ms == filters[j].end_ms
            {
                return Err(DriverError::Input((format!(
                    "duplicate filter '{}' over the same range",
                    filters[i].spec.name
                )).into()));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rust_form::flowblade::compositor::{Keyframe, KeyframedParam};

    #[test]
    fn catalog_categories() {
        assert_eq!(image_categories().len(), 9);
        assert!(image_categories().contains(&"color correction"));
        assert_eq!(audio_categories().len(), 6);
        assert!(audio_categories().contains(&"volume mixing"));
    }

    #[test]
    fn keyframed_volume_ramp() {
        let mut f = AppliedFilter::new(
            FilterSpec::audio("volume", "volume mixing"),
            0,
            4000,
        )
        .unwrap();
        f.params.push((
            "volume".to_string(),
            KeyframedParam::new(vec![
                Keyframe::new(0, 0.0),
                Keyframe::new(1000, 1.0),
                Keyframe::new(4000, 1.0),
            ])
            .unwrap(),
        ));
        assert_eq!(f.param_at("volume", 500), Some(0.5));
        assert_eq!(f.param_at("volume", 2000), Some(1.0));
        assert_eq!(f.param_at("gain", 500), None);
    }

    #[test]
    fn filter_outside_clip_refused() {
        let f = AppliedFilter::new(FilterSpec::image("brightness", "color correction"), 0, 5000)
            .unwrap();
        let err = validate_filters(std::slice::from_ref(&f), 0, 4000).unwrap_err();
        assert_eq!(err.mcp_kind(), "input");
    }

    #[test]
    fn duplicate_filter_same_range_refused() {
        let f1 = AppliedFilter::new(FilterSpec::image("blur", "blur"), 0, 2000).unwrap();
        let f2 = AppliedFilter::new(FilterSpec::image("blur", "blur"), 0, 2000).unwrap();
        let err = validate_filters(&[f1, f2], 0, 4000).unwrap_err();
        assert_eq!(err.mcp_kind(), "input");
    }

    #[test]
    fn different_ranges_same_filter_ok() {
        let f1 = AppliedFilter::new(FilterSpec::image("blur", "blur"), 0, 1000).unwrap();
        let f2 = AppliedFilter::new(FilterSpec::image("blur", "blur"), 2000, 3000).unwrap();
        assert!(validate_filters(&[f1, f2], 0, 4000).is_ok());
    }
}
