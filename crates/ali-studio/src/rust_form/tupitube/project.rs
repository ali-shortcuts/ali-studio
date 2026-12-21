//! Project data: canvas, caller-supplied drawings/library props,
//! exposure-sheet scenes/layers/cells, linear tweens, camera,
//! onion-skin authoring data, timing-only audio + lip-sync cues, and
//! the pure `frame_state(frame)` seek shape (merge round 13).
//!
//! Rust-form workflow shape only — NOT a port of TupiTube's code
//! (GPL-2.0-or-later per its official docs; LICENSE file not read
//! verbatim — see RUST-FORM.md). GPL reference only: clean-room
//! re-expression from RUST-FORM-SPEC.md; no TupiTube code, parser,
//! render engine, doc text, or asset copied/vendored/linked/
//! translated/executed. Never label this a port, clone, or importer.
//!
//! DEDUP at merge: the work dir's `TupiError` / `ErrorKind` / local
//! `Result` are dropped; the crate's single
//! `driver_common::DriverError` and `crate::rust_form::Result` are
//! used (`Cancelled` is a unit variant, so cancelled messages are
//! not preserved — motion-design precedent). Validation still
//! collects every invalid item into one `Input` error (`input_many`).
//! The frame-boundary rule `ms * fps % 1000 == 0` stays local: the
//! shared `rust_form` module has no free function for it (concat
//! carries it as a method on its own project type).

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use std::collections::BTreeSet;

/// One `Input` error listing every invalid item found.
pub(crate) fn input_many(items: Vec<String>) -> DriverError {
    DriverError::Input(format!(
        "{} invalid item(s): {}",
        items.len(),
        items.join("; ")
    ))
}

/// Shared frame-boundary rule: on a boundary iff `ms * fps % 1000 == 0`.
pub fn is_frame_boundary(ms: u64, fps: u32) -> bool {
    fps > 0 && (ms as u128 * fps as u128) % 1000 == 0
}

// ---------------------------------------------------------------- canvas

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Rgba {
    pub const WHITE: Self = Self {
        r: 255,
        g: 255,
        b: 255,
        a: 255,
    };
    fn lerp(self, other: Self, t: f64) -> Self {
        let c = |x: u8, y: u8| {
            (x as f64 + (y as f64 - x as f64) * t)
                .round()
                .clamp(0.0, 255.0) as u8
        };
        Self {
            r: c(self.r, other.r),
            g: c(self.g, other.g),
            b: c(self.b, other.b),
            a: c(self.a, other.a),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Canvas {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub background: Rgba,
}

impl Canvas {
    pub fn new(width: u32, height: u32, fps: u32, background: Rgba) -> Result<Self> {
        let c = Self {
            width,
            height,
            fps,
            background,
        };
        c.validate()?;
        Ok(c)
    }
    pub fn validate(&self) -> Result<()> {
        let mut bad = Vec::new();
        if self.width == 0 || self.width > 16384 {
            bad.push(format!("canvas width {} outside 1..=16384", self.width));
        }
        if self.height == 0 || self.height > 16384 {
            bad.push(format!("canvas height {} outside 1..=16384", self.height));
        }
        if !(1..=120).contains(&self.fps) {
            bad.push(format!("fps {} outside 1..=120", self.fps));
        }
        if bad.is_empty() {
            Ok(())
        } else {
            Err(input_many(bad))
        }
    }
    /// Rounded duration; exactness is frame count / fps.
    pub fn frames_to_ms(&self, frames: u32) -> u64 {
        ((frames as u128 * 1000 + self.fps as u128 / 2) / self.fps.max(1) as u128) as u64
    }
}

// ---------------------------------------------------------------- assets

fn has_ext(path: &str, exts: &[&str]) -> bool {
    let lower = path.to_ascii_lowercase();
    exts.iter().any(|e| lower.ends_with(e))
}

/// Caller-supplied drawing asset, referenced by id from exposure cells.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DrawingAsset {
    pub id: String,
    pub path: String,
}

impl DrawingAsset {
    pub fn new(id: impl Into<String>, path: impl Into<String>) -> Result<Self> {
        let (id, path) = (id.into(), path.into());
        if id.trim().is_empty() {
            return Err(DriverError::Input(
                "drawing id must not be empty".to_string(),
            ));
        }
        if path.to_ascii_lowercase().ends_with(".tup") {
            return Err(DriverError::Unsupported(
                "TupiTube project files (.tup) are never read or parsed (GPL reference only); supply drawing images instead".to_string(),
            ));
        }
        if !has_ext(
            &path,
            &[".png", ".jpg", ".jpeg", ".gif", ".svg", ".bmp", ".webp"],
        ) {
            return Err(DriverError::Input(format!(
                "drawing {id:?} must be a caller-supplied image (png/jpg/gif/svg/bmp/webp): {path:?}"
            )));
        }
        Ok(Self { id, path })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PropKind {
    Image,
    Audio,
}

/// Library prop as data: referenced by id, never embedded/vendored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryProp {
    pub id: String,
    pub kind: PropKind,
    pub path: String,
}

impl LibraryProp {
    pub fn new(id: impl Into<String>, kind: PropKind, path: impl Into<String>) -> Result<Self> {
        let (id, path) = (id.into(), path.into());
        if id.trim().is_empty() {
            return Err(DriverError::Input(
                "library prop id must not be empty".to_string(),
            ));
        }
        let ok = match kind {
            PropKind::Image => has_ext(&path, &[".png", ".jpg", ".jpeg", ".gif", ".svg"]),
            PropKind::Audio => has_ext(&path, &[".wav", ".mp3", ".ogg", ".m4a", ".flac"]),
        };
        if !ok {
            return Err(DriverError::Input(format!(
                "library prop {id:?} path {path:?} does not match its kind {kind:?}"
            )));
        }
        Ok(Self { id, kind, path })
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Library {
    pub props: Vec<LibraryProp>,
}

impl Library {
    pub fn get(&self, id: &str) -> Option<&LibraryProp> {
        self.props.iter().find(|p| p.id == id)
    }
}

// ---------------------------------------------------------------- tweens

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TweenProperty {
    Position,
    Colour,
    Rotation,
    Scale,
    Shear,
    Opacity,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Value {
    Scalar(f64),
    Vec2 { x: f64, y: f64 },
    Colour(Rgba),
}

impl Value {
    fn finite(&self) -> bool {
        match self {
            Value::Scalar(v) => v.is_finite(),
            Value::Vec2 { x, y } => x.is_finite() && y.is_finite(),
            Value::Colour(_) => true,
        }
    }
    fn same_shape(&self, other: &Value) -> bool {
        matches!(
            (self, other),
            (Value::Scalar(_), Value::Scalar(_))
                | (Value::Vec2 { .. }, Value::Vec2 { .. })
                | (Value::Colour(_), Value::Colour(_))
        )
    }
    fn lerp(&self, other: &Value, t: f64) -> Value {
        match (self, other) {
            (Value::Scalar(a), Value::Scalar(b)) => Value::Scalar(a + (b - a) * t),
            (Value::Vec2 { x: ax, y: ay }, Value::Vec2 { x: bx, y: by }) => Value::Vec2 {
                x: ax + (bx - ax) * t,
                y: ay + (by - ay) * t,
            },
            (Value::Colour(a), Value::Colour(b)) => Value::Colour(a.lerp(*b, t)),
            // Validation refuses mismatched shapes; clamp defensively.
            _ => *self,
        }
    }
}

/// Basic linear tween (no easing claimed; richer easings belong to the
/// gsap-timeline shape). Pure function of frame, clamped outside range.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tween {
    pub property: TweenProperty,
    pub from: Value,
    pub to: Value,
    pub start_frame: u32,
    pub end_frame: u32,
}

impl Tween {
    pub fn new(
        property: TweenProperty,
        from: Value,
        to: Value,
        start_frame: u32,
        end_frame: u32,
    ) -> Result<Self> {
        let t = Self {
            property,
            from,
            to,
            start_frame,
            end_frame,
        };
        let bad = t.problems();
        if bad.is_empty() {
            Ok(t)
        } else {
            Err(input_many(bad))
        }
    }

    fn problems(&self) -> Vec<String> {
        let mut bad = Vec::new();
        if self.start_frame >= self.end_frame {
            bad.push(format!(
                "tween {:?} start_frame {} must be < end_frame {}",
                self.property, self.start_frame, self.end_frame
            ));
        }
        if !self.from.finite() || !self.to.finite() {
            bad.push(format!("tween {:?} values must be finite", self.property));
        }
        if !self.from.same_shape(&self.to) {
            bad.push(format!(
                "tween {:?} from/to value shapes differ",
                self.property
            ));
        }
        // Property/value shape + range rules.
        match self.property {
            TweenProperty::Position | TweenProperty::Shear => {
                if !matches!(self.from, Value::Vec2 { .. }) {
                    bad.push(format!("tween {:?} needs Vec2 values", self.property));
                }
            }
            TweenProperty::Scale => {
                // Vec2 (per-axis) or Scalar (uniform, e.g. camera zoom).
                if !matches!(self.from, Value::Vec2 { .. } | Value::Scalar(_)) {
                    bad.push("tween Scale needs Vec2 or Scalar values".into());
                }
            }
            TweenProperty::Colour => {
                if !matches!(self.from, Value::Colour(_)) {
                    bad.push("tween Colour needs Colour values".into());
                }
            }
            TweenProperty::Rotation | TweenProperty::Opacity => {
                if !matches!(self.from, Value::Scalar(_)) {
                    bad.push(format!("tween {:?} needs Scalar values", self.property));
                }
            }
        }
        if self.property == TweenProperty::Opacity {
            for v in [self.from, self.to] {
                if let Value::Scalar(s) = v {
                    if !(0.0..=1.0).contains(&s) {
                        bad.push(format!("opacity tween value {s} outside 0..=1"));
                    }
                }
            }
        }
        if self.property == TweenProperty::Scale {
            for v in [self.from, self.to] {
                match v {
                    Value::Vec2 { x, y } if x <= 0.0 || y <= 0.0 => {
                        bad.push(format!("scale tween value ({x},{y}) must be positive"));
                    }
                    Value::Scalar(s) if s <= 0.0 => {
                        bad.push(format!("scale tween value {s} must be positive"));
                    }
                    _ => {}
                }
            }
        }
        bad
    }

    /// Linear interpolation over [start, end]; clamps outside.
    pub fn value_at(&self, frame: u32) -> Value {
        if frame <= self.start_frame {
            return self.from;
        }
        if frame >= self.end_frame {
            return self.to;
        }
        let t = (frame - self.start_frame) as f64 / (self.end_frame - self.start_frame) as f64;
        self.from.lerp(&self.to, t)
    }

    pub fn contains(&self, frame: u32) -> bool {
        frame >= self.start_frame && frame <= self.end_frame
    }
}

/// Camera pan/zoom as tweens (either may be absent = static).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Camera {
    pub pan: Option<Tween>,
    pub zoom: Option<Tween>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CameraState {
    pub pan: (f64, f64),
    pub zoom: f64,
}

impl Default for CameraState {
    fn default() -> Self {
        Self {
            pan: (0.0, 0.0),
            zoom: 1.0,
        }
    }
}

impl Camera {
    pub fn state_at(&self, frame: u32) -> CameraState {
        let pan = match self.pan.map(|t| t.value_at(frame)) {
            Some(Value::Vec2 { x, y }) => (x, y),
            _ => (0.0, 0.0),
        };
        let zoom = match self.zoom.map(|t| t.value_at(frame)) {
            Some(Value::Scalar(z)) if z > 0.0 => z,
            _ => 1.0,
        };
        CameraState { pan, zoom }
    }
    fn problems(&self, scene_frames: u32) -> Vec<String> {
        let mut bad = Vec::new();
        for (label, tween, want) in [
            ("camera pan", self.pan, TweenProperty::Position),
            ("camera zoom", self.zoom, TweenProperty::Scale),
        ] {
            if let Some(t) = tween {
                bad.extend(t.problems().into_iter().map(|p| format!("{label}: {p}")));
                if t.property != want {
                    bad.push(format!(
                        "{label} tween must be {want:?}, got {:?}",
                        t.property
                    ));
                }
                if t.end_frame >= scene_frames && scene_frames > 0 {
                    // end == last frame is fine; beyond the scene is not.
                    if t.end_frame > scene_frames - 1 {
                        bad.push(format!(
                            "{label} tween end_frame {} beyond scene frames {scene_frames}",
                            t.end_frame
                        ));
                    }
                }
            }
        }
        if let Some(z) = self.zoom {
            for v in [z.from, z.to] {
                if let Value::Scalar(s) = v {
                    if s <= 0.0 {
                        bad.push(format!("camera zoom {s} must be positive"));
                    }
                }
            }
        }
        bad
    }
}

// ---------------------------------------------------------------- layers

/// Three-mode canvas, as a layer-kind validation rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayerKind {
    Frames,
    StaticBackground,
    DynamicBackground,
}

/// Authoring-only onion skin; never renders.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OnionSkin {
    pub prev: u8,
    pub next: u8,
    pub opacity: f32,
}

impl OnionSkin {
    pub fn new(prev: u8, next: u8, opacity: f32) -> Result<Self> {
        let o = Self {
            prev,
            next,
            opacity,
        };
        let bad = o.problems();
        if bad.is_empty() {
            Ok(o)
        } else {
            Err(input_many(bad))
        }
    }
    fn problems(&self) -> Vec<String> {
        let mut bad = Vec::new();
        if self.prev > 60 || self.next > 60 {
            bad.push(format!(
                "onion skin prev/next {}/{} above 60",
                self.prev, self.next
            ));
        }
        if !self.opacity.is_finite() || !(0.0..=1.0).contains(&self.opacity) {
            bad.push(format!("onion skin opacity {} outside 0..=1", self.opacity));
        }
        bad
    }
    /// Neighbour frames shown as guides around `frame` (authoring data).
    pub fn ghost_frames(&self, frame: u32, scene_frames: u32) -> Vec<u32> {
        let mut out = Vec::new();
        for d in 1..=self.prev as u32 {
            if frame >= d {
                out.push(frame - d);
            }
        }
        for d in 1..=self.next as u32 {
            if frame + d < scene_frames {
                out.push(frame + d);
            }
        }
        out
    }
}

/// One exposure-sheet cell. Time flows down; ranges are frame-exact.
#[derive(Debug, Clone, PartialEq)]
pub enum Cell {
    Empty {
        start_frame: u32,
        frames: u32,
    },
    Hold {
        start_frame: u32,
        drawing_id: String,
        exposure: u32,
    },
    Tween {
        drawing_id: Option<String>,
        tween: Tween,
    },
}

impl Cell {
    pub fn start_frame(&self) -> u32 {
        match self {
            Cell::Empty { start_frame, .. } | Cell::Hold { start_frame, .. } => *start_frame,
            Cell::Tween { tween, .. } => tween.start_frame,
        }
    }
    /// Exclusive end frame.
    pub fn end_frame(&self) -> u32 {
        match self {
            Cell::Empty {
                start_frame,
                frames,
            } => start_frame.saturating_add(*frames),
            Cell::Hold {
                start_frame,
                exposure,
                ..
            } => start_frame.saturating_add(*exposure),
            // Tween end_frame is its last keyed frame (inclusive).
            Cell::Tween { tween, .. } => tween.end_frame.saturating_add(1),
        }
    }
    pub fn contains(&self, frame: u32) -> bool {
        frame >= self.start_frame() && frame < self.end_frame()
    }
    pub fn drawing_id(&self) -> Option<&str> {
        match self {
            Cell::Empty { .. } => None,
            Cell::Hold { drawing_id, .. } => Some(drawing_id),
            Cell::Tween { drawing_id, .. } => drawing_id.as_deref(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Layer {
    pub kind: LayerKind,
    pub name: String,
    pub cells: Vec<Cell>,
    pub onion_skin: Option<OnionSkin>,
}

impl Layer {
    pub fn new(kind: LayerKind, name: impl Into<String>, cells: Vec<Cell>) -> Self {
        Self {
            kind,
            name: name.into(),
            cells,
            onion_skin: None,
        }
    }

    /// Pure function of frame: drawing held/tweened at `frame`.
    pub fn drawing_at(&self, frame: u32) -> Option<&str> {
        self.cells
            .iter()
            .find(|c| c.contains(frame))
            .and_then(Cell::drawing_id)
    }

    /// Tween values active at `frame` on this layer.
    pub fn tween_values_at(&self, frame: u32) -> Vec<(TweenProperty, Value)> {
        self.cells
            .iter()
            .filter_map(|c| match c {
                Cell::Tween { tween, .. } if tween.contains(frame) => {
                    Some((tween.property, tween.value_at(frame)))
                }
                _ => None,
            })
            .collect()
    }

    fn problems(&self, scene_frames: u32, known_drawings: &BTreeSet<&str>) -> Vec<String> {
        let mut bad = Vec::new();
        if self.name.trim().is_empty() {
            bad.push("layer name must not be empty".into());
        }
        if let Some(o) = self.onion_skin {
            bad.extend(
                o.problems()
                    .into_iter()
                    .map(|p| format!("layer {:?}: {p}", self.name)),
            );
        }
        // Sorted, non-overlapping, in-range cells.
        let mut prev: Option<&Cell> = None;
        for cell in &self.cells {
            match cell {
                Cell::Empty { frames, .. } if *frames == 0 => {
                    bad.push(format!("layer {:?}: empty cell with 0 frames", self.name))
                }
                Cell::Hold {
                    exposure,
                    drawing_id,
                    ..
                } => {
                    if *exposure == 0 {
                        bad.push(format!("layer {:?}: hold exposure 0", self.name));
                    }
                    if !known_drawings.contains(drawing_id.as_str()) {
                        bad.push(format!(
                            "layer {:?}: unknown drawing id {drawing_id:?}",
                            self.name
                        ));
                    }
                }
                Cell::Tween { drawing_id, tween } => {
                    bad.extend(
                        tween
                            .problems()
                            .into_iter()
                            .map(|p| format!("layer {:?}: {p}", self.name)),
                    );
                    if let Some(id) = drawing_id {
                        if !known_drawings.contains(id.as_str()) {
                            bad.push(format!("layer {:?}: unknown drawing id {id:?}", self.name));
                        }
                    }
                }
                _ => {}
            }
            if cell.end_frame() > scene_frames {
                bad.push(format!(
                    "layer {:?}: cell [{},{}) beyond scene frames {scene_frames}",
                    self.name,
                    cell.start_frame(),
                    cell.end_frame()
                ));
            }
            if let Some(p) = prev {
                if cell.start_frame() < p.start_frame() {
                    bad.push(format!(
                        "layer {:?}: cells must be sorted by start_frame",
                        self.name
                    ));
                } else if cell.start_frame() < p.end_frame() {
                    bad.push(format!(
                        "layer {:?}: overlapping cells [{},{}) and [{},{})",
                        self.name,
                        p.start_frame(),
                        p.end_frame(),
                        cell.start_frame(),
                        cell.end_frame()
                    ));
                }
            }
            prev = Some(cell);
        }
        // Three-mode rules.
        match self.kind {
            LayerKind::StaticBackground => {
                let ok = matches!(
                    self.cells.as_slice(),
                    [Cell::Hold { start_frame: 0, exposure, .. }] if *exposure == scene_frames
                );
                if !ok {
                    bad.push(format!(
                        "static background layer {:?} must hold exactly one drawing for the whole scene (0..{scene_frames})",
                        self.name
                    ));
                }
            }
            LayerKind::DynamicBackground => {
                if !self.cells.iter().any(|c| c.drawing_id().is_some()) {
                    bad.push(format!(
                        "dynamic background layer {:?} needs at least one drawing cell",
                        self.name
                    ));
                }
            }
            LayerKind::Frames => {}
        }
        bad
    }
}

// ---------------------------------------------------------------- scenes

#[derive(Debug, Clone, PartialEq)]
pub struct Scene {
    pub name: String,
    /// Exposure-sheet columns, bottom = back.
    pub layers: Vec<Layer>,
    pub frames: u32,
    pub camera: Camera,
}

impl Scene {
    pub fn new(name: impl Into<String>, layers: Vec<Layer>, frames: u32) -> Self {
        Self {
            name: name.into(),
            layers,
            frames,
            camera: Camera::default(),
        }
    }
    fn problems(&self, known_drawings: &BTreeSet<&str>) -> Vec<String> {
        let mut bad = Vec::new();
        if self.name.trim().is_empty() {
            bad.push("scene name must not be empty".into());
        }
        if self.frames == 0 {
            bad.push(format!("scene {:?}: frames must be >= 1", self.name));
        }
        if self.layers.is_empty() {
            bad.push(format!("scene {:?}: layers must be non-empty", self.name));
        }
        let mut names = BTreeSet::new();
        for layer in &self.layers {
            if !names.insert(layer.name.as_str()) {
                bad.push(format!(
                    "scene {:?}: duplicate layer name {:?}",
                    self.name, layer.name
                ));
            }
            bad.extend(
                layer
                    .problems(self.frames, known_drawings)
                    .into_iter()
                    .map(|p| format!("scene {:?}: {p}", self.name)),
            );
        }
        let statics = self
            .layers
            .iter()
            .filter(|l| l.kind == LayerKind::StaticBackground)
            .count();
        if statics > 1 {
            bad.push(format!(
                "scene {:?}: {statics} static background layers, at most 1",
                self.name
            ));
        }
        bad.extend(
            self.camera
                .problems(self.frames)
                .into_iter()
                .map(|p| format!("scene {:?}: {p}", self.name)),
        );
        bad
    }
}

// ---------------------------------------------------------------- audio

/// Caller-supplied lip-sync cue (Papagayo-shaped data, never parsed here).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LipSyncCue {
    pub frame: u32,
    pub mouth_id: String,
}

/// Timing-only single audio track; mixed at -14 LUFS by existing tools.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioTrack {
    pub prop_id: String,
    pub start_ms: u64,
    pub duration_ms: u64,
    pub lip_sync: Vec<LipSyncCue>,
}

// ---------------------------------------------------------------- project

#[derive(Debug, Clone, PartialEq)]
pub struct TupiProject {
    pub canvas: Canvas,
    pub scenes: Vec<Scene>,
    pub drawings: Vec<DrawingAsset>,
    pub library: Library,
    pub audio: Option<AudioTrack>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LayerState {
    pub name: String,
    pub kind: LayerKind,
    pub drawing_id: Option<String>,
    pub tweens: Vec<(TweenProperty, Value)>,
}

/// Whole scene as data at one frame — the Lane A `seek(t)` shape.
/// Onion-skin ghosts are authoring-only and never appear here.
#[derive(Debug, Clone, PartialEq)]
pub struct FrameState {
    pub scene_index: usize,
    pub scene_name: String,
    pub frame_in_scene: u32,
    pub background: Rgba,
    pub layers: Vec<LayerState>,
    pub camera: CameraState,
}

impl TupiProject {
    pub fn total_frames(&self) -> u32 {
        self.scenes.iter().map(|s| s.frames).sum()
    }
    pub fn duration_ms(&self) -> u64 {
        self.canvas.frames_to_ms(self.total_frames())
    }

    /// Every invalid item, in one list (empty = valid).
    pub fn problems(&self) -> Vec<String> {
        let mut bad = Vec::new();
        if let Err(e) = self.canvas.validate() {
            bad.push(e.message());
        }
        if self.scenes.is_empty() {
            bad.push("project needs at least one scene".into());
        }
        let mut scene_names = BTreeSet::new();
        for s in &self.scenes {
            if !scene_names.insert(s.name.as_str()) {
                bad.push(format!("duplicate scene name {:?}", s.name));
            }
        }
        let mut drawing_ids = BTreeSet::new();
        for d in &self.drawings {
            if !drawing_ids.insert(d.id.as_str()) {
                bad.push(format!("duplicate drawing id {:?}", d.id));
            }
        }
        // Library image props may also be referenced as drawings.
        let mut known: BTreeSet<&str> = drawing_ids.clone();
        let mut prop_ids = BTreeSet::new();
        for p in &self.library.props {
            if !prop_ids.insert(p.id.as_str()) {
                bad.push(format!("duplicate library prop id {:?}", p.id));
            }
            if p.kind == PropKind::Image {
                known.insert(p.id.as_str());
            }
        }
        for scene in &self.scenes {
            bad.extend(scene.problems(&known));
        }
        if let Some(audio) = &self.audio {
            match self.library.get(&audio.prop_id) {
                Some(p) if p.kind == PropKind::Audio => {}
                Some(_) => bad.push(format!(
                    "audio prop {:?} is not an audio prop",
                    audio.prop_id
                )),
                None => bad.push(format!("audio prop {:?} not in library", audio.prop_id)),
            }
            if audio.duration_ms == 0 {
                bad.push("audio duration_ms must be >= 1".into());
            }
            if !is_frame_boundary(audio.start_ms, self.canvas.fps) {
                bad.push(format!(
                    "audio start_ms {} is not on a frame boundary at {} fps",
                    audio.start_ms, self.canvas.fps
                ));
            }
            let mut prev: Option<u32> = None;
            for cue in &audio.lip_sync {
                if cue.mouth_id.trim().is_empty() {
                    bad.push("lip-sync cue mouth_id must not be empty".into());
                }
                if cue.frame >= self.total_frames() {
                    bad.push(format!(
                        "lip-sync cue frame {} beyond total frames {}",
                        cue.frame,
                        self.total_frames()
                    ));
                }
                if let Some(p) = prev {
                    if cue.frame <= p {
                        bad.push("lip-sync cues must be strictly increasing by frame".into());
                    }
                }
                prev = Some(cue.frame);
            }
        }
        bad
    }

    pub fn validate(&self) -> Result<()> {
        let bad = self.problems();
        if bad.is_empty() {
            Ok(())
        } else {
            Err(input_many(bad))
        }
    }

    /// Pure function of global frame across concatenated scenes.
    pub fn frame_state(&self, frame: u32) -> Result<FrameState> {
        self.validate()?;
        let mut offset = 0u32;
        for (i, scene) in self.scenes.iter().enumerate() {
            if frame < offset + scene.frames {
                let f = frame - offset;
                return Ok(FrameState {
                    scene_index: i,
                    scene_name: scene.name.clone(),
                    frame_in_scene: f,
                    background: self.canvas.background,
                    layers: scene
                        .layers
                        .iter()
                        .map(|l| LayerState {
                            name: l.name.clone(),
                            kind: l.kind,
                            drawing_id: l.drawing_at(f).map(str::to_string),
                            tweens: l.tween_values_at(f),
                        })
                        .collect(),
                    camera: scene.camera.state_at(f),
                });
            }
            offset += scene.frames;
        }
        Err(DriverError::Input(format!(
            "frame {frame} beyond total frames {}",
            self.total_frames()
        )))
    }

    /// Mouth shape at a global frame from caller lip-sync data.
    pub fn mouth_at(&self, frame: u32) -> Option<&str> {
        let audio = self.audio.as_ref()?;
        audio
            .lip_sync
            .iter()
            .rev()
            .find(|c| c.frame <= frame)
            .map(|c| c.mouth_id.as_str())
    }
}

// ---------------------------------------------------------------- tests

#[cfg(test)]
mod tests {
    use super::*;

    fn hold(start: u32, id: &str, exposure: u32) -> Cell {
        Cell::Hold {
            start_frame: start,
            drawing_id: id.into(),
            exposure,
        }
    }

    fn demo_project() -> TupiProject {
        let pos = Tween::new(
            TweenProperty::Position,
            Value::Vec2 { x: 0.0, y: 0.0 },
            Value::Vec2 { x: 100.0, y: 50.0 },
            0,
            23,
        )
        .unwrap();
        let mut hero = Layer::new(
            LayerKind::Frames,
            "hero",
            vec![Cell::Tween {
                drawing_id: Some("hero-a".into()),
                tween: pos,
            }],
        );
        hero.onion_skin = Some(OnionSkin::new(1, 1, 0.5).unwrap());
        let mut scene = Scene::new(
            "intro",
            vec![
                Layer::new(LayerKind::StaticBackground, "bg", vec![hold(0, "bg", 24)]),
                Layer::new(
                    LayerKind::DynamicBackground,
                    "clouds",
                    vec![hold(0, "cloud-a", 12), hold(12, "cloud-b", 12)],
                ),
                hero,
            ],
            24,
        );
        scene.camera = Camera {
            pan: Some(
                Tween::new(
                    TweenProperty::Position,
                    Value::Vec2 { x: 0.0, y: 0.0 },
                    Value::Vec2 { x: 24.0, y: 0.0 },
                    0,
                    23,
                )
                .unwrap(),
            ),
            zoom: Some(
                Tween::new(
                    TweenProperty::Scale,
                    Value::Scalar(1.0),
                    Value::Scalar(2.0),
                    0,
                    23,
                )
                .unwrap(),
            ),
        };
        TupiProject {
            canvas: Canvas::new(1920, 1080, 24, Rgba::WHITE).unwrap(),
            scenes: vec![scene],
            drawings: vec![
                DrawingAsset::new("bg", "bg.png").unwrap(),
                DrawingAsset::new("cloud-a", "cloud-a.png").unwrap(),
                DrawingAsset::new("cloud-b", "cloud-b.png").unwrap(),
                DrawingAsset::new("hero-a", "hero-a.svg").unwrap(),
            ],
            library: Library {
                props: vec![LibraryProp::new("voice", PropKind::Audio, "voice.wav").unwrap()],
            },
            audio: Some(AudioTrack {
                prop_id: "voice".into(),
                start_ms: 0,
                duration_ms: 1000,
                lip_sync: vec![
                    LipSyncCue {
                        frame: 0,
                        mouth_id: "closed".into(),
                    },
                    LipSyncCue {
                        frame: 12,
                        mouth_id: "open".into(),
                    },
                ],
            }),
        }
    }

    #[test]
    fn demo_project_validates() {
        assert!(demo_project().validate().is_ok());
        assert_eq!(demo_project().total_frames(), 24);
        assert_eq!(demo_project().duration_ms(), 1000);
    }

    #[test]
    fn exposure_lookup_hold_and_gap() {
        let layer = Layer::new(
            LayerKind::Frames,
            "l",
            vec![
                hold(0, "a", 6),
                Cell::Empty {
                    start_frame: 6,
                    frames: 6,
                },
                hold(12, "b", 6),
            ],
        );
        assert_eq!(layer.drawing_at(0), Some("a"));
        assert_eq!(layer.drawing_at(5), Some("a"));
        assert_eq!(layer.drawing_at(6), None);
        assert_eq!(layer.drawing_at(17), Some("b"));
        assert_eq!(layer.drawing_at(18), None);
    }

    #[test]
    fn tween_linear_and_clamped() {
        let t = Tween::new(
            TweenProperty::Opacity,
            Value::Scalar(0.0),
            Value::Scalar(1.0),
            10,
            20,
        )
        .unwrap();
        assert_eq!(t.value_at(0), Value::Scalar(0.0));
        assert_eq!(t.value_at(15), Value::Scalar(0.5));
        assert_eq!(t.value_at(99), Value::Scalar(1.0));
    }

    #[test]
    fn tween_colour_and_vec2() {
        let c = Tween::new(
            TweenProperty::Colour,
            Value::Colour(Rgba {
                r: 0,
                g: 0,
                b: 0,
                a: 255,
            }),
            Value::Colour(Rgba {
                r: 100,
                g: 50,
                b: 0,
                a: 255,
            }),
            0,
            10,
        )
        .unwrap();
        assert_eq!(
            c.value_at(5),
            Value::Colour(Rgba {
                r: 50,
                g: 25,
                b: 0,
                a: 255
            })
        );
        let p = demo_project();
        let s = p.frame_state(23).unwrap();
        let hero = s.layers.iter().find(|l| l.name == "hero").unwrap();
        assert_eq!(hero.tweens[0].1, Value::Vec2 { x: 100.0, y: 50.0 });
    }

    #[test]
    fn tween_validation() {
        assert_eq!(
            Tween::new(
                TweenProperty::Opacity,
                Value::Scalar(0.0),
                Value::Scalar(2.0),
                0,
                10
            )
            .unwrap_err()
            .mcp_kind(),
            "input"
        );
        assert!(Tween::new(
            TweenProperty::Rotation,
            Value::Scalar(0.0),
            Value::Scalar(90.0),
            10,
            10
        )
        .is_err());
        assert!(Tween::new(
            TweenProperty::Position,
            Value::Scalar(0.0),
            Value::Scalar(1.0),
            0,
            10
        )
        .is_err());
        assert!(Tween::new(
            TweenProperty::Scale,
            Value::Scalar(0.0),
            Value::Scalar(1.0),
            0,
            10
        )
        .is_err());
    }

    #[test]
    fn frame_state_layers_camera_no_onion() {
        let p = demo_project();
        let s = p.frame_state(12).unwrap();
        assert_eq!(s.scene_name, "intro");
        assert_eq!(s.layers[0].drawing_id.as_deref(), Some("bg"));
        assert_eq!(s.layers[1].drawing_id.as_deref(), Some("cloud-b"));
        assert!((s.camera.zoom - (1.0 + 12.0 / 23.0)).abs() < 1e-9);
        assert!(p.frame_state(24).is_err());
    }

    #[test]
    fn multi_scene_frame_state_and_mouth() {
        let mut p = demo_project();
        let mut second = p.scenes[0].clone();
        second.name = "outro".into();
        p.scenes.push(second);
        assert_eq!(p.total_frames(), 48);
        let s = p.frame_state(30).unwrap();
        assert_eq!((s.scene_index, s.frame_in_scene), (1, 6));
        assert_eq!(p.mouth_at(0), Some("closed"));
        assert_eq!(p.mouth_at(20), Some("open"));
    }

    #[test]
    fn static_background_rule() {
        let mut p = demo_project();
        p.scenes[0].layers[0].cells = vec![hold(0, "bg", 12)];
        let err = p.validate().unwrap_err();
        assert_eq!(err.mcp_kind(), "input");
        assert!(
            err.message().contains("static background"),
            "{}",
            err.message()
        );
    }

    #[test]
    fn overlap_and_unknown_drawing_listed_together() {
        let mut p = demo_project();
        p.scenes[0].layers[1].cells = vec![hold(0, "cloud-a", 12), hold(6, "nope", 12)];
        let err = p.validate().unwrap_err();
        assert!(err.message().contains("overlapping"), "{}", err.message());
        assert!(
            err.message().contains("unknown drawing"),
            "{}",
            err.message()
        );
    }

    #[test]
    fn canvas_and_onion_validation() {
        assert!(Canvas::new(0, 1080, 24, Rgba::WHITE).is_err());
        assert!(Canvas::new(1920, 1080, 121, Rgba::WHITE).is_err());
        assert!(OnionSkin::new(1, 1, 1.5).is_err());
        assert_eq!(
            OnionSkin::new(1, 2, 0.5).unwrap().ghost_frames(10, 24),
            vec![9, 11, 12]
        );
    }

    #[test]
    fn frame_boundary_rule() {
        assert!(is_frame_boundary(0, 24));
        assert!(is_frame_boundary(1000, 24));
        assert!(!is_frame_boundary(100, 24));
        assert!(is_frame_boundary(40, 25));
    }

    #[test]
    fn audio_validation() {
        let mut p = demo_project();
        p.audio.as_mut().unwrap().start_ms = 100; // not boundary at 24fps
        assert!(p
            .validate()
            .unwrap_err()
            .message()
            .contains("frame boundary"));
        let mut p = demo_project();
        p.audio.as_mut().unwrap().prop_id = "missing".into();
        assert!(p.validate().is_err());
    }

    #[test]
    fn library_prop_reference_as_drawing() {
        let mut p = demo_project();
        p.library
            .props
            .push(LibraryProp::new("prop-star", PropKind::Image, "star.svg").unwrap());
        p.scenes[0].layers[1].cells = vec![hold(0, "prop-star", 24)];
        assert!(p.validate().is_ok());
    }

    #[test]
    fn tup_and_bad_assets_refused() {
        assert_eq!(
            DrawingAsset::new("x", "scene.tup").unwrap_err().mcp_kind(),
            "unsupported"
        );
        assert_eq!(
            DrawingAsset::new("x", "scene.mp4").unwrap_err().mcp_kind(),
            "input"
        );
        assert!(LibraryProp::new("v", PropKind::Audio, "v.png").is_err());
    }
}
