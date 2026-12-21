//! RipClips pipeline as an original Rust state machine.
//!
//! Pipeline (from the repo README, read as data only):
//!   Idle -> TranscriptLoaded -> MomentsPicked -> Downloaded
//!        -> Clipped -> Reframed -> Captioned -> Delivered
//!
//! Rules enforced here, matching Ali Studio's honesty rules:
//! - A transcript is caller-supplied only; `transcribe()` refuses
//!   `Unsupported` — no transcript is ever invented.
//! - Moment ranking is a deterministic placeholder (duration band +
//!   speech density), labelled NOT AI scoring.
//! - Download is a plan only: the module records the exact yt-dlp
//!   command that *would* run and never executes it; no media is
//!   downloaded by this module.
//! - Face-track reframe refuses `Unsupported` (no face-track driver
//!   exists yet). Centre-crop is the only reframe this module plans.
//! - Export over the preset cap refuses instead of silently trimming.

/// DEDUP (Agent U merge): the work-dir `ErrorKind` enum and
/// `RustFormError` struct (`{kind, message}` + `new`/`input`/
/// `unsupported`/`not_measured`/`missing_tool` constructors) are
/// dropped — errors are the crate's single `driver_common::DriverError`
/// (7 MCP kinds). `RustFormError` is kept as an alias so existing
/// call sites keep working after the mechanical rename below
/// (`RustFormError::Input(` -> `RustFormError::Input(`, etc.).
/// The work-dir `TranscriptSegment` (start/end/text) is dropped —
/// the shared `rust_form::TranscriptSegment` is the same shape (it
/// also carries an optional VAD `speech_ms`). The work-dir
/// `ExportPreset` (reels 90 s / shorts 180 s / tiktok 600 s) is
/// dropped too — the crate's single `tools::export::Preset`
/// (`lookup_preset`) carries the same caps.
/// `RipClips::vertical_crop_plan` is KEPT: it is a different plan
/// from the shared `vertical_crop_plan` — a fixed 1080-wide crop
/// for a 1080x1920 output, not a 9:16 crop of the full height.
pub use crate::driver_common::DriverError as RustFormError;
pub use crate::rust_form::TranscriptSegment;
pub use crate::tools::export::{lookup_preset, Preset as ExportPreset};

use super::Result;

/// A picked best moment: a time range plus a deterministic rank score.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Moment {
    pub start_ms: u64,
    pub end_ms: u64,
    /// Deterministic placeholder score 0.0..=1.0. NOT AI scoring.
    pub score: f64,
}

impl Moment {
    pub fn duration_ms(&self) -> u64 {
        self.end_ms - self.start_ms
    }
}

/// A planned vertical clip: one moment, cut and reframed.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ClipPlan {
    pub index: usize,
    pub start_ms: u64,
    pub end_ms: u64,
    /// Vertical output size, always 1080x1920 for RipClips.
    pub width: u32,
    pub height: u32,
    pub caption_style: CaptionStyle,
    /// Centre-crop x offset in the source frame (face-track would move
    /// this per frame; centre-crop keeps it fixed).
    pub crop_x: u32,
}

impl ClipPlan {
    pub fn duration_ms(&self) -> u64 {
        self.end_ms - self.start_ms
    }
}

/// Reframe mode, from the repo config.yaml (`mode:`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ReframeMode {
    /// Any video; face-track follows the dominant face, centre when none.
    General,
    /// Two-speaker interviews; crop rotates between the two speakers.
    Podcast,
}

/// The 8 caption styles from the repo README (ids 1-8).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CaptionStyle {
    TikTokClassic = 1,
    WordPop = 2,
    PodcastModern = 3,
    WordByWord = 4,
    HighlightKaraoke = 5,
    BoldYellow = 6,
    Neon = 7,
    BoxedBar = 8,
}

impl CaptionStyle {
    pub fn from_id(id: u8) -> Result<Self> {
        match id {
            1 => Ok(Self::TikTokClassic),
            2 => Ok(Self::WordPop),
            3 => Ok(Self::PodcastModern),
            4 => Ok(Self::WordByWord),
            5 => Ok(Self::HighlightKaraoke),
            6 => Ok(Self::BoldYellow),
            7 => Ok(Self::Neon),
            8 => Ok(Self::BoxedBar),
            other => Err(RustFormError::Input(format!(
                "unknown caption style id {other}; valid styles are 1-8"
            ))),
        }
    }

    pub fn name(&self) -> &'static str {
        match self {
            Self::TikTokClassic => "TikTok Classic",
            Self::WordPop => "Word Pop",
            Self::PodcastModern => "Podcast Modern",
            Self::WordByWord => "Word-by-Word",
            Self::HighlightKaraoke => "Highlight Karaoke",
            Self::BoldYellow => "Bold Yellow",
            Self::Neon => "Neon",
            Self::BoxedBar => "Boxed Bar",
        }
    }
}

/// Pipeline state, in order. Steps never run out of order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub enum State {
    Idle,
    TranscriptLoaded,
    MomentsPicked,
    Downloaded,
    Clipped,
    Reframed,
    Captioned,
    Delivered,
}

/// A download plan: the command that *would* run. Never executed here.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct DownloadPlan {
    pub url: String,
    /// The yt-dlp command recorded for the caller to run, not run here.
    pub command: String,
}

/// The RipClips pipeline.
#[derive(Debug, Clone)]
pub struct RipClips {
    pub state: State,
    pub mode: ReframeMode,
    pub caption_style: CaptionStyle,
    pub transcript: Vec<TranscriptSegment>,
    pub moments: Vec<Moment>,
    pub download: Option<DownloadPlan>,
    pub clips: Vec<ClipPlan>,
}

impl RipClips {
    pub fn new(mode: ReframeMode, caption_style: CaptionStyle) -> Self {
        Self {
            state: State::Idle,
            mode,
            caption_style,
            transcript: Vec::new(),
            moments: Vec::new(),
            download: None,
            clips: Vec::new(),
        }
    }

    fn require(&self, state: State, step: &str) -> Result<()> {
        if self.state != state {
            return Err(RustFormError::Input(format!(
                "cannot run {step} in state {:?}; expected {:?}",
                self.state, state
            )));
        }
        Ok(())
    }

    /// Step 0 — transcribe. Always refused: no Whisper/WhisperX engine
    /// or weights exist in Ali Studio, so a transcript is never invented.
    pub fn transcribe(&self, _url: &str) -> Result<Vec<TranscriptSegment>> {
        Err(RustFormError::Unsupported("transcribe is unsupported: no Whisper/WhisperX engine or model weights; supply an SRT transcript instead".to_string()))
    }

    /// Step 1 — load a caller-supplied transcript (SRT segments).
    pub fn load_transcript(&mut self, segments: Vec<TranscriptSegment>) -> Result<()> {
        self.require(State::Idle, "load_transcript")?;
        if segments.is_empty() {
            return Err(RustFormError::Input(
                "transcript is empty; supply at least one SRT segment".to_string(),
            ));
        }
        self.transcript = segments;
        self.state = State::TranscriptLoaded;
        Ok(())
    }

    /// Step 2 — pick best moments.
    ///
    /// Deterministic placeholder ranking only: a segment scores higher
    /// when its duration is in the 15-60 s band and it carries more
    /// words (speech density). This is NOT AI scoring and must not be
    /// described as the repo's moment detection.
    pub fn pick_moments(&mut self, max_moments: usize) -> Result<&[Moment]> {
        self.require(State::TranscriptLoaded, "pick_moments")?;
        if max_moments == 0 {
            return Err(RustFormError::Input(
                "max_moments must be at least 1".to_string(),
            ));
        }
        let mut scored: Vec<Moment> = self
            .transcript
            .iter()
            .map(|seg| {
                let dur = seg.duration_ms() as f64;
                // Duration band: 15-60 s scores 1.0, falling off outside.
                let band = if (15_000.0..=60_000.0).contains(&dur) {
                    1.0
                } else if dur < 15_000.0 {
                    (dur / 15_000.0).max(0.0)
                } else {
                    (60_000.0 / dur).max(0.0)
                };
                let words = seg.text.split_whitespace().count() as f64;
                let density = (words / (dur / 1000.0)).min(3.0) / 3.0;
                Moment {
                    start_ms: seg.start_ms,
                    end_ms: seg.end_ms,
                    score: (0.6 * band + 0.4 * density).min(1.0),
                }
            })
            .collect();
        scored.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        scored.truncate(max_moments);
        scored.sort_by_key(|m| m.start_ms);
        self.moments = scored;
        self.state = State::MomentsPicked;
        Ok(&self.moments)
    }

    /// Step 3 — download plan. Records the yt-dlp command; never runs
    /// it and downloads no media. The caller runs the download.
    pub fn plan_download(&mut self, url: &str) -> Result<&DownloadPlan> {
        self.require(State::MomentsPicked, "plan_download")?;
        if !url.starts_with("http://") && !url.starts_with("https://") {
            return Err(RustFormError::Input(
                "download URL must start with http:// or https://".to_string(),
            ));
        }
        let plan = DownloadPlan {
            url: url.to_string(),
            command: format!(
                "yt-dlp --format \"bestvideo[height<=1080]+bestaudio/best[height<=1080]\" --output \"3_download/downloads/%(title)s.%(ext)s\" {url}"
            ),
        };
        self.download = Some(plan);
        self.state = State::Downloaded;
        Ok(self.download.as_ref().unwrap())
    }

    /// Step 4 — cut clips from the picked moments.
    /// `source_duration_ms` is the downloaded video's measured duration;
    /// moments outside it are refused, never clipped silently.
    pub fn cut_clips(&mut self, source_duration_ms: u64) -> Result<&[ClipPlan]> {
        self.require(State::Downloaded, "cut_clips")?;
        if source_duration_ms == 0 {
            return Err(RustFormError::Input(
                "source_duration_ms must be measured and non-zero".to_string(),
            ));
        }
        let mut clips = Vec::new();
        for (i, m) in self.moments.iter().enumerate() {
            if m.end_ms > source_duration_ms {
                return Err(RustFormError::Input(format!(
                    "moment {} ({}-{} ms) exceeds source duration {} ms",
                    i, m.start_ms, m.end_ms, source_duration_ms
                )));
            }
            clips.push(ClipPlan {
                index: i,
                start_ms: m.start_ms,
                end_ms: m.end_ms,
                width: 1080,
                height: 1920,
                caption_style: self.caption_style,
                // Centre-crop: fixed x offset; face-track would move it.
                crop_x: 0,
            });
        }
        self.clips = clips;
        self.state = State::Clipped;
        Ok(&self.clips)
    }

    /// Step 5a — face-track reframe. Always refused: Ali Studio has no
    /// face-track driver yet (no OpenCV face detection wired in).
    pub fn reframe_face_track(&self) -> Result<()> {
        Err(RustFormError::Unsupported("face-track reframe is unsupported: no face-track driver in Ali Studio yet; use centre-crop reframe instead".to_string()))
    }

    /// Step 5b — centre-crop reframe to vertical 1080x1920.
    /// `source_width`/`source_height` are the measured source size;
    /// a source narrower than 1080 cannot be centre-cropped to 1080 wide.
    pub fn reframe_centre(&mut self, source_width: u32, source_height: u32) -> Result<&[ClipPlan]> {
        self.require(State::Clipped, "reframe_centre")?;
        if source_width < 1080 {
            return Err(RustFormError::Input(format!(
                "source width {source_width} is below 1080; cannot centre-crop to 1080x1920"
            )));
        }
        if source_height == 0 {
            return Err(RustFormError::Input(
                "source_height must be non-zero".to_string(),
            ));
        }
        // Centre the 1080-wide crop in the source frame.
        let crop_x = (source_width - 1080) / 2;
        for clip in self.clips.iter_mut() {
            clip.crop_x = crop_x;
            clip.width = 1080;
            clip.height = 1920;
        }
        self.state = State::Reframed;
        Ok(&self.clips)
    }

    /// Step 5c — podcast mode: rotate the crop between two speakers.
    /// Refused without measured speaker positions: positions are never
    /// guessed. With positions supplied, the crop alternates per clip.
    pub fn reframe_podcast(&mut self, speaker_x: Option<(u32, u32)>) -> Result<&[ClipPlan]> {
        self.require(State::Clipped, "reframe_podcast")?;
        if self.mode != ReframeMode::Podcast {
            return Err(RustFormError::Input(
                "podcast reframe requires ReframeMode::Podcast".to_string(),
            ));
        }
        let (left, right) = match speaker_x {
            Some((l, r)) => (l, r),
            None => {
                return Err(RustFormError::NotMeasured("podcast speaker positions are not measured; auto-detection is unsupported, supply positions or use centre-crop".to_string()));
            }
        };
        for (i, clip) in self.clips.iter_mut().enumerate() {
            clip.crop_x = if i % 2 == 0 { left } else { right };
            clip.width = 1080;
            clip.height = 1920;
        }
        self.state = State::Reframed;
        Ok(&self.clips)
    }

    /// Step 6 — burn captions (plan only). The style was chosen at
    /// construction; changing it here requires an explicit new style.
    /// Every clip must be within the export preset cap, else refused.
    pub fn burn_captions(&mut self, preset: ExportPreset) -> Result<&[ClipPlan]> {
        self.require(State::Reframed, "burn_captions")?;
        let cap_ms = (preset.duration_cap_s * 1000.0) as u64;
        for clip in &self.clips {
            if clip.duration_ms() > cap_ms {
                return Err(RustFormError::Input(format!(
                    "clip {} is {} ms, over the {} preset cap of {} ms; refusing instead of silently trimming",
                    clip.index,
                    clip.duration_ms(),
                    preset.name,
                    cap_ms
                )));
            }
        }
        self.state = State::Captioned;
        Ok(&self.clips)
    }

    /// Deliver: only after captions are burned.
    pub fn deliver(&mut self) -> Result<()> {
        self.require(State::Captioned, "deliver")?;
        self.state = State::Delivered;
        Ok(())
    }

    /// Vertical crop plan for one source frame, centre-crop.
    /// Returns (crop_x, crop_width, crop_height) for a 1080x1920 output.
    pub fn vertical_crop_plan(source_width: u32, source_height: u32) -> Result<(u32, u32, u32)> {
        if source_width < 1080 || source_height == 0 {
            return Err(RustFormError::Input(
                "source must be at least 1080 wide for a 1080x1920 vertical crop".to_string(),
            ));
        }
        Ok(((source_width - 1080) / 2, 1080, 1920))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn segments() -> Vec<TranscriptSegment> {
        vec![
            TranscriptSegment::new(0, 45_000, "hello world this is a great moment for the clip")
                .unwrap(),
            TranscriptSegment::new(60_000, 70_000, "short").unwrap(),
            TranscriptSegment::new(
                120_000,
                180_000,
                "another long and interesting segment with many words in it for the audience",
            )
            .unwrap(),
        ]
    }

    fn pipeline() -> RipClips {
        let mut p = RipClips::new(ReframeMode::General, CaptionStyle::TikTokClassic);
        p.load_transcript(segments()).unwrap();
        p.pick_moments(2).unwrap();
        p.plan_download("https://youtu.be/EXAMPLE").unwrap();
        p.cut_clips(200_000).unwrap();
        p
    }

    #[test]
    fn full_pipeline_centre_crop_delivers() {
        let mut p = pipeline();
        p.reframe_centre(1920, 1080).unwrap();
        assert_eq!(p.clips[0].crop_x, 420);
        assert_eq!(p.clips[0].width, 1080);
        assert_eq!(p.clips[0].height, 1920);
        p.burn_captions(lookup_preset("shorts").unwrap()).unwrap();
        p.deliver().unwrap();
        assert_eq!(p.state, State::Delivered);
    }

    #[test]
    fn transcribe_refused_unsupported() {
        let p = RipClips::new(ReframeMode::General, CaptionStyle::Neon);
        let err = p.transcribe("https://youtu.be/EXAMPLE").unwrap_err();
        assert_eq!(err.mcp_kind(), "unsupported");
    }

    #[test]
    fn face_track_refused_unsupported() {
        let p = pipeline();
        let err = p.reframe_face_track().unwrap_err();
        assert_eq!(err.mcp_kind(), "unsupported");
    }

    #[test]
    fn moments_ranked_deterministically() {
        let mut p = RipClips::new(ReframeMode::General, CaptionStyle::WordPop);
        p.load_transcript(segments()).unwrap();
        let moments = p.pick_moments(2).unwrap().to_vec();
        assert_eq!(moments.len(), 2);
        // The 45 s and 60 s segments are in the 15-60 s band; the 10 s one is not.
        assert!(moments.iter().all(|m| m.score > 0.0 && m.score <= 1.0));
        assert!(moments[0].start_ms == 0 || moments[0].start_ms == 120_000);
    }

    #[test]
    fn empty_transcript_refused() {
        let mut p = RipClips::new(ReframeMode::General, CaptionStyle::BoldYellow);
        let err = p.load_transcript(vec![]).unwrap_err();
        assert_eq!(err.mcp_kind(), "input");
    }

    #[test]
    fn bad_url_refused() {
        let mut p = RipClips::new(ReframeMode::General, CaptionStyle::TikTokClassic);
        p.load_transcript(segments()).unwrap();
        p.pick_moments(1).unwrap();
        let err = p.plan_download("not-a-url").unwrap_err();
        assert_eq!(err.mcp_kind(), "input");
    }

    #[test]
    fn download_is_plan_only_no_media() {
        let mut p = RipClips::new(ReframeMode::General, CaptionStyle::TikTokClassic);
        p.load_transcript(segments()).unwrap();
        p.pick_moments(1).unwrap();
        let plan = p.plan_download("https://youtu.be/EXAMPLE").unwrap();
        assert!(plan.command.contains("yt-dlp"));
        assert!(plan.command.contains("https://youtu.be/EXAMPLE"));
    }

    #[test]
    fn moment_beyond_source_refused() {
        let mut p = RipClips::new(ReframeMode::General, CaptionStyle::TikTokClassic);
        p.load_transcript(segments()).unwrap();
        p.pick_moments(3).unwrap();
        p.plan_download("https://youtu.be/EXAMPLE").unwrap();
        let err = p.cut_clips(100_000).unwrap_err();
        assert_eq!(err.mcp_kind(), "input");
    }

    #[test]
    fn narrow_source_refused_for_vertical_crop() {
        let mut p = pipeline();
        let err = p.reframe_centre(640, 360).unwrap_err();
        assert_eq!(err.mcp_kind(), "input");
    }

    #[test]
    fn over_cap_clip_refused_not_trimmed() {
        let mut p = RipClips::new(ReframeMode::General, CaptionStyle::BoxedBar);
        p.load_transcript(vec![TranscriptSegment::new(
            0,
            200_000,
            "a very long segment with many words",
        )
        .unwrap()])
            .unwrap();
        p.pick_moments(1).unwrap();
        p.plan_download("https://youtu.be/EXAMPLE").unwrap();
        p.cut_clips(300_000).unwrap();
        p.reframe_centre(1920, 1080).unwrap();
        let err = p
            .burn_captions(lookup_preset("reels").unwrap())
            .unwrap_err();
        assert_eq!(err.mcp_kind(), "input");
    }

    #[test]
    fn podcast_without_positions_is_not_measured() {
        let mut p = RipClips::new(ReframeMode::Podcast, CaptionStyle::PodcastModern);
        p.load_transcript(segments()).unwrap();
        p.pick_moments(2).unwrap();
        p.plan_download("https://youtu.be/EXAMPLE").unwrap();
        p.cut_clips(200_000).unwrap();
        let err = p.reframe_podcast(None).unwrap_err();
        assert_eq!(err.mcp_kind(), "not_measured");
    }

    #[test]
    fn podcast_with_positions_alternates() {
        let mut p = RipClips::new(ReframeMode::Podcast, CaptionStyle::PodcastModern);
        p.load_transcript(segments()).unwrap();
        p.pick_moments(2).unwrap();
        p.plan_download("https://youtu.be/EXAMPLE").unwrap();
        p.cut_clips(200_000).unwrap();
        let clips = p.reframe_podcast(Some((100, 800))).unwrap().to_vec();
        assert_eq!(clips[0].crop_x, 100);
        assert_eq!(clips[1].crop_x, 800);
    }

    #[test]
    fn caption_style_ids_1_to_8_only() {
        assert_eq!(
            CaptionStyle::from_id(1).unwrap(),
            CaptionStyle::TikTokClassic
        );
        assert_eq!(CaptionStyle::from_id(8).unwrap(), CaptionStyle::BoxedBar);
        assert_eq!(CaptionStyle::from_id(9).unwrap_err().mcp_kind(), "input");
        assert_eq!(CaptionStyle::from_id(0).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn out_of_order_step_refused() {
        let mut p = RipClips::new(ReframeMode::General, CaptionStyle::Neon);
        let err = p.pick_moments(1).unwrap_err();
        assert_eq!(err.mcp_kind(), "input");
        let err = p.deliver().unwrap_err();
        assert_eq!(err.mcp_kind(), "input");
    }

    #[test]
    fn vertical_crop_plan_centres() {
        assert_eq!(
            RipClips::vertical_crop_plan(1920, 1080).unwrap(),
            (420, 1080, 1920)
        );
        assert_eq!(
            RipClips::vertical_crop_plan(640, 360)
                .unwrap_err()
                .mcp_kind(),
            "input"
        );
    }
}

/// CLI request for one ripclips run. The transcript is always
/// caller-supplied (transcribe stays `Unsupported`); the download
/// is a plan only (no media is downloaded by this module).
#[derive(Debug, Clone, serde::Deserialize)]
pub struct RipClipsRequest {
    pub segments: Vec<TranscriptSegment>,
    #[serde(default = "default_mode")]
    pub mode: ReframeMode,
    #[serde(default = "default_caption_style")]
    pub caption_style_id: u8,
    #[serde(default = "default_max_moments")]
    pub max_moments: usize,
    pub url: String,
    pub source_duration_ms: u64,
    pub source_width: u32,
    pub source_height: u32,
    #[serde(default = "default_preset")]
    pub preset: String,
    /// Speaker x positions for podcast reframe, if any. Without
    /// them podcast reframe is `NotMeasured`, never guessed.
    #[serde(default)]
    pub speaker_x: Option<(u32, u32)>,
    /// Round 4 opt-in real render (default false = plan only).
    /// Caller media: `real_frames` or `real_clips` (+
    /// `real_transitions`) or a single `source_path` rendered
    /// whole; result carries measured `real_output`.
    #[serde(flatten)]
    pub real: crate::rust_form::real_render::RealRenderFields,
}

fn default_mode() -> ReframeMode {
    ReframeMode::General
}

fn default_caption_style() -> u8 {
    1
}

fn default_max_moments() -> usize {
    3
}

fn default_preset() -> String {
    "shorts".to_string()
}

/// Result of a ripclips run.
#[derive(Debug, Clone, serde::Serialize)]
pub struct RipClipsResult {
    pub state: State,
    pub moments: Vec<Moment>,
    pub download: Option<DownloadPlan>,
    pub clips: Vec<ClipPlan>,
    /// Round 4: measured real render, present only when
    /// `execute_real` rendered caller media.
    #[serde(default)]
    pub real_output: Option<crate::rust_form::real_render::RealOutput>,
}

/// Run the ripclips shape end to end: load transcript -> pick
/// moments -> download plan -> cut clips -> centre-crop reframe
/// (or podcast reframe when positions are supplied) -> burn
/// captions (over-cap clips refused, never silently trimmed) ->
/// deliver. Face-track reframe is refused `Unsupported` (no
/// face-track driver). Rust-form workflow shape, NOT a port of
/// ripclips' code.
pub fn run_ripclips(req: RipClipsRequest) -> Result<RipClipsResult> {
    // Round 4 execute_real: caller media rendered for real;
    // default plan unchanged.
    let real_output = req.real.execute("ripclips")?;
    let mut p = RipClips::new(req.mode, CaptionStyle::from_id(req.caption_style_id)?);
    p.load_transcript(req.segments)?;
    let moments = p.pick_moments(req.max_moments)?.to_vec();
    let download = p.plan_download(&req.url)?.clone();
    let _ = p.cut_clips(req.source_duration_ms)?.to_vec();
    if req.mode == ReframeMode::Podcast {
        p.reframe_podcast(req.speaker_x)?;
    } else {
        p.reframe_centre(req.source_width, req.source_height)?;
    }
    let clips = p.burn_captions(lookup_preset(&req.preset)?)?.to_vec();
    p.deliver()?;
    Ok(RipClipsResult {
            real_output,
        state: p.state,
        moments,
        download: Some(download),
        clips,
    })
}
