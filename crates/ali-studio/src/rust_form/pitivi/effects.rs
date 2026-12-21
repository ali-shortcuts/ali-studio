//! Effects library: named GStreamer-style effects with properties
//! animated by keyframe curves. An effect here is *data* — a name, a
//! category, and a list of properties — never an executed filter.
//! A property value is a pure function of time via `KeyframeCurve`.



use crate::driver_common::DriverError;
use crate::rust_form::Result;

/// One keyframe point: time in ms and a value.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct KeyframePoint {
    pub time_ms: u64,
    pub value: f32,
}

/// A keyframe curve: linear interpolation between points, constant
/// outside the range. Pitivi animates effect properties this way
/// (keyframe curves on clips, since 0.91).
#[derive(Debug, Clone, PartialEq)]
pub struct KeyframeCurve {
    pub points: Vec<KeyframePoint>,
}

impl KeyframeCurve {
    pub fn new(mut points: Vec<KeyframePoint>) -> Result<Self> {
        if points.is_empty() {
            return Err(DriverError::Input(("keyframe curve needs at least one point").into()));
        }
        points.sort_by_key(|p| p.time_ms);
        for w in points.windows(2) {
            if w[1].time_ms == w[0].time_ms {
                return Err(DriverError::Input(("duplicate keyframe time").into()));
            }
        }
        Ok(Self { points })
    }

    /// Constant curve: one value for all time.
    pub fn constant(value: f32) -> Self {
        Self { points: vec![KeyframePoint { time_ms: 0, value }] }
    }

    /// Value at a time, linearly interpolated; pure function of time.
    pub fn value_at(&self, ms: u64) -> f32 {
        if ms <= self.points[0].time_ms {
            return self.points[0].value;
        }
        for w in self.points.windows(2) {
            if ms <= w[1].time_ms {
                let f = (ms - w[0].time_ms) as f32 / (w[1].time_ms - w[0].time_ms) as f32;
                return w[0].value + (w[1].value - w[0].value) * f;
            }
        }
        self.points.last().unwrap().value
    }
}

/// One animatable property of an effect.
#[derive(Debug, Clone, PartialEq)]
pub struct EffectProperty {
    pub name: String,
    /// Allowed range (min, max); the curve must stay inside it.
    pub range: (f32, f32),
    pub curve: KeyframeCurve,
}

impl EffectProperty {
    pub fn new(name: &str, range: (f32, f32), curve: KeyframeCurve) -> Result<Self> {
        for p in &curve.points {
            if p.value < range.0 || p.value > range.1 {
                return Err(DriverError::Input((format!(
                    "property '{name}' value {} outside range {:?}",
                    p.value, range
                )).into()));
            }
        }
        Ok(Self { name: name.to_string(), range, curve })
    }

    pub fn value_at(&self, ms: u64) -> f32 {
        self.curve.value_at(ms)
    }
}

/// Effect categories in Pitivi's Effects Library.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EffectCategory {
    /// Colour correction / filters.
    Colour,
    /// Blur, sharpen, noise, distortion.
    Filter,
    /// Geometric: scale, crop, rotate, Ken Burns.
    Geometry,
    /// Audio effects.
    Audio,
}

/// A named effect from the library, as data. Pitivi ships hundreds of
/// GStreamer effects; the catalogue below names the well-known ones
/// (the library itself is a GStreamer plugin registry, not a fixed list).
#[derive(Debug, Clone, PartialEq)]
pub struct Effect {
    pub name: String,
    pub category: EffectCategory,
    pub properties: Vec<EffectProperty>,
}

impl Effect {
    pub fn new(name: &str, category: EffectCategory, properties: Vec<EffectProperty>) -> Self {
        Self { name: name.to_string(), category, properties }
    }

    pub fn property(&self, name: &str) -> Option<&EffectProperty> {
        self.properties.iter().find(|p| p.name == name)
    }

    /// Ken Burns effect: a slow zoom/pan over the clip, expressed as
    /// two keyframed properties (scale and x-offset). This is a plan,
    /// not a render.
    pub fn ken_burns(start_scale: f32, end_scale: f32, duration_ms: u64) -> Result<Self> {
        let scale = EffectProperty::new(
            "scale",
            (0.5, 4.0),
            KeyframeCurve::new(vec![
                KeyframePoint { time_ms: 0, value: start_scale },
                KeyframePoint { time_ms: duration_ms, value: end_scale },
            ])?,
        )?;
        let pan = EffectProperty::new(
            "x-offset",
            (-1.0, 1.0),
            KeyframeCurve::new(vec![
                KeyframePoint { time_ms: 0, value: 0.0 },
                KeyframePoint { time_ms: duration_ms, value: 0.2 },
            ])?,
        )?;
        Ok(Self::new("kenburns", EffectCategory::Geometry, vec![scale, pan]))
    }

    /// A small well-known catalogue (names only; no filter code).
    pub fn catalogue() -> Vec<(&'static str, EffectCategory)> {
        vec![
            ("videobalance", EffectCategory::Colour),
            ("gamma", EffectCategory::Colour),
            ("videobalance", EffectCategory::Colour),
            ("agingtv", EffectCategory::Filter),
            ("edgetv", EffectCategory::Filter),
            ("vertigotv", EffectCategory::Filter),
            ("gaussianblur", EffectCategory::Filter),
            ("frei0r", EffectCategory::Filter),
            ("videoscale", EffectCategory::Geometry),
            ("videocrop", EffectCategory::Geometry),
            ("kenburns", EffectCategory::Geometry),
            ("volume", EffectCategory::Audio),
            ("audiodynamic", EffectCategory::Audio),
            ("audioecho", EffectCategory::Audio),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curve_interpolation() {
        let c = KeyframeCurve::new(vec![
            KeyframePoint { time_ms: 0, value: 0.0 },
            KeyframePoint { time_ms: 1000, value: 1.0 },
        ])
        .unwrap();
        assert_eq!(c.value_at(0), 0.0);
        assert_eq!(c.value_at(500), 0.5);
        assert_eq!(c.value_at(1000), 1.0);
        assert_eq!(c.value_at(5000), 1.0);
    }

    #[test]
    fn curve_empty_and_duplicate_refused() {
        assert!(KeyframeCurve::new(vec![]).is_err());
        assert!(KeyframeCurve::new(vec![
            KeyframePoint { time_ms: 100, value: 0.0 },
            KeyframePoint { time_ms: 100, value: 1.0 },
        ])
        .is_err());
    }

    #[test]
    fn curve_sorts_points() {
        let c = KeyframeCurve::new(vec![
            KeyframePoint { time_ms: 1000, value: 1.0 },
            KeyframePoint { time_ms: 0, value: 0.0 },
        ])
        .unwrap();
        assert_eq!(c.value_at(500), 0.5);
    }

    #[test]
    fn property_range_enforced() {
        let curve = KeyframeCurve::new(vec![KeyframePoint { time_ms: 0, value: 2.0 }]).unwrap();
        assert!(EffectProperty::new("opacity", (0.0, 1.0), curve).is_err());
        let ok = KeyframeCurve::new(vec![KeyframePoint { time_ms: 0, value: 0.5 }]).unwrap();
        assert!(EffectProperty::new("opacity", (0.0, 1.0), ok).is_ok());
    }

    #[test]
    fn ken_burns_plan() {
        let fx = Effect::ken_burns(1.0, 1.5, 4000).unwrap();
        assert_eq!(fx.name, "kenburns");
        assert_eq!(fx.property("scale").unwrap().value_at(0), 1.0);
        assert_eq!(fx.property("scale").unwrap().value_at(4000), 1.5);
        assert_eq!(fx.property("scale").unwrap().value_at(2000), 1.25);
    }

    #[test]
    fn catalogue_is_data_only() {
        let cat = Effect::catalogue();
        assert!(cat.iter().any(|(n, _)| *n == "kenburns"));
        assert!(cat.iter().any(|(n, _)| *n == "videobalance"));
    }
}
