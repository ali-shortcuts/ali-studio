//! Project shape: multiple scenes per project; each scene is an
//! ordered layer stack (vector / raster / text / image / audio /
//! video / group) with keyframed transform/opacity, blend mode as
//! plan data, and ordered effects.
//!
//! Rust-form workflow shape only — NOT a port of Enve's code (Enve is
//! GPL-3.0, reference only; see `mod.rs`). No Enve code, text, asset,
//! shader, or file format is copied, vendored, linked, translated,
//! or executed here.
//!
//! Custom shader effects exist only as *declarations* (a name plus
//! typed, animatable properties): there is deliberately no field
//! that could hold GLSL source, and `EffectPlan::execute` always
//! refuses `Unsupported` — Lane A never runs untrusted shaders.

use crate::driver_common::DriverError;
use crate::rust_form::Result;

use super::keyframes::KeyframeTrack;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayerKind {
    Vector,
    Raster,
    Text,
    Image,
    Audio,
    Video,
    Group,
}

impl LayerKind {
    pub fn parse(name: &str) -> Result<Self> {
        Ok(match name {
            "vector" => LayerKind::Vector,
            "raster" => LayerKind::Raster,
            "text" => LayerKind::Text,
            "image" => LayerKind::Image,
            "audio" => LayerKind::Audio,
            "video" => LayerKind::Video,
            "group" => LayerKind::Group,
            other => return Err(DriverError::Input(format!("unknown layer kind: {other}"))),
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            LayerKind::Vector => "vector",
            LayerKind::Raster => "raster",
            LayerKind::Text => "text",
            LayerKind::Image => "image",
            LayerKind::Audio => "audio",
            LayerKind::Video => "video",
            LayerKind::Group => "group",
        }
    }

    /// Audio/video layers are timing-only in this shape.
    pub fn timing_only(self) -> bool {
        matches!(self, LayerKind::Audio | LayerKind::Video)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlendMode {
    Normal,
    Multiply,
    Screen,
    Overlay,
    Darken,
    Lighten,
}

impl BlendMode {
    pub fn parse(name: &str) -> Result<Self> {
        Ok(match name {
            "normal" => BlendMode::Normal,
            "multiply" => BlendMode::Multiply,
            "screen" => BlendMode::Screen,
            "overlay" => BlendMode::Overlay,
            "darken" => BlendMode::Darken,
            "lighten" => BlendMode::Lighten,
            other => return Err(DriverError::Input(format!("unknown blend mode: {other}"))),
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            BlendMode::Normal => "normal",
            BlendMode::Multiply => "multiply",
            BlendMode::Screen => "screen",
            BlendMode::Overlay => "overlay",
            BlendMode::Darken => "darken",
            BlendMode::Lighten => "lighten",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Transform {
    pub x: KeyframeTrack,
    pub y: KeyframeTrack,
    pub rotation_deg: KeyframeTrack,
    pub scale: KeyframeTrack,
}

impl Transform {
    pub fn identity() -> Result<Self> {
        Ok(Self {
            x: KeyframeTrack::constant(0.0)?,
            y: KeyframeTrack::constant(0.0)?,
            rotation_deg: KeyframeTrack::constant(0.0)?,
            scale: KeyframeTrack::constant(1.0)?,
        })
    }

    fn last_frame(&self) -> u64 {
        [
            self.x.last_frame(),
            self.y.last_frame(),
            self.rotation_deg.last_frame(),
            self.scale.last_frame(),
        ]
        .into_iter()
        .max()
        .unwrap_or(0)
    }
}

/// A declared animatable property of an effect. For shader effects
/// this is the whole representation: name + track. No shader source
/// exists here.
#[derive(Debug, Clone, PartialEq)]
pub struct EffectProperty {
    pub name: String,
    pub track: KeyframeTrack,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EffectKind {
    Vector,
    Raster,
    /// User-defined shader effect, declaration only — never executed.
    ShaderDeclaration,
}

/// Known effect names (plan data). Unknown name → `Input`; a known
/// effect is still never executed here → `Unsupported` at execution
/// time.
const KNOWN_EFFECTS: &[&str] = &[
    "blur",
    "drop-shadow",
    "glow",
    "opacity",
    "colorize",
    "distort",
    "motion-blur",
    "mask",
];

#[derive(Debug, Clone, PartialEq)]
pub struct EffectPlan {
    pub name: String,
    pub kind: EffectKind,
    pub properties: Vec<EffectProperty>,
}

impl EffectPlan {
    pub fn builtin(name: &str, kind: EffectKind, properties: Vec<EffectProperty>) -> Result<Self> {
        if kind == EffectKind::ShaderDeclaration {
            return Err(DriverError::Input(
                "use shader_declaration() for shader effects".to_string(),
            ));
        }
        if !KNOWN_EFFECTS.contains(&name) {
            return Err(DriverError::Input(format!("unknown effect name: {name}")));
        }
        Self::validate_properties(&properties)?;
        Ok(Self {
            name: name.to_string(),
            kind,
            properties,
        })
    }

    /// Declare a custom shader effect. Only the declaration is kept;
    /// there is deliberately no field that could hold GLSL source.
    pub fn shader_declaration(name: &str, properties: Vec<EffectProperty>) -> Result<Self> {
        if name.trim().is_empty() {
            return Err(DriverError::Input(
                "shader effect declaration needs a name".to_string(),
            ));
        }
        Self::validate_properties(&properties)?;
        Ok(Self {
            name: name.to_string(),
            kind: EffectKind::ShaderDeclaration,
            properties,
        })
    }

    fn validate_properties(properties: &[EffectProperty]) -> Result<()> {
        for (i, p) in properties.iter().enumerate() {
            if p.name.trim().is_empty() {
                return Err(DriverError::Input(
                    "effect property needs a name".to_string(),
                ));
            }
            if properties[..i].iter().any(|q| q.name == p.name) {
                return Err(DriverError::Input(format!(
                    "duplicate effect property: {}",
                    p.name
                )));
            }
        }
        Ok(())
    }

    /// Property values at a frame — pure function of frame, plan
    /// data only.
    pub fn property_values_at(&self, frame: u64) -> Vec<(String, f64)> {
        self.properties
            .iter()
            .map(|p| (p.name.clone(), p.track.value_at(frame)))
            .collect()
    }

    /// Execution is always refused. For a shader declaration this is
    /// the GLSL refusal: the declaration is data, never code to run.
    pub fn execute(&self) -> Result<()> {
        match self.kind {
            EffectKind::ShaderDeclaration => Err(DriverError::Unsupported(format!(
                "shader effect '{}' is a declaration only; GLSL execution is refused (Lane A never runs untrusted shaders)",
                self.name
            ))),
            _ => Err(DriverError::Unsupported(format!(
                "effect '{}' execution is not implemented (plan only)",
                self.name
            ))),
        }
    }
}

pub const MAX_GROUP_DEPTH: usize = 8;

#[derive(Debug, Clone, PartialEq)]
pub struct Layer {
    pub name: String,
    pub kind: LayerKind,
    pub transform: Transform,
    pub opacity: KeyframeTrack,
    pub blend: BlendMode,
    pub effects: Vec<EffectPlan>,
    /// Only meaningful for `Group` layers.
    pub children: Vec<Layer>,
    /// Caller-supplied media reference for image/audio/video layers.
    pub media: Option<String>,
}

impl Layer {
    pub fn new(name: &str, kind: LayerKind) -> Result<Self> {
        if name.trim().is_empty() {
            return Err(DriverError::Input("layer needs a name".to_string()));
        }
        Ok(Self {
            name: name.to_string(),
            kind,
            transform: Transform::identity()?,
            opacity: KeyframeTrack::constant(1.0)?,
            blend: BlendMode::Normal,
            effects: Vec::new(),
            children: Vec::new(),
            media: None,
        })
    }

    fn validate(&self, depth: usize, ancestors: &mut Vec<String>) -> Result<()> {
        if depth > MAX_GROUP_DEPTH {
            return Err(DriverError::Input(format!(
                "group nesting depth exceeds {MAX_GROUP_DEPTH}"
            )));
        }
        if ancestors.iter().any(|n| n == &self.name) {
            return Err(DriverError::Input(format!(
                "group cycle: layer '{}' contains itself",
                self.name
            )));
        }
        for k in self.opacity.keys() {
            if !(0.0..=1.0).contains(&k.value) {
                return Err(DriverError::Input(format!(
                    "opacity of layer '{}' must be within 0.0..=1.0",
                    self.name
                )));
            }
        }
        if self.kind != LayerKind::Group && !self.children.is_empty() {
            return Err(DriverError::Input(format!(
                "only group layers may have children ('{}')",
                self.name
            )));
        }
        if self.kind.timing_only() && self.media.is_none() {
            return Err(DriverError::Input(format!(
                "timing-only layer '{}' needs a caller-supplied media reference",
                self.name
            )));
        }
        ancestors.push(self.name.clone());
        for child in &self.children {
            child.validate(depth + 1, ancestors)?;
        }
        ancestors.pop();
        Ok(())
    }

    fn last_keyframe(&self) -> u64 {
        let mut last = self.transform.last_frame().max(self.opacity.last_frame());
        for e in &self.effects {
            for p in &e.properties {
                last = last.max(p.track.last_frame());
            }
        }
        for c in &self.children {
            last = last.max(c.last_keyframe());
        }
        last
    }

    /// First shader-declaration effect on this layer or its
    /// descendants, if any (for the GLSL-execution refusal).
    pub fn first_shader_declaration(&self) -> Option<&EffectPlan> {
        if let Some(fx) = self
            .effects
            .iter()
            .find(|e| e.kind == EffectKind::ShaderDeclaration)
        {
            return Some(fx);
        }
        self.children
            .iter()
            .find_map(|c| c.first_shader_declaration())
    }
}

/// Resolved layer state at one frame — deterministic plan data.
#[derive(Debug, Clone, PartialEq)]
pub struct LayerState {
    pub name: String,
    pub kind: LayerKind,
    pub depth: usize,
    pub x: f64,
    pub y: f64,
    pub rotation_deg: f64,
    pub scale: f64,
    pub opacity: f64,
    pub blend: BlendMode,
    pub timing_only: bool,
    pub effect_names: Vec<String>,
}

fn collect_state(
    layer: &Layer,
    frame: u64,
    depth: usize,
    parent_opacity: f64,
    out: &mut Vec<LayerState>,
) {
    let opacity = parent_opacity * layer.opacity.value_at(frame);
    out.push(LayerState {
        name: layer.name.clone(),
        kind: layer.kind,
        depth,
        x: layer.transform.x.value_at(frame),
        y: layer.transform.y.value_at(frame),
        rotation_deg: layer.transform.rotation_deg.value_at(frame),
        scale: layer.transform.scale.value_at(frame),
        opacity,
        blend: layer.blend,
        timing_only: layer.kind.timing_only(),
        effect_names: layer.effects.iter().map(|e| e.name.clone()).collect(),
    });
    for child in &layer.children {
        collect_state(child, frame, depth + 1, opacity, out);
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct EnveScene {
    pub name: String,
    pub duration_ms: u64,
    pub layers: Vec<Layer>,
}

impl EnveScene {
    pub fn new(name: &str, duration_ms: u64, layers: Vec<Layer>) -> Result<Self> {
        if name.trim().is_empty() {
            return Err(DriverError::Input("scene needs a name".to_string()));
        }
        if duration_ms == 0 {
            return Err(DriverError::Input("scene duration must be > 0".to_string()));
        }
        Ok(Self {
            name: name.to_string(),
            duration_ms,
            layers,
        })
    }

    /// Scene length in frames: declared duration, or the last
    /// keyframe if that is later (spec rule).
    pub fn duration_frames(&self, fps: u32) -> u64 {
        let declared = self.duration_ms * fps as u64 / 1000;
        let last_key = self
            .layers
            .iter()
            .map(|l| l.last_keyframe())
            .max()
            .unwrap_or(0);
        declared.max(last_key)
    }

    fn validate(&self, fps: u32) -> Result<()> {
        // Frame-boundary rule: ms × fps % 1000 == 0.
        if self.duration_ms * fps as u64 % 1000 != 0 {
            return Err(DriverError::Input(format!(
                "scene '{}' duration {} ms is not on a frame boundary at {fps} fps",
                self.name, self.duration_ms
            )));
        }
        let mut names: Vec<&str> = Vec::new();
        for layer in &self.layers {
            if names.contains(&layer.name.as_str()) {
                return Err(DriverError::Input(format!(
                    "duplicate layer name '{}' in scene '{}'",
                    layer.name, self.name
                )));
            }
            names.push(&layer.name);
            layer.validate(0, &mut Vec::new())?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct EnveProject {
    pub fps: u32,
    pub scenes: Vec<EnveScene>,
}

impl EnveProject {
    pub fn new(fps: u32, scenes: Vec<EnveScene>) -> Result<Self> {
        if !(1..=120).contains(&fps) {
            return Err(DriverError::Input("fps must be within 1..=120".to_string()));
        }
        if scenes.is_empty() {
            return Err(DriverError::Input(
                "project needs at least one scene".to_string(),
            ));
        }
        let project = Self { fps, scenes };
        project.validate()?;
        Ok(project)
    }

    pub fn validate(&self) -> Result<()> {
        let mut names: Vec<&str> = Vec::new();
        for scene in &self.scenes {
            if names.contains(&scene.name.as_str()) {
                return Err(DriverError::Input(format!(
                    "duplicate scene name: {}",
                    scene.name
                )));
            }
            names.push(&scene.name);
            scene.validate(self.fps)?;
        }
        Ok(())
    }

    pub fn total_duration_ms(&self) -> u64 {
        self.scenes.iter().map(|s| s.duration_ms).sum()
    }

    /// Flattened layer states of one scene at one frame. Pure
    /// function of frame; blending/effects are recorded, never
    /// composited here.
    pub fn frame_state(&self, scene_index: usize, frame: u64) -> Result<Vec<LayerState>> {
        let scene = self
            .scenes
            .get(scene_index)
            .ok_or_else(|| DriverError::Input(format!("no scene at index {scene_index}")))?;
        let mut out = Vec::new();
        for layer in &scene.layers {
            collect_state(layer, frame, 0, 1.0, &mut out);
        }
        Ok(out)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::super::keyframes::{Ease, Keyframe};
    use super::*;

    fn track(keys: &[(u64, f64, Ease)]) -> KeyframeTrack {
        KeyframeTrack::new(
            keys.iter()
                .map(|&(f, v, e)| Keyframe::new(f, v, e))
                .collect(),
        )
        .unwrap()
    }

    pub(crate) fn demo_project() -> EnveProject {
        let mut hero = Layer::new("hero", LayerKind::Vector).unwrap();
        hero.transform.x = track(&[(0, 0.0, Ease::EaseOut), (24, 100.0, Ease::Hold)]);
        hero.opacity = track(&[(0, 0.0, Ease::Linear), (12, 1.0, Ease::Hold)]);
        hero.effects.push(
            EffectPlan::shader_declaration(
                "my-glow",
                vec![EffectProperty {
                    name: "radius".into(),
                    track: track(&[(0, 2.0, Ease::Linear), (24, 8.0, Ease::Hold)]),
                }],
            )
            .unwrap(),
        );
        let mut group = Layer::new("group", LayerKind::Group).unwrap();
        group
            .children
            .push(Layer::new("caption", LayerKind::Text).unwrap());
        let scene1 = EnveScene::new("intro", 1000, vec![hero, group]).unwrap();
        let mut voice = Layer::new("voice", LayerKind::Audio).unwrap();
        voice.media = Some("voice.wav".into());
        let scene2 = EnveScene::new("outro", 500, vec![voice]).unwrap();
        EnveProject::new(24, vec![scene1, scene2]).unwrap()
    }

    #[test]
    fn unknown_kind_and_blend_are_input() {
        assert_eq!(
            LayerKind::parse("hologram").unwrap_err().mcp_kind(),
            "input"
        );
        assert_eq!(LayerKind::parse("vector").unwrap(), LayerKind::Vector);
        assert_eq!(BlendMode::parse("vivid").unwrap_err().mcp_kind(), "input");
        assert_eq!(BlendMode::parse("multiply").unwrap(), BlendMode::Multiply);
    }

    #[test]
    fn shader_declaration_is_data_never_executed() {
        let fx = EffectPlan::shader_declaration(
            "my-glow",
            vec![EffectProperty {
                name: "radius".into(),
                track: track(&[(0, 2.0, Ease::Linear), (24, 8.0, Ease::Hold)]),
            }],
        )
        .unwrap();
        assert_eq!(fx.property_values_at(12), vec![("radius".to_string(), 5.0)]);
        let err = fx.execute().unwrap_err();
        assert_eq!(err.mcp_kind(), "unsupported");
        assert!(err.message().contains("GLSL execution is refused"));
        assert!(EffectPlan::shader_declaration("  ", vec![]).is_err());
    }

    #[test]
    fn unknown_effect_input_known_effect_unsupported_to_run() {
        assert_eq!(
            EffectPlan::builtin("teleport", EffectKind::Raster, vec![])
                .unwrap_err()
                .mcp_kind(),
            "input"
        );
        let blur = EffectPlan::builtin("blur", EffectKind::Raster, vec![]).unwrap();
        assert_eq!(blur.execute().unwrap_err().mcp_kind(), "unsupported");
    }

    #[test]
    fn frame_state_is_pure_and_flattens_groups() {
        let p = demo_project();
        let a = p.frame_state(0, 12).unwrap();
        let b = p.frame_state(0, 12).unwrap();
        assert_eq!(a, b);
        assert_eq!(a.len(), 3);
        assert_eq!(a[0].name, "hero");
        assert_eq!(a[0].x, 75.0);
        assert_eq!(a[0].opacity, 1.0);
        assert_eq!(a[0].effect_names, vec!["my-glow".to_string()]);
        assert_eq!(a[2].name, "caption");
        assert_eq!(a[2].depth, 1);
        assert!(p.frame_state(9, 0).is_err());
    }

    #[test]
    fn multi_scene_total_and_timing_only() {
        let p = demo_project();
        assert_eq!(p.total_duration_ms(), 1500);
        let outro = p.frame_state(1, 0).unwrap();
        assert!(outro[0].timing_only);
        assert_eq!(p.scenes[0].duration_frames(24), 24);
    }

    #[test]
    fn fps_and_frame_boundary_validation() {
        assert!(EnveProject::new(0, vec![EnveScene::new("s", 1000, vec![]).unwrap()]).is_err());
        assert!(EnveProject::new(121, vec![EnveScene::new("s", 1000, vec![]).unwrap()]).is_err());
        // 1001 ms at 24 fps is not on a frame boundary.
        let bad = EnveProject::new(24, vec![EnveScene::new("s", 1001, vec![]).unwrap()]);
        assert_eq!(bad.unwrap_err().mcp_kind(), "input");
        assert!(EnveScene::new("s", 0, vec![]).is_err());
    }

    #[test]
    fn group_depth_cap_and_cycle_refusal() {
        let mut layer = Layer::new("leaf", LayerKind::Vector).unwrap();
        for i in 0..(MAX_GROUP_DEPTH + 2) {
            let mut g = Layer::new(&format!("g{i}"), LayerKind::Group).unwrap();
            g.children.push(layer);
            layer = g;
        }
        let scene = EnveScene::new("s", 1000, vec![layer]).unwrap();
        assert_eq!(
            EnveProject::new(24, vec![scene]).unwrap_err().mcp_kind(),
            "input"
        );

        let mut inner = Layer::new("same", LayerKind::Group).unwrap();
        inner
            .children
            .push(Layer::new("same", LayerKind::Vector).unwrap());
        let scene = EnveScene::new("s", 1000, vec![inner]).unwrap();
        assert!(EnveProject::new(24, vec![scene]).is_err());
    }

    #[test]
    fn layer_validation_rules() {
        // Non-group with children.
        let mut bad = Layer::new("v", LayerKind::Vector).unwrap();
        bad.children.push(Layer::new("c", LayerKind::Text).unwrap());
        let scene = EnveScene::new("s", 1000, vec![bad]).unwrap();
        assert!(EnveProject::new(24, vec![scene]).is_err());
        // Opacity out of range.
        let mut bad = Layer::new("v", LayerKind::Vector).unwrap();
        bad.opacity = KeyframeTrack::constant(1.5).unwrap();
        let scene = EnveScene::new("s", 1000, vec![bad]).unwrap();
        assert!(EnveProject::new(24, vec![scene]).is_err());
        // Timing-only layer without media.
        let bad = Layer::new("a", LayerKind::Audio).unwrap();
        let scene = EnveScene::new("s", 1000, vec![bad]).unwrap();
        assert!(EnveProject::new(24, vec![scene]).is_err());
        // Duplicate layer names in a scene.
        let scene = EnveScene::new(
            "s",
            1000,
            vec![
                Layer::new("x", LayerKind::Vector).unwrap(),
                Layer::new("x", LayerKind::Text).unwrap(),
            ],
        )
        .unwrap();
        assert!(EnveProject::new(24, vec![scene]).is_err());
    }
}
