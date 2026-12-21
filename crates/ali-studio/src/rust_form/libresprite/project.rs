//! Sprite project + workflow state machine (merge round 13 prep).
//!
//! Rust-form workflow shape only — NOT a port, clone, or importer of
//! LibreSprite (LibreSprite/LibreSprite, GPL-2.0-only, reference
//! only). No LibreSprite code, text, asset, or file-format parser
//! was copied or consulted. Cels are caller-supplied stills;
//! nothing is drawn, rasterised, or rendered here, and there is
//! NO `.ase`/`.aseprite` reader or writer — `.ase` cel paths are
//! refused `Unsupported` in `SpriteProject::validate`.
//!
//! Shape: canvas (W x H, colour mode) -> layers bottom->top
//! (visible/opacity/blend, one cel slot per frame, `None` =
//! transparent empty cell) -> frames with per-frame `duration_ms`
//! (variable durations are the timeline; boundaries at cumulative
//! sums, never an fps grid) -> frame tags (see `tags.rs`) ->
//! palette as data (never applied to pixels). Pure functions of
//! time (Lane A `seek(t)` contract): `frame_at`, `frame_start_ms`,
//! `cel_at`, `frame_state`, `onion_skin_frames` (authoring data).
//! Workflow: Empty -> CanvasSet -> LayersAdded -> Timed (validates
//! + every cel image must exist) -> Reviewed (shared gate, bar
//! 8/10, max 3 rounds, 3rd failure -> `Cancelled`) ->
//! ExportPlanned -> Delivered (measured duration only, +-150 ms).
//!
//! DEDUP at merge: the work dir's `SpriteError`/`ErrorKind` and
//! local `Result` are dropped for the crate's single
//! `driver_common::DriverError` (String variants, `Cancelled`
//! unit — cancelled messages are not preserved, motion-design
//! precedent) via `crate::rust_form::Result`; the local review
//! counter is dropped for the shared `ReviewGate`/`AxisScore`
//! (bar 8, max 3 rounds). Observable review semantics preserved
//! on top of the shared gate: a score of 0 is recorded as axis 1
//! (round-9 precedent; still below bar 8), a below-bar round is
//! `Input`, the 3rd failed round is `Cancelled` and cancels the
//! workflow, and any later action is `Cancelled`.
//! `review_rounds` stays a public field synced to the gate.

use std::path::Path;

use crate::driver_common::DriverError;
use crate::rust_form::{AxisScore, Result, ReviewGate};
use crate::tools::export::Preset;

use super::export::ExportPlan;
use super::tags::FrameTag;
use super::{MAX_REVIEW_ROUNDS, REVIEW_BAR};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColourMode {
    Rgb,
    Indexed,
    Grayscale,
}

impl ColourMode {
    pub fn parse(name: &str) -> Result<Self> {
        match name {
            "rgb" => Ok(ColourMode::Rgb),
            "indexed" => Ok(ColourMode::Indexed),
            "grayscale" => Ok(ColourMode::Grayscale),
            other => Err(DriverError::Input(format!(
                "unknown colour mode '{other}' (rgb | indexed | grayscale)"
            ))),
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            ColourMode::Rgb => "rgb",
            ColourMode::Indexed => "indexed",
            ColourMode::Grayscale => "grayscale",
        }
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
        match name {
            "normal" => Ok(BlendMode::Normal),
            "multiply" => Ok(BlendMode::Multiply),
            "screen" => Ok(BlendMode::Screen),
            "overlay" => Ok(BlendMode::Overlay),
            "darken" => Ok(BlendMode::Darken),
            "lighten" => Ok(BlendMode::Lighten),
            other => Err(DriverError::Input(format!(
                "unknown blend mode '{other}' (normal | multiply | screen | overlay | darken | lighten)"
            ))),
        }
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Canvas {
    pub width: u32,
    pub height: u32,
    pub colour_mode: ColourMode,
}

/// One frame slot. Frames are time, not pictures: the picture is the cel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Frame {
    pub duration_ms: u32,
}

/// A caller-supplied still at one (layer, frame) intersection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cel {
    pub image: String,
}

impl Cel {
    pub fn new(image: impl Into<String>) -> Self {
        Self {
            image: image.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Layer {
    pub name: String,
    pub visible: bool,
    pub opacity: f32,
    pub blend: BlendMode,
    /// One slot per frame; `None` is an empty (transparent) cell.
    pub cels: Vec<Option<Cel>>,
}

/// Indexed colour table, stored as data only; never applied to pixels.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Palette {
    pub colours: Vec<String>, // "#RRGGBB"
}

/// A sprite project: canvas + layer x frame cel grid + tags.
#[derive(Debug, Clone, PartialEq)]
pub struct SpriteProject {
    pub canvas: Canvas,
    /// Preview hint only; per-frame durations rule the timeline.
    pub fps_hint: u32,
    pub layers: Vec<Layer>, // bottom -> top
    pub frames: Vec<Frame>,
    pub tags: Vec<FrameTag>,
    pub palette: Option<Palette>,
}

/// One visible cel in a frame's stack (bottom -> top order).
#[derive(Debug, Clone, PartialEq)]
pub struct VisibleCel<'a> {
    pub layer_name: &'a str,
    pub image: &'a str,
    pub opacity: f32,
    pub blend: BlendMode,
}

impl SpriteProject {
    pub fn validate(&self) -> Result<()> {
        if self.canvas.width == 0 || self.canvas.height == 0 {
            return Err(DriverError::Input(
                "canvas width/height must be >= 1".to_string(),
            ));
        }
        if !(1..=120).contains(&self.fps_hint) {
            return Err(DriverError::Input(
                "fps_hint must be in 1..=120".to_string(),
            ));
        }
        if self.layers.is_empty() {
            return Err(DriverError::Input(
                "at least 1 layer is required".to_string(),
            ));
        }
        if self.frames.is_empty() {
            return Err(DriverError::Input(
                "at least 1 frame is required".to_string(),
            ));
        }
        for (i, frame) in self.frames.iter().enumerate() {
            if frame.duration_ms == 0 {
                return Err(DriverError::Input(format!(
                    "frame {i} duration_ms must be >= 1"
                )));
            }
        }
        let mut layer_names = Vec::new();
        for layer in &self.layers {
            if layer.name.is_empty() {
                return Err(DriverError::Input(
                    "layer name must not be empty".to_string(),
                ));
            }
            if layer_names.contains(&layer.name.as_str()) {
                return Err(DriverError::Input(format!(
                    "duplicate layer name '{}'",
                    layer.name
                )));
            }
            layer_names.push(layer.name.as_str());
            if !(0.0..=1.0).contains(&layer.opacity) || !layer.opacity.is_finite() {
                return Err(DriverError::Input(format!(
                    "layer '{}' opacity must be in 0.0..=1.0",
                    layer.name
                )));
            }
            if layer.cels.len() != self.frames.len() {
                return Err(DriverError::Input(format!(
                    "layer '{}' has {} cel slots for {} frames",
                    layer.name,
                    layer.cels.len(),
                    self.frames.len()
                )));
            }
            for cel in layer.cels.iter().flatten() {
                if cel.image.is_empty() {
                    return Err(DriverError::Input(format!(
                        "layer '{}' has a cel with an empty image path",
                        layer.name
                    )));
                }
                let lower = cel.image.to_ascii_lowercase();
                if lower.ends_with(".ase") || lower.ends_with(".aseprite") {
                    return Err(DriverError::Unsupported(
                        ".ase/.aseprite import/export is refused: no .ase reader or writer exists in Ali Studio (GPL reference only)"
                            .to_string(),
                    ));
                }
            }
        }
        // Tags: in range, sorted, non-overlapping, unique names.
        let mut prev_to: Option<usize> = None;
        let mut tag_names = Vec::new();
        for tag in &self.tags {
            if tag.name.is_empty() {
                return Err(DriverError::Input("tag name must not be empty".to_string()));
            }
            if tag_names.contains(&tag.name.as_str()) {
                return Err(DriverError::Input(format!(
                    "duplicate tag name '{}'",
                    tag.name
                )));
            }
            tag_names.push(tag.name.as_str());
            if tag.from_frame > tag.to_frame {
                return Err(DriverError::Input(format!(
                    "tag '{}' from_frame {} > to_frame {}",
                    tag.name, tag.from_frame, tag.to_frame
                )));
            }
            if tag.to_frame >= self.frames.len() {
                return Err(DriverError::Input(format!(
                    "tag '{}' range {}..={} is outside 0..{}",
                    tag.name,
                    tag.from_frame,
                    tag.to_frame,
                    self.frames.len()
                )));
            }
            if let Some(prev) = prev_to {
                if tag.from_frame <= prev {
                    return Err(DriverError::Input(format!(
                        "tag '{}' overlaps or is out of order (starts {}, previous ends {})",
                        tag.name, tag.from_frame, prev
                    )));
                }
            }
            prev_to = Some(tag.to_frame);
            if tag.loops == Some(0) {
                return Err(DriverError::Input(format!(
                    "tag '{}' loops must be >= 1 when set",
                    tag.name
                )));
            }
        }
        if let Some(palette) = &self.palette {
            if palette.colours.is_empty() || palette.colours.len() > 256 {
                return Err(DriverError::Input(
                    "palette must hold 1..=256 colours".to_string(),
                ));
            }
            for colour in &palette.colours {
                let hex = colour.strip_prefix('#').unwrap_or("");
                if hex.len() != 6 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
                    return Err(DriverError::Input(format!(
                        "palette colour '{colour}' is not #RRGGBB"
                    )));
                }
            }
        }
        Ok(())
    }

    /// Every cel image must be a caller-supplied path that exists;
    /// a missing image is `Input`, never silently skipped.
    pub fn validate_images_exist(&self) -> Result<()> {
        for layer in &self.layers {
            for cel in layer.cels.iter().flatten() {
                if !Path::new(&cel.image).is_file() {
                    return Err(DriverError::Input(format!(
                        "cel image '{}' (layer '{}') does not exist",
                        cel.image, layer.name
                    )));
                }
            }
        }
        Ok(())
    }

    pub fn total_duration_ms(&self) -> u64 {
        self.frames.iter().map(|f| u64::from(f.duration_ms)).sum()
    }

    /// Cumulative start time of a frame (variable durations, no fps grid).
    pub fn frame_start_ms(&self, frame: usize) -> Result<u64> {
        if frame >= self.frames.len() {
            return Err(DriverError::Input(format!(
                "frame {frame} is outside 0..{}",
                self.frames.len()
            )));
        }
        Ok(self.frames[..frame]
            .iter()
            .map(|f| u64::from(f.duration_ms))
            .sum())
    }

    /// Which frame is showing at `ms` (cumulative-duration walk).
    pub fn frame_at(&self, ms: u64) -> Result<usize> {
        let total = self.total_duration_ms();
        if ms >= total {
            return Err(DriverError::Input(format!(
                "ms {ms} is outside the sprite duration 0..{total}"
            )));
        }
        let mut acc = 0u64;
        for (i, frame) in self.frames.iter().enumerate() {
            acc += u64::from(frame.duration_ms);
            if ms < acc {
                return Ok(i);
            }
        }
        unreachable!("ms < total guarantees a frame")
    }

    pub fn cel_at(&self, layer: usize, frame: usize) -> Result<Option<&Cel>> {
        let layer_ref = self.layers.get(layer).ok_or_else(|| {
            DriverError::Input(format!("layer {layer} is outside 0..{}", self.layers.len()))
        })?;
        if frame >= self.frames.len() {
            return Err(DriverError::Input(format!(
                "frame {frame} is outside 0..{}",
                self.frames.len()
            )));
        }
        Ok(layer_ref.cels[frame].as_ref())
    }

    /// The visible cel stack at a frame, bottom -> top, skipping
    /// invisible layers and empty cells. Lane A `seek(t)` input.
    pub fn frame_state(&self, frame: usize) -> Result<Vec<VisibleCel<'_>>> {
        if frame >= self.frames.len() {
            return Err(DriverError::Input(format!(
                "frame {frame} is outside 0..{}",
                self.frames.len()
            )));
        }
        let mut stack = Vec::new();
        for layer in &self.layers {
            if !layer.visible {
                continue;
            }
            if let Some(cel) = &layer.cels[frame] {
                stack.push(VisibleCel {
                    layer_name: &layer.name,
                    image: &cel.image,
                    opacity: layer.opacity,
                    blend: layer.blend,
                });
            }
        }
        Ok(stack)
    }

    /// Onion-skin neighbour frames, as authoring data only.
    /// Ghosts never render into the delivered clip.
    pub fn onion_skin_frames(
        &self,
        frame: usize,
        before: usize,
        after: usize,
    ) -> Result<Vec<usize>> {
        if frame >= self.frames.len() {
            return Err(DriverError::Input(format!(
                "frame {frame} is outside 0..{}",
                self.frames.len()
            )));
        }
        let start = frame.saturating_sub(before);
        let end = (frame + after).min(self.frames.len() - 1);
        Ok((start..=end).filter(|&f| f != frame).collect())
    }
}

// ---------------------------------------------------------------------------
// Honest refusals (all `Unsupported`, never faked)
// ---------------------------------------------------------------------------

pub fn render() -> Result<()> {
    Err(DriverError::Unsupported(
        "rendering a sprite project is unsupported: no rasteriser; use the Lane A export plan"
            .to_string(),
    ))
}
pub fn import_ase() -> Result<()> {
    Err(DriverError::Unsupported(
        ".ase/.aseprite import is unsupported: no .ase reader may be built (GPL reference only)"
            .to_string(),
    ))
}
pub fn export_ase() -> Result<()> {
    Err(DriverError::Unsupported(
        ".ase/.aseprite export is unsupported: no .ase writer may be built (GPL reference only)"
            .to_string(),
    ))
}
pub fn draw_pixels() -> Result<()> {
    Err(DriverError::Unsupported(
        "drawing/editing pixels is unsupported: cels are caller-supplied stills".to_string(),
    ))
}
pub fn render_onion_skin() -> Result<()> {
    Err(DriverError::Unsupported(
        "onion-skin rendering is unsupported: authoring aid only, never rendered".to_string(),
    ))
}
pub fn import_sprite_sheet() -> Result<()> {
    Err(DriverError::Unsupported(
        "sprite-sheet import is unsupported: no image processing in this shape".to_string(),
    ))
}
pub fn run_script() -> Result<()> {
    Err(DriverError::Unsupported(
        "scripting is unsupported: scripts are never executed".to_string(),
    ))
}
pub fn transcribe() -> Result<()> {
    Err(DriverError::Unsupported(
        "transcribe is unsupported: no audio in a sprite project".to_string(),
    ))
}

// ---------------------------------------------------------------------------
// Workflow state machine
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Empty,
    CanvasSet,
    LayersAdded,
    Timed,
    Reviewed,
    ExportPlanned,
    Delivered,
    Cancelled,
}

#[derive(Debug)]
pub struct Workflow {
    pub state: State,
    project: Option<SpriteProject>,
    /// Synced to `gate.rounds_used` (shotcut precedent, round 9).
    pub review_rounds: u8,
    /// Shared review gate (bar 8, max 3 rounds).
    pub gate: ReviewGate,
    pub export_plan: Option<ExportPlan>,
}

impl Default for Workflow {
    fn default() -> Self {
        Self::new()
    }
}

impl Workflow {
    pub fn new() -> Self {
        Self {
            state: State::Empty,
            project: None,
            review_rounds: 0,
            gate: ReviewGate::new(REVIEW_BAR, MAX_REVIEW_ROUNDS).expect("bar 8, max 3 are valid"),
            export_plan: None,
        }
    }

    fn require(&self, expected: State, action: &str) -> Result<()> {
        if self.state == State::Cancelled {
            return Err(DriverError::Cancelled);
        }
        if self.state != expected {
            return Err(DriverError::Input(format!(
                "cannot {action} in state {:?}; expected {:?}",
                self.state, expected
            )));
        }
        Ok(())
    }

    pub fn set_canvas(&mut self, project: SpriteProject) -> Result<()> {
        self.require(State::Empty, "set canvas")?;
        if project.canvas.width == 0 || project.canvas.height == 0 {
            return Err(DriverError::Input(
                "canvas width/height must be >= 1".to_string(),
            ));
        }
        self.project = Some(project);
        self.state = State::CanvasSet;
        Ok(())
    }

    pub fn add_layers(&mut self) -> Result<()> {
        self.require(State::CanvasSet, "add layers")?;
        let project = self.project.as_ref().expect("canvas set");
        if project.layers.is_empty() {
            return Err(DriverError::Input(
                "at least 1 layer is required".to_string(),
            ));
        }
        self.state = State::LayersAdded;
        Ok(())
    }

    /// Timing is validated here, including that every cel image exists.
    pub fn time_frames(&mut self) -> Result<()> {
        self.require(State::LayersAdded, "time frames")?;
        let project = self.project.as_ref().expect("canvas set");
        project.validate()?;
        project.validate_images_exist()?;
        self.state = State::Timed;
        Ok(())
    }

    /// Review bar 8/10, max 3 rounds; 3rd failed round cancels.
    /// Semantics on the shared gate: see the module doc.
    pub fn review(&mut self, score: u8) -> Result<()> {
        self.require(State::Timed, "review")?;
        if score > 10 {
            return Err(DriverError::Input(
                "review score must be in 0..=10".to_string(),
            ));
        }
        // A score of 0 is recorded as axis 1 (shared axes are 1..=10).
        let passed = match self
            .gate
            .record_round(vec![AxisScore::new("overall", score.max(1))?])
        {
            Ok(p) => p,
            // The shared gate refuses a round past the cap as
            // Unsupported; here that is a cancellation.
            Err(_) => {
                self.state = State::Cancelled;
                return Err(DriverError::Cancelled);
            }
        };
        self.review_rounds = self.gate.rounds_used;
        if passed {
            self.state = State::Reviewed;
            return Ok(());
        }
        if self.review_rounds >= MAX_REVIEW_ROUNDS {
            self.state = State::Cancelled;
            return Err(DriverError::Cancelled);
        }
        Err(DriverError::Input(format!(
            "review score {score}/10 is below the {REVIEW_BAR}/10 bar (round {} of {MAX_REVIEW_ROUNDS})",
            self.review_rounds
        )))
    }

    pub fn plan_export(&mut self, preset: Preset, upscale: u32) -> Result<ExportPlan> {
        self.require(State::Reviewed, "plan export")?;
        let plan = self
            .project
            .as_ref()
            .expect("canvas set")
            .export_plan(preset, upscale)?;
        self.export_plan = Some(plan.clone());
        self.state = State::ExportPlanned;
        Ok(plan)
    }

    /// Delivery only from a caller-supplied measured duration (+-150 ms).
    pub fn deliver(&mut self, measured_ms: Option<u64>) -> Result<()> {
        self.require(State::ExportPlanned, "deliver")?;
        let measured = measured_ms.ok_or_else(|| {
            DriverError::NotMeasured(
                "delivery needs a measured duration; none supplied".to_string(),
            )
        })?;
        let planned = self
            .export_plan
            .as_ref()
            .expect("export planned")
            .duration_ms;
        if measured.abs_diff(planned) > 150 {
            return Err(DriverError::Input(format!(
                "measured duration {measured} ms differs from planned {planned} ms by more than 150 ms"
            )));
        }
        self.state = State::Delivered;
        Ok(())
    }

    pub fn project(&self) -> Option<&SpriteProject> {
        self.project.as_ref()
    }
}

/// Shared test fixture: 4 frames 100+500+100+200 = 900 ms, two
/// layers (one invisible, one empty cell), tags idle/walk.
#[cfg(test)]
pub(crate) fn test_project(dir: &Path) -> SpriteProject {
    use super::tags::AniDir;

    fn still(dir: &Path, name: &str) -> String {
        let path = dir.join(name);
        std::fs::write(&path, b"caller-supplied still").unwrap();
        path.to_string_lossy().into_owned()
    }
    SpriteProject {
        canvas: Canvas {
            width: 32,
            height: 32,
            colour_mode: ColourMode::Indexed,
        },
        fps_hint: 12,
        frames: vec![
            Frame { duration_ms: 100 },
            Frame { duration_ms: 500 },
            Frame { duration_ms: 100 },
            Frame { duration_ms: 200 },
        ],
        layers: vec![
            Layer {
                name: "body".into(),
                visible: true,
                opacity: 1.0,
                blend: BlendMode::Normal,
                cels: vec![
                    Some(Cel::new(still(dir, "body0.png"))),
                    Some(Cel::new(still(dir, "body1.png"))),
                    Some(Cel::new(still(dir, "body2.png"))),
                    None,
                ],
            },
            Layer {
                name: "shadow".into(),
                visible: false,
                opacity: 0.5,
                blend: BlendMode::Multiply,
                cels: vec![Some(Cel::new(still(dir, "shadow0.png"))), None, None, None],
            },
        ],
        tags: vec![
            FrameTag {
                name: "idle".into(),
                from_frame: 0,
                to_frame: 1,
                direction: AniDir::Forward,
                loops: Some(2),
            },
            FrameTag {
                name: "walk".into(),
                from_frame: 2,
                to_frame: 3,
                direction: AniDir::PingPong,
                loops: None,
            },
        ],
        palette: Some(Palette {
            colours: vec!["#000000".into(), "#FFCC00".into()],
        }),
    }
}

#[cfg(test)]
pub(crate) fn test_dir(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "libresprite-rust-form-test-{}-{tag}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::export::lookup_preset;

    #[test]
    fn cumulative_ms_frame_lookup() {
        let dir = test_dir("lookup");
        let p = test_project(&dir);
        p.validate().unwrap();
        assert_eq!(p.total_duration_ms(), 900);
        assert_eq!(p.frame_at(0).unwrap(), 0);
        assert_eq!(p.frame_at(99).unwrap(), 0);
        assert_eq!(p.frame_at(100).unwrap(), 1); // the 500 ms hold
        assert_eq!(p.frame_at(599).unwrap(), 1);
        assert_eq!(p.frame_at(600).unwrap(), 2);
        assert_eq!(p.frame_at(899).unwrap(), 3);
        assert_eq!(p.frame_at(900).unwrap_err().mcp_kind(), "input");
        assert_eq!(p.frame_start_ms(2).unwrap(), 600);
    }

    #[test]
    fn frame_state_skips_invisible_and_empty() {
        let dir = test_dir("state");
        let p = test_project(&dir);
        let stack = p.frame_state(0).unwrap();
        assert_eq!(stack.len(), 1); // shadow layer invisible
        assert_eq!(stack[0].layer_name, "body");
        assert!(p.frame_state(3).unwrap().is_empty()); // empty cell = transparent
        assert_eq!(p.frame_state(4).unwrap_err().mcp_kind(), "input");
        assert!(p.cel_at(0, 3).unwrap().is_none());
    }

    #[test]
    fn validation_refusals() {
        let dir = test_dir("validate");
        let mut p = test_project(&dir);
        p.frames[0].duration_ms = 0;
        assert_eq!(p.validate().unwrap_err().mcp_kind(), "input");

        let mut p = test_project(&dir);
        p.tags[1].from_frame = 1; // overlaps idle 0..=1
        assert_eq!(p.validate().unwrap_err().mcp_kind(), "input");

        let mut p = test_project(&dir);
        p.tags[0].to_frame = 9; // out of range
        assert_eq!(p.validate().unwrap_err().mcp_kind(), "input");

        let mut p = test_project(&dir);
        p.layers[0].opacity = 1.5;
        assert_eq!(p.validate().unwrap_err().mcp_kind(), "input");

        let mut p = test_project(&dir);
        p.layers[0].cels.pop(); // wrong slot count
        assert_eq!(p.validate().unwrap_err().mcp_kind(), "input");

        let mut p = test_project(&dir);
        p.layers[0].cels[0] = Some(Cel::new("hero.ase"));
        assert_eq!(p.validate().unwrap_err().mcp_kind(), "unsupported");

        let mut p = test_project(&dir);
        p.layers[0].cels[0] = Some(Cel::new("hero.ASEPRITE"));
        assert_eq!(p.validate().unwrap_err().mcp_kind(), "unsupported");

        let mut p = test_project(&dir);
        p.palette = Some(Palette {
            colours: vec!["red".into()],
        });
        assert_eq!(p.validate().unwrap_err().mcp_kind(), "input");

        assert_eq!(BlendMode::parse("vivid").unwrap_err().mcp_kind(), "input");
        assert_eq!(ColourMode::parse("cmyk").unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn missing_cel_image_is_input() {
        let dir = test_dir("missing");
        let mut p = test_project(&dir);
        p.validate_images_exist().unwrap();
        p.layers[0].cels[0] = Some(Cel::new(
            dir.join("nope.png").to_string_lossy().into_owned(),
        ));
        assert_eq!(p.validate_images_exist().unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn onion_skin_is_data_only() {
        let dir = test_dir("onion");
        let p = test_project(&dir);
        assert_eq!(p.onion_skin_frames(1, 1, 2).unwrap(), vec![0, 2, 3]);
        assert_eq!(p.onion_skin_frames(0, 2, 1).unwrap(), vec![1]);
        assert_eq!(render_onion_skin().unwrap_err().mcp_kind(), "unsupported");
    }

    #[test]
    fn workflow_happy_path_and_review_gate() {
        let dir = test_dir("workflow");
        let mut wf = Workflow::new();
        wf.set_canvas(test_project(&dir)).unwrap();
        wf.add_layers().unwrap();
        wf.time_frames().unwrap();
        assert_eq!(wf.review(6).unwrap_err().mcp_kind(), "input");
        wf.review(9).unwrap();
        assert_eq!(wf.review_rounds, 2);
        let plan = wf.plan_export(lookup_preset("shorts").unwrap(), 2).unwrap();
        assert_eq!(plan.duration_ms, 900);
        assert_eq!(wf.deliver(None).unwrap_err().mcp_kind(), "not_measured");
        assert_eq!(wf.deliver(Some(2000)).unwrap_err().mcp_kind(), "input");
        wf.deliver(Some(950)).unwrap();
        assert_eq!(wf.state, State::Delivered);
    }

    #[test]
    fn workflow_third_failed_review_cancels() {
        let dir = test_dir("cancel");
        let mut wf = Workflow::new();
        wf.set_canvas(test_project(&dir)).unwrap();
        wf.add_layers().unwrap();
        wf.time_frames().unwrap();
        let _ = wf.review(0); // recorded as axis 1, still below bar
        let _ = wf.review(6);
        assert_eq!(wf.review(7).unwrap_err().mcp_kind(), "cancelled");
        assert_eq!(wf.state, State::Cancelled);
        assert_eq!(
            wf.plan_export(lookup_preset("reels").unwrap(), 1)
                .unwrap_err()
                .mcp_kind(),
            "cancelled"
        );
    }

    #[test]
    fn refusals_are_unsupported() {
        for result in [
            render(),
            import_ase(),
            export_ase(),
            draw_pixels(),
            render_onion_skin(),
            import_sprite_sheet(),
            run_script(),
            transcribe(),
        ] {
            assert_eq!(result.unwrap_err().mcp_kind(), "unsupported");
        }
    }
}
