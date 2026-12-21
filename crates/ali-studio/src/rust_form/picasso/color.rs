//! Color page as data.
//!
//! Picasso Suite's Color page: serial, parallel and layer nodes; lift,
//! gamma, gain and offset wheels; custom curves (Y, R, G, B, intensity and
//! soft clip); qualifier and power windows; LUTs; gallery stills; parade,
//! waveform, vectorscope and histogram scopes.
//!
//! A grade here is a validated plan, never a rendered pixel: Ali Studio
//! has no colour driver, so `render_grade` is refused as `Unsupported`
//! and scopes are only ever reported from caller-supplied measurements.

use crate::driver_common::DriverError;
use crate::rust_form::Result;

/// One colour wheel (lift / gamma / gain / offset). Each channel offset is
/// in [-1, 1]; 0 is neutral.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Wheel {
    pub r: f32,
    pub g: f32,
    pub b: f32,
}

impl Wheel {
    pub fn neutral() -> Self {
        Wheel {
            r: 0.0,
            g: 0.0,
            b: 0.0,
        }
    }

    pub fn new(r: f32, g: f32, b: f32) -> Result<Self> {
        for v in [r, g, b] {
            if !v.is_finite() || v < -1.0 || v > 1.0 {
                return Err(DriverError::Input(format!(
                    "wheel channel {v} outside [-1, 1]"
                )));
            }
        }
        Ok(Wheel { r, g, b })
    }
}

/// A custom curve: control points with x in [0, 1], strictly increasing,
/// y in [0, 1].
#[derive(Debug, Clone, PartialEq)]
pub struct Curve {
    pub channel: CurveChannel,
    pub points: Vec<(f32, f32)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CurveChannel {
    Y,
    R,
    G,
    B,
    Intensity,
    SoftClip,
}

impl Curve {
    pub fn new(channel: CurveChannel, points: Vec<(f32, f32)>) -> Result<Self> {
        if points.len() < 2 {
            return Err(DriverError::Input(
                "a curve needs at least 2 control points".to_string(),
            ));
        }
        let mut prev_x: Option<f32> = None;
        for (x, y) in &points {
            if !x.is_finite()
                || !y.is_finite()
                || !(0.0..=1.0).contains(x)
                || !(0.0..=1.0).contains(y)
            {
                return Err(DriverError::Input("curve point outside [0, 1]".to_string()));
            }
            if let Some(px) = prev_x {
                if *x <= px {
                    return Err(DriverError::Input(
                        "curve x values must be strictly increasing".to_string(),
                    ));
                }
            }
            prev_x = Some(*x);
        }
        Ok(Curve { channel, points })
    }

    /// Linear interpolation of the curve at `x`. Pure function, no grading.
    pub fn value_at(&self, x: f32) -> f32 {
        if x <= self.points[0].0 {
            return self.points[0].1;
        }
        for w in self.points.windows(2) {
            let (x0, y0) = w[0];
            let (x1, y1) = w[1];
            if x <= x1 {
                let t = (x - x0) / (x1 - x0);
                return y0 + t * (y1 - y0);
            }
        }
        self.points.last().unwrap().1
    }
}

/// How a node combines with the nodes before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeKind {
    Serial,
    Parallel,
    Layer,
}

/// One node of the grade graph.
#[derive(Debug, Clone, PartialEq)]
pub struct ColorNode {
    pub kind: NodeKind,
    pub name: String,
    pub lift: Wheel,
    pub gamma: Wheel,
    pub gain: Wheel,
    pub offset: Wheel,
    pub curve: Option<Curve>,
    /// Named LUT applied by this node, if any (name only — no file read).
    pub lut: Option<String>,
    /// Qualifier description (e.g. "skin tones, HSL"), if any.
    pub qualifier: Option<String>,
}

impl ColorNode {
    pub fn new(kind: NodeKind, name: &str) -> Self {
        ColorNode {
            kind,
            name: name.to_string(),
            lift: Wheel::neutral(),
            gamma: Wheel::neutral(),
            gain: Wheel::neutral(),
            offset: Wheel::neutral(),
            curve: None,
            lut: None,
            qualifier: None,
        }
    }
}

/// A whole grade: an ordered node graph for one clip.
#[derive(Debug, Clone, PartialEq)]
pub struct Grade {
    pub clip_id: String,
    pub nodes: Vec<ColorNode>,
}

impl Grade {
    pub fn new(clip_id: &str) -> Self {
        Grade {
            clip_id: clip_id.to_string(),
            nodes: Vec::new(),
        }
    }

    pub fn add_node(&mut self, node: ColorNode) -> Result<()> {
        if self.nodes.iter().any(|n| n.name == node.name) {
            return Err(DriverError::Input(format!(
                "node name {} already exists in this grade",
                node.name
            )));
        }
        self.nodes.push(node);
        Ok(())
    }

    pub fn validate(&self) -> Result<()> {
        if self.nodes.is_empty() {
            return Err(DriverError::Input(
                "a grade needs at least one node".to_string(),
            ));
        }
        Ok(())
    }

    /// The grade as a human-readable plan (ffmpeg `curves`/`eq` filter
    /// text is deliberately NOT emitted: no colour driver has verified it).
    pub fn plan(&self) -> Result<String> {
        self.validate()?;
        let mut out = format!(
            "grade for clip {}: {} node(s)\n",
            self.clip_id,
            self.nodes.len()
        );
        for n in &self.nodes {
            out.push_str(&format!(
                "- {:?} {} lift=({:.2},{:.2},{:.2}) gain=({:.2},{:.2},{:.2})",
                n.kind, n.name, n.lift.r, n.lift.g, n.lift.b, n.gain.r, n.gain.g, n.gain.b
            ));
            if let Some(lut) = &n.lut {
                out.push_str(&format!(" lut={lut}"));
            }
            if let Some(q) = &n.qualifier {
                out.push_str(&format!(" qualifier={q}"));
            }
            out.push('\n');
        }
        Ok(out)
    }

    /// Actually grading pixels. Refused: no colour driver in Ali Studio.
    pub fn render_grade(&self) -> Result<()> {
        Err(DriverError::Unsupported("colour grading render: no colour driver in Ali Studio (no wheels/curves/LUT pixel pipeline)".to_string(),
        ))
    }

    /// Scope readings (parade / waveform / vectorscope / histogram) are
    /// only ever reported from caller-supplied measurements.
    pub fn scopes(&self, measured: Option<&str>) -> Result<String> {
        match measured {
            Some(m) => Ok(format!("scopes for clip {}: {m}", self.clip_id)),
            None => Err(DriverError::NotMeasured(
                "scope readings need a measured frame analysis; nothing measured".to_string(),
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::driver_common::DriverError;

    #[test]
    fn wheel_rejects_out_of_range() {
        assert!(Wheel::new(0.5, 0.0, -0.5).is_ok());
        assert!(Wheel::new(1.5, 0.0, 0.0).is_err());
        assert!(Wheel::new(f32::NAN, 0.0, 0.0).is_err());
    }

    #[test]
    fn curve_validates_and_interpolates() {
        let c = Curve::new(CurveChannel::Y, vec![(0.0, 0.0), (0.5, 0.6), (1.0, 1.0)]).unwrap();
        assert!((c.value_at(0.25) - 0.3).abs() < 1e-6);
        assert!((c.value_at(0.75) - 0.8).abs() < 1e-6);
        assert_eq!(c.value_at(0.0), 0.0);
        assert_eq!(c.value_at(1.0), 1.0);
        assert!(Curve::new(CurveChannel::R, vec![(0.0, 0.0)]).is_err());
        assert!(Curve::new(CurveChannel::R, vec![(0.5, 0.5), (0.5, 0.6)]).is_err());
        assert!(Curve::new(CurveChannel::R, vec![(0.0, 0.0), (1.2, 1.0)]).is_err());
    }

    #[test]
    fn grade_needs_a_node_and_rejects_duplicate_names() {
        let mut g = Grade::new("a");
        assert!(g.validate().is_err());
        g.add_node(ColorNode::new(NodeKind::Serial, "base"))
            .unwrap();
        assert!(g
            .add_node(ColorNode::new(NodeKind::Parallel, "base"))
            .is_err());
        assert!(g.validate().is_ok());
    }

    #[test]
    fn plan_lists_nodes_lut_and_qualifier() {
        let mut g = Grade::new("a");
        let mut n = ColorNode::new(NodeKind::Serial, "look");
        n.lut = Some("teal-orange.cube".to_string());
        n.qualifier = Some("skin tones".to_string());
        g.add_node(n).unwrap();
        let plan = g.plan().unwrap();
        assert!(plan.contains("teal-orange.cube"));
        assert!(plan.contains("skin tones"));
    }

    #[test]
    fn render_refused_and_scopes_need_measurement() {
        let mut g = Grade::new("a");
        g.add_node(ColorNode::new(NodeKind::Serial, "base"))
            .unwrap();
        assert!(matches!(g.render_grade(), Err(DriverError::Unsupported(_))));
        assert!(matches!(g.scopes(None), Err(DriverError::NotMeasured(_))));
        assert!(g.scopes(Some("waveform luma 16..235")).is_ok());
    }
}
