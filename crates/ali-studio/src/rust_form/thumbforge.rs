//! Rust-form re-expression of khiladisngh/thumbforge (MIT).
//!
//! thumbforge generates consistent, spec-compliant YouTube thumbnails
//! from a hero image and a playlist, from the terminal:
//! fetch playlist -> generate hero candidates -> pick one -> batch the
//! playlist in the hero's style (deterministic titles + "Part N" badges)
//! -> export. Runs are resumable; assets are content-addressed.
//!
//! This is a re-expression of that workflow's SHAPE in Rust, from the
//! README / template files / compliance module read as plain text.
//! It is NOT a port of thumbforge's Python code. Image-art generation
//! itself is a provider call: only the deterministic `fake` provider
//! shape is implemented (placeholder frame); real providers
//! (Antigravity CLI, YouTube Data API) are refused as `Unsupported`,
//! never called. No network, no API key, no model is used here.
//!
//! Ali Studio mapping:
//! - fetch playlist metadata -> caller-supplied video list (no yt-dlp
//!   call here; Ali Studio's yt-dlp probe-url shape is the source)
//! - hero frame -> Ali Studio `probe` + frame extraction at time `t`
//!   (ffmpeg `select` / `-ss`, one frame)
//! - title + "Part N" badge -> Ali Studio `overlay` (ffmpeg drawtext)
//! - spec compliance -> Ali Studio `verify` (header-only check, pixels
//!   never decoded, exactly like thumbforge's compliance.py)
//! - batch resume -> skip items whose status is already `Completed`

use std::collections::BTreeMap;

/// DEDUP (Agent U merge): the work-dir `ThumbError` enum (7 MCP kinds,
/// incl. `Cancelled(String)`) is dropped. Errors are the crate's single
/// `driver_common::DriverError` (7 kinds; `Cancelled` is a unit variant,
/// so a cancelled message is not preserved — the policy is explicit).
/// `ThumbError` is kept as an alias so existing constructors and the
/// `matches!(..., Err(ThumbError::Unsupported(_)))` test keep working.
pub use crate::driver_common::DriverError as ThumbError;

use super::Result;

/// YouTube thumbnail spec, from thumbforge `imaging/compliance.py`:
/// 16:9 within ±1 px, width >= 1280, JPEG or PNG, at most 2,097,152
/// bytes (2 MiB), sRGB. Only the header is read; pixels are never decoded.
pub const MIN_WIDTH: u32 = 1280;
pub const MAX_BYTES: usize = 2_097_152;

/// Image format detected from the header.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub enum ImageFormat {
    Jpeg,
    Png,
    Other,
}

/// Header-only compliance report for one thumbnail image.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Compliance {
    pub format: ImageFormat,
    pub width: u32,
    pub height: u32,
    pub size_bytes: usize,
    /// Some(true) if an sRGB chunk/marker was found, Some(false) if a
    /// non-sRGB colour profile was found, None if the header says
    /// nothing about colour space (unmeasured, never a fake pass).
    pub srgb: Option<bool>,
}

impl Compliance {
    /// 16:9 within ±1 px of height.
    pub fn aspect_ok(&self) -> bool {
        if self.width == 0 {
            return false;
        }
        let expected_h = self.width as f64 * 9.0 / 16.0;
        (self.height as f64 - expected_h).abs() <= 1.0
    }

    pub fn width_ok(&self) -> bool {
        self.width >= MIN_WIDTH
    }

    pub fn format_ok(&self) -> bool {
        matches!(self.format, ImageFormat::Jpeg | ImageFormat::Png)
    }

    pub fn size_ok(&self) -> bool {
        self.size_bytes <= MAX_BYTES
    }

    /// Compliant only when every measured check passes and colour space
    /// is not positively non-sRGB. An unmeasured colour space is
    /// reported, not silently passed.
    pub fn passed(&self) -> bool {
        self.aspect_ok()
            && self.width_ok()
            && self.format_ok()
            && self.size_ok()
            && self.srgb != Some(false)
    }

    pub fn failures(&self) -> Vec<&'static str> {
        let mut out = Vec::new();
        if !self.aspect_ok() {
            out.push("aspect_not_16_9");
        }
        if !self.width_ok() {
            out.push("width_below_1280");
        }
        if !self.format_ok() {
            out.push("format_not_jpeg_or_png");
        }
        if !self.size_ok() {
            out.push("size_over_2mib");
        }
        if self.srgb == Some(false) {
            out.push("not_srgb");
        }
        out
    }
}

/// Parse image dimensions from the header only (PNG IHDR or JPEG SOF0/2).
/// Returns an error for anything else — never decodes pixels.
pub fn check_compliance(data: &[u8]) -> Result<Compliance> {
    if data.len() < 8 {
        return Err(ThumbError::Input(
            "image too short for a header".to_string(),
        ));
    }
    // PNG: 8-byte signature, IHDR chunk at offset 8.
    if data.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        if data.len() < 29 || &data[12..16] != b"IHDR" {
            return Err(ThumbError::Input("png without IHDR".to_string()));
        }
        let width = u32::from_be_bytes([data[16], data[17], data[18], data[19]]);
        let height = u32::from_be_bytes([data[20], data[21], data[22], data[23]]);
        // sRGB chunk present anywhere in the header area?
        let srgb = if find_chunk(data, b"sRGB").is_some() {
            Some(true)
        } else if find_chunk(data, b"iCCP").is_some() {
            Some(false)
        } else {
            None
        };
        return Ok(Compliance {
            format: ImageFormat::Png,
            width,
            height,
            size_bytes: data.len(),
            srgb,
        });
    }
    // JPEG: SOI FFD8, then scan segments for SOF0 (0xC0) / SOF2 (0xC2).
    if data.starts_with(&[0xFF, 0xD8]) {
        let mut i = 2usize;
        while i + 9 < data.len() {
            if data[i] != 0xFF {
                return Err(ThumbError::Input("jpeg marker scan lost sync".to_string()));
            }
            let marker = data[i + 1];
            if marker == 0xD9 {
                break; // EOI
            }
            if marker == 0xC0 || marker == 0xC2 {
                let height = u16::from_be_bytes([data[i + 5], data[i + 6]]) as u32;
                let width = u16::from_be_bytes([data[i + 7], data[i + 8]]) as u32;
                return Ok(Compliance {
                    format: ImageFormat::Jpeg,
                    width,
                    height,
                    size_bytes: data.len(),
                    srgb: None, // JPEG colour space is not in the SOF header
                });
            }
            if marker == 0x01 || (0xD0..=0xD7).contains(&marker) {
                i += 2;
                continue;
            }
            let len = u16::from_be_bytes([data[i + 2], data[i + 3]]) as usize;
            if len < 2 || i + 2 + len > data.len() {
                return Err(ThumbError::Input(
                    "jpeg segment length out of range".to_string(),
                ));
            }
            i += 2 + len;
        }
        return Err(ThumbError::Input("jpeg without SOF0/SOF2".to_string()));
    }
    Ok(Compliance {
        format: ImageFormat::Other,
        width: 0,
        height: 0,
        size_bytes: data.len(),
        srgb: None,
    })
}

fn find_chunk(data: &[u8], name: &[u8; 4]) -> Option<usize> {
    data.windows(4).position(|w| w == name)
}

/// Title case rule from the templates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TitleCase {
    Upper,
    AsIs,
}

/// One thumbforge template (TOML shape: bold-title / minimal /
/// series-parts). Only the fields Ali Studio can render are kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Template {
    pub name: &'static str,
    pub canvas_w: u32,
    pub canvas_h: u32,
    pub safe_margin_px: u32,
    pub title_enabled: bool,
    pub title_size_px: u32,
    pub title_min_size_px: u32,
    pub title_max_lines: u32,
    pub title_case: TitleCase,
    /// Title box (x, y, w, h) inside the canvas.
    pub title_box: (u32, u32, u32, u32),
    pub part_badge_enabled: bool,
    pub part_size_px: u32,
}

impl Template {
    pub fn bold_title() -> Self {
        Template {
            name: "bold-title",
            canvas_w: 1920,
            canvas_h: 1080,
            safe_margin_px: 64,
            title_enabled: true,
            title_size_px: 160,
            title_min_size_px: 96,
            title_max_lines: 2,
            title_case: TitleCase::Upper,
            title_box: (96, 560, 1728, 440),
            part_badge_enabled: false,
            part_size_px: 72,
        }
    }

    pub fn minimal() -> Self {
        Template {
            name: "minimal",
            canvas_w: 1920,
            canvas_h: 1080,
            safe_margin_px: 64,
            title_enabled: true,
            title_size_px: 96,
            title_min_size_px: 64,
            title_max_lines: 1,
            title_case: TitleCase::AsIs,
            title_box: (96, 840, 1728, 180),
            part_badge_enabled: false,
            part_size_px: 72,
        }
    }

    pub fn series_parts() -> Self {
        let mut t = Self::bold_title();
        t.name = "series-parts";
        t.part_badge_enabled = true;
        t
    }

    /// The title box must sit inside the canvas and respect the safe margin.
    pub fn validate(&self) -> Result<()> {
        let (x, y, w, h) = self.title_box;
        if x < self.safe_margin_px || y < self.safe_margin_px {
            return Err(ThumbError::Input(
                "title box violates safe margin".to_string(),
            ));
        }
        if x + w > self.canvas_w - self.safe_margin_px
            || y + h > self.canvas_h - self.safe_margin_px
        {
            return Err(ThumbError::Input(
                "title box exceeds canvas safe area".to_string(),
            ));
        }
        if self.canvas_w * 9 != self.canvas_h * 16 {
            return Err(ThumbError::Input("template canvas is not 16:9".to_string()));
        }
        Ok(())
    }

    pub fn render_title(&self, title: &str) -> String {
        match self.title_case {
            TitleCase::Upper => title.to_uppercase(),
            TitleCase::AsIs => title.to_string(),
        }
    }

    /// "Part N" badge text for a playlist position (1-based).
    pub fn part_badge(&self, part: u32) -> Result<String> {
        if !self.part_badge_enabled {
            return Err(ThumbError::Unsupported(
                "template has no part badge".to_string(),
            ));
        }
        if part == 0 {
            return Err(ThumbError::Input("part numbers are 1-based".to_string()));
        }
        Ok(format!("Part {part}"))
    }
}

/// Image-art provider. Only the deterministic `fake` provider shape is
/// implemented (placeholder frame, never claimed as real art). Real
/// providers need accounts/keys and are refused, never called.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Provider {
    Fake,
    Antigravity,
    Custom(String),
}

impl Provider {
    pub fn generate_art(&self, prompt: &str) -> Result<String> {
        match self {
            Provider::Fake => Ok(format!("placeholder-frame:{prompt}")),
            Provider::Antigravity => Err(ThumbError::Unsupported(
                "antigravity provider needs the Antigravity CLI and an account".to_string(),
            )),
            Provider::Custom(name) => Err(ThumbError::Unsupported(format!(
                "provider {name} is not configured"
            ))),
        }
    }
}

/// One video in a fetched playlist.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PlaylistVideo {
    pub video_id: String,
    pub title: String,
    pub part: u32,
}

/// Batch item status — resume skips `Completed` items.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemStatus {
    Pending,
    Completed,
    Failed,
}

/// The plan for one thumbnail: hero frame at time `t`, title overlay,
/// optional part badge, output file, then a compliance check.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ThumbnailPlan {
    pub video_id: String,
    pub frame_time_ms: u64,
    pub title_text: String,
    pub part_badge: Option<String>,
    pub template: &'static str,
    pub output: String,
    /// ffmpeg shape, for the record: frame -> drawtext -> 1280x720 jpeg.
    pub ffmpeg_filter: String,
}

impl ThumbnailPlan {
    pub fn build(
        video: &PlaylistVideo,
        template: &Template,
        frame_time_ms: u64,
        output: &str,
    ) -> Result<Self> {
        template.validate()?;
        if !template.title_enabled {
            return Err(ThumbError::Unsupported(
                "template has no title layer".to_string(),
            ));
        }
        let title_text = template.render_title(&video.title);
        let part_badge = if template.part_badge_enabled {
            Some(template.part_badge(video.part)?)
        } else {
            None
        };
        let badge = match &part_badge {
            Some(b) => format!(
                ", drawtext=text='{b}':x=w-tw-64:y=64:fontsize={}",
                template.part_size_px
            ),
            None => String::new(),
        };
        Ok(ThumbnailPlan {
            video_id: video.video_id.clone(),
            frame_time_ms,
            title_text,
            part_badge,
            template: template.name,
            output: output.to_string(),
            ffmpeg_filter: format!(
                "scale=1280:720,drawtext=text='{{title}}':x=96:y=560:fontsize={}{badge}",
                template.title_size_px
            ),
        })
    }
}

/// Hero + batch workflow state machine.
/// Idle -> PlaylistFetched -> CandidatesGenerated -> HeroPicked
/// -> BatchPlanned -> BatchCompleted -> Exported.
/// Picking sends nothing back; a batch item is only re-run if it is
/// still Pending (resume), never regenerated when Completed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HeroState {
    Idle,
    PlaylistFetched,
    CandidatesGenerated { n: u32 },
    HeroPicked { ordinal: u32 },
    BatchPlanned { total: usize },
    BatchCompleted { completed: usize },
    Exported,
}

#[derive(Debug)]
pub struct HeroRun {
    pub state: HeroState,
    pub playlist: Vec<PlaylistVideo>,
    pub items: BTreeMap<String, ItemStatus>,
    pub hero_ordinal: Option<u32>,
}

impl HeroRun {
    pub fn new() -> Self {
        HeroRun {
            state: HeroState::Idle,
            playlist: Vec::new(),
            items: BTreeMap::new(),
            hero_ordinal: None,
        }
    }

    /// Fetch a playlist: caller supplies the video list (metadata comes
    /// from Ali Studio's yt-dlp probe-url shape, not from here).
    pub fn fetch_playlist(&mut self, videos: Vec<PlaylistVideo>) -> Result<()> {
        if self.state != HeroState::Idle {
            return Err(ThumbError::Input("playlist already fetched".to_string()));
        }
        if videos.is_empty() {
            return Err(ThumbError::Input("playlist is empty".to_string()));
        }
        for v in &videos {
            self.items.insert(v.video_id.clone(), ItemStatus::Pending);
        }
        self.playlist = videos;
        self.state = HeroState::PlaylistFetched;
        Ok(())
    }

    /// Generate `n` hero candidates for one video. Art comes from the
    /// provider; only `Fake` works here (placeholder frames).
    pub fn generate_hero(
        &mut self,
        video_id: &str,
        n: u32,
        provider: &Provider,
    ) -> Result<Vec<String>> {
        if self.state != HeroState::PlaylistFetched
            && !matches!(self.state, HeroState::CandidatesGenerated { .. })
        {
            return Err(ThumbError::Input(
                "fetch a playlist before generating a hero".to_string(),
            ));
        }
        if n == 0 || n > 8 {
            return Err(ThumbError::Input("generate 1-8 candidates".to_string()));
        }
        if !self.items.contains_key(video_id) {
            return Err(ThumbError::Input("unknown video id".to_string()));
        }
        let mut out = Vec::new();
        for i in 0..n {
            out.push(provider.generate_art(&format!("{video_id} hero {i}"))?);
        }
        self.state = HeroState::CandidatesGenerated { n };
        Ok(out)
    }

    /// Pick one candidate (1-based ordinal). The picked image becomes
    /// the style reference for the batch.
    pub fn pick(&mut self, ordinal: u32) -> Result<()> {
        let n = match self.state {
            HeroState::CandidatesGenerated { n } => n,
            _ => {
                return Err(ThumbError::Input(
                    "generate candidates before picking".to_string(),
                ))
            }
        };
        if ordinal == 0 || ordinal > n {
            return Err(ThumbError::Input("pick ordinal out of range".to_string()));
        }
        self.hero_ordinal = Some(ordinal);
        self.state = HeroState::HeroPicked { ordinal };
        Ok(())
    }

    /// Plan the batch: one thumbnail per playlist video, in the hero's
    /// style. `only` limits the run (e.g. 1-3); dry-run plans nothing.
    pub fn plan_batch(&mut self, only: Option<(u32, u32)>) -> Result<Vec<ThumbnailPlan>> {
        if !matches!(self.state, HeroState::HeroPicked { .. }) {
            return Err(ThumbError::Input(
                "pick a hero before planning the batch".to_string(),
            ));
        }
        let template = Template::series_parts();
        let mut plans = Vec::new();
        for v in &self.playlist {
            if let Some((lo, hi)) = only {
                if v.part < lo || v.part > hi {
                    continue;
                }
            }
            if self.items.get(&v.video_id) == Some(&ItemStatus::Completed) {
                continue; // resume rule: never regenerate a finished item
            }
            plans.push(ThumbnailPlan::build(
                v,
                &template,
                1000,
                &format!("{}.jpg", v.video_id),
            )?);
        }
        self.state = HeroState::BatchPlanned { total: plans.len() };
        Ok(plans)
    }

    /// Mark one batch item finished. Returns the ids still pending
    /// (what a resume would run).
    pub fn complete_item(&mut self, video_id: &str) -> Result<Vec<String>> {
        match self.items.get_mut(video_id) {
            Some(s) => *s = ItemStatus::Completed,
            None => {
                return Err(ThumbError::Input("unknown video id".to_string()));
            }
        }
        let pending: Vec<String> = self
            .items
            .iter()
            .filter(|(_, s)| **s == ItemStatus::Pending)
            .map(|(id, _)| id.clone())
            .collect();
        if pending.is_empty() {
            self.state = HeroState::BatchCompleted {
                completed: self.items.len(),
            };
        }
        Ok(pending)
    }

    /// Resume: the pending items only, in playlist order.
    pub fn resume_list(&self) -> Vec<String> {
        self.playlist
            .iter()
            .filter(|v| self.items.get(&v.video_id) == Some(&ItemStatus::Pending))
            .map(|v| v.video_id.clone())
            .collect()
    }

    pub fn export(&mut self) -> Result<()> {
        if !matches!(self.state, HeroState::BatchCompleted { .. }) {
            return Err(ThumbError::Input(
                "batch must complete before export".to_string(),
            ));
        }
        self.state = HeroState::Exported;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Minimal PNG header: signature + IHDR 1280x720, colour type 2.
    fn png_bytes(w: u32, h: u32) -> Vec<u8> {
        let mut b = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        b.extend_from_slice(&13u32.to_be_bytes());
        b.extend_from_slice(b"IHDR");
        b.extend_from_slice(&w.to_be_bytes());
        b.extend_from_slice(&h.to_be_bytes());
        b.extend_from_slice(&[8, 2, 0, 0, 0]); // 8-bit, truecolour
        b.extend_from_slice(&[0, 0, 0, 0]); // dummy CRC
        b
    }

    /// Minimal JPEG: SOI + APP0 + SOF0 with given dimensions.
    fn jpeg_bytes(w: u16, h: u16) -> Vec<u8> {
        let mut b = vec![0xFF, 0xD8];
        b.extend_from_slice(&[0xFF, 0xE0, 0x00, 0x10]);
        b.extend_from_slice(b"JFIF\0");
        b.extend_from_slice(&[1, 1, 0, 0, 1, 0, 1, 0, 0]);
        b.extend_from_slice(&[0xFF, 0xC0, 0x00, 0x11, 8]);
        b.extend_from_slice(&h.to_be_bytes());
        b.extend_from_slice(&w.to_be_bytes());
        b.extend_from_slice(&[3, 1, 0x22, 0, 2, 0x11, 1, 3, 0x11, 1]);
        b.extend_from_slice(&[0xFF, 0xD9]);
        b
    }

    fn videos() -> Vec<PlaylistVideo> {
        vec![
            PlaylistVideo {
                video_id: "v1".into(),
                title: "First video".into(),
                part: 1,
            },
            PlaylistVideo {
                video_id: "v2".into(),
                title: "Second video".into(),
                part: 2,
            },
            PlaylistVideo {
                video_id: "v3".into(),
                title: "Third video".into(),
                part: 3,
            },
        ]
    }

    #[test]
    fn png_1280x720_passes() {
        let c = check_compliance(&png_bytes(1280, 720)).unwrap();
        assert_eq!(c.format, ImageFormat::Png);
        assert!(c.passed());
        assert!(c.failures().is_empty());
    }

    #[test]
    fn png_1920x1080_passes() {
        assert!(check_compliance(&png_bytes(1920, 1080)).unwrap().passed());
    }

    #[test]
    fn png_narrow_fails_width() {
        let c = check_compliance(&png_bytes(640, 360)).unwrap();
        assert!(!c.passed());
        assert!(c.failures().contains(&"width_below_1280"));
    }

    #[test]
    fn png_wrong_aspect_fails() {
        let c = check_compliance(&png_bytes(1280, 700)).unwrap();
        assert!(!c.passed());
        assert!(c.failures().contains(&"aspect_not_16_9"));
    }

    #[test]
    fn png_one_px_aspect_tolerance() {
        // 1280x721 is within the ±1 px rule, so it passes aspect.
        let c = check_compliance(&png_bytes(1280, 721)).unwrap();
        assert!(c.aspect_ok());
    }

    #[test]
    fn jpeg_1280x720_passes() {
        let c = check_compliance(&jpeg_bytes(1280, 720)).unwrap();
        assert_eq!(c.format, ImageFormat::Jpeg);
        assert!(c.passed());
    }

    #[test]
    fn oversize_fails() {
        let mut b = png_bytes(1280, 720);
        b.resize(MAX_BYTES + 1, 0);
        let c = check_compliance(&b).unwrap();
        assert!(!c.size_ok());
        assert!(c.failures().contains(&"size_over_2mib"));
    }

    #[test]
    fn unknown_format_fails() {
        let c = check_compliance(b"not an image at all........").unwrap();
        assert_eq!(c.format, ImageFormat::Other);
        assert!(!c.passed());
    }

    #[test]
    fn short_input_is_error() {
        assert!(check_compliance(b"tiny").is_err());
    }

    #[test]
    fn template_bold_title_validates_and_uppercases() {
        let t = Template::bold_title();
        assert!(t.validate().is_ok());
        assert_eq!(t.render_title("hello world"), "HELLO WORLD");
        assert!(t.part_badge(1).is_err()); // no badge on bold-title
    }

    #[test]
    fn series_parts_badge() {
        let t = Template::series_parts();
        assert_eq!(t.part_badge(3).unwrap(), "Part 3");
        assert!(t.part_badge(0).is_err());
    }

    #[test]
    fn plan_has_title_and_badge() {
        let v = PlaylistVideo {
            video_id: "v2".into(),
            title: "Second video".into(),
            part: 2,
        };
        let p = ThumbnailPlan::build(&v, &Template::series_parts(), 1500, "v2.jpg").unwrap();
        assert_eq!(p.title_text, "SECOND VIDEO");
        assert_eq!(p.part_badge.as_deref(), Some("Part 2"));
        assert_eq!(p.frame_time_ms, 1500);
        assert!(p.ffmpeg_filter.contains("scale=1280:720"));
    }

    #[test]
    fn fake_provider_placeholder_only() {
        assert!(Provider::Fake
            .generate_art("hero")
            .unwrap()
            .starts_with("placeholder-frame:"));
        assert!(matches!(
            Provider::Antigravity.generate_art("hero"),
            Err(ThumbError::Unsupported(_))
        ));
    }

    #[test]
    fn state_machine_happy_path() {
        let mut r = HeroRun::new();
        assert!(r.pick(1).is_err());
        r.fetch_playlist(videos()).unwrap();
        let cands = r.generate_hero("v1", 4, &Provider::Fake).unwrap();
        assert_eq!(cands.len(), 4);
        assert!(r.pick(5).is_err());
        r.pick(2).unwrap();
        let plans = r.plan_batch(Some((1, 2))).unwrap();
        assert_eq!(plans.len(), 2);
        assert_eq!(plans[0].part_badge.as_deref(), Some("Part 1"));
        assert!(r.export().is_err());
        let pending = r.complete_item("v1").unwrap();
        assert_eq!(pending, vec!["v2".to_string(), "v3".to_string()]);
        assert_eq!(r.resume_list(), vec!["v2".to_string(), "v3".to_string()]);
        r.complete_item("v2").unwrap();
        r.complete_item("v3").unwrap();
        r.export().unwrap();
        assert_eq!(r.state, HeroState::Exported);
    }

    #[test]
    fn resume_skips_completed_items() {
        let mut r = HeroRun::new();
        r.fetch_playlist(videos()).unwrap();
        r.generate_hero("v1", 2, &Provider::Fake).unwrap();
        r.pick(1).unwrap();
        r.complete_item("v1").unwrap();
        // v1 completed before planning: the batch must not regenerate it.
        let plans = r.plan_batch(None).unwrap();
        assert_eq!(plans.len(), 2);
        assert!(!plans.iter().any(|p| p.video_id == "v1"));
    }

    #[test]
    fn empty_playlist_rejected() {
        let mut r = HeroRun::new();
        assert!(r.fetch_playlist(vec![]).is_err());
    }
}

/// CLI request: a caller-supplied playlist (metadata comes from Ali
/// Studio's yt-dlp probe-url shape, not from here), the hero video,
/// how many fake-provider candidates to generate, which ordinal to
/// pick, an optional part range, and optional raw image bytes for a
/// header-only compliance check of the picked hero frame.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ThumbnailRequest {
    pub videos: Vec<PlaylistVideo>,
    pub hero_video_id: String,
    #[serde(default = "default_candidates")]
    pub candidates: u32,
    #[serde(default = "default_pick")]
    pub pick: u32,
    #[serde(default)]
    pub only: Option<(u32, u32)>,
    /// Raw bytes of a thumbnail image to compliance-check, if any.
    /// Read by the CLI from a file; never fetched from the network.
    #[serde(default)]
    pub check_image_bytes: Option<Vec<u8>>,
    /// Frame time for execute_real thumbnail PNG.
    #[serde(default)]
    pub at_ms: u64,
    #[serde(default)]
    pub title_text: Option<String>,

    #[serde(default)]
    pub execute_real: bool,
    #[serde(default)]
    pub source_path: Option<String>,
    #[serde(default)]
    pub output_path: Option<String>,
    #[serde(default)]
    pub work_dir: Option<String>,
}

fn default_candidates() -> u32 {
    4
}

fn default_pick() -> u32 {
    1
}

/// CLI result: the batch plans plus the hero compliance check, if one
/// was supplied. `compliance_passed` is None when no image bytes were
/// supplied — unmeasured, never a fake pass.
#[derive(Debug, Clone, serde::Serialize)]
pub struct ThumbnailResult {
    pub plans: Vec<ThumbnailPlan>,
    pub hero_ordinal: u32,
    pub compliance: Option<Compliance>,
    pub compliance_passed: Option<bool>,
    #[serde(default)]
    pub real_output: Option<crate::rust_form::real_render::RealOutput>,
}

/// Run the thumbforge shape end to end on caller-supplied data:
/// fetch playlist -> generate fake-provider hero candidates -> pick
/// -> plan the batch (resume-skipping Completed items) -> optional
/// header-only compliance check. Real art providers (Antigravity,
/// YouTube Data API) are refused `Unsupported`, never called; no
/// network, no API key, no model is used. Rust-form workflow shape,
/// NOT a port of thumbforge's Python code.
pub fn run_thumbnail(req: ThumbnailRequest) -> Result<ThumbnailResult> {
    let mut run = HeroRun::new();
    run.fetch_playlist(req.videos)?;
    run.generate_hero(&req.hero_video_id, req.candidates, &Provider::Fake)?;
    run.pick(req.pick)?;
    let plans = run.plan_batch(req.only)?;
    let compliance = match &req.check_image_bytes {
        Some(bytes) => Some(check_compliance(bytes)?),
        None => None,
    };
    let compliance_passed = compliance.as_ref().map(|c| c.passed());
    // execute_real: real 1280x720 PNG from caller media frame + title.
    let real_output = if req.execute_real {
        use crate::rust_form::real_render::*;
        let source = require_source(&req.source_path, "thumbnail")?;
        let title = req.title_text.clone()
            .or_else(|| plans.first().map(|p| p.title_text.clone()))
            .unwrap_or_default();
        let out = output_file(&req.output_path, &req.work_dir, "thumbnail.png")?;
        Some(render_thumbnail(&source, req.at_ms, &title, 1280, 720, &out)?)
    } else { None };
    Ok(ThumbnailResult {
        plans,
        hero_ordinal: req.pick,
        compliance,
        compliance_passed,
        real_output,
    })
}
