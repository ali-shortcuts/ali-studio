//! Layer stack (bottom -> top): shape / text / group / precomp.
//!
//! Masking is a validated layer relationship (sibling target, no
//! self-mask), never a raster operation. Precompositions nest to
//! depth <= 8 and a reference-id cycle is refused `Input`. Text
//! layers carry only the font *name* plus a caller-supplied font
//! file path — fonts are never bundled.

use std::collections::HashSet;

use super::project::GlaxCanvas;
use super::track::{Color, Fill, KeyTrack, MotionPath, Point};
use crate::driver_common::DriverError;
use crate::rust_form::Result;

pub const MAX_PRECOMP_DEPTH: usize = 8;

#[derive(Debug, Clone, PartialEq)]
pub enum ShapeKind {
    Rect {
        width: f64,
        height: f64,
    },
    Ellipse {
        rx: f64,
        ry: f64,
    },
    Path {
        points: Vec<Point>,
        closed: bool,
    },
    Bezier {
        p0: Point,
        p1: Point,
        p2: Point,
        p3: Point,
    },
}

impl ShapeKind {
    pub fn validate(&self) -> Result<()> {
        match self {
            ShapeKind::Rect { width, height } if *width <= 0.0 || *height <= 0.0 => {
                Err(DriverError::Input("rect width/height must be > 0".into()))
            }
            ShapeKind::Ellipse { rx, ry } if *rx <= 0.0 || *ry <= 0.0 => {
                Err(DriverError::Input("ellipse radii must be > 0".into()))
            }
            ShapeKind::Path { points, .. } if points.len() < 2 => {
                Err(DriverError::Input("path needs at least 2 points".into()))
            }
            _ => Ok(()),
        }
    }

    pub fn name(&self) -> &'static str {
        match self {
            ShapeKind::Rect { .. } => "rect",
            ShapeKind::Ellipse { .. } => "ellipse",
            ShapeKind::Path { .. } => "path",
            ShapeKind::Bezier { .. } => "bezier",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct LayerCommon {
    pub name: String,
    pub visible: bool,
    pub opacity: KeyTrack<f64>, // 0..=1 values
    pub x: KeyTrack<f64>,
    pub y: KeyTrack<f64>,
    pub motion_path: Option<MotionPath>,
    /// Masking is a layer relationship (this layer masks the named
    /// target), never a raster operation.
    pub mask_target: Option<String>,
}

impl LayerCommon {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            visible: true,
            opacity: KeyTrack::constant(1.0),
            x: KeyTrack::constant(0.0),
            y: KeyTrack::constant(0.0),
            motion_path: None,
            mask_target: None,
        }
    }

    pub fn validate(&self) -> Result<()> {
        if self.name.trim().is_empty() {
            return Err(DriverError::Input("layer name must not be empty".into()));
        }
        self.opacity.validate()?;
        self.x.validate()?;
        self.y.validate()?;
        if self
            .opacity
            .keys
            .iter()
            .any(|k| !k.value.is_finite() || !(0.0..=1.0).contains(&k.value))
        {
            return Err(DriverError::Input(
                "opacity key values must be in 0..=1".into(),
            ));
        }
        if let Some(mp) = &self.motion_path {
            mp.progress.validate()?;
        }
        Ok(())
    }

    pub fn position_at(&self, frame: u32) -> Point {
        match &self.motion_path {
            Some(mp) => mp.point_at(frame),
            None => Point {
                x: self.x.value_at(frame, 0.0),
                y: self.y.value_at(frame, 0.0),
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ShapeLayer {
    pub common: LayerCommon,
    pub shape: ShapeKind,
    pub fill: Fill,
    pub stroke: Option<Color>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TextLayer {
    pub common: LayerCommon,
    pub text: String,
    /// Font *name* only; the font file is caller-supplied, never bundled.
    pub font_name: String,
    pub font_file: Option<String>,
    pub size: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GroupLayer {
    pub common: LayerCommon,
    pub children: Vec<GlaxLayer>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PrecompLayer {
    pub common: LayerCommon,
    /// Identity used for cycle detection.
    pub reference_id: String,
    pub canvas: GlaxCanvas,
    pub layers: Vec<GlaxLayer>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum GlaxLayer {
    Shape(ShapeLayer),
    Text(TextLayer),
    Group(GroupLayer),
    Precomp(PrecompLayer),
}

impl GlaxLayer {
    pub fn common(&self) -> &LayerCommon {
        match self {
            GlaxLayer::Shape(l) => &l.common,
            GlaxLayer::Text(l) => &l.common,
            GlaxLayer::Group(l) => &l.common,
            GlaxLayer::Precomp(l) => &l.common,
        }
    }

    pub fn kind_name(&self) -> &'static str {
        match self {
            GlaxLayer::Shape(_) => "shape",
            GlaxLayer::Text(_) => "text",
            GlaxLayer::Group(_) => "group",
            GlaxLayer::Precomp(_) => "precomp",
        }
    }
}

pub fn validate_layers(
    layers: &[GlaxLayer],
    depth: usize,
    precomp_path: &mut HashSet<String>,
) -> Result<()> {
    if depth > MAX_PRECOMP_DEPTH {
        return Err(DriverError::Input(format!(
            "precomp/group nesting depth exceeds {MAX_PRECOMP_DEPTH}"
        )));
    }
    let mut names = HashSet::new();
    for layer in layers {
        let c = layer.common();
        c.validate()?;
        if !names.insert(c.name.clone()) {
            return Err(DriverError::Input(format!(
                "duplicate layer name '{}'",
                c.name
            )));
        }
        if let Some(target) = &c.mask_target {
            if target == &c.name {
                return Err(DriverError::Input("a layer cannot mask itself".into()));
            }
            if !layers.iter().any(|l| &l.common().name == target) {
                return Err(DriverError::Input(format!(
                    "mask target '{target}' is not a sibling layer"
                )));
            }
        }
        match layer {
            GlaxLayer::Shape(s) => {
                s.shape.validate()?;
                s.fill.validate()?;
            }
            GlaxLayer::Text(t) => {
                if t.text.is_empty() || t.font_name.trim().is_empty() || t.size <= 0.0 {
                    return Err(DriverError::Input(
                        "text layer needs text, a font name, and size > 0".into(),
                    ));
                }
            }
            GlaxLayer::Group(g) => validate_layers(&g.children, depth + 1, precomp_path)?,
            GlaxLayer::Precomp(p) => {
                p.canvas.validate()?;
                if !precomp_path.insert(p.reference_id.clone()) {
                    return Err(DriverError::Input(format!(
                        "precomp cycle: '{}' references itself directly or transitively",
                        p.reference_id
                    )));
                }
                let r = validate_layers(&p.layers, depth + 1, precomp_path);
                precomp_path.remove(&p.reference_id);
                r?;
            }
        }
    }
    Ok(())
}

/// True when at least one track with >= 2 keys exists somewhere in
/// the tree (tweening must actually be exercised).
pub fn any_tween(layers: &[GlaxLayer]) -> bool {
    layers.iter().any(|layer| {
        let c = layer.common();
        c.opacity.keys.len() >= 2
            || c.x.keys.len() >= 2
            || c.y.keys.len() >= 2
            || c.motion_path
                .as_ref()
                .is_some_and(|mp| mp.progress.keys.len() >= 2)
            || match layer {
                GlaxLayer::Group(g) => any_tween(&g.children),
                GlaxLayer::Precomp(p) => any_tween(&p.layers),
                _ => false,
            }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shape(name: &str) -> GlaxLayer {
        GlaxLayer::Shape(ShapeLayer {
            common: LayerCommon::new(name),
            shape: ShapeKind::Rect {
                width: 1.0,
                height: 1.0,
            },
            fill: Fill::None,
            stroke: None,
        })
    }

    #[test]
    fn precomp_cycle_and_depth_refused() {
        fn precomp(id: &str, inner: Vec<GlaxLayer>) -> GlaxLayer {
            GlaxLayer::Precomp(PrecompLayer {
                common: LayerCommon::new(id),
                reference_id: id.into(),
                canvas: GlaxCanvas {
                    width: 100,
                    height: 100,
                    fps: 30,
                    duration_ms: 1000,
                },
                layers: inner,
            })
        }
        // Self-reference through nesting.
        let cyclic = vec![precomp("a", vec![precomp("a", vec![])])];
        assert_eq!(
            validate_layers(&cyclic, 0, &mut HashSet::new())
                .unwrap_err()
                .mcp_kind(),
            "input"
        );
        // Depth beyond 8.
        let mut deep = vec![shape("leaf")];
        for i in 0..10 {
            deep = vec![precomp(&format!("p{i}"), deep)];
        }
        assert!(validate_layers(&deep, 0, &mut HashSet::new()).is_err());
    }

    #[test]
    fn mask_relationship_validated() {
        let mut mask = LayerCommon::new("mask");
        mask.mask_target = Some("missing".into());
        let layers = vec![GlaxLayer::Shape(ShapeLayer {
            common: mask,
            shape: ShapeKind::Rect {
                width: 10.0,
                height: 10.0,
            },
            fill: Fill::None,
            stroke: None,
        })];
        assert!(validate_layers(&layers, 0, &mut HashSet::new()).is_err());
        // A sibling target is accepted; self-mask is not.
        let mut m2 = LayerCommon::new("mask");
        m2.mask_target = Some("hero".into());
        let ok = vec![
            GlaxLayer::Shape(ShapeLayer {
                common: m2,
                shape: ShapeKind::Rect {
                    width: 10.0,
                    height: 10.0,
                },
                fill: Fill::None,
                stroke: None,
            }),
            shape("hero"),
        ];
        validate_layers(&ok, 0, &mut HashSet::new()).unwrap();
    }
}
