//! Project state machine: CanvasSet -> LayersAdded -> Posed ->
//! Reviewed -> ExportPlanned -> Delivered (plus Cancelled). The
//! canvas holds an ordered layer stack (bottom -> top, ~45 layer
//! kinds as data) and named keyframe poses; `frame_state(frame)`
//! evaluates the full stack plus skeleton pose at a frame — a
//! pure, deterministic function of frame (the Lane A `seek(t)`
//! contract). Rendering, `.sif`/`.sifz` import, and transcription
//! are honestly refused (`Unsupported`).
//!
//! Rust-form workflow shape only — NOT a port of Synfig Studio's
//! code (Synfig is GPL-3.0, reference only; no Synfig code, format
//! parser, asset, or documentation text is used here). This is
//! not a clone and not an importer.
//!
//! DEDUP at merge: the work dir's `SynfigError` / `ErrorKind` and
//! its local review counter are dropped; the crate's single
//! `driver_common::DriverError` is used, and the review gate is
//! the crate's shared `rust_form::ReviewGate` (bar 8, max 3
//! rounds). The work dir's observable semantics are preserved on
//! top of the shared gate and are documented here:
//! - a score of 0 is recorded as axis 1 (round-9 precedent — the
//!   shared gate scores axes 1..=10; 0 is still below bar 8, so
//!   pass/fail is unchanged);
//! - a score above 10 is `Input` and consumes no round (checked
//!   before the gate, as the work dir did);
//! - the 3rd failed round moves the project to `Cancelled` and
//!   returns `DriverError::Cancelled`;
//! - any further call on a cancelled project is `Cancelled`.
//! `review_rounds` stays a public field, synced to the gate
//! (shotcut precedent, round 9). `DriverError::Cancelled` is a
//! unit variant, so the cancelled message is not preserved
//! (motion-design precedent). `SynfigProject` drops `PartialEq`
//! because the shared `ReviewGate` does not implement it.

use std::collections::HashSet;

use super::export::{ExportPlan, ExportTarget};
use super::param::Param;
use super::skeleton::Skeleton;
use super::{MAX_REVIEW_ROUNDS, REVIEW_BAR};
use crate::driver_common::DriverError;
use crate::rust_form::{AxisScore, Result, ReviewGate};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Canvas {
    pub width_px: u32,
    pub height_px: u32,
    pub fps: u32,
    pub duration_frames: u32,
}
impl Canvas {
    pub fn new(width_px: u32, height_px: u32, fps: u32, duration_frames: u32) -> Result<Self> {
        let c = Self {
            width_px,
            height_px,
            fps,
            duration_frames,
        };
        c.validate()?;
        Ok(c)
    }
    pub fn validate(&self) -> Result<()> {
        if self.width_px == 0 || self.height_px == 0 {
            return Err(DriverError::Input(
                "canvas width and height must be > 0".to_string(),
            ));
        }
        if !(1..=120).contains(&self.fps) {
            return Err(DriverError::Input(format!(
                "fps {} outside 1..=120",
                self.fps
            )));
        }
        if self.duration_frames == 0 {
            return Err(DriverError::Input(
                "duration_frames must be >= 1".to_string(),
            ));
        }
        Ok(())
    }
    pub fn duration_ms(&self) -> u64 {
        (self.duration_frames as u64 * 1000) / self.fps as u64
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayerKind {
    // Geometry
    Circle,
    SimpleCircle,
    Rectangle,
    Star,
    Polygon,
    Region,
    Outline,
    AdvancedOutline,
    Text,
    Plant,
    Spiral,
    Checkerboard,
    SolidColor,
    // Gradients / fills
    LinearGradient,
    RadialGradient,
    ConicalGradient,
    CurveGradient,
    NoiseGradient,
    SpiralGradient,
    Shade,
    Bevel,
    // Transform / distort (plan data only; render refused)
    Translate,
    Rotate,
    Scale,
    Stretch,
    Spherize,
    Twirl,
    Warp,
    CurveWarp,
    NoiseDistort,
    LumaKey,
    // Blur / motion (plan data only; render refused)
    Blur,
    RadialBlur,
    MotionBlur,
    SuperSample,
    Stroboscope,
    // Structure
    Group,
    SwitchGroup,
    Duplicate,
    TimeLoop,
    SkeletonLayer,
    SkeletonDeformation,
    Sound,
    Mandelbrot,
    Metaballs,
    XorPattern,
}
impl LayerKind {
    pub fn label(self) -> &'static str {
        use LayerKind::*;
        match self {
            Circle => "circle",
            SimpleCircle => "simple_circle",
            Rectangle => "rectangle",
            Star => "star",
            Polygon => "polygon",
            Region => "region",
            Outline => "outline",
            AdvancedOutline => "advanced_outline",
            Text => "text",
            Plant => "plant",
            Spiral => "spiral",
            Checkerboard => "checkerboard",
            SolidColor => "solid_color",
            LinearGradient => "linear_gradient",
            RadialGradient => "radial_gradient",
            ConicalGradient => "conical_gradient",
            CurveGradient => "curve_gradient",
            NoiseGradient => "noise_gradient",
            SpiralGradient => "spiral_gradient",
            Shade => "shade",
            Bevel => "bevel",
            Translate => "translate",
            Rotate => "rotate",
            Scale => "scale",
            Stretch => "stretch",
            Spherize => "spherize",
            Twirl => "twirl",
            Warp => "warp",
            CurveWarp => "curve_warp",
            NoiseDistort => "noise_distort",
            LumaKey => "luma_key",
            Blur => "blur",
            RadialBlur => "radial_blur",
            MotionBlur => "motion_blur",
            SuperSample => "super_sample",
            Stroboscope => "stroboscope",
            Group => "group",
            SwitchGroup => "switch_group",
            Duplicate => "duplicate",
            TimeLoop => "time_loop",
            SkeletonLayer => "skeleton",
            SkeletonDeformation => "skeleton_deformation",
            Sound => "sound",
            Mandelbrot => "mandelbrot",
            Metaballs => "metaballs",
            XorPattern => "xor_pattern",
        }
    }

    pub fn from_label(label: &str) -> Result<Self> {
        use LayerKind::*;
        Ok(match label {
            "circle" => Circle,
            "simple_circle" => SimpleCircle,
            "rectangle" => Rectangle,
            "star" => Star,
            "polygon" => Polygon,
            "region" => Region,
            "outline" => Outline,
            "advanced_outline" => AdvancedOutline,
            "text" => Text,
            "plant" => Plant,
            "spiral" => Spiral,
            "checkerboard" => Checkerboard,
            "solid_color" => SolidColor,
            "linear_gradient" => LinearGradient,
            "radial_gradient" => RadialGradient,
            "conical_gradient" => ConicalGradient,
            "curve_gradient" => CurveGradient,
            "noise_gradient" => NoiseGradient,
            "spiral_gradient" => SpiralGradient,
            "shade" => Shade,
            "bevel" => Bevel,
            "translate" => Translate,
            "rotate" => Rotate,
            "scale" => Scale,
            "stretch" => Stretch,
            "spherize" => Spherize,
            "twirl" => Twirl,
            "warp" => Warp,
            "curve_warp" => CurveWarp,
            "noise_distort" => NoiseDistort,
            "luma_key" => LumaKey,
            "blur" => Blur,
            "radial_blur" => RadialBlur,
            "motion_blur" => MotionBlur,
            "super_sample" => SuperSample,
            "stroboscope" => Stroboscope,
            "group" => Group,
            "switch_group" => SwitchGroup,
            "duplicate" => Duplicate,
            "time_loop" => TimeLoop,
            "skeleton" => SkeletonLayer,
            "skeleton_deformation" => SkeletonDeformation,
            "sound" => Sound,
            "mandelbrot" => Mandelbrot,
            "metaballs" => Metaballs,
            "xor_pattern" => XorPattern,
            other => {
                return Err(DriverError::Input(format!(
                    "unknown layer kind {other:?} (see LayerKind::label for the ~45 kinds as data)"
                )));
            }
        })
    }

    fn is_container(self) -> bool {
        matches!(self, Self::Group | Self::SwitchGroup)
    }
}

pub const MAX_GROUP_DEPTH: usize = 8;

#[derive(Debug, Clone, PartialEq)]
pub struct Layer {
    pub kind: LayerKind,
    pub name: String,
    pub visible: bool,
    pub opacity: Param,
    pub params: Vec<Param>,
    pub children: Vec<Layer>,
    /// SwitchGroup only: active child index as a pure function of frame.
    pub active_child: Option<Param>,
    /// TimeLoop only: repeated `[start, end)` segment.
    pub time_loop: Option<(u32, u32)>,
}
impl Layer {
    pub fn new(kind: LayerKind, name: impl Into<String>) -> Self {
        Self {
            kind,
            name: name.into(),
            visible: true,
            opacity: Param::static_value("opacity", 1.0),
            params: Vec::new(),
            children: Vec::new(),
            active_child: None,
            time_loop: None,
        }
    }
    pub fn with_opacity(mut self, opacity: Param) -> Self {
        self.opacity = opacity;
        self
    }
    pub fn with_param(mut self, param: Param) -> Self {
        self.params.push(param);
        self
    }
    pub fn with_children(mut self, children: Vec<Layer>) -> Self {
        self.children = children;
        self
    }
    pub fn with_active_child(mut self, active: Param) -> Self {
        self.active_child = Some(active);
        self
    }
    pub fn with_time_loop(mut self, start: u32, end: u32) -> Self {
        self.time_loop = Some((start, end));
        self
    }

    pub fn validate(&self, duration_frames: u32) -> Result<()> {
        self.validate_at(duration_frames, 0, &mut Vec::new())
    }

    fn validate_at(&self, duration: u32, depth: usize, path: &mut Vec<String>) -> Result<()> {
        if self.name.trim().is_empty() {
            return Err(DriverError::Input(
                "layer name must not be empty".to_string(),
            ));
        }
        if path.iter().any(|n| n == &self.name) {
            return Err(DriverError::Input(format!(
                "layer group cycle through '{}'",
                self.name
            )));
        }
        if depth > MAX_GROUP_DEPTH {
            return Err(DriverError::Input(format!(
                "group nesting depth exceeds {MAX_GROUP_DEPTH}"
            )));
        }
        self.opacity.validate(duration)?;
        // Opacity range is validated, never silently clamped.
        let check_opacity = |v: f64| -> Result<()> {
            if !(0.0..=1.0).contains(&v) {
                return Err(DriverError::Input(format!(
                    "layer '{}' opacity {v} outside 0.0..=1.0",
                    self.name
                )));
            }
            Ok(())
        };
        check_opacity(self.opacity.default)?;
        for w in &self.opacity.waypoints {
            check_opacity(w.value)?;
        }
        let mut names = HashSet::new();
        for p in &self.params {
            if !names.insert(p.name.clone()) {
                return Err(DriverError::Input(format!(
                    "layer '{}' duplicate parameter '{}'",
                    self.name, p.name
                )));
            }
            p.validate(duration)?;
        }
        if !self.kind.is_container() && !self.children.is_empty() {
            return Err(DriverError::Input(format!(
                "layer '{}' ({}) may not have children",
                self.name,
                self.kind.label()
            )));
        }
        match self.kind {
            LayerKind::SwitchGroup => {
                if self.children.is_empty() {
                    return Err(DriverError::Input(format!(
                        "switch group '{}' needs at least one child",
                        self.name
                    )));
                }
                let active = self.active_child.as_ref().ok_or_else(|| {
                    DriverError::Input(format!(
                        "switch group '{}' needs an active_child parameter",
                        self.name
                    ))
                })?;
                active.validate(duration)?;
                let check_idx = |v: f64| -> Result<()> {
                    if v.fract() != 0.0 || v < 0.0 || v as usize >= self.children.len() {
                        return Err(DriverError::Input(format!(
                            "switch group '{}' active index {v} outside 0..{}",
                            self.name,
                            self.children.len()
                        )));
                    }
                    Ok(())
                };
                check_idx(active.default)?;
                for w in &active.waypoints {
                    check_idx(w.value)?;
                }
            }
            LayerKind::TimeLoop => {
                let (start, end) = self.time_loop.ok_or_else(|| {
                    DriverError::Input(format!(
                        "time loop '{}' needs a [start, end) segment",
                        self.name
                    ))
                })?;
                if start >= end || end > duration {
                    return Err(DriverError::Input(format!(
                        "time loop '{}' segment [{start}, {end}) must be inside 0..{duration}",
                        self.name
                    )));
                }
            }
            _ => {
                if self.active_child.is_some() {
                    return Err(DriverError::Input(format!(
                        "layer '{}' active_child is switch-group only",
                        self.name
                    )));
                }
                if self.time_loop.is_some() {
                    return Err(DriverError::Input(format!(
                        "layer '{}' time_loop segment is time-loop only",
                        self.name
                    )));
                }
            }
        }
        path.push(self.name.clone());
        for child in &self.children {
            child.validate_at(duration, depth + 1, path)?;
        }
        path.pop();
        Ok(())
    }

    /// Frame actually sampled inside a TimeLoop layer.
    pub fn looped_frame(&self, frame: u32) -> u32 {
        match self.time_loop {
            Some((start, end)) if frame >= start => start + (frame - start) % (end - start),
            _ => frame,
        }
    }

    fn state_at(&self, frame: u32, out: &mut Vec<LayerState>) {
        let f = self.looped_frame(frame);
        out.push(LayerState {
            name: self.name.clone(),
            kind: self.kind,
            visible: self.visible,
            opacity: self.opacity.value_at(f),
            params: self
                .params
                .iter()
                .map(|p| (p.name.clone(), p.value_at(f)))
                .collect(),
        });
        match self.kind {
            LayerKind::SwitchGroup => {
                // Exactly one child is shown: the active index at frame.
                if let Some(active) = &self.active_child {
                    let idx = active.value_at(f).round() as usize;
                    if let Some(child) = self.children.get(idx) {
                        child.state_at(f, out);
                    }
                }
            }
            LayerKind::Group => {
                for child in &self.children {
                    child.state_at(f, out);
                }
            }
            _ => {}
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct LayerState {
    pub name: String,
    pub kind: LayerKind,
    pub visible: bool,
    pub opacity: f64,
    pub params: Vec<(String, f64)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Keyframe {
    pub frame: u32,
    pub length_frames: u32,
    pub description: String,
}
impl Keyframe {
    pub fn new(frame: u32, length_frames: u32, description: impl Into<String>) -> Self {
        Self {
            frame,
            length_frames,
            description: description.into(),
        }
    }
    fn end(&self) -> u32 {
        self.frame.saturating_add(self.length_frames)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectState {
    Empty,
    CanvasSet,
    LayersAdded,
    Posed,
    Reviewed,
    ExportPlanned,
    Delivered,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FrameState {
    pub frame: u32,
    pub layers: Vec<LayerState>,
    pub pose: Vec<(String, f64)>,
}

#[derive(Debug, Clone)]
pub struct SynfigProject {
    pub canvas: Canvas,
    pub layers: Vec<Layer>, // bottom -> top
    pub keyframes: Vec<Keyframe>,
    pub skeleton: Option<Skeleton>,
    pub state: ProjectState,
    /// Review rounds used, kept in sync with `gate.rounds_used`.
    pub review_rounds: u8,
    /// Shared review gate (bar 8, max 3 rounds).
    pub gate: ReviewGate,
}

impl SynfigProject {
    pub fn new(canvas: Canvas) -> Result<Self> {
        canvas.validate()?;
        Ok(Self {
            canvas,
            layers: Vec::new(),
            keyframes: Vec::new(),
            skeleton: None,
            state: ProjectState::CanvasSet,
            review_rounds: 0,
            gate: ReviewGate::new(REVIEW_BAR, MAX_REVIEW_ROUNDS)?,
        })
    }

    fn ensure_not_terminal(&self) -> Result<()> {
        match self.state {
            ProjectState::Cancelled => Err(DriverError::Cancelled),
            ProjectState::Delivered => {
                Err(DriverError::Input("project already delivered".to_string()))
            }
            _ => Ok(()),
        }
    }

    pub fn add_layer(&mut self, layer: Layer) -> Result<()> {
        self.ensure_not_terminal()?;
        layer.validate(self.canvas.duration_frames)?;
        self.layers.push(layer);
        if self.state == ProjectState::CanvasSet {
            self.state = ProjectState::LayersAdded;
        }
        Ok(())
    }

    pub fn set_skeleton(&mut self, skeleton: Skeleton) -> Result<()> {
        self.ensure_not_terminal()?;
        skeleton.validate(self.canvas.duration_frames)?;
        self.skeleton = Some(skeleton);
        Ok(())
    }

    fn validate_keyframes(keyframes: &[Keyframe], duration: u32) -> Result<()> {
        let mut prev: Option<&Keyframe> = None;
        for k in keyframes {
            if k.length_frames == 0 {
                return Err(DriverError::Input(format!(
                    "keyframe '{}' length_frames must be >= 1",
                    k.description
                )));
            }
            if k.frame >= duration || k.end() > duration {
                return Err(DriverError::Input(format!(
                    "keyframe '{}' [{}, {}) outside 0..{duration}",
                    k.description,
                    k.frame,
                    k.end()
                )));
            }
            if let Some(p) = prev {
                if k.frame == p.frame {
                    return Err(DriverError::Input(format!(
                        "duplicate keyframe frame {}",
                        k.frame
                    )));
                }
                if k.frame < p.frame {
                    return Err(DriverError::Input(
                        "keyframes must be sorted by frame".to_string(),
                    ));
                }
                if k.frame < p.end() {
                    return Err(DriverError::Input(format!(
                        "keyframe '{}' overlaps previous keyframe '{}'",
                        k.description, p.description
                    )));
                }
            }
            prev = Some(k);
        }
        Ok(())
    }

    pub fn add_keyframe(&mut self, keyframe: Keyframe) -> Result<()> {
        self.ensure_not_terminal()?;
        let mut next = self.keyframes.clone();
        next.push(keyframe);
        next.sort_by_key(|k| k.frame);
        Self::validate_keyframes(&next, self.canvas.duration_frames)?;
        self.keyframes = next;
        Ok(())
    }

    /// Pose reuse rule: duplicate a named pose to another frame.
    /// Copies the pose record, never a transition.
    pub fn duplicate_keyframe(&mut self, from_frame: u32, to_frame: u32) -> Result<()> {
        let src = self
            .keyframes
            .iter()
            .find(|k| k.frame == from_frame)
            .cloned()
            .ok_or_else(|| DriverError::Input(format!("no keyframe at frame {from_frame}")))?;
        self.add_keyframe(Keyframe::new(to_frame, src.length_frames, src.description))
    }

    pub fn validate(&self) -> Result<()> {
        self.canvas.validate()?;
        for layer in &self.layers {
            layer.validate(self.canvas.duration_frames)?;
        }
        Self::validate_keyframes(&self.keyframes, self.canvas.duration_frames)?;
        if let Some(s) = &self.skeleton {
            s.validate(self.canvas.duration_frames)?;
        }
        Ok(())
    }

    /// LayersAdded -> Posed. Requires >= 1 layer and >= 1 keyframe.
    /// Static parameters (no waypoints) are allowed and stay static.
    pub fn pose(&mut self) -> Result<()> {
        self.ensure_not_terminal()?;
        if self.layers.is_empty() {
            return Err(DriverError::Input(
                "pose requires at least one layer".to_string(),
            ));
        }
        if self.keyframes.is_empty() {
            return Err(DriverError::Input(
                "pose requires at least one keyframe".to_string(),
            ));
        }
        self.validate()?;
        self.state = ProjectState::Posed;
        Ok(())
    }

    /// Shared review gate: bar 8/10, max 3 rounds; the 3rd failed
    /// round cancels the project (see the module doc for how the
    /// work dir's semantics map onto the shared gate).
    pub fn review(&mut self, score: u32) -> Result<()> {
        self.ensure_not_terminal()?;
        if self.state != ProjectState::Posed {
            return Err(DriverError::Input(
                "review requires Posed state".to_string(),
            ));
        }
        if score > 10 {
            return Err(DriverError::Input(format!(
                "review score {score} outside 0..=10"
            )));
        }
        let passed = match self
            .gate
            .record_round(vec![AxisScore::new("overall", (score as u8).max(1))?])
        {
            Ok(p) => p,
            // The shared gate refuses a round past the cap as
            // Unsupported; here that is a cancellation (see module doc).
            Err(_) => {
                self.state = ProjectState::Cancelled;
                return Err(DriverError::Cancelled);
            }
        };
        self.review_rounds = self.gate.rounds_used;
        if passed {
            self.state = ProjectState::Reviewed;
            return Ok(());
        }
        if self.review_rounds >= MAX_REVIEW_ROUNDS {
            self.state = ProjectState::Cancelled;
            return Err(DriverError::Cancelled);
        }
        Err(DriverError::Input(format!(
            "review score {score}/10 below bar {REVIEW_BAR}/10 (round {} of {MAX_REVIEW_ROUNDS})",
            self.review_rounds
        )))
    }

    pub fn export_plan(&mut self, target: ExportTarget) -> Result<ExportPlan> {
        self.ensure_not_terminal()?;
        if self.state != ProjectState::Reviewed {
            return Err(DriverError::Input(
                "export plan requires Reviewed state".to_string(),
            ));
        }
        self.validate()?;
        self.state = ProjectState::ExportPlanned;
        Ok(ExportPlan {
            target,
            width_px: self.canvas.width_px,
            height_px: self.canvas.height_px,
            fps: self.canvas.fps,
            frame_start: 0,
            frame_end: self.canvas.duration_frames,
            layer_count: self.layers.len(),
            keyframe_count: self.keyframes.len(),
        })
    }

    /// Deliver only against a caller-supplied measured frame count.
    /// Unmeasured delivery is refused, never assumed.
    pub fn deliver(&mut self, measured_frames: Option<u32>) -> Result<()> {
        self.ensure_not_terminal()?;
        if self.state != ProjectState::ExportPlanned {
            return Err(DriverError::Input(
                "deliver requires ExportPlanned state".to_string(),
            ));
        }
        let measured = measured_frames.ok_or_else(|| {
            DriverError::NotMeasured("delivery requires a measured frame count".to_string())
        })?;
        if measured != self.canvas.duration_frames {
            return Err(DriverError::Input(format!(
                "measured {measured} frames, planned {} frames",
                self.canvas.duration_frames
            )));
        }
        self.state = ProjectState::Delivered;
        Ok(())
    }

    /// Full evaluated state at `frame`: pure function of frame,
    /// deterministic — same project + same frame, identical state.
    pub fn frame_state(&self, frame: u32) -> Result<FrameState> {
        if frame >= self.canvas.duration_frames {
            return Err(DriverError::Input(format!(
                "frame {frame} outside 0..{}",
                self.canvas.duration_frames
            )));
        }
        let mut layers = Vec::new();
        for layer in &self.layers {
            layer.state_at(frame, &mut layers);
        }
        Ok(FrameState {
            frame,
            layers,
            pose: self
                .skeleton
                .as_ref()
                .map(|s| s.pose_at(frame))
                .unwrap_or_default(),
        })
    }

    // ---- Honest refusals ----
    pub fn render(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "rendering refused: no vector renderer or bone-deformation engine in Ali Studio; export is a plan only".to_string(),
        ))
    }
    pub fn import_sif(&self, _path: &str) -> Result<()> {
        Err(DriverError::Unsupported(
            ".sif/.sifz import refused: GPL project format, no reader is built".to_string(),
        ))
    }
    pub fn transcribe(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "transcribe refused: no speech model weights".to_string(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rust_form::synfig::param::{Interpolation, Waypoint};
    use crate::rust_form::synfig::skeleton::tests::skeleton;

    fn canvas() -> Canvas {
        Canvas::new(1920, 1080, 24, 48).unwrap()
    }

    fn project() -> SynfigProject {
        let mut p = SynfigProject::new(canvas()).unwrap();
        p.add_layer(
            Layer::new(LayerKind::Circle, "ball").with_param(Param::animated(
                "x",
                0.0,
                vec![
                    Waypoint::new(0, 0.0, Interpolation::Linear),
                    Waypoint::new(24, 100.0, Interpolation::Linear),
                ],
            )),
        )
        .unwrap();
        p.add_keyframe(Keyframe::new(0, 12, "start")).unwrap();
        p.add_keyframe(Keyframe::new(24, 12, "end")).unwrap();
        p
    }

    #[test]
    fn canvas_validation() {
        assert_eq!(
            Canvas::new(0, 1080, 24, 48).unwrap_err().mcp_kind(),
            "input"
        );
        assert_eq!(
            Canvas::new(1920, 1080, 0, 48).unwrap_err().mcp_kind(),
            "input"
        );
        assert_eq!(
            Canvas::new(1920, 1080, 121, 48).unwrap_err().mcp_kind(),
            "input"
        );
        assert_eq!(
            Canvas::new(1920, 1080, 24, 0).unwrap_err().mcp_kind(),
            "input"
        );
        assert_eq!(canvas().duration_ms(), 2000);
    }

    #[test]
    fn opacity_out_of_range_refused_not_clamped() {
        let mut p = SynfigProject::new(canvas()).unwrap();
        let bad = Layer::new(LayerKind::Rectangle, "box")
            .with_opacity(Param::static_value("opacity", 1.5));
        assert_eq!(p.add_layer(bad).unwrap_err().mcp_kind(), "input");
        let bad_wp = Layer::new(LayerKind::Rectangle, "box").with_opacity(Param::animated(
            "opacity",
            1.0,
            vec![Waypoint::new(0, -0.1, Interpolation::Linear)],
        ));
        assert_eq!(p.add_layer(bad_wp).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn keyframe_overlap_and_duplicate_refused() {
        let mut p = SynfigProject::new(canvas()).unwrap();
        p.add_keyframe(Keyframe::new(0, 24, "a")).unwrap();
        assert_eq!(
            p.add_keyframe(Keyframe::new(12, 4, "b"))
                .unwrap_err()
                .mcp_kind(),
            "input"
        );
        assert_eq!(
            p.add_keyframe(Keyframe::new(0, 4, "b"))
                .unwrap_err()
                .mcp_kind(),
            "input"
        );
        assert_eq!(
            p.add_keyframe(Keyframe::new(44, 8, "b"))
                .unwrap_err()
                .mcp_kind(),
            "input"
        );
        assert_eq!(p.keyframes.len(), 1); // failed adds change nothing
    }

    #[test]
    fn duplicate_keyframe_reuses_pose() {
        let mut p = project();
        p.duplicate_keyframe(0, 36).unwrap();
        assert_eq!(p.keyframes.len(), 3);
        assert_eq!(p.keyframes[2].description, "start");
        assert_eq!(p.duplicate_keyframe(7, 40).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn group_depth_and_cycle_refused() {
        let mut layer = Layer::new(LayerKind::Circle, "leaf");
        for i in 0..10 {
            layer = Layer::new(LayerKind::Group, format!("g{i}")).with_children(vec![layer]);
        }
        assert_eq!(layer.validate(48).unwrap_err().mcp_kind(), "input");

        let cyclic = Layer::new(LayerKind::Group, "same")
            .with_children(vec![Layer::new(LayerKind::Group, "same")]);
        assert_eq!(cyclic.validate(48).unwrap_err().mcp_kind(), "input");

        let non_container = Layer::new(LayerKind::Circle, "c")
            .with_children(vec![Layer::new(LayerKind::Star, "s")]);
        assert_eq!(non_container.validate(48).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn switch_group_shows_exactly_one_child() {
        let mut p = SynfigProject::new(canvas()).unwrap();
        p.add_layer(
            Layer::new(LayerKind::SwitchGroup, "mouth")
                .with_children(vec![
                    Layer::new(LayerKind::Circle, "mouth-o"),
                    Layer::new(LayerKind::Rectangle, "mouth-a"),
                ])
                .with_active_child(Param::animated(
                    "active",
                    0.0,
                    vec![
                        Waypoint::new(0, 0.0, Interpolation::Constant),
                        Waypoint::new(24, 1.0, Interpolation::Constant),
                    ],
                )),
        )
        .unwrap();
        p.add_keyframe(Keyframe::new(0, 12, "talk")).unwrap();
        let s0 = p.frame_state(0).unwrap();
        assert!(s0.layers.iter().any(|l| l.name == "mouth-o"));
        assert!(!s0.layers.iter().any(|l| l.name == "mouth-a"));
        let s1 = p.frame_state(30).unwrap();
        assert!(s1.layers.iter().any(|l| l.name == "mouth-a"));
        assert!(!s1.layers.iter().any(|l| l.name == "mouth-o"));

        let bad = Layer::new(LayerKind::SwitchGroup, "m")
            .with_children(vec![Layer::new(LayerKind::Circle, "c")])
            .with_active_child(Param::static_value("active", 5.0));
        assert_eq!(bad.validate(48).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn time_loop_segment_validated_and_wraps() {
        let layer = Layer::new(LayerKind::TimeLoop, "loop").with_time_loop(0, 12);
        layer.validate(48).unwrap();
        assert_eq!(layer.looped_frame(5), 5);
        assert_eq!(layer.looped_frame(12), 0);
        assert_eq!(layer.looped_frame(25), 1);
        let bad = Layer::new(LayerKind::TimeLoop, "loop").with_time_loop(40, 60);
        assert_eq!(bad.validate(48).unwrap_err().mcp_kind(), "input");
        let missing = Layer::new(LayerKind::TimeLoop, "loop");
        assert_eq!(missing.validate(48).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn frame_state_is_deterministic_pure_function() {
        let mut p = project();
        p.set_skeleton(skeleton()).unwrap();
        let a = p.frame_state(12).unwrap();
        let b = p.frame_state(12).unwrap();
        assert_eq!(a, b);
        assert_eq!(a.layers[0].params, vec![("x".to_string(), 50.0)]);
        assert_eq!(a.pose[1], ("arm".to_string(), 45.0));
        assert_eq!(p.frame_state(48).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn state_machine_happy_path() {
        let mut p = project();
        assert_eq!(p.state, ProjectState::LayersAdded);
        p.pose().unwrap();
        assert_eq!(p.state, ProjectState::Posed);
        p.review(9).unwrap();
        assert_eq!(p.state, ProjectState::Reviewed);
        let plan = p.export_plan(ExportTarget::Lottie).unwrap();
        assert_eq!(plan.target.label(), "lottie");
        assert_eq!((plan.frame_start, plan.frame_end), (0, 48));
        assert_eq!(plan.layer_count, 1);
        assert_eq!(p.deliver(None).unwrap_err().mcp_kind(), "not_measured");
        assert_eq!(p.deliver(Some(47)).unwrap_err().mcp_kind(), "input");
        p.deliver(Some(48)).unwrap();
        assert_eq!(p.state, ProjectState::Delivered);
    }

    #[test]
    fn state_machine_order_enforced() {
        let mut p = SynfigProject::new(canvas()).unwrap();
        assert_eq!(p.pose().unwrap_err().mcp_kind(), "input"); // no layers
        p.add_layer(Layer::new(LayerKind::Star, "s")).unwrap();
        assert_eq!(p.pose().unwrap_err().mcp_kind(), "input"); // no keyframes
        assert_eq!(p.review(9).unwrap_err().mcp_kind(), "input");
        assert_eq!(
            p.export_plan(ExportTarget::Video).unwrap_err().mcp_kind(),
            "input"
        );
        assert_eq!(p.deliver(Some(48)).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn review_gate_three_failures_cancel() {
        let mut p = project();
        p.pose().unwrap();
        assert_eq!(p.review(11).unwrap_err().mcp_kind(), "input");
        assert_eq!(p.review_rounds, 0); // score > 10 consumes no round
        assert_eq!(p.review(5).unwrap_err().mcp_kind(), "input");
        assert_eq!(p.review(6).unwrap_err().mcp_kind(), "input");
        assert_eq!(p.review(7).unwrap_err().mcp_kind(), "cancelled");
        assert_eq!(p.state, ProjectState::Cancelled);
        assert_eq!(p.review_rounds, 3);
        assert_eq!(
            p.export_plan(ExportTarget::Video).unwrap_err().mcp_kind(),
            "cancelled"
        );
    }

    #[test]
    fn review_passes_on_later_round() {
        let mut p = project();
        p.pose().unwrap();
        assert!(p.review(4).is_err());
        p.review(8).unwrap();
        assert_eq!(p.state, ProjectState::Reviewed);
        assert_eq!(p.review_rounds, 2);
    }

    #[test]
    fn honest_refusals() {
        let p = project();
        assert_eq!(p.render().unwrap_err().mcp_kind(), "unsupported");
        assert_eq!(
            p.import_sif("scene.sif").unwrap_err().mcp_kind(),
            "unsupported"
        );
        assert_eq!(
            p.import_sif("scene.sifz").unwrap_err().mcp_kind(),
            "unsupported"
        );
        assert_eq!(p.transcribe().unwrap_err().mcp_kind(), "unsupported");
    }

    #[test]
    fn duplicate_param_name_refused() {
        let layer = Layer::new(LayerKind::Circle, "c")
            .with_param(Param::static_value("x", 0.0))
            .with_param(Param::static_value("x", 1.0));
        assert_eq!(layer.validate(48).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn layer_kind_labels_round_trip() {
        for kind in [
            LayerKind::Circle,
            LayerKind::SwitchGroup,
            LayerKind::TimeLoop,
            LayerKind::SkeletonLayer,
            LayerKind::XorPattern,
        ] {
            assert_eq!(LayerKind::from_label(kind.label()).unwrap(), kind);
        }
        assert_eq!(
            LayerKind::from_label("hologram").unwrap_err().mcp_kind(),
            "input"
        );
    }
}
