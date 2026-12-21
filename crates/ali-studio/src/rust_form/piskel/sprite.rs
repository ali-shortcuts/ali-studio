//! Sprite document: canvas + ordered layers (top first) sharing one
//! frame list, frame/layer list arithmetic, preview timing plan, and
//! export plans as data. Frames are caller-supplied stills (paths +
//! declared dimensions, checked against the canvas, never opened).
//!
//! DEDUP at merge: the work dir's local `Error` enum and `Result`
//! alias are dropped for the single `DriverError` (String variants,
//! `Cancelled` unit) via `crate::rust_form::Result`. No export
//! preset exists in this shape (GIF / spritesheet / PixiJS /
//! single-PNG plans are sprite-native), so `lookup_preset` is not
//! used — the merge checklist names no preset. `Frame` / `Layer` /
//! `ExportPlan` stay module-local: they are sprite cells/layers,
//! not the crate's timeline types (pitivi precedent).

use crate::driver_common::DriverError;
use crate::rust_form::Result;

/// Highest stored frame rate this shape accepts. (The editor UI allows
/// 0 = stopped; a stored sprite in this shape always has `fps >= 1`.)
pub const MAX_FPS: u32 = 120;
/// Spritesheet scale bounds (pixels replicated, never smoothed).
pub const MAX_SHEET_SCALE: u32 = 32;

fn input<T>(msg: impl Into<String>) -> Result<T> {
    Err(DriverError::Input(msg.into()))
}

fn unsupported<T>(what: &str) -> Result<T> {
    Err(DriverError::Unsupported(format!(
        "{what} is not implemented in this Rust-form shape; frames are caller-supplied and exports are plans only"
    )))
}

/// One caller-supplied still image for one frame of one layer.
/// Dimensions are declared by the caller and checked against the canvas;
/// the file itself is never opened here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrameImage {
    pub path: String,
    pub width: u32,
    pub height: u32,
}

impl FrameImage {
    pub fn new(path: impl Into<String>, width: u32, height: u32) -> Self {
        Self {
            path: path.into(),
            width,
            height,
        }
    }
}

/// One frame cell. `image: None` is an empty frame — the shape never
/// invents pixels to fill it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub image: Option<FrameImage>,
    /// Preview-only visibility. A hidden frame is still edited, saved and
    /// exported; only the preview skips it.
    pub visible_in_preview: bool,
}

impl Frame {
    pub fn empty() -> Self {
        Self {
            image: None,
            visible_in_preview: true,
        }
    }
    pub fn with_image(image: FrameImage) -> Self {
        Self {
            image: Some(image),
            visible_in_preview: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Layer {
    pub name: String,
    /// 0.0..=1.0, default 1.0. Out-of-range values refuse `Input`
    /// (the editor leaves the value unchanged; this shape refuses and
    /// says so, per the spec).
    pub opacity: f32,
    /// Length always equals the sprite frame count, same in every layer.
    pub frames: Vec<Frame>,
}

impl Layer {
    pub fn new(name: impl Into<String>, frames: Vec<Frame>) -> Self {
        Self {
            name: name.into(),
            opacity: 1.0,
            frames,
        }
    }
}

/// The sprite document: canvas + fps + ordered layers (top layer first),
/// every layer holding the same frames.
#[derive(Debug, Clone, PartialEq)]
pub struct PiskelSprite {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub title: String,
    pub description: String,
    pub layers: Vec<Layer>,
    /// Authoring-only onion-skin flag (default off). Never rendered,
    /// never exported.
    pub onion_skin: bool,
    pub current_layer: usize,
    pub current_frame: usize,
}

impl PiskelSprite {
    /// A new sprite: 12 fps by default in the editor; here fps is explicit
    /// and validated. Starts with one layer holding one empty frame.
    pub fn new(width: u32, height: u32, fps: u32, title: impl Into<String>) -> Result<Self> {
        let sprite = Self {
            width,
            height,
            fps,
            title: title.into(),
            description: String::new(),
            layers: vec![Layer::new("Layer 1", vec![Frame::empty()])],
            onion_skin: false,
            current_layer: 0,
            current_frame: 0,
        };
        sprite.validate()?;
        Ok(sprite)
    }

    pub fn frame_count(&self) -> usize {
        self.layers.first().map_or(0, |l| l.frames.len())
    }

    /// Indexes hidden from preview (kept in sync by construction: the
    /// flag lives on the frame, so add/delete/reorder cannot desync it).
    pub fn hidden_frames(&self) -> Vec<usize> {
        match self.layers.first() {
            None => Vec::new(),
            Some(layer) => layer
                .frames
                .iter()
                .enumerate()
                .filter(|(_, f)| !f.visible_in_preview)
                .map(|(i, _)| i)
                .collect(),
        }
    }

    /// Frame indexes the preview plays, in order.
    pub fn visible_frames(&self) -> Vec<usize> {
        match self.layers.first() {
            None => Vec::new(),
            Some(layer) => layer
                .frames
                .iter()
                .enumerate()
                .filter(|(_, f)| f.visible_in_preview)
                .map(|(i, _)| i)
                .collect(),
        }
    }

    /// Planned clip duration: every frame (hidden included) at `fps`.
    pub fn duration_ms(&self) -> u64 {
        if self.fps == 0 {
            return 0;
        }
        (self.frame_count() as u64 * 1000) / self.fps as u64
    }

    pub fn validate(&self) -> Result<()> {
        if self.width == 0 {
            return input("canvas width must be >= 1 pixel");
        }
        if self.height == 0 {
            return input("canvas height must be >= 1 pixel");
        }
        if self.fps == 0 || self.fps > MAX_FPS {
            return input(format!("fps must be in 1..={MAX_FPS} for a stored sprite"));
        }
        if self.title.trim().is_empty() {
            return input("title must not be empty (it names exported files)");
        }
        if self.layers.is_empty() {
            return input("a sprite always has at least 1 layer");
        }
        let frames = self.frame_count();
        if frames == 0 {
            return input("a sprite always has at least 1 frame");
        }
        for layer in &self.layers {
            if layer.frames.len() != frames {
                return input(format!(
                    "layer {:?} has {} frames, sprite has {frames}: every layer holds the same frames",
                    layer.name,
                    layer.frames.len()
                ));
            }
            if !layer.opacity.is_finite() || !(0.0..=1.0).contains(&layer.opacity) {
                return input(format!(
                    "layer {:?} opacity {} is outside 0.0..=1.0",
                    layer.name, layer.opacity
                ));
            }
            for frame in &layer.frames {
                if let Some(image) = &frame.image {
                    if image.path.trim().is_empty() {
                        return input("frame image path must not be empty");
                    }
                    if image.width != self.width || image.height != self.height {
                        return input(format!(
                            "frame image {:?} is {}x{}, canvas is {}x{}",
                            image.path, image.width, image.height, self.width, self.height
                        ));
                    }
                }
            }
        }
        if self.current_layer >= self.layers.len() {
            return input("current_layer is out of range");
        }
        if self.current_frame >= frames {
            return input("current_frame is out of range");
        }
        Ok(())
    }

    fn check_frame_index(&self, i: usize) -> Result<()> {
        if i >= self.frame_count() {
            return input(format!(
                "frame index {i} out of range ({} frames)",
                self.frame_count()
            ));
        }
        Ok(())
    }

    fn check_layer_index(&self, i: usize) -> Result<()> {
        if i >= self.layers.len() {
            return input(format!(
                "layer index {i} out of range ({} layers)",
                self.layers.len()
            ));
        }
        Ok(())
    }

    fn check_images(&self, images: &[Option<FrameImage>]) -> Result<()> {
        if images.len() != self.layers.len() {
            return input(format!(
                "one image per layer required: got {}, sprite has {} layers",
                images.len(),
                self.layers.len()
            ));
        }
        for image in images.iter().flatten() {
            if image.width != self.width || image.height != self.height {
                return input(format!(
                    "frame image {:?} is {}x{}, canvas is {}x{}",
                    image.path, image.width, image.height, self.width, self.height
                ));
            }
        }
        Ok(())
    }

    // ---- frame operations (pure list arithmetic, applied to every layer)

    /// Append an empty frame at the end and select it.
    pub fn add_empty_frame(&mut self) -> usize {
        for layer in &mut self.layers {
            layer.frames.push(Frame::empty());
        }
        self.current_frame = self.frame_count() - 1;
        self.current_frame
    }

    /// Insert a frame after `i` (one caller-supplied image per layer,
    /// `None` for an empty cell) and select it.
    pub fn insert_frame_after(
        &mut self,
        i: usize,
        images: Vec<Option<FrameImage>>,
    ) -> Result<usize> {
        self.check_frame_index(i)?;
        self.check_images(&images)?;
        for (layer, image) in self.layers.iter_mut().zip(images) {
            layer.frames.insert(
                i + 1,
                Frame {
                    image,
                    visible_in_preview: true,
                },
            );
        }
        self.current_frame = i + 1;
        Ok(self.current_frame)
    }

    /// Duplicate frame `i` directly after it and select the copy.
    pub fn duplicate_frame(&mut self, i: usize) -> Result<usize> {
        self.check_frame_index(i)?;
        for layer in &mut self.layers {
            let copy = layer.frames[i].clone();
            layer.frames.insert(i + 1, copy);
        }
        self.current_frame = i + 1;
        Ok(self.current_frame)
    }

    /// Delete frame `i`. The current frame becomes the previous one
    /// (or the new first frame). Deleting the only frame refuses.
    pub fn delete_frame(&mut self, i: usize) -> Result<()> {
        self.check_frame_index(i)?;
        if self.frame_count() == 1 {
            return input("cannot delete the only frame");
        }
        for layer in &mut self.layers {
            layer.frames.remove(i);
        }
        self.current_frame = i.saturating_sub(1).min(self.frame_count() - 1);
        Ok(())
    }

    /// Move a frame by drag (`from` -> `to`), in every layer.
    pub fn reorder_frame(&mut self, from: usize, to: usize) -> Result<()> {
        self.check_frame_index(from)?;
        self.check_frame_index(to)?;
        if from != to {
            for layer in &mut self.layers {
                let frame = layer.frames.remove(from);
                layer.frames.insert(to, frame);
            }
        }
        self.current_frame = to;
        Ok(())
    }

    /// Toggle preview visibility only; export still includes the frame.
    pub fn set_frame_visible(&mut self, i: usize, visible: bool) -> Result<()> {
        self.check_frame_index(i)?;
        for layer in &mut self.layers {
            layer.frames[i].visible_in_preview = visible;
        }
        Ok(())
    }

    // ---- layer operations (top layer first; "above" = smaller index)

    fn fresh_layer_name(&self) -> String {
        let mut n = self.layers.len() + 1;
        loop {
            let candidate = format!("Layer {n}");
            if self.layers.iter().all(|l| l.name != candidate) {
                return candidate;
            }
            n += 1;
        }
    }

    /// Add an empty layer above the current one and select it.
    pub fn add_layer(&mut self) -> usize {
        let name = self.fresh_layer_name();
        let frames = vec![Frame::empty(); self.frame_count()];
        self.layers
            .insert(self.current_layer, Layer::new(name, frames));
        self.current_layer
    }

    /// Duplicate the current layer above itself, named "<name> (clone)".
    pub fn duplicate_layer(&mut self) -> usize {
        let mut copy = self.layers[self.current_layer].clone();
        copy.name = format!("{} (clone)", copy.name);
        self.layers.insert(self.current_layer, copy);
        self.current_layer
    }

    /// Rename a layer; an empty name keeps the old one.
    pub fn rename_layer(&mut self, i: usize, name: impl Into<String>) -> Result<()> {
        self.check_layer_index(i)?;
        let name = name.into();
        if !name.trim().is_empty() {
            self.layers[i].name = name;
        }
        Ok(())
    }

    /// Move the current layer one step up (towards the top).
    pub fn move_layer_up(&mut self) -> Result<usize> {
        if self.current_layer == 0 {
            return input("current layer is already the top layer");
        }
        self.layers.swap(self.current_layer, self.current_layer - 1);
        self.current_layer -= 1;
        Ok(self.current_layer)
    }

    /// Move the current layer one step down (towards the bottom).
    pub fn move_layer_down(&mut self) -> Result<usize> {
        if self.current_layer + 1 >= self.layers.len() {
            return input("current layer is already the bottom layer");
        }
        self.layers.swap(self.current_layer, self.current_layer + 1);
        self.current_layer += 1;
        Ok(self.current_layer)
    }

    /// Move the current layer to the very top / bottom (shift-move).
    pub fn move_layer_to_top(&mut self) -> usize {
        let layer = self.layers.remove(self.current_layer);
        self.layers.insert(0, layer);
        self.current_layer = 0;
        0
    }

    pub fn move_layer_to_bottom(&mut self) -> usize {
        let layer = self.layers.remove(self.current_layer);
        self.layers.push(layer);
        self.current_layer = self.layers.len() - 1;
        self.current_layer
    }

    /// Merge the current layer down into the one below it, keeping the
    /// upper layer's name. Structural only: pixels are never composited
    /// here, so a cell keeps the upper image when present, else the lower.
    /// Merge-down on the bottom layer refuses.
    pub fn merge_down(&mut self) -> Result<usize> {
        if self.current_layer + 1 >= self.layers.len() {
            return input("cannot merge down: current layer is the bottom layer");
        }
        let upper = self.layers.remove(self.current_layer);
        let lower = &mut self.layers[self.current_layer];
        for (cell, upper_cell) in lower.frames.iter_mut().zip(upper.frames) {
            if upper_cell.image.is_some() {
                cell.image = upper_cell.image;
            }
        }
        lower.name = upper.name;
        lower.opacity = upper.opacity;
        Ok(self.current_layer)
    }

    /// Delete the current layer and select the one below it (or the new
    /// bottom layer). Deleting the only layer refuses.
    pub fn delete_layer(&mut self) -> Result<usize> {
        if self.layers.len() == 1 {
            return input("cannot delete the only layer");
        }
        self.layers.remove(self.current_layer);
        self.current_layer = self.current_layer.min(self.layers.len() - 1);
        Ok(self.current_layer)
    }

    pub fn set_opacity(&mut self, i: usize, opacity: f32) -> Result<()> {
        self.check_layer_index(i)?;
        if !opacity.is_finite() || !(0.0..=1.0).contains(&opacity) {
            return input(format!("opacity {opacity} is outside 0.0..=1.0"));
        }
        self.layers[i].opacity = opacity;
        Ok(())
    }

    // ---- preview timing (Lane A plan: frame_at(t) is a pure function)

    /// Which frame the preview shows at `t_ms`: visible frames only,
    /// looping at `fps` — `visible[floor(t * fps / 1000) % visible_len]`.
    pub fn preview_frame_at_ms(&self, t_ms: u64) -> Result<usize> {
        let visible = self.visible_frames();
        if visible.is_empty() {
            return input("preview has no visible frames (all frames hidden)");
        }
        let step = (t_ms * self.fps as u64) / 1000;
        Ok(visible[(step as usize) % visible.len()])
    }

    // ---- export plans (data only; encoding is refused below)

    /// Animated-GIF plan. Transparency rule: a transparent colour is used
    /// only when the sprite has < 256 colours AND no layer opacity < 1;
    /// otherwise transparent pixels render on white. A warning is recorded
    /// at >= 256 colours. All frames export, hidden included.
    pub fn plan_gif(&self, colours: u32, looping: bool) -> Result<ExportPlan> {
        self.validate()?;
        let transparent = colours < 256 && self.layers.iter().all(|l| l.opacity == 1.0);
        Ok(ExportPlan {
            kind: ExportKind::Gif {
                looping,
                colours,
                transparent,
                white_background: !transparent,
                colour_warning: colours >= 256,
            },
            filename: format!("{}.gif", self.title),
            frame_count: self.frame_count(),
            fps: self.fps,
            duration_ms: self.duration_ms(),
            width: self.width,
            height: self.height,
        })
    }

    fn sheet_grid(&self, columns: Option<u32>, scale: u32) -> Result<(u32, u32)> {
        if scale == 0 || scale > MAX_SHEET_SCALE {
            return input(format!(
                "spritesheet scale must be in 1..={MAX_SHEET_SCALE}"
            ));
        }
        let frames = self.frame_count() as u32;
        let columns = match columns {
            Some(c) => {
                if c == 0 || c > frames {
                    return input(format!("spritesheet columns must be in 1..={frames}"));
                }
                c
            }
            // Best fit: smallest square-ish grid.
            None => {
                let mut c = 1;
                while c * c < frames {
                    c += 1;
                }
                c
            }
        };
        let rows = frames.div_ceil(columns);
        Ok((columns, rows))
    }

    /// PNG spritesheet plan: grid of all frames, scale 1x–32x with pixels
    /// replicated, never smoothed.
    pub fn plan_spritesheet(&self, columns: Option<u32>, scale: u32) -> Result<ExportPlan> {
        self.validate()?;
        let (columns, rows) = self.sheet_grid(columns, scale)?;
        Ok(ExportPlan {
            kind: ExportKind::Spritesheet {
                columns,
                rows,
                scale,
            },
            filename: format!("{}.png", self.title),
            frame_count: self.frame_count(),
            fps: self.fps,
            duration_ms: self.duration_ms(),
            width: self.width * columns * scale,
            height: self.height * rows * scale,
        })
    }

    /// PixiJS movie plan: spritesheet PNG + JSON frame metadata, as data.
    pub fn plan_pixi(&self, columns: Option<u32>, scale: u32) -> Result<ExportPlan> {
        self.validate()?;
        let (columns, rows) = self.sheet_grid(columns, scale)?;
        Ok(ExportPlan {
            kind: ExportKind::PixiMovie {
                columns,
                rows,
                scale,
            },
            filename: format!("{}.zip", self.title),
            frame_count: self.frame_count(),
            fps: self.fps,
            duration_ms: self.duration_ms(),
            width: self.width * columns * scale,
            height: self.height * rows * scale,
        })
    }

    /// Single-frame PNG plan: `<title>-<n>.png` (1-based, as in the editor).
    pub fn plan_single_png(&self, frame: usize) -> Result<ExportPlan> {
        self.validate()?;
        self.check_frame_index(frame)?;
        Ok(ExportPlan {
            kind: ExportKind::SinglePng { frame },
            filename: format!("{}-{}.png", self.title, frame + 1),
            frame_count: 1,
            fps: self.fps,
            duration_ms: 1000 / self.fps as u64,
            width: self.width,
            height: self.height,
        })
    }

    // ---- honest refusals

    pub fn draw(&self) -> Result<()> {
        unsupported("pixel drawing / rasterisation")
    }
    pub fn transform(&self) -> Result<()> {
        unsupported("transform tools (crop/flip/rotate/center/clone)")
    }
    pub fn encode_gif(&self) -> Result<()> {
        unsupported("GIF encoding (the GIF export is a plan only)")
    }
    pub fn render_spritesheet(&self) -> Result<()> {
        unsupported("PNG spritesheet rendering (the sheet is a plan only)")
    }
    pub fn import_piskel(&self) -> Result<()> {
        unsupported(".piskel import (the ZIP format is not read here)")
    }
    pub fn export_piskel(&self) -> Result<()> {
        unsupported(".piskel export (the ZIP format is not written here)")
    }
    pub fn render_onion_skin(&self) -> Result<()> {
        unsupported("onion-skin rendering (authoring-only data)")
    }
    pub fn play_preview(&self) -> Result<()> {
        unsupported("preview playback (the preview is a Lane A timing plan)")
    }
    pub fn transcribe(&self) -> Result<()> {
        unsupported("transcribe (a sprite has no audio)")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExportKind {
    Gif {
        looping: bool,
        colours: u32,
        transparent: bool,
        white_background: bool,
        colour_warning: bool,
    },
    Spritesheet {
        columns: u32,
        rows: u32,
        scale: u32,
    },
    PixiMovie {
        columns: u32,
        rows: u32,
        scale: u32,
    },
    SinglePng {
        frame: usize,
    },
}

/// An export plan as data. No file is produced by this shape.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportPlan {
    pub kind: ExportKind,
    pub filename: String,
    /// Frames included in the export — hidden frames included.
    pub frame_count: usize,
    pub fps: u32,
    pub duration_ms: u64,
    pub width: u32,
    pub height: u32,
}

#[cfg(test)]
mod tests {
    use super::super::project::{PiskelProject, State};
    use super::*;

    fn img(name: &str) -> Option<FrameImage> {
        Some(FrameImage::new(name, 16, 16))
    }

    /// 16x16 @12fps, 1 layer, 4 frames, frame 2 hidden from preview.
    fn sprite() -> PiskelSprite {
        let mut s = PiskelSprite::new(16, 16, 12, "hero").unwrap();
        s.layers[0].frames[0].image = img("f0.png");
        s.insert_frame_after(0, vec![img("f1.png")]).unwrap();
        s.insert_frame_after(1, vec![img("f2.png")]).unwrap();
        s.insert_frame_after(2, vec![img("f3.png")]).unwrap();
        s.set_frame_visible(2, false).unwrap();
        s
    }

    #[test]
    fn new_sprite_defaults() {
        let s = PiskelSprite::new(32, 32, 12, "hero").unwrap();
        assert_eq!(s.frame_count(), 1);
        assert_eq!(s.layers.len(), 1);
        assert_eq!(s.layers[0].name, "Layer 1");
        assert_eq!(s.layers[0].opacity, 1.0);
        assert!(!s.onion_skin);
    }

    #[test]
    fn canvas_validation() {
        assert_eq!(
            PiskelSprite::new(0, 16, 12, "x").unwrap_err().mcp_kind(),
            "input"
        );
        assert_eq!(
            PiskelSprite::new(16, 0, 12, "x").unwrap_err().mcp_kind(),
            "input"
        );
        assert_eq!(
            PiskelSprite::new(16, 16, 0, "x").unwrap_err().mcp_kind(),
            "input"
        );
        assert_eq!(
            PiskelSprite::new(16, 16, MAX_FPS + 1, "x")
                .unwrap_err()
                .mcp_kind(),
            "input"
        );
        assert_eq!(
            PiskelSprite::new(16, 16, 12, "  ").unwrap_err().mcp_kind(),
            "input"
        );
    }

    #[test]
    fn frame_count_invariant_across_layers() {
        let mut s = sprite();
        s.add_layer();
        assert_eq!(s.layers[0].frames.len(), s.layers[1].frames.len());
        s.layers[1].frames.pop();
        assert_eq!(s.validate().unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn image_dimensions_checked() {
        let mut s = sprite();
        let bad = vec![Some(FrameImage::new("big.png", 32, 16))];
        assert_eq!(
            s.insert_frame_after(0, bad).unwrap_err().mcp_kind(),
            "input"
        );
        assert_eq!(s.frame_count(), 4);
    }

    #[test]
    fn hidden_frames_skip_preview_but_export() {
        let s = sprite();
        assert_eq!(s.hidden_frames(), vec![2]);
        assert_eq!(s.visible_frames(), vec![0, 1, 3]);
        // 12 fps: t=0 -> f0, 100ms -> step 1 -> f1, 200ms -> step 2 -> f3
        assert_eq!(s.preview_frame_at_ms(0).unwrap(), 0);
        assert_eq!(s.preview_frame_at_ms(100).unwrap(), 1);
        assert_eq!(s.preview_frame_at_ms(200).unwrap(), 3);
        // Export includes the hidden frame: 4 frames, 333 ms.
        let plan = s.plan_gif(16, true).unwrap();
        assert_eq!(plan.frame_count, 4);
        assert_eq!(plan.duration_ms, 333);
    }

    #[test]
    fn hidden_sync_on_delete_and_reorder() {
        let mut s = sprite();
        s.delete_frame(0).unwrap();
        assert_eq!(s.hidden_frames(), vec![1]);
        s.reorder_frame(1, 2).unwrap();
        assert_eq!(s.hidden_frames(), vec![2]);
        assert_eq!(s.current_frame, 2);
    }

    #[test]
    fn frame_op_guards() {
        let mut s = PiskelSprite::new(16, 16, 12, "x").unwrap();
        assert_eq!(s.delete_frame(0).unwrap_err().mcp_kind(), "input");
        assert_eq!(s.duplicate_frame(9).unwrap_err().mcp_kind(), "input");
        s.duplicate_frame(0).unwrap();
        assert_eq!(s.frame_count(), 2);
        assert_eq!(s.current_frame, 1);
    }

    #[test]
    fn layer_ops_and_guards() {
        let mut s = sprite();
        assert_eq!(s.delete_layer().unwrap_err().mcp_kind(), "input");
        assert_eq!(s.merge_down().unwrap_err().mcp_kind(), "input");
        s.add_layer();
        assert_eq!(s.layers.len(), 2);
        assert_eq!(s.current_layer, 0);
        s.duplicate_layer();
        assert!(s.layers[0].name.ends_with("(clone)"));
        s.rename_layer(0, "").unwrap();
        assert!(s.layers[0].name.ends_with("(clone)")); // empty keeps old
        s.rename_layer(0, "top").unwrap();
        assert_eq!(s.layers[0].name, "top");
        s.move_layer_to_bottom();
        assert_eq!(s.layers.last().unwrap().name, "top");
        s.move_layer_up().unwrap();
        s.delete_layer().unwrap();
        assert_eq!(s.layers.len(), 2);
    }

    #[test]
    fn merge_down_keeps_upper_name() {
        let mut s = sprite();
        s.add_layer(); // empty layer above, selected
        s.rename_layer(0, "upper").unwrap();
        s.merge_down().unwrap();
        assert_eq!(s.layers.len(), 1);
        assert_eq!(s.layers[0].name, "upper");
        // Upper cells were empty, so lower images survive structurally.
        assert_eq!(s.layers[0].frames[0].image.as_ref().unwrap().path, "f0.png");
    }

    #[test]
    fn opacity_bounds() {
        let mut s = sprite();
        assert_eq!(s.set_opacity(0, 1.5).unwrap_err().mcp_kind(), "input");
        assert_eq!(s.set_opacity(0, f32::NAN).unwrap_err().mcp_kind(), "input");
        s.set_opacity(0, 0.5).unwrap();
        assert_eq!(s.layers[0].opacity, 0.5);
    }

    #[test]
    fn gif_transparency_rule() {
        let mut s = sprite();
        let plan = s.plan_gif(255, true).unwrap();
        match plan.kind {
            ExportKind::Gif {
                transparent,
                white_background,
                colour_warning,
                ..
            } => {
                assert!(transparent);
                assert!(!white_background);
                assert!(!colour_warning);
            }
            _ => panic!("expected gif plan"),
        }
        // >= 256 colours: no transparency, warning recorded.
        let plan = s.plan_gif(256, false).unwrap();
        match plan.kind {
            ExportKind::Gif {
                transparent,
                white_background,
                colour_warning,
                looping,
                ..
            } => {
                assert!(!transparent);
                assert!(white_background);
                assert!(colour_warning);
                assert!(!looping);
            }
            _ => panic!("expected gif plan"),
        }
        // Any layer opacity < 1 also kills transparency.
        s.set_opacity(0, 0.9).unwrap();
        let plan = s.plan_gif(16, true).unwrap();
        match plan.kind {
            ExportKind::Gif { transparent, .. } => assert!(!transparent),
            _ => panic!("expected gif plan"),
        }
        assert_eq!(plan.filename, "hero.gif");
    }

    #[test]
    fn spritesheet_grid_and_scale() {
        let s = sprite(); // 4 frames
        let plan = s.plan_spritesheet(None, 2).unwrap();
        match plan.kind {
            ExportKind::Spritesheet {
                columns,
                rows,
                scale,
            } => {
                assert_eq!((columns, rows, scale), (2, 2, 2));
            }
            _ => panic!("expected sheet plan"),
        }
        assert_eq!((plan.width, plan.height), (64, 64));
        assert_eq!(
            s.plan_spritesheet(Some(0), 1).unwrap_err().mcp_kind(),
            "input"
        );
        assert_eq!(
            s.plan_spritesheet(Some(5), 1).unwrap_err().mcp_kind(),
            "input"
        );
        assert_eq!(s.plan_spritesheet(None, 0).unwrap_err().mcp_kind(), "input");
        assert_eq!(
            s.plan_spritesheet(None, MAX_SHEET_SCALE + 1)
                .unwrap_err()
                .mcp_kind(),
            "input"
        );
        let pixi = s.plan_pixi(Some(4), 1).unwrap();
        assert_eq!(pixi.filename, "hero.zip");
        let single = s.plan_single_png(2).unwrap();
        assert_eq!(single.filename, "hero-3.png");
    }

    #[test]
    fn workflow_happy_path() {
        let mut p = PiskelProject::new(sprite()).unwrap();
        assert_eq!(p.state, State::CanvasSet);
        p.mark_layers_drawn().unwrap();
        assert_eq!(p.time_preview().unwrap(), vec![0, 1, 3]);
        p.review(6).unwrap();
        assert_eq!(p.state, State::Timed);
        p.review(9).unwrap();
        assert_eq!(p.state, State::Reviewed);
        let plan = p.sprite.plan_gif(16, true).unwrap();
        p.plan_export(plan).unwrap();
        assert_eq!(p.deliver(None).unwrap_err().mcp_kind(), "not_measured");
        let receipt = p.deliver(Some(333)).unwrap();
        assert_eq!(receipt.filename, "hero.gif");
        assert_eq!(receipt.frame_count, 4);
        assert_eq!(p.state, State::Delivered);
    }

    #[test]
    fn workflow_guards_and_review_cancel() {
        // Empty cell blocks LayersDrawn as NotMeasured.
        let s = PiskelSprite::new(16, 16, 12, "x").unwrap();
        let mut p = PiskelProject::new(s).unwrap();
        assert_eq!(
            p.mark_layers_drawn().unwrap_err().mcp_kind(),
            "not_measured"
        );
        assert_eq!(p.review(9).unwrap_err().mcp_kind(), "input");

        let mut p = PiskelProject::new(sprite()).unwrap();
        p.mark_layers_drawn().unwrap();
        p.time_preview().unwrap();
        p.review(5).unwrap();
        p.review(5).unwrap();
        assert_eq!(p.review(5).unwrap_err().mcp_kind(), "cancelled");
        assert_eq!(p.state, State::Cancelled);
    }

    #[test]
    fn delivery_tolerance() {
        let mut p = PiskelProject::new(sprite()).unwrap();
        p.mark_layers_drawn().unwrap();
        p.time_preview().unwrap();
        p.review(10).unwrap();
        let plan = p.sprite.plan_spritesheet(None, 1).unwrap();
        p.plan_export(plan).unwrap();
        assert_eq!(p.deliver(Some(900)).unwrap_err().mcp_kind(), "input");
        assert!(p.deliver(Some(400)).is_ok()); // 333 planned, within 150 ms
    }

    #[test]
    fn refusals_are_unsupported() {
        let s = sprite();
        for err in [
            s.draw().unwrap_err(),
            s.transform().unwrap_err(),
            s.encode_gif().unwrap_err(),
            s.render_spritesheet().unwrap_err(),
            s.import_piskel().unwrap_err(),
            s.export_piskel().unwrap_err(),
            s.render_onion_skin().unwrap_err(),
            s.play_preview().unwrap_err(),
            s.transcribe().unwrap_err(),
        ] {
            assert_eq!(err.mcp_kind(), "unsupported");
        }
    }
}
