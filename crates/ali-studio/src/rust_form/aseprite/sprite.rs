//! Sprite clip: canvas + caller-supplied PNG frames + per-frame
//! durations + named tags/slices, with pure timing functions.
//!
//! Proprietary-EULA shape only: no `.ase`/`.aseprite` file is ever
//! read or written (refused `Unsupported`), no Aseprite binary or
//! Lua script is ever run. Frames enter only as caller-supplied
//! exported PNGs.

use crate::driver_common::DriverError;
use crate::rust_form::Result;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ColorMode {
    Rgb,
    Grayscale,
    Indexed,
}

/// One frame: a caller-supplied still image plus its duration
/// (Aseprite's default is 100 ms).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SpriteFrame {
    pub image: String,
    pub duration_ms: u32,
}

impl SpriteFrame {
    pub fn new(image: impl Into<String>, duration_ms: u32) -> Self {
        Self { image: image.into(), duration_ms }
    }
    pub fn default_duration(image: impl Into<String>) -> Self {
        Self::new(image, 100)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum PlayDirection {
    Forward,
    Reverse,
    PingPong,
}

/// A named animation: a contiguous, inclusive, 1-based frame range.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Tag {
    pub name: String,
    pub from_frame: u32,
    pub to_frame: u32,
    pub direction: PlayDirection,
}

/// A named rectangular region of the canvas (e.g. a hitbox).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Slice {
    pub name: String,
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// The whole sprite as Ali Studio understands it. No `.ase` file is
/// ever read: the caller supplies exported frames (+ JSON metadata
/// as data, outside this module).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SpriteClip {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub color_mode: ColorMode,
    /// Present iff Indexed; 1..=256 entries.
    pub palette: Option<Vec<[u8; 3]>>,
    pub frames: Vec<SpriteFrame>,
    pub tags: Vec<Tag>,
    pub slices: Vec<Slice>,
}

impl SpriteClip {
    /// Validation rules 1–6 of the spec (rule 7: onion skinning is
    /// authoring-only and simply is not part of the clip).
    pub fn validate(&self) -> Result<()> {
        if self.name.trim().is_empty() {
            return Err(DriverError::Input("sprite name must be non-empty".into()));
        }
        if self.width == 0 || self.height == 0 {
            return Err(DriverError::Input(
                "canvas width and height must be > 0".into(),
            ));
        }
        if self.frames.is_empty() {
            return Err(DriverError::Input(
                "sprite must have at least one frame".into(),
            ));
        }
        for (i, frame) in self.frames.iter().enumerate() {
            if frame.duration_ms == 0 {
                return Err(DriverError::Input(format!(
                    "frame {} duration_ms must be > 0",
                    i + 1
                )));
            }
            let lower = frame.image.to_ascii_lowercase();
            if lower.ends_with(".ase") || lower.ends_with(".aseprite") {
                return Err(DriverError::Unsupported(
                    "reading .ase/.aseprite files is unsupported (proprietary format); supply exported PNG frames".into(),
                ));
            }
            if !lower.ends_with(".png") {
                return Err(DriverError::Input(format!(
                    "frame {} image must be a caller-supplied PNG, got '{}'",
                    i + 1,
                    frame.image
                )));
            }
        }
        match (self.color_mode, &self.palette) {
            (ColorMode::Indexed, None) => {
                return Err(DriverError::Input("Indexed mode requires a palette".into()));
            }
            (ColorMode::Indexed, Some(p)) if p.is_empty() || p.len() > 256 => {
                return Err(DriverError::Input(
                    "Indexed palette must have 1..=256 entries".into(),
                ));
            }
            (ColorMode::Indexed, Some(_)) => {}
            (_, Some(_)) => {
                return Err(DriverError::Input(
                    "RGB/Grayscale sprites must not carry a palette".into(),
                ));
            }
            (_, None) => {}
        }
        let count = self.frames.len() as u32;
        let mut tag_names: Vec<&str> = Vec::new();
        for tag in &self.tags {
            if tag.name.trim().is_empty() {
                return Err(DriverError::Input("tag name must be non-empty".into()));
            }
            if tag_names.contains(&tag.name.as_str()) {
                return Err(DriverError::Input(format!(
                    "duplicate tag name '{}'",
                    tag.name
                )));
            }
            tag_names.push(&tag.name);
            if tag.from_frame == 0 || tag.from_frame > tag.to_frame || tag.to_frame > count {
                return Err(DriverError::Input(format!(
                    "tag '{}' range {}..={} outside 1..={}",
                    tag.name, tag.from_frame, tag.to_frame, count
                )));
            }
        }
        let mut slice_names: Vec<&str> = Vec::new();
        for slice in &self.slices {
            if slice.name.trim().is_empty() {
                return Err(DriverError::Input("slice name must be non-empty".into()));
            }
            if slice_names.contains(&slice.name.as_str()) {
                return Err(DriverError::Input(format!(
                    "duplicate slice name '{}'",
                    slice.name
                )));
            }
            slice_names.push(&slice.name);
            if slice.width == 0 || slice.height == 0 {
                return Err(DriverError::Input(format!(
                    "slice '{}' width and height must be > 0",
                    slice.name
                )));
            }
            if slice.x.saturating_add(slice.width) > self.width
                || slice.y.saturating_add(slice.height) > self.height
            {
                return Err(DriverError::Input(format!(
                    "slice '{}' lies outside the {}x{} canvas",
                    slice.name, self.width, self.height
                )));
            }
        }
        Ok(())
    }

    pub fn frame_count(&self) -> usize {
        self.frames.len()
    }

    pub fn total_duration_ms(&self) -> u64 {
        self.frames.iter().map(|f| f.duration_ms as u64).sum()
    }

    /// 1000 / average frame duration. Variable durations are
    /// normalised to this rate at render-plan time.
    pub fn fps(&self) -> f64 {
        if self.frames.is_empty() {
            return 0.0;
        }
        1000.0 * self.frames.len() as f64 / self.total_duration_ms() as f64
    }

    /// Frame index (0-based) visible at `t_ms` — pure function of
    /// time (the Lane A `seek(t)` contract). Times outside
    /// `0..total_duration_ms` are `Input`, never guessed or looped.
    pub fn frame_at(&self, t_ms: u64) -> Result<usize> {
        let total = self.total_duration_ms();
        if t_ms >= total {
            return Err(DriverError::Input(format!(
                "t_ms {t_ms} outside sprite duration 0..{total}"
            )));
        }
        let mut acc: u64 = 0;
        for (i, frame) in self.frames.iter().enumerate() {
            acc += frame.duration_ms as u64;
            if t_ms < acc {
                return Ok(i);
            }
        }
        unreachable!("t_ms < total guarantees a frame")
    }

    fn find_tag(&self, name: &str) -> Result<&Tag> {
        self.tags
            .iter()
            .find(|t| t.name == name)
            .ok_or_else(|| DriverError::Input(format!("unknown tag '{name}'")))
    }

    /// Inclusive 1-based frame range of a tag; unknown name is `Input`.
    pub fn tag_range(&self, name: &str) -> Result<(u32, u32)> {
        let tag = self.find_tag(name)?;
        Ok((tag.from_frame, tag.to_frame))
    }

    /// Frame order (1-based) a tag plays in. Ping-pong does not
    /// repeat the endpoints; a single-frame tag plays just itself.
    pub fn tag_playback(&self, name: &str) -> Result<Vec<u32>> {
        let tag = self.find_tag(name)?;
        let (from, to) = (tag.from_frame, tag.to_frame);
        Ok(match tag.direction {
            PlayDirection::Forward => (from..=to).collect(),
            PlayDirection::Reverse => (from..=to).rev().collect(),
            PlayDirection::PingPong => {
                if from == to {
                    vec![from]
                } else {
                    let mut order: Vec<u32> = (from..=to).collect();
                    order.extend((from + 1..to).rev());
                    order
                }
            }
        })
    }

    /// Duration of one tag playback, honouring per-frame durations
    /// and direction (ping-pong endpoints counted once per visit).
    pub fn tag_duration_ms(&self, name: &str) -> Result<u64> {
        Ok(self
            .tag_playback(name)?
            .iter()
            .map(|&f| self.frames[(f - 1) as usize].duration_ms as u64)
            .sum())
    }
}

// ---- Honest refusals (all Unsupported) ----

fn refuse(what: &str) -> DriverError {
    DriverError::Unsupported(format!(
        "{what} is unsupported in the Aseprite Rust-form shape"
    ))
}

pub fn draw() -> Result<()> {
    Err(refuse("drawing/painting/dithering (Aseprite is the editor)"))
}
pub fn onion_skin_render() -> Result<()> {
    Err(refuse("onion-skin rendering (authoring-only, ghosts never render)"))
}
pub fn palette_enforce() -> Result<()> {
    Err(refuse("palette enforcement / RGB to Indexed conversion"))
}
pub fn read_ase() -> Result<()> {
    Err(refuse("reading .ase/.aseprite files (proprietary format, no reader)"))
}
pub fn write_ase() -> Result<()> {
    Err(refuse("writing .ase/.aseprite files (proprietary format)"))
}
pub fn run_aseprite_cli() -> Result<()> {
    Err(refuse("running the Aseprite CLI/binary (paid software, not installed)"))
}
pub fn run_lua_script() -> Result<()> {
    Err(refuse("running Aseprite Lua scripts"))
}
pub fn tilemap_export() -> Result<()> {
    Err(refuse("tilemap layers / tileset export"))
}
pub fn gif_export() -> Result<()> {
    Err(refuse("GIF export (no GIF writer in the engine today)"))
}
pub fn transcribe() -> Result<()> {
    Err(refuse("transcribe (no weights; a sprite has no audio track)"))
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn hero() -> SpriteClip {
        SpriteClip {
            name: "hero".into(),
            width: 32,
            height: 32,
            color_mode: ColorMode::Indexed,
            palette: Some(vec![[0, 0, 0], [255, 255, 255]]),
            frames: vec![
                SpriteFrame::new("hero-0001.png", 100),
                SpriteFrame::new("hero-0002.png", 100),
                SpriteFrame::new("hero-0003.png", 200),
                SpriteFrame::new("hero-0002.png", 100), // linked cel: shared path
            ],
            tags: vec![
                Tag { name: "idle".into(), from_frame: 1, to_frame: 2, direction: PlayDirection::PingPong },
                Tag { name: "walk".into(), from_frame: 2, to_frame: 4, direction: PlayDirection::Forward },
                Tag { name: "hurt".into(), from_frame: 4, to_frame: 4, direction: PlayDirection::Reverse },
            ],
            slices: vec![Slice { name: "hitbox".into(), x: 4, y: 4, width: 24, height: 28 }],
        }
    }

    #[test]
    fn valid_clip_passes_and_linked_cels_are_data() {
        hero().validate().unwrap();
    }

    #[test]
    fn duration_fps_and_frame_at_boundaries() {
        let c = hero();
        assert_eq!(c.frame_count(), 4);
        assert_eq!(c.total_duration_ms(), 500);
        assert!((c.fps() - 8.0).abs() < 1e-9);
        assert_eq!(c.frame_at(0).unwrap(), 0);
        assert_eq!(c.frame_at(99).unwrap(), 0);
        assert_eq!(c.frame_at(100).unwrap(), 1);
        assert_eq!(c.frame_at(200).unwrap(), 2);
        assert_eq!(c.frame_at(399).unwrap(), 2);
        assert_eq!(c.frame_at(400).unwrap(), 3);
        assert_eq!(c.frame_at(499).unwrap(), 3);
        assert_eq!(c.frame_at(500).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn tag_playback_orders() {
        let c = hero();
        assert_eq!(c.tag_range("walk").unwrap(), (2, 4));
        assert_eq!(c.tag_playback("walk").unwrap(), vec![2, 3, 4]);
        assert_eq!(c.tag_playback("hurt").unwrap(), vec![4]);
        // ping-pong over 1..=2: endpoints not repeated
        assert_eq!(c.tag_playback("idle").unwrap(), vec![1, 2]);
        assert_eq!(c.tag_duration_ms("walk").unwrap(), 400);
        assert_eq!(c.tag_playback("nope").unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn ping_pong_longer_range() {
        let mut c = hero();
        c.tags[0].to_frame = 4;
        assert_eq!(c.tag_playback("idle").unwrap(), vec![1, 2, 3, 4, 3, 2]);
    }

    #[test]
    fn validation_rules() {
        let mut c = hero();
        c.width = 0;
        assert_eq!(c.validate().unwrap_err().mcp_kind(), "input");

        let mut c = hero();
        c.frames.clear();
        assert_eq!(c.validate().unwrap_err().mcp_kind(), "input");

        let mut c = hero();
        c.frames[0].duration_ms = 0;
        assert_eq!(c.validate().unwrap_err().mcp_kind(), "input");

        let mut c = hero();
        c.palette = None;
        assert_eq!(c.validate().unwrap_err().mcp_kind(), "input");

        let mut c = hero();
        c.palette = Some(vec![[0, 0, 0]; 257]);
        assert_eq!(c.validate().unwrap_err().mcp_kind(), "input");

        let mut c = hero();
        c.color_mode = ColorMode::Rgb;
        assert_eq!(c.validate().unwrap_err().mcp_kind(), "input");

        let mut c = hero();
        c.tags[0].to_frame = 99;
        assert_eq!(c.validate().unwrap_err().mcp_kind(), "input");

        let mut c = hero();
        c.tags.push(c.tags[0].clone());
        assert_eq!(c.validate().unwrap_err().mcp_kind(), "input");

        let mut c = hero();
        c.slices[0].x = 20; // 20 + 24 > 32
        assert_eq!(c.validate().unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn ase_frame_is_unsupported_not_input() {
        let mut c = hero();
        c.frames[0].image = "hero.aseprite".into();
        assert_eq!(c.validate().unwrap_err().mcp_kind(), "unsupported");
        let mut c = hero();
        c.frames[0].image = "hero.ase".into();
        assert_eq!(c.validate().unwrap_err().mcp_kind(), "unsupported");
        let mut c = hero();
        c.frames[0].image = "hero.gif".into();
        assert_eq!(c.validate().unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn refusals_are_unsupported() {
        for r in [
            draw(),
            onion_skin_render(),
            palette_enforce(),
            read_ase(),
            write_ase(),
            run_aseprite_cli(),
            run_lua_script(),
            tilemap_export(),
            gif_export(),
            transcribe(),
        ] {
            assert_eq!(r.unwrap_err().mcp_kind(), "unsupported");
        }
    }
}
