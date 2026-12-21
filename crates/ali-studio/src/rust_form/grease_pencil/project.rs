//! Grease Pencil data model, validation, and frame evaluation.
//!
//! Layers (bottom to top) hold keyframes; each keyframe holds one
//! drawing of strokes. `frame_state` is a pure function of frame
//! (Lane A seek contract): nearest keyframe at or before the frame
//! (hold — breakdowns are NOT interpolated), empty before the first
//! keyframe, invisible layers skipped, onion-skin ghosts never
//! included. Gradient/texture fills refuse `Unsupported` at
//! evaluation, not silently degraded.

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use std::collections::BTreeMap;

fn default_alpha() -> u8 {
    255
}
fn default_one_f32() -> f32 {
    1.0
}
fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Rgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    #[serde(default = "default_alpha")]
    pub a: u8,
}
impl Rgba {
    pub const fn new(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct GpPoint {
    pub x: f32,
    pub y: f32,
    #[serde(default)]
    pub z: f32,
    /// 0.0..=1.0
    #[serde(default = "default_one_f32")]
    pub pressure: f32,
    /// 0.0..=1.0
    #[serde(default = "default_one_f32")]
    pub strength: f32,
}
impl GpPoint {
    pub fn new(x: f32, y: f32) -> Self {
        Self {
            x,
            y,
            z: 0.0,
            pressure: 1.0,
            strength: 1.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FillStyle {
    Solid { color: Rgba },
    Gradient { from: Rgba, to: Rgba },
    Texture { id: String },
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct GpStroke {
    pub points: Vec<GpPoint>,
    /// Index into `GpProject::materials`.
    pub material: usize,
    /// `Some` only when the outline is closed.
    #[serde(default)]
    pub fill: Option<FillStyle>,
    #[serde(default)]
    pub closed: bool,
}

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct GpDrawing {
    #[serde(default)]
    pub strokes: Vec<GpStroke>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct GpLayer {
    pub name: String,
    /// 0.0..=1.0
    #[serde(default = "default_one_f32")]
    pub opacity: f32,
    #[serde(default = "default_true")]
    pub visible: bool,
    /// Locked layers cannot be edited.
    #[serde(default)]
    pub locked: bool,
    #[serde(default = "default_true")]
    pub onion_skin: bool,
    /// False = layer frozen at the current drawing (hold rule).
    #[serde(default = "default_true")]
    pub show_all_keyframes: bool,
    #[serde(default)]
    pub use_mask: bool,
    /// Frame -> drawing.
    #[serde(default)]
    pub keyframes: BTreeMap<u32, GpDrawing>,
}
impl GpLayer {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            opacity: 1.0,
            visible: true,
            locked: false,
            onion_skin: true,
            show_all_keyframes: true,
            use_mask: false,
            keyframes: BTreeMap::new(),
        }
    }
    /// Locked layers reject edits.
    pub fn add_keyframe(&mut self, frame: u32, drawing: GpDrawing) -> Result<()> {
        if self.locked {
            return Err(DriverError::Input(format!(
                "layer '{}' is locked",
                self.name
            )));
        }
        self.keyframes.insert(frame, drawing);
        Ok(())
    }
    fn drawing_at(&self, frame: u32) -> Option<&GpDrawing> {
        // Hold rule: nearest keyframe at or before frame; breakdowns are NOT
        // interpolated. Frozen layers (show_all_keyframes == false) follow
        // the same hold per spec. Before the first keyframe: empty.
        self.keyframes.range(..=frame).next_back().map(|(_, d)| d)
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct GpMaterial {
    pub name: String,
    pub stroke_color: Rgba,
    #[serde(default)]
    pub fill: Option<FillStyle>,
}

/// Onion-skin ghost frame counts (drawing aid only, never rendered).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct OnionSkin {
    #[serde(default = "default_one_u32")]
    pub before: u32,
    #[serde(default = "default_one_u32")]
    pub after: u32,
}
fn default_one_u32() -> u32 {
    1
}
impl Default for OnionSkin {
    fn default() -> Self {
        Self {
            before: 1,
            after: 1,
        }
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct GpProject {
    pub name: String,
    pub width: u32,
    pub height: u32,
    /// 1..=120
    pub fps: u32,
    pub start_frame: u32,
    pub end_frame: u32,
    /// Bottom to top.
    #[serde(default)]
    pub layers: Vec<GpLayer>,
    #[serde(default)]
    pub materials: Vec<GpMaterial>,
    #[serde(default)]
    pub onion_skin: OnionSkin,
}
impl GpProject {
    pub fn frame_count(&self) -> u32 {
        self.end_frame.saturating_sub(self.start_frame) + 1
    }
    pub fn duration_ms(&self) -> u64 {
        (self.frame_count() as u64 * 1000) / self.fps.max(1) as u64
    }
    pub fn max_keyframes_on_a_layer(&self) -> usize {
        self.layers
            .iter()
            .map(|l| l.keyframes.len())
            .max()
            .unwrap_or(0)
    }
    pub fn total_keyframes(&self) -> usize {
        self.layers.iter().map(|l| l.keyframes.len()).sum()
    }
    pub fn total_strokes(&self) -> usize {
        self.layers
            .iter()
            .flat_map(|l| l.keyframes.values())
            .map(|d| d.strokes.len())
            .sum()
    }
}

/// Frame-boundary rule: on a boundary iff ms * fps % 1000 == 0.
pub fn on_frame_boundary(ms: u64, fps: u32) -> bool {
    (ms * fps as u64) % 1000 == 0
}

pub fn validate(project: &GpProject, for_animation: bool) -> Result<()> {
    if !(1..=120).contains(&project.fps) {
        return Err(DriverError::Input("fps must be in 1..=120".into()));
    }
    if project.end_frame <= project.start_frame {
        return Err(DriverError::Input("end_frame must be > start_frame".into()));
    }
    if project.width == 0 || project.height == 0 {
        return Err(DriverError::Input("canvas must be non-empty".into()));
    }
    if project.onion_skin.before > 32 || project.onion_skin.after > 32 {
        return Err(DriverError::Input(
            "onion_skin before/after must each be <= 32".into(),
        ));
    }
    let mut names = Vec::new();
    for layer in &project.layers {
        if names.contains(&layer.name) {
            return Err(DriverError::Input(format!(
                "duplicate layer name '{}'",
                layer.name
            )));
        }
        names.push(layer.name.clone());
        if !(0.0..=1.0).contains(&layer.opacity) {
            return Err(DriverError::Input(
                "layer opacity must be in 0.0..=1.0".into(),
            ));
        }
        for (frame, drawing) in &layer.keyframes {
            if *frame < project.start_frame || *frame > project.end_frame {
                return Err(DriverError::Input(format!(
                    "keyframe {frame} outside project range"
                )));
            }
            for stroke in &drawing.strokes {
                if stroke.points.len() < 2 {
                    return Err(DriverError::Input("every stroke needs >= 2 points".into()));
                }
                if stroke.material >= project.materials.len() {
                    return Err(DriverError::Input(format!(
                        "material index {} out of range",
                        stroke.material
                    )));
                }
                if stroke.fill.is_some() && !stroke.closed {
                    return Err(DriverError::Input("fill requires a closed outline".into()));
                }
                for p in &stroke.points {
                    if !(0.0..=1.0).contains(&p.pressure) || !(0.0..=1.0).contains(&p.strength) {
                        return Err(DriverError::Input(
                            "point pressure/strength must be in 0.0..=1.0".into(),
                        ));
                    }
                    if !p.x.is_finite() || !p.y.is_finite() || !p.z.is_finite() {
                        return Err(DriverError::Input(
                            "point coordinates must be finite".into(),
                        ));
                    }
                }
            }
        }
    }
    if for_animation && project.max_keyframes_on_a_layer() < 2 {
        return Err(DriverError::Input(
            "animation plan needs at least 2 keyframes on one layer (a single drawing is a still)"
                .into(),
        ));
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedStroke {
    pub layer: String,
    pub points: Vec<GpPoint>,
    pub stroke_color: Rgba,
    pub fill_color: Option<Rgba>,
    pub closed: bool,
    /// Layer opacity x mean point strength.
    pub opacity: f32,
    pub z_order: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FrameState {
    pub frame: u32,
    pub strokes: Vec<ResolvedStroke>,
}

/// Pure function of frame: hold previous keyframe, never interpolate,
/// onion-skin ghosts never included. Gradient/texture fills are refused
/// `Unsupported` (solid only), not silently degraded.
pub fn frame_state(project: &GpProject, frame: u32) -> Result<FrameState> {
    validate(project, false)?;
    if frame < project.start_frame || frame > project.end_frame {
        return Err(DriverError::Input(format!(
            "frame {frame} outside project range"
        )));
    }
    let mut strokes = Vec::new();
    for layer in &project.layers {
        if !layer.visible {
            continue;
        }
        let Some(drawing) = layer.drawing_at(frame) else {
            continue;
        };
        for stroke in &drawing.strokes {
            let material = &project.materials[stroke.material];
            let fill = stroke.fill.as_ref().or(material.fill.as_ref());
            let fill_color = match fill {
                None => None,
                Some(FillStyle::Solid { color }) => Some(*color),
                Some(FillStyle::Gradient { .. }) => {
                    return Err(DriverError::Unsupported(
                        "gradient fills are not supported in a Lane A scene (solid only)".into(),
                    ))
                }
                Some(FillStyle::Texture { .. }) => {
                    return Err(DriverError::Unsupported(
                        "texture fills are not supported in a Lane A scene (solid only)".into(),
                    ))
                }
            };
            let mean_strength =
                stroke.points.iter().map(|p| p.strength).sum::<f32>() / stroke.points.len() as f32;
            let z_order = strokes.len();
            strokes.push(ResolvedStroke {
                layer: layer.name.clone(),
                points: stroke.points.clone(),
                stroke_color: material.stroke_color,
                fill_color,
                closed: stroke.closed,
                opacity: layer.opacity * mean_strength,
                z_order,
            });
        }
    }
    Ok(FrameState { frame, strokes })
}

// Honest refusals.
pub fn render(_p: &GpProject) -> Result<()> {
    Err(DriverError::Unsupported(
        "rendering a Grease Pencil project is not supported (no Blender / stroke rasteriser)"
            .into(),
    ))
}
pub fn import_blend(_path: &str) -> Result<GpProject> {
    Err(DriverError::Unsupported(
        ".blend import is not supported".into(),
    ))
}
pub fn export_blend(_p: &GpProject) -> Result<()> {
    Err(DriverError::Unsupported(
        ".blend export is not supported".into(),
    ))
}
pub fn interpolate(_p: &GpProject, _from: u32, _to: u32) -> Result<GpDrawing> {
    Err(DriverError::Unsupported(
        "interpolate / stroke morphing is not supported; breakdowns hold the previous drawing"
            .into(),
    ))
}
pub fn apply_modifier(_p: &GpProject, name: &str) -> Result<()> {
    Err(DriverError::Unsupported(format!(
        "modifier '{name}' is not supported"
    )))
}
pub fn transcribe() -> Result<()> {
    Err(DriverError::Unsupported(
        "transcribe is not supported (no weights)".into(),
    ))
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;
    pub fn stroke(fill: Option<FillStyle>, closed: bool) -> GpStroke {
        GpStroke {
            points: vec![GpPoint::new(0.0, 0.0), GpPoint::new(10.0, 10.0)],
            material: 0,
            fill,
            closed,
        }
    }
    pub fn project() -> GpProject {
        let mut layer = GpLayer::new("character");
        layer
            .add_keyframe(
                1,
                GpDrawing {
                    strokes: vec![stroke(None, false)],
                },
            )
            .unwrap();
        layer
            .add_keyframe(
                13,
                GpDrawing {
                    strokes: vec![stroke(
                        Some(FillStyle::Solid {
                            color: Rgba::new(255, 0, 0, 255),
                        }),
                        true,
                    )],
                },
            )
            .unwrap();
        GpProject {
            name: "demo".into(),
            width: 1920,
            height: 1080,
            fps: 24,
            start_frame: 1,
            end_frame: 24,
            layers: vec![layer],
            materials: vec![GpMaterial {
                name: "ink".into(),
                stroke_color: Rgba::new(0, 0, 0, 255),
                fill: None,
            }],
            onion_skin: OnionSkin::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::{project, stroke};
    use super::*;

    #[test]
    fn frame_state_holds_no_interpolation() {
        let p = project();
        // Frame 12 holds the frame-1 drawing (no fill); frame 13 shows the new one.
        assert_eq!(frame_state(&p, 12).unwrap().strokes[0].fill_color, None);
        assert_eq!(
            frame_state(&p, 13).unwrap().strokes[0].fill_color,
            Some(Rgba::new(255, 0, 0, 255))
        );
        assert_eq!(frame_state(&p, 12).unwrap(), frame_state(&p, 12).unwrap()); // pure
    }
    #[test]
    fn empty_before_first_keyframe_and_invisible_skipped() {
        let mut p = project();
        p.start_frame = 0;
        assert!(frame_state(&p, 0).unwrap().strokes.is_empty());
        p.layers[0].visible = false;
        assert!(frame_state(&p, 13).unwrap().strokes.is_empty());
    }
    #[test]
    fn frozen_layer_holds() {
        let mut p = project();
        p.layers[0].show_all_keyframes = false;
        assert_eq!(frame_state(&p, 12).unwrap().strokes.len(), 1);
    }
    #[test]
    fn locked_layer_rejects_edits() {
        let mut p = project();
        p.layers[0].locked = true;
        assert_eq!(
            p.layers[0]
                .add_keyframe(5, GpDrawing::default())
                .unwrap_err()
                .mcp_kind(),
            "input"
        );
    }
    #[test]
    fn open_outline_fill_refused() {
        let mut p = project();
        p.layers[0].keyframes.insert(
            2,
            GpDrawing {
                strokes: vec![stroke(
                    Some(FillStyle::Solid {
                        color: Rgba::new(0, 0, 0, 255),
                    }),
                    false,
                )],
            },
        );
        assert_eq!(validate(&p, false).unwrap_err().mcp_kind(), "input");
    }
    #[test]
    fn gradient_and_texture_fills_refused() {
        for fill in [
            FillStyle::Gradient {
                from: Rgba::new(0, 0, 0, 255),
                to: Rgba::new(9, 9, 9, 255),
            },
            FillStyle::Texture { id: "paper".into() },
        ] {
            let mut p = project();
            p.layers[0].keyframes.insert(
                13,
                GpDrawing {
                    strokes: vec![stroke(Some(fill), true)],
                },
            );
            assert_eq!(frame_state(&p, 13).unwrap_err().mcp_kind(), "unsupported");
        }
    }
    #[test]
    fn validation_rules() {
        let mut p = project();
        p.fps = 0;
        assert!(validate(&p, false).is_err());
        let mut p = project();
        p.onion_skin.before = 33;
        assert!(validate(&p, false).is_err());
        let mut p = project();
        p.layers.push(GpLayer::new("character"));
        assert!(validate(&p, false).is_err());
        let mut p = project();
        p.layers[0].keyframes.remove(&13);
        // A still, not an animation.
        assert_eq!(validate(&p, true).unwrap_err().mcp_kind(), "input");
        assert!(on_frame_boundary(1000, 24));
        assert!(!on_frame_boundary(40, 24));
    }
    #[test]
    fn refusals_are_unsupported() {
        let p = project();
        for e in [
            render(&p).unwrap_err(),
            export_blend(&p).unwrap_err(),
            interpolate(&p, 1, 13).unwrap_err(),
            apply_modifier(&p, "build").unwrap_err(),
            transcribe().unwrap_err(),
            import_blend("x.blend").unwrap_err(),
        ] {
            assert_eq!(e.mcp_kind(), "unsupported");
        }
    }
    #[test]
    fn opacity_resolved() {
        let mut p = project();
        p.layers[0].opacity = 0.5;
        assert_eq!(frame_state(&p, 1).unwrap().strokes[0].opacity, 0.5);
    }
}
