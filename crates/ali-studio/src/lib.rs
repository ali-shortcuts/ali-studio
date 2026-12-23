#![recursion_limit = "512"]
//! Ali Studio core — v0.1 merged engine (2026-12-02, Agent G).
//!
//! Merged from:
//! - Agent A (`work/engine-v01/`): proven probe → cut → verify loop on
//!   FFmpeg 8.1.2, std-only subprocess contract.
//! - Agent B (`work/skills-port/`): ffmpeg-skill workflow + 10 MCP tool
//!   schemas (contract only; no ffmpeg-skill Python was copied).
//! - Agent D (`work/timeline-motion/TIMELINE-MODEL.md`): OTIO-inspired
//!   Timeline v0.2 model.
//!
//! What this is NOT: no 33 tools are merged, no GPL code was copied,
//! no Whisper/WhisperX model is bundled. An MCP server DOES exist now
//! (Agent N, 2026-12-02): `mcp` module, JSON-RPC over stdio, the 10
//! tools from `work/skills-port/mcp-tools.json`, dispatching to the
//! engine methods above — no ffmpeg logic re-implemented.
//! The engine is one FFmpeg subprocess driver behind the `VideoEngine`
//! trait. Transcription is `Unsupported` until a Whisper/WhisperX
//! engine lands (Agent C design). Scene detection and silence trimming
//! ARE merged (Agent J drivers, merged by Agent K, 2026-12-02):
//! PySceneDetect + torch-free Silero VAD ONNX + auto-editor, all as
//! subprocesses — the Silero ONNX model file itself is NOT vendored
//! into this crate (its own terms were not separately checked); the
//! drivers resolve it from `work/drivers-scene-silence/` at dev time
//! or from `ALI_STUDIO_VAD_MODEL`.
//!
//! Driver modules (moved in from `work/drivers-scene-silence/`):
//! * `driver_common` — `DriverError` (7 MCP kinds) + timeout runner.
//! * `scene_detect` — PySceneDetect subprocess + CSV parser.
//! * `silence_trim` — ONNX VAD sidecar + auto-editor `--keep` trim.
//!
//! Tools modules (moved in from `work/tools-ffmpeg-skill-2/`, Agent L,
//! merged by Agent M, 2026-12-02):
//! * `tools::caption` — SRT-only burn/mux via ffmpeg-skill `caption.py`.
//! * `tools::overlay` — text overlay via direct ffmpeg `drawtext`.
//! * `tools::loudness` — two-pass EBU R128 via ffmpeg-skill `loudness.py`.
//! * `tools::export` — reels/shorts/tiktok via ffmpeg-skill `export.py`.
//! L's `driver_common.rs` was NOT moved in — the crate already has the
//! newer copy (Agent K), whose `to_video_error()` returns `VideoError`;
//! L's copy returned a `String`. One copy only, no duplicate code.

pub mod archive;
pub mod audio_synth;
pub mod batch;
pub mod capture;
pub mod cache;
pub mod crash;
pub mod doctor;
pub mod color_audio;
pub mod decorate;
pub mod draw_anim;
pub mod driver_common;
pub mod grade;
pub mod hwaccel;
pub mod interchange;
pub mod mcp;
pub mod mcp_http;
pub mod node_graph;
pub mod script;
pub mod plugins;
pub mod photo;
pub mod review;
pub mod restore;
pub mod media;
pub mod presets;
pub mod project_file;
pub mod qc;
pub mod rust_form;
pub mod scene_detect;
pub mod scene3d;
pub mod settings;
pub mod silence_trim;
pub mod smart_local;
pub mod social;
pub mod templates;
pub mod timeline_pro;
pub use timeline_pro::{ClipMask, MaskShape};
pub mod timeline_edit;
pub mod tools;
pub mod vector_motion;
pub mod vfx;
pub mod video360;
pub mod frameio;
pub mod tracker;
pub mod inpaint;
pub mod greenscreen;
pub mod render_util;
pub mod hdr;
pub mod retime;
pub mod scale;
pub mod podcast;
pub mod tutorial;
pub mod dataviz;
pub mod raster;
pub mod map_route;
pub mod lyric_video;
pub mod sports;
pub mod whiteboard;
pub mod meme;
pub mod tour;

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;
use thiserror::Error;

/// Product name — defined in ONE place only.
///
/// Provisional and changeable (owner, 2026-12-02): "Ali Studio" is the
/// name for now, not final. Renaming = changing this constant (plus the
/// Cargo package name) and rebuilding. No timeline, engine or Skill
/// logic depends on this value.
pub const PRODUCT_NAME: &str = "Ali Studio";

/// User-visible version: exactly two numbers (owner rule). The internal
/// Cargo package version stays three-number for tooling and is never shown.
pub const VERSION: &str = "v0.1";

#[derive(Debug, Error)]
pub enum VideoError {
    #[error("input not found: {0}")]
    InputNotFound(PathBuf),
    #[error("engine not available: {0}")]
    EngineUnavailable(String),
    #[error("render failed: {0}")]
    RenderFailed(String),
    #[error("cancelled")]
    Cancelled,
    #[error("missing tool: {0}")]
    MissingTool(String),
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("probe failed: {0}")]
    ProbeFailed(String),
    #[error("cut failed: {0}")]
    CutFailed(String),
    #[error("verify failed: {0}")]
    VerifyFailed(String),
    #[error("unsupported in v0.1: {0}")]
    Unsupported(String),
    /// A subprocess ran longer than its timeout (Agent K: added at the
    /// scene/silence merge so `DriverError::Timeout` maps 1:1 instead
    /// of being hidden behind `EngineUnavailable`).
    #[error("timed out: {0}")]
    Timeout(String),
    /// A property could not be measured (e.g. a detector produced no
    /// usable output). Added at the scene/silence merge so
    /// `DriverError::NotMeasured` maps 1:1 instead of being hidden
    /// behind `ProbeFailed`.
    #[error("not measured: {0}")]
    NotMeasured(String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

// ---------------------------------------------------------------------------
// Timeline v0.2 (Agent D design, OTIO-inspired, frame-quantised)
// ---------------------------------------------------------------------------

/// Frame-quantised time. Seconds = value as f64 / rate as f64.
/// All timeline math is integer frames; never float milliseconds.
///
/// NOTE (breaking change vs the v0.1 skeleton): the old
/// `Clip { source, start_ms, duration_ms }` is REPLACED, not kept.
/// `start_ms` conflated "where in the source" with "where on the
/// timeline". v0.2 keeps them separate: `source_range` is the trimmed
/// segment inside the source file; a clip's position on its track is
/// derived (sum of preceding items' durations), never stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RationalTime {
    /// Frame number.
    pub value: i64,
    /// Frames per second (timeline rate).
    pub rate: i32,
}

impl Default for RationalTime {
    fn default() -> Self { Self { value: 0, rate: 30 } }
}
impl Default for TimeRange {
    fn default() -> Self { Self { start: RationalTime::default(), duration: RationalTime::default() } }
}
impl Default for Clip {
    fn default() -> Self {
        Self {
            name: String::new(), source: PathBuf::new(),
            source_range: TimeRange::default(), available_range: None,
            speed: 1.0, enabled: true, effects: Vec::new(),
            metadata: serde_json::Map::new(), mask: None, sequence_ref: None, group: None,
        }
    }
}

impl RationalTime {
    pub fn new(value: i64, rate: i32) -> Result<Self, VideoError> {
        if rate <= 0 {
            return Err(VideoError::InvalidInput(format!(
                "RationalTime rate must be > 0, got {rate}"
            )));
        }
        Ok(Self { value, rate })
    }

    /// Build from seconds at the given rate (rounded to nearest frame).
    pub fn from_seconds(seconds: f64, rate: i32) -> Result<Self, VideoError> {
        if rate <= 0 {
            return Err(VideoError::InvalidInput(format!(
                "RationalTime rate must be > 0, got {rate}"
            )));
        }
        if !seconds.is_finite() || seconds < 0.0 {
            return Err(VideoError::InvalidInput(format!(
                "seconds must be finite and >= 0, got {seconds}"
            )));
        }
        Ok(Self {
            value: (seconds * rate as f64).round() as i64,
            rate,
        })
    }

    pub fn seconds(&self) -> f64 {
        self.value as f64 / self.rate as f64
    }

    /// Rescale to another rate by integer frames (round half-up).
    pub fn rescale(&self, new_rate: i32) -> Result<Self, VideoError> {
        if new_rate <= 0 {
            return Err(VideoError::InvalidInput(format!(
                "rescale rate must be > 0, got {new_rate}"
            )));
        }
        if self.rate <= 0 {
            return Err(VideoError::InvalidInput(format!(
                "RationalTime rate must be > 0, got {} (deserialised project?)",
                self.rate
            )));
        }
        let value = self
            .value
            .checked_mul(new_rate as i64)
            .and_then(|v| v.checked_add(self.rate as i64 / 2))
            .map(|v| v / self.rate as i64)
            .ok_or_else(|| {
                VideoError::InvalidInput("RationalTime rescale overflow".into())
            })?;
        Ok(Self {
            value,
            rate: new_rate,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimeRange {
    pub start: RationalTime,
    pub duration: RationalTime,
}

impl TimeRange {
    pub fn new(start: RationalTime, duration: RationalTime) -> Result<Self, VideoError> {
        if start.rate != duration.rate {
            return Err(VideoError::InvalidInput(format!(
                "TimeRange start rate {} != duration rate {}",
                start.rate, duration.rate
            )));
        }
        if duration.value < 0 {
            return Err(VideoError::InvalidInput(
                "TimeRange duration must be >= 0".to_string(),
            ));
        }
        Ok(Self { start, duration })
    }

    pub fn end(&self) -> RationalTime {
        RationalTime {
            value: self.start.value + self.duration.value,
            rate: self.start.rate,
        }
    }

    pub fn seconds_start(&self) -> f64 {
        self.start.seconds()
    }
    pub fn seconds_duration(&self) -> f64 {
        self.duration.seconds()
    }
    pub fn seconds_end(&self) -> f64 {
        self.end().seconds()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum TrackKind {
    #[default]
    Video,
    Audio,
    /// Adjustment layer: clips carry real_effects applied to the
    /// composite below during their time range (timeline_pro).
    Adjustment,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Transition {
    /// e.g. "cross_dissolve" | "wipe" | "fade_black". Unknown kinds must
    /// fail import, never be silently mapped (Agent D rule).
    pub kind: String,
    pub in_offset: RationalTime,
    pub out_offset: RationalTime,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Clip {
    pub name: String,
    /// Source media file (OTIO `target_url`).
    pub source: PathBuf,
    /// Trimmed segment of the source actually used (OTIO `source_range`).
    pub source_range: TimeRange,
    /// Whole source file, if known (OTIO `available_range`).
    /// `None` = unknown — probe with ffprobe before render.
    pub available_range: Option<TimeRange>,
    /// Playback speed; 1.0 = normal. Ali Studio extension (OTIO has none).
    #[serde(default = "default_speed")]
    pub speed: f64,
    /// OTIO `Item.enabled`.
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    /// Effect names only in v0.2; typed effects later.
    #[serde(default)]
    pub effects: Vec<String>,
    /// Unknown metadata preserved verbatim on round-trip.
    #[serde(default)]
    pub metadata: serde_json::Map<String, serde_json::Value>,
    /// Clip mask (rectangle/ellipse, feather, invert) — timeline_pro.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mask: Option<ClipMask>,
    /// Nested sequence: name of a timeline in Project.sequences.
    /// When set, `source` is ignored at render (the sequence is
    /// rendered recursively first); source_range trims into it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sequence_ref: Option<String>,
    /// Editor group name (timeline-ux): clips sharing a group are
    /// selected/moved/deleted together in the GUI. Render ignores it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
}

fn default_speed() -> f64 {
    1.0
}
fn default_enabled() -> bool {
    true
}

impl Clip {
    /// Convenience constructor for a whole-file clip starting at 0.
    pub fn whole_file(
        name: impl Into<String>,
        source: PathBuf,
        duration: TimeRange,
        fps: i32,
    ) -> Result<Self, VideoError> {
        let start = RationalTime::new(0, fps)?;
        Ok(Self {
            name: name.into(),
            source,
            source_range: TimeRange::new(start, duration.duration)?,
            available_range: Some(duration),
            speed: 1.0,
            enabled: true,
            effects: Vec::new(),
            metadata: serde_json::Map::new(),
            mask: None,
            sequence_ref: None,
            group: None,
        })
    }

    /// Migration helper from the deleted v0.1 `Clip { start_ms, duration_ms }`.
    /// `start_ms` was the source in-point; the timeline position was
    /// never stored in v0.1 and is not invented here.
    pub fn from_legacy_ms(
        source: PathBuf,
        start_ms: u64,
        duration_ms: u64,
        fps: i32,
    ) -> Result<Self, VideoError> {
        let start = RationalTime::from_seconds(start_ms as f64 / 1000.0, fps)?;
        let duration = RationalTime::from_seconds(duration_ms as f64 / 1000.0, fps)?;
        Ok(Self {
            name: source
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| "clip".to_string()),
            source,
            source_range: TimeRange::new(start, duration)?,
            available_range: None,
            speed: 1.0,
            enabled: true,
            effects: Vec::new(),
            metadata: serde_json::Map::new(),
            mask: None,
            sequence_ref: None,
            group: None,
        })
    }

    /// Duration of this item on its track, in frames.
    pub fn duration_frames(&self) -> i64 {
        // Effective timeline duration: speed 2.0 halves it.
        if self.speed.is_finite() && self.speed > 0.0 {
            (self.source_range.duration.value as f64 / self.speed).round() as i64
        } else { self.source_range.duration.value }
    }
    pub fn effective_seconds(&self) -> f64 {
        if self.speed.is_finite() && self.speed > 0.0 {
            self.source_range.seconds_duration() / self.speed
        } else { self.source_range.seconds_duration() }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum TimelineItem {
    Clip(Clip),
    Gap { duration: RationalTime },
    Transition(Transition),
}

impl TimelineItem {
    pub fn duration_frames(&self) -> i64 {
        match self {
            TimelineItem::Clip(c) => c.duration_frames(),
            TimelineItem::Gap { duration } => duration.value,
            // A transition overlaps its neighbours; it adds no length.
            TimelineItem::Transition(_) => 0,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Track {
    pub kind: TrackKind,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub items: Vec<TimelineItem>,
    /// Edit protection: split/trim/delete/add refuse on locked tracks.
    #[serde(default, skip_serializing_if = "is_false")]
    pub locked: bool,
    /// Audio tracks: excluded from the mix.
    #[serde(default, skip_serializing_if = "is_false")]
    pub muted: bool,
    /// Solo: when any track of a kind is solo, only solo tracks render.
    #[serde(default, skip_serializing_if = "is_false")]
    pub solo: bool,
    /// Video/adjustment tracks: excluded from render.
    #[serde(default, skip_serializing_if = "is_false")]
    pub hidden: bool,
    /// Mixer gain for this track's audio, dB -60..=12 (mixer round).
    /// Applied per source before amix/loudnorm, so it sets the
    /// balance between tracks; final loudness stays -14 LUFS when
    /// an audio mix runs. 0 = unity.
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub volume_db: f64,
    /// Mixer stereo pan -1.0 (full left) ..= 1.0 (full right),
    /// constant-power law. 0 = centre.
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub pan: f64,
}

fn is_false(b: &bool) -> bool {
    !*b
}
fn is_zero_f64(v: &f64) -> bool {
    *v == 0.0
}

/// Validate mixer settings; out-of-range refuses, never clamps
/// silently (a typed 30 dB in project JSON is a mistake to name).
pub fn validate_mixer(volume_db: f64, pan: f64, what: &str) -> Result<(), VideoError> {
    if !volume_db.is_finite() || !(-60.0..=12.0).contains(&volume_db) {
        return Err(VideoError::InvalidInput(format!(
            "{what}: volume_db {volume_db} out of range -60..=12"
        )));
    }
    if !pan.is_finite() || !(-1.0..=1.0).contains(&pan) {
        return Err(VideoError::InvalidInput(format!(
            "{what}: pan {pan} out of range -1..=1"
        )));
    }
    Ok(())
}

/// ffmpeg filter applying mixer gain+pan to a stereo stream.
/// Constant-power balance law normalised at centre:
/// L = cos((pan+1)*pi/4)/cos(pi/4), R = sin((pan+1)*pi/4)/cos(pi/4),
/// so centre is unity on both channels, hard pan silences the
/// opposite channel and boosts the kept one by +3 dB (total power
/// preserved). Implemented with the `pan` filter on already-stereo
/// input (callers aresample/aformat to stereo first, so mono
/// sources are upmixed before panning; a stereo source keeps its
/// own L/R content — this is balance, not mono re-panning).
/// Returns None at unity/centre so default renders are unchanged.
pub fn mixer_filter(volume_db: f64, pan: f64) -> Option<String> {
    if volume_db == 0.0 && pan == 0.0 {
        return None;
    }
    let gain = 10f64.powf(volume_db / 20.0) / std::f64::consts::FRAC_1_SQRT_2;
    let angle = (pan + 1.0) * std::f64::consts::FRAC_PI_4;
    let (l, r) = (gain * angle.cos(), gain * angle.sin());
    // pan filter coefficients are exact per-channel gains
    // (measured: 1.414/0 on mono-upmixed sine -> L RMS x1.414, R 0).
    Some(format!(
        "pan=stereo|c0={l:.6}*c0|c1={r:.6}*c1"
    ))
}

impl Track {
    pub fn duration_frames(&self) -> i64 {
        self.items.iter().map(|i| i.duration_frames()).sum()
    }

    /// Position (in frames from track start) of item `index`, derived as
    /// the cumulative sum of preceding items — never stored.
    pub fn item_position_frames(&self, index: usize) -> i64 {
        self.items[..index.min(self.items.len())]
            .iter()
            .map(|i| i.duration_frames())
            .sum()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Marker {
    pub time: RationalTime,
    #[serde(default)]
    pub comment: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Timeline {
    /// Single timeline rate (fps); every RationalTime.rate must equal it.
    pub fps: i32,
    #[serde(default)]
    pub tracks: Vec<Track>,
    #[serde(default)]
    pub markers: Vec<Marker>,
}

impl Default for Timeline {
    fn default() -> Self {
        Self {
            fps: 30,
            tracks: Vec::new(),
            markers: Vec::new(),
        }
    }
}

impl Timeline {
    pub fn new(fps: i32) -> Self {
        Self {
            fps,
            tracks: Vec::new(),
            markers: Vec::new(),
        }
    }

    /// One video track holding the given clips (v0.1 flat-list migration).
    pub fn single_track(fps: i32, clips: Vec<Clip>) -> Self {
        Self {
            fps,
            tracks: vec![Track {
                kind: TrackKind::Video,
                name: "V1".to_string(),
                items: clips.into_iter().map(TimelineItem::Clip).collect(),
             ..Default::default() }],
            markers: Vec::new(),
        }
    }

    pub fn duration_frames(&self) -> i64 {
        self.tracks
            .iter()
            .map(|t| t.duration_frames())
            .max()
            .unwrap_or(0)
    }

    pub fn duration_seconds(&self) -> f64 {
        self.duration_frames() as f64 / self.fps as f64
    }

    /// First enabled video clip, if the timeline has exactly one clip
    /// in total. Used by the v0.1 single-clip render path.
    pub fn single_clip(&self) -> Option<&Clip> {
        let mut found: Option<&Clip> = None;
        for track in &self.tracks {
            for item in &track.items {
                if let TimelineItem::Clip(c) = item {
                    if !c.enabled {
                        continue;
                    }
                    if found.is_some() {
                        return None;
                    }
                    found = Some(c);
                }
            }
        }
        found
    }

    pub fn clip_count(&self) -> usize {
        self.tracks
            .iter()
            .flat_map(|t| t.items.iter())
            .filter(|i| matches!(i, TimelineItem::Clip(_)))
            .count()
    }

    /// Video tracks that contain at least one item.
    pub fn video_tracks(&self) -> Vec<&Track> {
        self.tracks
            .iter()
            .filter(|t| t.kind == TrackKind::Video && !t.items.is_empty())
            .collect()
    }

    /// Audio tracks that contain at least one item.
    pub fn audio_tracks(&self) -> Vec<&Track> {
        self.tracks
            .iter()
            .filter(|t| t.kind == TrackKind::Audio && !t.items.is_empty())
            .collect()
    }

    /// Enabled clips on the first video track, in play order.
    pub fn enabled_video_clips(&self) -> Vec<&Clip> {
        self.video_tracks()
            .first()
            .map(|t| {
                t.items
                    .iter()
                    .filter_map(|i| match i {
                        TimelineItem::Clip(c) if c.enabled => Some(c),
                        _ => None,
                    })
                    .collect()
            })
            .unwrap_or_default()
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Project {
    pub name: String,
    pub timeline: Timeline,
    /// Named nested sequences referenced by Clip.sequence_ref.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub sequences: std::collections::BTreeMap<String, Timeline>,
}

impl Project {
    pub fn load_json(path: &std::path::Path) -> Result<Self, VideoError> {
        let text = crate::driver_common::read_text_capped(
            path,
            crate::driver_common::CAP_PROJECT,
            "project JSON",
        )
        .map_err(|e| VideoError::InvalidInput(e.message()))?;
        serde_json::from_str(&text).map_err(|e| {
            VideoError::InvalidInput(format!("invalid project JSON {}: {e}", path.display()))
        })
    }

    pub fn to_json(&self) -> Result<String, VideoError> {
        serde_json::to_string_pretty(self)
            .map_err(|e| VideoError::InvalidInput(format!("cannot serialise project: {e}")))
    }

    /// Import a minimal OTIO JSON subset (`.otio` file) into a Project.
    ///
    /// Subset supported (Agent I, 2026-12-02; per TIMELINE-MODEL.md §4/§6):
    /// - `Timeline.1` with a `Stack.1` of `Track.1` children.
    /// - `Clip.2` with `source_range` and/or `ExternalReference.1`
    ///   `target_url` + `available_range`; `source_range: None` falls back
    ///   to the full `available_range`; both missing → import rejected.
    /// - `Gap.1` with a `source_range` (duration only; no source_range → rejected).
    /// - `Transition.1`: `SMPTE_Dissolve` / `CrossDissolve` map to
    ///   `cross_dissolve`; any other `transition_type` → import rejected
    ///   (a wrong dissolve is worse than a refused one).
    /// - `Item.enabled`, `effects` (names only), `metadata` (preserved
    ///   verbatim), timeline `markers`.
    /// - Mixed rates are rescaled to the timeline fps by integer frames
    ///   (round half-up); the fps is the rate of the first time value seen.
    /// - Nested stacks are flattened with a warning (not silently dropped).
    /// - Unknown track `kind` is kept as Video with a warning + metadata.
    ///
    /// NOT supported (export is not implemented at all): `.otioz` / `.otiod`,
    /// nested stacks beyond flattening, `active_media_reference_key` other
    /// than `DEFAULT_MEDIA`, audio-track rendering, `global_start_time`
    /// (stored in clip metadata, render still starts at 0).
    pub fn from_otio_json(path: &std::path::Path) -> Result<OtioImport, VideoError> {
        let text = crate::driver_common::read_text_capped(
            path,
            crate::driver_common::CAP_PROJECT,
            "OTIO",
        )
        .map_err(|e| VideoError::InvalidInput(e.message()))?;
        let v: serde_json::Value = serde_json::from_str(&text).map_err(|e| {
            VideoError::InvalidInput(format!("invalid OTIO JSON {}: {e}", path.display()))
        })?;
        OtioImport::from_value(&v)
    }

    /// Export this project as the minimal OTIO JSON subset that
    /// `from_otio_json` reads (Agent Y, 2026-12-02), so export →
    /// import round-trips: same clips, gaps, cross-dissolve
    /// transitions, markers and clip metadata.
    ///
    /// What the subset cannot express is refused with ONE error
    /// listing every unsupported item found (nothing is silently
    /// dropped or re-interpreted):
    /// - more than one non-empty video track,
    /// - any non-empty audio track (audio tracks are not part of the
    ///   minimal subset; render the music mix first, then export),
    /// - a clip with speed != 1.0 (OTIO has no speed),
    /// - a transition whose kind is not `cross_dissolve` (the only
    ///   kind the subset imports).
    /// Empty tracks are exported (as empty `Track.1` children) so a
    /// round-trip keeps the track layout; clip `effects` (names
    /// only), `enabled` and `metadata` are written verbatim.
    /// `target_url` is written as the clip's source path as stored
    /// (no `file://` prefix is added, so relative paths survive the
    /// round-trip exactly); the importer strips `file://` if present.
    pub fn to_otio_json(&self) -> Result<String, VideoError> {
        let v = self.to_otio_value()?;
        serde_json::to_string_pretty(&v).map_err(|e| {
            VideoError::InvalidInput(format!("cannot serialise OTIO JSON: {e}"))
        })
    }

    pub fn to_otio_value(&self) -> Result<serde_json::Value, VideoError> {
        let fps = self.timeline.fps;
        let mut unsupported: Vec<String> = Vec::new();
        let video_tracks: Vec<&Track> = self
            .timeline
            .tracks
            .iter()
            .filter(|t| t.kind == TrackKind::Video && !t.items.is_empty())
            .collect();
        if video_tracks.len() > 1 {
            unsupported.push(format!(
                "{} non-empty video tracks (the OTIO subset supports one)",
                video_tracks.len()
            ));
        }
        let audio_tracks: Vec<&Track> = self
            .timeline
            .tracks
            .iter()
            .filter(|t| t.kind == TrackKind::Audio && !t.items.is_empty())
            .collect();
        if !audio_tracks.is_empty() {
            unsupported.push(format!(
                "{} non-empty audio track(s) ({}) — audio tracks are not expressible in the minimal OTIO subset",
                audio_tracks.len(),
                audio_tracks
                    .iter()
                    .map(|t| if t.name.is_empty() { "(unnamed)".to_string() } else { t.name.clone() })
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        if !self.sequences.is_empty() {
            unsupported.push(format!(
                "{} nested sequence(s) (not expressible in the OTIO subset)",
                self.sequences.len()
            ));
        }
        for track in &self.timeline.tracks {
            if track.kind == TrackKind::Adjustment && !track.items.is_empty() {
                unsupported.push(format!(
                    "adjustment track {:?} (not expressible in the OTIO subset)",
                    track.name
                ));
            }
            if track.hidden || track.muted || track.solo {
                unsupported.push(format!(
                    "track {:?} hidden/muted/solo state (not expressible in the OTIO subset)",
                    track.name
                ));
            }
            if track.volume_db != 0.0 || track.pan != 0.0 {
                unsupported.push(format!(
                    "track {:?} mixer volume_db={} pan={} (not expressible in the OTIO subset)",
                    track.name, track.volume_db, track.pan
                ));
            }
            if track.kind != TrackKind::Video {
                continue;
            }
            for item in &track.items {
                match item {
                    TimelineItem::Clip(c) => {
                        if c.mask.is_some() {
                            unsupported.push(format!(
                                "clip {:?} has a mask (not expressible in the OTIO subset)",
                                c.name
                            ));
                        }
                        if let Some(r) = &c.sequence_ref {
                            unsupported.push(format!(
                                "clip {:?} references nested sequence {r:?} (not expressible in the OTIO subset)",
                                c.name
                            ));
                        }
                        if (c.speed - 1.0).abs() > 1e-9 {
                            unsupported.push(format!(
                                "clip {:?} has speed {} (OTIO has no speed; speed must be 1.0)",
                                c.name, c.speed
                            ));
                        }
                    }
                    TimelineItem::Transition(t) => {
                        if t.kind != "cross_dissolve" {
                            unsupported.push(format!(
                                "transition kind {:?} (only cross_dissolve is expressible in the OTIO subset)",
                                t.kind
                            ));
                        }
                    }
                    TimelineItem::Gap { .. } => {}
                }
            }
        }
        if !unsupported.is_empty() {
            return Err(VideoError::Unsupported(format!(
                "OTIO export refuses: {}",
                unsupported.join("; ")
            )));
        }
        let rt = |t: RationalTime| -> Result<serde_json::Value, VideoError> {
            let t = if t.rate == fps { t } else { t.rescale(fps)? };
            Ok(serde_json::json!({
                "OTIO_SCHEMA": "RationalTime.1",
                "rate": t.rate,
                "value": t.value,
            }))
        };
        let range = |r: TimeRange| -> Result<serde_json::Value, VideoError> {
            Ok(serde_json::json!({
                "OTIO_SCHEMA": "TimeRange.1",
                "start_time": rt(r.start)?,
                "duration": rt(r.duration)?,
            }))
        };
        let mut track_jsons: Vec<serde_json::Value> = Vec::new();
        for track in &self.timeline.tracks {
            let mut children: Vec<serde_json::Value> = Vec::new();
            for item in &track.items {
                match item {
                    TimelineItem::Clip(c) => {
                        let mut media_ref = serde_json::json!({
                            "OTIO_SCHEMA": "ExternalReference.1",
                            "target_url": c.source.to_string_lossy(),
                        });
                        if let Some(ar) = &c.available_range {
                            media_ref["available_range"] = range(*ar)?;
                        }
                        let effects: Vec<serde_json::Value> = c
                            .effects
                            .iter()
                            .map(|e| {
                                serde_json::json!({
                                    "OTIO_SCHEMA": "Effect.1",
                                    "effect_name": e,
                                })
                            })
                            .collect();
                        children.push(serde_json::json!({
                            "OTIO_SCHEMA": "Clip.2",
                            "name": c.name,
                            "source_range": range(c.source_range)?,
                            "media_references": { "DEFAULT_MEDIA": media_ref },
                            "enabled": c.enabled,
                            "effects": effects,
                            "metadata": c.metadata,
                        }));
                    }
                    TimelineItem::Gap { duration } => {
                        let gap_range = TimeRange::new(RationalTime::new(0, fps)?, *duration)?;
                        children.push(serde_json::json!({
                            "OTIO_SCHEMA": "Gap.1",
                            "source_range": range(gap_range)?,
                        }));
                    }
                    TimelineItem::Transition(t) => {
                        children.push(serde_json::json!({
                            "OTIO_SCHEMA": "Transition.1",
                            "transition_type": "SMPTE_Dissolve",
                            "in_offset": rt(t.in_offset)?,
                            "out_offset": rt(t.out_offset)?,
                        }));
                    }
                }
            }
            let kind = match track.kind {
                TrackKind::Video => "Video",
                TrackKind::Audio => "Audio",
                // Refused above before serialising; never emitted.
                TrackKind::Adjustment => "Video",
            };
            track_jsons.push(serde_json::json!({
                "OTIO_SCHEMA": "Track.1",
                "kind": kind,
                "name": track.name,
                "children": children,
            }));
        }
        let mut markers: Vec<serde_json::Value> = Vec::new();
        for m in &self.timeline.markers {
            let marked = TimeRange::new(m.time, RationalTime::new(0, fps)?)?;
            markers.push(serde_json::json!({
                "OTIO_SCHEMA": "Marker.1",
                "name": "",
                "marked_range": range(marked)?,
                "comment": m.comment,
            }));
        }
        Ok(serde_json::json!({
            "OTIO_SCHEMA": "Timeline.1",
            "name": self.name,
            "tracks": {
                "OTIO_SCHEMA": "Stack.1",
                "children": track_jsons,
            },
            "markers": markers,
        }))
    }
}

/// Result of an OTIO import: the project plus non-fatal warnings.
/// Warnings must be shown to the user (CLI prints them); they are never
/// silent, because a flattened stack or a rescaled rate changes the edit.
#[derive(Debug, Clone)]
pub struct OtioImport {
    pub project: Project,
    pub warnings: Vec<String>,
}

fn otio_schema(v: &serde_json::Value) -> String {
    v.get("OTIO_SCHEMA")
        .and_then(|s| s.as_str())
        .unwrap_or("")
        .to_string()
}

/// "Timeline.1" -> "Timeline"; "Clip.2" -> "Clip"; "" -> "".
fn otio_base_schema(v: &serde_json::Value) -> String {
    otio_schema(v)
        .split('.')
        .next()
        .unwrap_or("")
        .to_string()
}

fn otio_rational_time(
    v: &serde_json::Value,
    fps: i32,
    what: &str,
) -> Result<RationalTime, VideoError> {
    let rate = v
        .get("rate")
        .and_then(|r| r.as_i64())
        .ok_or_else(|| VideoError::InvalidInput(format!("OTIO {what}: no rate")))?;
    let value = v
        .get("value")
        .and_then(|r| r.as_i64())
        .ok_or_else(|| VideoError::InvalidInput(format!("OTIO {what}: no value")))?;
    if rate <= 0 {
        return Err(VideoError::InvalidInput(format!(
            "OTIO {what}: rate must be > 0, got {rate}"
        )));
    }
    let t = RationalTime::new(value, rate as i32)?;
    if t.rate == fps {
        Ok(t)
    } else {
        // Rescale by integer frames, round half-up (TIMELINE-MODEL §4).
        t.rescale(fps)
    }
}

fn otio_time_range(
    v: &serde_json::Value,
    fps: i32,
    what: &str,
) -> Result<TimeRange, VideoError> {
    let start = v
        .get("start_time")
        .ok_or_else(|| VideoError::InvalidInput(format!("OTIO {what}: no start_time")))?;
    let duration = v
        .get("duration")
        .ok_or_else(|| VideoError::InvalidInput(format!("OTIO {what}: no duration")))?;
    TimeRange::new(
        otio_rational_time(start, fps, &format!("{what}.start_time"))?,
        otio_rational_time(duration, fps, &format!("{what}.duration"))?,
    )
}

impl OtioImport {
    pub fn from_value(v: &serde_json::Value) -> Result<Self, VideoError> {
        if otio_base_schema(v) != "Timeline" {
            return Err(VideoError::InvalidInput(format!(
                "OTIO import expects a Timeline.1 object, got schema {:?}",
                otio_schema(v)
            )));
        }
        let name = v
            .get("name")
            .and_then(|n| n.as_str())
            .unwrap_or("otio-import")
            .to_string();
        let mut warnings: Vec<String> = Vec::new();

        // Timeline fps: rate of the first RationalTime found, else 30.
        let fps = find_first_rate(v).unwrap_or(30);
        let mut timeline = Timeline::new(fps);

        let stack = v
            .get("tracks")
            .ok_or_else(|| VideoError::InvalidInput("OTIO Timeline: no tracks".into()))?;
        let stack_children = stack
            .get("children")
            .and_then(|c| c.as_array())
            .ok_or_else(|| {
                VideoError::InvalidInput("OTIO Timeline.tracks: no children array".into())
            })?;
        for child in stack_children {
            match otio_base_schema(child).as_str() {
                "Track" => {
                    timeline.tracks.push(parse_otio_track(child, fps, &mut warnings)?);
                }
                "Stack" => {
                    // Nested stack: flatten with a warning (TIMELINE-MODEL §4).
                    warnings.push(
                        "nested Stack inside Timeline.tracks flattened (nested-stack support is a later step)"
                            .to_string(),
                    );
                    let nested = child
                        .get("children")
                        .and_then(|c| c.as_array())
                        .ok_or_else(|| {
                            VideoError::InvalidInput("OTIO nested Stack: no children".into())
                        })?;
                    for n in nested {
                        if otio_base_schema(n) == "Track" {
                            timeline.tracks.push(parse_otio_track(n, fps, &mut warnings)?);
                        } else {
                            return Err(VideoError::InvalidInput(format!(
                                "OTIO nested Stack child schema {:?} not supported",
                                otio_schema(n)
                            )));
                        }
                    }
                }
                other => {
                    return Err(VideoError::InvalidInput(format!(
                        "OTIO Timeline.tracks child schema {other:?} not supported"
                    )));
                }
            }
        }
        if timeline.tracks.is_empty() {
            return Err(VideoError::InvalidInput(
                "OTIO import produced no tracks".into(),
            ));
        }
        // Timeline-level markers, if present.
        if let Some(markers) = v.get("markers").and_then(|m| m.as_array()) {
            for m in markers {
                if let Some(range) = m.get("marked_range") {
                    let tr = otio_time_range(range, fps, "Marker.marked_range")?;
                    timeline.markers.push(Marker {
                        time: tr.start,
                        comment: m
                            .get("comment")
                            .and_then(|c| c.as_str())
                            .unwrap_or("")
                            .to_string(),
                    });
                }
            }
        }
        if let Some(gst) = v.get("global_start_time") {
            warnings.push(format!(
                "global_start_time {gst} stored in metadata; render still starts at 0"
            ));
        }
        Ok(OtioImport {
            project: Project { name, timeline , ..Default::default() },
            warnings,
        })
    }
}

fn find_first_rate(v: &serde_json::Value) -> Option<i32> {
    match v {
        serde_json::Value::Object(map) => {
            if map.contains_key("rate") && map.contains_key("value") {
                if let Some(r) = v.get("rate").and_then(|r| r.as_i64()) {
                    if r > 0 {
                        return Some(r as i32);
                    }
                }
            }
            for child in map.values() {
                if let Some(r) = find_first_rate(child) {
                    return Some(r);
                }
            }
            None
        }
        serde_json::Value::Array(items) => items.iter().find_map(find_first_rate),
        _ => None,
    }
}

fn otio_metadata(v: &serde_json::Value) -> serde_json::Map<String, serde_json::Value> {
    v.get("metadata")
        .and_then(|m| m.as_object())
        .cloned()
        .unwrap_or_default()
}

fn parse_otio_track(
    track: &serde_json::Value,
    fps: i32,
    warnings: &mut Vec<String>,
) -> Result<Track, VideoError> {
    let kind_str = track
        .get("kind")
        .and_then(|k| k.as_str())
        .unwrap_or("Video");
    let kind = match kind_str {
        "Video" => TrackKind::Video,
        "Audio" => TrackKind::Audio,
        other => {
            warnings.push(format!(
                "unknown track kind {other:?} kept as Video (original in metadata otio_kind)"
            ));
            TrackKind::Video
        }
    };
    let mut out = Track {
        kind,
        name: track
            .get("name")
            .and_then(|n| n.as_str())
            .unwrap_or("")
            .to_string(),
        items: Vec::new(),
     ..Default::default() };
    if kind_str != "Video" && kind_str != "Audio" {
        // Record the original kind on the track via a leading marker is
        // impossible (markers are timeline-level); keep it in the first
        // clip's metadata instead, handled by the caller below.
        warnings.push(format!(
            "track {:?} original kind {kind_str:?} recorded on its first clip metadata",
            out.name
        ));
    }
    let children = track
        .get("children")
        .and_then(|c| c.as_array())
        .ok_or_else(|| VideoError::InvalidInput("OTIO Track: no children array".into()))?;
    let mut first_clip_meta_kind: Option<String> = None;
    if kind_str != "Video" && kind_str != "Audio" {
        first_clip_meta_kind = Some(kind_str.to_string());
    }
    for child in children {
        match otio_base_schema(child).as_str() {
            "Clip" => {
                let mut clip = parse_otio_clip(child, fps, warnings)?;
                if let Some(k) = first_clip_meta_kind.take() {
                    clip.metadata.insert(
                        "otio_kind".to_string(),
                        serde_json::Value::String(k),
                    );
                }
                out.items.push(TimelineItem::Clip(clip));
            }
            "Gap" => {
                let range = child
                    .get("source_range")
                    .ok_or_else(|| {
                        VideoError::InvalidInput(
                            "OTIO Gap with no source_range has no length — rejected".into(),
                        )
                    })?;
                let tr = otio_time_range(range, fps, "Gap.source_range")?;
                out.items.push(TimelineItem::Gap {
                    duration: tr.duration,
                });
            }
            "Transition" => {
                let ttype = child
                    .get("transition_type")
                    .and_then(|t| t.as_str())
                    .unwrap_or("")
                    .to_string();
                let kind = match ttype.as_str() {
                    "SMPTE_Dissolve" | "CrossDissolve" => "cross_dissolve".to_string(),
                    other => {
                        return Err(VideoError::InvalidInput(format!(
                            "OTIO Transition type {other:?} unknown — import rejected (a wrong dissolve is worse than a refused one)"
                        )));
                    }
                };
                let in_offset = child
                    .get("in_offset")
                    .map(|o| otio_rational_time(o, fps, "Transition.in_offset"))
                    .transpose()?
                    .unwrap_or(RationalTime::new(0, fps)?);
                let out_offset = child
                    .get("out_offset")
                    .map(|o| otio_rational_time(o, fps, "Transition.out_offset"))
                    .transpose()?
                    .unwrap_or(RationalTime::new(0, fps)?);
                out.items.push(TimelineItem::Transition(Transition {
                    kind,
                    in_offset,
                    out_offset,
                }));
            }
            other => {
                return Err(VideoError::InvalidInput(format!(
                    "OTIO Track child schema {other:?} not supported"
                )));
            }
        }
    }
    Ok(out)
}

fn parse_otio_clip(
    clip: &serde_json::Value,
    fps: i32,
    warnings: &mut Vec<String>,
) -> Result<Clip, VideoError> {
    let name = clip
        .get("name")
        .and_then(|n| n.as_str())
        .unwrap_or("clip")
        .to_string();
    let media_refs = clip.get("media_references");
    let active_key = clip
        .get("active_media_reference_key")
        .and_then(|k| k.as_str())
        .unwrap_or("DEFAULT_MEDIA");
    if active_key != "DEFAULT_MEDIA" {
        return Err(VideoError::InvalidInput(format!(
            "OTIO Clip {name:?}: active_media_reference_key {active_key:?} != DEFAULT_MEDIA — not supported in v0.2"
        )));
    }
    let def = media_refs
        .and_then(|m| m.get("DEFAULT_MEDIA"))
        .ok_or_else(|| {
            VideoError::InvalidInput(format!(
                "OTIO Clip {name:?}: no DEFAULT_MEDIA reference"
            ))
        })?;
    let target_url = def
        .get("target_url")
        .and_then(|u| u.as_str())
        .ok_or_else(|| {
            VideoError::InvalidInput(format!(
                "OTIO Clip {name:?}: DEFAULT_MEDIA has no target_url"
            ))
        })?
        .to_string();
    // Strip file:// prefix if present; keep the path as written otherwise.
    let source = PathBuf::from(target_url.strip_prefix("file://").unwrap_or(&target_url));
    let available_range = match def.get("available_range") {
        Some(ar) => Some(otio_time_range(ar, fps, "ExternalReference.available_range")?),
        None => {
            warnings.push(format!(
                "clip {name:?}: no available_range — duration unverified, probe with ffprobe before render"
            ));
            None
        }
    };
    let source_range = match clip.get("source_range") {
        Some(sr) if !sr.is_null() => otio_time_range(sr, fps, "Clip.source_range")?,
        _ => match &available_range {
            Some(ar) => {
                // source_range None → whole available_range (TIMELINE-MODEL §4).
                TimeRange::new(
                    RationalTime::new(0, fps)?,
                    ar.duration,
                )?
            }
            None => {
                return Err(VideoError::InvalidInput(format!(
                    "OTIO Clip {name:?}: no source_range and no available_range — duration unknown, import rejected"
                )));
            }
        },
    };
    if let Some(ar) = &available_range {
        if source_range.start.value < ar.start.value
            || source_range.end().value > ar.end().value
        {
            return Err(VideoError::InvalidInput(format!(
                "OTIO Clip {name:?}: source_range {}..{} lies outside available_range {}..{}",
                source_range.seconds_start(),
                source_range.seconds_end(),
                ar.seconds_start(),
                ar.seconds_end()
            )));
        }
    }
    let effects = clip
        .get("effects")
        .and_then(|e| e.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|e| {
                    e.get("effect_name")
                        .and_then(|n| n.as_str())
                        .map(|s| s.to_string())
                        .or_else(|| {
                            otio_schema(e)
                                .split('.')
                                .next()
                                .map(|s| s.to_string())
                        })
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(Clip {
        name,
        source,
        source_range,
        available_range,
        speed: 1.0,
        enabled: clip
            .get("enabled")
            .and_then(|e| e.as_bool())
            .unwrap_or(true),
        effects,
        metadata: otio_metadata(clip),
     ..Default::default() })
}

// ---------------------------------------------------------------------------
// Media reports / requests
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaInput {
    pub path: PathBuf,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MediaReport {
    pub path: PathBuf,
    pub duration_s: f64,
    pub format_name: Option<String>,
    pub video_codec: Option<String>,
    pub audio_codec: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    /// Frames per second (first video stream), if present.
    pub fps: Option<f64>,
    pub channels: Option<u32>,
    /// Full ffprobe JSON, kept verbatim for transparency.
    pub raw_json: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AnalysisReport {
    pub media: MediaReport,
    pub has_video: bool,
    pub has_audio: bool,
}

#[derive(Debug, Clone)]
pub struct CutRequest {
    pub input: PathBuf,
    pub start_s: f64,
    pub end_s: f64,
    pub output: PathBuf,
    /// true = re-encode (frame-accurate); false = stream copy
    /// (fast, snaps to keyframes, NOT frame-accurate — Agent A finding).
    pub accurate: bool,
}

impl CutRequest {
    pub fn validate(&self) -> Result<(), VideoError> {
        if !self.start_s.is_finite() || !self.end_s.is_finite() {
            return Err(VideoError::InvalidInput(
                "cut start/end must be finite seconds".to_string(),
            ));
        }
        if self.start_s < 0.0 || self.end_s <= self.start_s {
            return Err(VideoError::InvalidInput(format!(
                "cut range must satisfy 0 <= start < end, got {}..{}",
                self.start_s, self.end_s
            )));
        }
        if self.input == self.output {
            return Err(VideoError::InvalidInput(
                "cut must never overwrite its input".to_string(),
            ));
        }
        Ok(())
    }

    pub fn duration_s(&self) -> f64 {
        self.end_s - self.start_s
    }
}

#[derive(Debug, Clone)]
pub struct CutResult {
    pub output: PathBuf,
    pub duration_s: f64,
    /// true when the cut was re-encoded (frame-accurate).
    pub accurate: bool,
}

#[derive(Debug, Clone)]
pub struct ConcatRequest {
    pub inputs: Vec<PathBuf>,
    pub output: PathBuf,
}

#[derive(Debug, Clone)]
pub struct VerifyReport {
    pub path: PathBuf,
    pub duration_s: f64,
    pub expected_s: Option<f64>,
    pub duration_ok: bool,
    pub decodes_cleanly: bool,
}

#[derive(Debug, Clone, Default)]
pub struct CapabilityReport {
    pub ffmpeg_available: bool,
    pub ffprobe_available: bool,
    pub ffmpeg_version: Option<String>,
    pub ffprobe_version: Option<String>,
    pub backends: Vec<String>,
    /// PySceneDetect reachable via the resolved Python (Agent K).
    pub scene_detect_available: bool,
    /// VAD sidecar + model + auto-editor all reachable (Agent K).
    pub silence_trim_available: bool,
    /// ffmpeg-skill repo dir resolved and its scripts present (Agent M).
    pub ffmpeg_skill_available: bool,
    /// caption.py present under the resolved ffmpeg-skill dir (Agent M).
    pub caption_available: bool,
    /// loudness.py present under the resolved ffmpeg-skill dir (Agent M).
    pub loudness_available: bool,
    /// export.py present under the resolved ffmpeg-skill dir (Agent M).
    pub export_available: bool,
    /// Text overlay needs only ffmpeg drawtext (Agent M).
    pub overlay_available: bool,
}

impl CapabilityReport {
    /// `ali-studio doctor` output lines.
    pub fn doctor_lines(&self) -> Vec<String> {
        vec![
            format!(
                "ffmpeg: {}",
                self.ffmpeg_version
                    .clone()
                    .unwrap_or_else(|| "NOT FOUND".to_string())
            ),
            format!(
                "ffprobe: {}",
                self.ffprobe_version
                    .clone()
                    .unwrap_or_else(|| "NOT FOUND".to_string())
            ),
            format!("backends: {}", self.backends.join(", ")),
            "transcription: NOT INSTALLED (Whisper/WhisperX — no model weights; see Agent C design)".to_string(),
            if self.scene_detect_available {
                "scene detection: AVAILABLE (PySceneDetect subprocess driver)".to_string()
            } else {
                "scene detection: NOT INSTALLED (PySceneDetect venv python not found; see ALI_STUDIO_PYTHON)".to_string()
            },
            if self.silence_trim_available {
                "silence trim: AVAILABLE (Silero VAD ONNX sidecar + auto-editor subprocess drivers)".to_string()
            } else {
                "silence trim: NOT INSTALLED (VAD sidecar/model/auto-editor not all found; see ALI_STUDIO_VAD_MODEL / ALI_STUDIO_AUTO_EDITOR)".to_string()
            },
            if self.ffmpeg_skill_available {
                "ffmpeg-skill: AVAILABLE (repo resolved; see ALI_STUDIO_FFMPEG_SKILL_DIR)".to_string()
            } else {
                "ffmpeg-skill: NOT INSTALLED (repo dir not found; set ALI_STUDIO_FFMPEG_SKILL_DIR)".to_string()
            },
            format!(
                "caption (SRT burn/mux): {}",
                if self.caption_available { "AVAILABLE" } else { "NOT INSTALLED (caption.py missing)" }
            ),
            format!(
                "overlay (text drawtext): {}",
                if self.overlay_available { "AVAILABLE" } else { "NOT INSTALLED (ffmpeg drawtext missing)" }
            ),
            format!(
                "loudness (EBU R128): {}",
                if self.loudness_available { "AVAILABLE" } else { "NOT INSTALLED (loudness.py missing)" }
            ),
            format!(
                "export (reels/shorts/tiktok): {}",
                if self.export_available { "AVAILABLE" } else { "NOT INSTALLED (export.py missing)" }
            ),
            "caption transcribe: NOT INSTALLED (Whisper/Parakeet — no engine, no model weights; transcribe is refused, never invents dialogue)".to_string(),
        ]
    }
}

#[derive(Debug, Clone, Default)]
pub struct RenderProgress {
    pub step: String,
    /// 0.0..=1.0 when known.
    pub fraction: Option<f64>,
}

pub type ProgressCallback = Arc<dyn Fn(RenderProgress) + Send + Sync>;
pub type CancelFlag = Arc<AtomicBool>;

// No Debug derive: the progress callback (dyn Fn) has no Debug impl.
#[derive(Clone)]
pub struct RenderRequest {
    pub project: Project,
    pub output: PathBuf,
    pub progress: Option<ProgressCallback>,
    /// When set, render checks it between steps and aborts with Cancelled.
    pub cancel: Option<CancelFlag>,
}

#[derive(Debug, Clone)]
pub struct RenderResult {
    pub output: PathBuf,
    pub duration_s: f64,
}

/// Result of an OTIO export (Agent Y): the file written plus the
/// counts, so the CLI/MCP can report what round-tripped.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OtioExportResult {
    pub output: PathBuf,
    pub clips: usize,
    pub tracks: usize,
    pub duration_s: f64,
}

#[derive(Debug, Clone)]
pub struct TranscribeRequest {
    pub input: PathBuf,
    /// e.g. "fa", "en". None = auto-detect (engine-dependent).
    pub language: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Transcript {
    pub text: String,
}

// ---------------------------------------------------------------------------
// VideoEngine trait (async, Master Prompt v3 §6)
// ---------------------------------------------------------------------------

/// Async engine trait. Cancellation and progress are part of the
/// contract from day one; `edit()` from the old Master Prompt was
/// ambiguous and is replaced by explicit `cut` / `concat` / `render`.
/// Native `async fn` in traits (Rust 1.75+) is used deliberately:
/// the trait is only implemented in this crate, so the auto-trait
/// limitation the lint warns about does not apply here.
#[allow(async_fn_in_trait)]
pub trait VideoEngine: Send + Sync {
    async fn inspect(&self, input: &MediaInput) -> Result<MediaReport, VideoError>;
    async fn analyze(&self, input: &MediaInput) -> Result<AnalysisReport, VideoError>;
    async fn cut(&self, req: CutRequest) -> Result<CutResult, VideoError>;
    async fn concat(&self, req: ConcatRequest) -> Result<CutResult, VideoError>;
    async fn verify(
        &self,
        path: &std::path::Path,
        expected_s: Option<f64>,
        tolerance_s: f64,
    ) -> Result<VerifyReport, VideoError>;
    async fn render(&self, request: RenderRequest) -> Result<RenderResult, VideoError>;
    /// OTIO export (Agent Y): write the project as the minimal OTIO
    /// JSON subset `Project::to_otio_json` produces, so export →
    /// import round-trips. Refusals (all listed in one error):
    /// multiple video tracks, any non-empty audio track, clip speed
    /// != 1.0, transition kinds other than `cross_dissolve`.
    async fn export_otio(
        &self,
        project: Project,
        output: &std::path::Path,
    ) -> Result<OtioExportResult, VideoError>;
    async fn transcribe(&self, req: TranscribeRequest) -> Result<Transcript, VideoError>;
    /// Scene detection (Agent J driver, merged by Agent K): runs
    /// PySceneDetect as a subprocess; scenes are candidates, never
    /// forced cuts.
    async fn scene_detect(
        &self,
        input: &std::path::Path,
    ) -> Result<scene_detect::SceneList, VideoError>;
    /// Silence trim (Agent J driver, merged by Agent K): torch-free
    /// ONNX VAD builds a keep-list, auto-editor trims last. On a clip
    /// with no speech the guard is the loudness fallback and the
    /// result says so (`guard: "vad-empty-fallback-loudness"`).
    async fn silence_trim(
        &self,
        input: &std::path::Path,
        output: &std::path::Path,
    ) -> Result<silence_trim::SilenceTrimResult, VideoError>;
    /// Caption burn/mux from an existing SRT file (Agent L driver,
    /// merged by Agent M). SRT-only: `transcribe=true` in the request
    /// is refused `Unsupported` before any work runs.
    async fn caption(
        &self,
        req: tools::caption::CaptionRequest,
    ) -> Result<tools::caption::CaptionResult, VideoError>;
    /// Text overlay via direct ffmpeg drawtext (Agent L driver, merged
    /// by Agent M). Text-only: image/video PiP and chromakey are not
    /// implemented and are refused `Unsupported` by the CLI.
    async fn overlay(
        &self,
        req: tools::overlay::OverlayRequest,
    ) -> Result<tools::overlay::OverlayResult, VideoError>;
    /// Two-pass EBU R128 loudness normalisation (Agent L driver, merged
    /// by Agent M). `measure_only` writes nothing and returns the
    /// pass-1 measurement.
    async fn loudness(
        &self,
        req: tools::loudness::LoudnessRequest,
    ) -> Result<tools::loudness::LoudnessResult, VideoError>;
    /// Delivery export, reels/shorts/tiktok presets only (Agent L
    /// driver, merged by Agent M). Any other preset is refused
    /// `Unsupported` by the driver.
    async fn export(
        &self,
        req: tools::export::ExportRequest,
    ) -> Result<tools::export::ExportResult, VideoError>;
    /// Generic shorts pipeline (Rust-form, Agent P, merged by Agent R):
    /// caller-supplied transcript segments -> placeholder score ->
    /// vertical 9:16 crop -> caption count -> export plan. The score
    /// is a deterministic placeholder (NOT AI scoring); transcribe and
    /// natural-pause cutting are refused `Unsupported`. This is NOT a
    /// port of claude-shorts' workflow (that repo was blocked before
    /// any workflow summary could be made).
    async fn shorts(
        &self,
        req: rust_form::shorts::ShortsRequest,
    ) -> Result<rust_form::shorts::ShortsExport, VideoError>;
    /// Transcript-based edit (Rust-form, Agent P, merged by Agent R):
    /// caller-supplied transcript -> EDL -> cut plan -> captions ->
    /// render-length check, with session memory (project + transcript
    /// + EDL held together) and a cut-boundary self-evaluation against
    /// a scene-cut list. Transcribe and colour grading are refused
    /// `Unsupported`.
    async fn transcript_edit(
        &self,
        req: rust_form::transcript_edit::TranscriptEditRequest,
    ) -> Result<rust_form::transcript_edit::TranscriptEditResult, VideoError>;
    /// Talking-head -> vertical reel (Rust-form, Agent P, merged by
    /// Agent R): prep -> word transcript (caller-supplied) -> best
    /// take per sentence -> style preset -> approval gate -> render
    /// plan -> deliver. Render refuses until `approved: true`;
    /// transcribe, face-track caption placement and HyperFrames
    /// render are refused `Unsupported`.
    async fn talking_head(
        &self,
        req: rust_form::talking_head::TalkingHeadRequest,
    ) -> Result<rust_form::talking_head::ReelRender, VideoError>;
    /// take-one film workflow (Rust-form, Agent Q, merged by Agent S):
    /// brief -> look -> pitch -> storyboard -> build (+ stills gate)
    /// -> fresh review (bar 8/10, max 3 rounds) -> render -> deliver.
    /// A re-expression of the workflow's shape in Rust, NOT a port of
    /// the original tool's code. Paid services are refused, never called.
    async fn take_one(
        &self,
        req: rust_form::take_one::TakeOneRequest,
    ) -> Result<rust_form::take_one::TakeOneResult, VideoError>;
    /// herk-edit-kit workflow (Rust-form, Agent Q, merged by Agent S):
    /// silence/mistake cut -> story plan -> motion scenes -> export.
    /// Based ONLY on the inventory summary + the task brief (the
    /// per-tool report was missing when Agent Q wrote it); it does NOT
    /// claim the 15 skills or the 406-card style library. Word-timed
    /// mistake cutting without a transcript is refused `NotMeasured`.
    async fn herk_edit(
        &self,
        req: rust_form::herk_edit::HerkEditRequest,
    ) -> Result<rust_form::herk_edit::HerkEditResult, VideoError>;
    /// motion-skills hub shape (Rust-form, Agent Q, merged by Agent S):
    /// brief -> seekable HTML scene spec -> frame check -> render.
    /// Routes one of the hub's 19 packs to a lane; gated lanes
    /// (Remotion, Manim, talking-head generation, paid MCP) are
    /// refused, never silently fallen back from.
    async fn motion_skills(
        &self,
        req: rust_form::motion_skills::MotionSkillsRequest,
    ) -> Result<rust_form::motion_skills::MotionSkillsResult, VideoError>;
    /// Promo-film workflow (Rust-form, Mort1d motion-graphics-skills,
    /// merged by Agent S): brief -> direction (3 concepts) ->
    /// plan-check -> scenes -> score brief -> critique (bar 8/10,
    /// max 3 rounds) -> render plan -> deliver. Score synthesis and
    /// HTML render are refused `Unsupported`.
    async fn promo_film(
        &self,
        req: rust_form::promo_film::PromoFilmRequest,
    ) -> Result<rust_form::promo_film::PromoFilmResult, VideoError>;
    /// DaVinci Resolve MCP adapter (Rust-form, merged by Agent S):
    /// routes one Resolve MCP call (55 known tools) to an Ali Studio
    /// operation or refuses it honestly (Resolve-only / no engine).
    /// Resolve itself is NOT installed and is never called.
    async fn resolve_adapter(
        &self,
        call: rust_form::resolve_adapter::ResolveCall,
    ) -> Result<rust_form::resolve_adapter::Dispatch, VideoError>;
    /// Uncut edit workflow (Rust-form, merged by Agent S): brief ->
    /// storyboard -> timeline build (one undoable op per turn, locked
    /// cuts enforced) -> critic review of rendered frames -> render
    /// plan -> deliver. macOS-only parts and paid generators are
    /// refused `Unsupported`; transcribe is `Unsupported`.
    async fn uncut_edit(
        &self,
        req: rust_form::uncut::UncutRequest,
    ) -> Result<rust_form::uncut::UncutResult, VideoError>;
    /// Declarative JSON5 edit (editly's idea, Rust form, merged by
    /// Agent S): clips (video + title layers) -> per-clip render ->
    /// concat -> ffprobe verify. Runs real ffmpeg subprocesses.
    /// Transitions, audio/image layers and speed != 1.0 are refused.
    async fn declarative_edit(
        &self,
        req: rust_form::declarative_edit::DeclarativeEditRequest,
    ) -> Result<rust_form::declarative_edit::DeclarativeEditResult, VideoError>;
    /// Motion-design plan (Rust-form, LottieFiles motion-design
    /// skill, merged by Agent T): brief -> computed plan -> quality
    /// check -> Lane A scene validation -> frame check (if measured).
    /// A re-expression of the workflow's shape in Rust, NOT a port
    /// of the skill's text. The skill's own render (Creator MCP, a
    /// remote hosted service) is refused, never called.
    async fn motion_plan(
        &self,
        req: rust_form::motion_design::MotionPlanRequest,
    ) -> Result<rust_form::motion_design::MotionPlanResult, VideoError>;
    /// yap-studio talking-head workflow (Rust-form, merged by Agent
    /// T): footage -> caller-supplied words -> story cut (fillers,
    /// restarts, long pauses out) -> captions -> look -> cards ->
    /// phone review -> render plan -> verify -> deliver. Transcribe
    /// is refused `Unsupported`; cards need the HyperFrames lane.
    async fn yap_studio(
        &self,
        req: rust_form::yap::YapRequest,
    ) -> Result<rust_form::yap::YapResult, VideoError>;
    /// whisper.cpp transcription (Rust-form driver, merged by Agent
    /// T): ffmpeg extracts 16 kHz mono WAV, `whisper-cli` runs with
    /// `-ojf --split-on-word`, the JSON is parsed into segments with
    /// word timings. DRAFT timing: a segment is `timing: "rough"`
    /// when any token lacks timestamps, and Persian (fa) word timing
    /// is UNPROVEN until hand-checked on a real Persian clip. The
    /// binary and model are never downloaded — a missing one is
    /// `MissingTool`. The plain `transcribe()` method stays
    /// `Unsupported` until this driver is proven.
    async fn transcribe_cpp(
        &self,
        req: rust_form::whisper_cpp::TranscribeCppRequest,
    ) -> Result<rust_form::whisper_cpp::TranscribeCppResult, VideoError>;
    /// vawe HTML-to-MP4 Lane A render (Rust-form driver, merged by
    /// Agent T): seek(t) HTML page -> headless-Chrome screenshots
    /// frame by frame -> ffmpeg MP4, verified with ffprobe. Audio
    /// is refused `Unsupported` (no offline mix driver).
    async fn vawe_render(
        &self,
        req: rust_form::vawe::VaweRequest,
    ) -> Result<rust_form::vawe::RenderReport, VideoError>;
    /// frame-motion deterministic render shape (Rust-form, merged by
    /// Agent T): seek(t) scene -> render plan (draft = half res) ->
    /// beat grid -> optional Lane A render through vawe. Motion blur
    /// (subframes > 1), pops, loop and parallel checks are refused.
    async fn frame_motion(
        &self,
        req: rust_form::frame_motion::FrameMotionRequest,
    ) -> Result<rust_form::frame_motion::FrameMotionResult, VideoError>;
    /// Remotion Lane B render plan (Rust-form adapter, merged by
    /// Agent T): licence gate (owner-declared eligibility; Company
    /// License needed for a 4+ person for-profit org) -> composition
    /// validation -> Remotion CLI probe -> plan. The plan's command
    /// is recorded, never executed here; no real Remotion render has
    /// run in this VM. Cloud renders, transitions, audio tracks and
    /// React execution are refused.
    async fn remotion_render(
        &self,
        req: rust_form::remotion::RemotionRequest,
    ) -> Result<rust_form::remotion::RemotionResult, VideoError>;
    /// thumbnail plans (Rust-form, merged by Agent U): playlist
    /// of videos -> hero candidates -> pick -> thumbnail plans per
    /// video -> optional header-only compliance check. Real art
    /// providers (Antigravity, YouTube Data API) are refused
    /// `Unsupported`, never called; no network, no API key, no model.
    async fn thumbnail(
        &self,
        req: rust_form::thumbforge::ThumbnailRequest,
    ) -> Result<rust_form::thumbforge::ThumbnailResult, VideoError>;
    /// explainer-canvas (Rust-form, merged by Agent U): brief ->
    /// script -> scenes (seekable Lane A spec) -> frame check ->
    /// render plan -> deliver. Render and voice-over synthesis are
    /// refused `Unsupported`.
    async fn explainer_canvas(
        &self,
        req: rust_form::motion_canvas::ExplainerCanvasRequest,
    ) -> Result<rust_form::motion_canvas::ExplainerCanvasResult, VideoError>;
    /// vedit-edit (Rust-form, merged by Agent U): transcript ->
    /// autocut (fillers/flubs/long pauses out) or caller-supplied
    /// clips -> EDL -> render plan -> verify -> optional shorts +
    /// thumbnail pick. Video overlays and face detection are
    /// refused `Unsupported`.
    async fn vedit_edit(
        &self,
        req: rust_form::vedit::VeditRequest,
    ) -> Result<rust_form::vedit::VeditResult, VideoError>;
    /// ripclips (Rust-form, merged by Agent U): transcript ->
    /// moments -> download plan -> cut clips -> centre-crop reframe
    /// -> burn captions. Face-track reframe is refused
    /// `Unsupported`.
    async fn ripclips(
        &self,
        req: rust_form::ripclips::RipClipsRequest,
    ) -> Result<rust_form::ripclips::RipClipsResult, VideoError>;
    /// explainroo (Rust-form, merged by Agent U): brief -> script
    /// -> voice plan -> scenes -> check -> stills -> render plan ->
    /// verify -> deliver. Voice synthesis, paid voices and Persian
    /// (fa) are refused.
    async fn explainroo(
        &self,
        req: rust_form::explainroo::ExplainrooRequest,
    ) -> Result<rust_form::explainroo::ExplainrooResult, VideoError>;
    /// makemyclip (Rust-form, merged by Agent U): editor with
    /// undo/redo — media -> transcript -> silence / cut-words /
    /// retakes -> captions -> reframe -> loudness -> short -> check
    /// -> export. Transcribe is refused `Unsupported`; FCPXML/XMEML
    /// export with a cover-fill reframe is refused with the fix.
    async fn makemyclip(
        &self,
        req: rust_form::makemyclip::MakeMyClipRequest,
    ) -> Result<rust_form::makemyclip::MakeMyClipResult, VideoError>;
    /// rank-clips (Rust-form, merged by Agent U): local-only clip
    /// ranking — scene cuts + VAD-kept intervals -> deterministic
    /// local scores (`score_source = "local"`, NOT LLM scores) ->
    /// snap to cuts -> threshold/min_keep/max_clips selection. LLM
    /// ranking, transcribe and NLE export are refused.
    async fn rank_clips(
        &self,
        req: rust_form::autoclip::RankClipsRequest,
    ) -> Result<rust_form::autoclip::RankClipsResult, VideoError>;
    /// html-anim (Rust-form, merged by Agent U): one HTML file ->
    /// MP4 job — build scene (Lane A contract enforced) -> verify
    /// (a motionless hold >= 2 s blocks the render) -> plan the
    /// export -> optional frame check (measured values only) ->
    /// deliver (needs a measured duration). The repo's Playwright
    /// export is refused `Unsupported`.
    async fn html_anim(
        &self,
        req: rust_form::html_animation::HtmlAnimRequest,
    ) -> Result<rust_form::html_animation::HtmlAnimResult, VideoError>;
    /// transcribe-fast (Rust-form, merged by Agent U):
    /// faster-whisper draft transcription — ffmpeg extracts 16 kHz
    /// mono WAV, the python sidecar runs faster-whisper (CPU,
    /// int8), segments JSON is parsed, SRT is rendered for the
    /// merged `caption` tool. Every segment is `timing: "rough"`
    /// (decoder word timestamps, NOT WhisperX alignment). The model
    /// is a local path only and is never downloaded — a missing one
    /// is `MissingTool`.
    /// transcribe-fast (Rust-form, merged by Agent U):
    /// faster-whisper draft transcription — ffmpeg extracts 16 kHz
    /// mono WAV, the python sidecar runs faster-whisper (CPU,
    /// int8), segments JSON is parsed, SRT is rendered for the
    /// merged `caption` tool. Every segment is `timing: "rough"`
    /// (decoder word timestamps, NOT WhisperX alignment). The model
    /// is a local path only and is never downloaded — a missing one
    /// is `MissingTool`.
    async fn transcribe_fast(
        &self,
        req: rust_form::faster_whisper::TranscribeFastRequest,
    ) -> Result<rust_form::faster_whisper::TranscribeFastResult, VideoError>;
    /// montage (Rust-form, merged by Agent W): OpenMontage
    /// orchestration shape — one pipeline (12 manifests) -> locked
    /// render runtime -> budget -> deterministic provider selection
    /// -> decision log -> stage-by-stage completion with human
    /// approvals -> tool routing -> pre-compose check -> post-render
    /// review -> publish. Paid / generation / cloud / avatar tools
    /// are refused `Unsupported`; unknown tools are `Input`.
    /// OpenMontage is AGPLv3: original re-expression only, never
    /// copied, never invoked.
    async fn montage(
        &self,
        req: rust_form::openmontage::MontageRequest,
    ) -> Result<rust_form::openmontage::MontageResult, VideoError>;
    /// openmotion (Rust-form, merged by Agent W): Motion.md recreate
    /// shape — reference breakdown (caller-supplied shots) -> brand
    /// kit -> seekable HTML scenes (Lane A contract) -> frame check
    /// (measured values only) -> review (bar 8/10, max 3 rounds) ->
    /// render plan -> deliver (Motion.md remake compared). Paid BYOK
    /// generation and the Cloud MCP connection are refused
    /// `Unsupported`. Licence: Apache-2.0 per secondary sources only,
    /// NOT verified from the LICENSE file.
    async fn openmotion(
        &self,
        req: rust_form::openmotion::OpenMotionRequest,
    ) -> Result<rust_form::openmotion::OpenMotionResult, VideoError>;
    /// chatcut (Rust-form, merged by Agent W): OpenChatCut
    /// conversational-edit shape — begin session -> propose ops on
    /// an isolated draft -> review -> apply (one undo step) ->
    /// timeline -> transcript cut (fillers, pauses) -> captions ->
    /// publish plan (explicit confirmation first). Generation,
    /// export and project deletion stay refused inside a session;
    /// `transcribe` stays `Unsupported`. OpenChatCut is
    /// AGPL-3.0-or-later: original re-expression only.
    async fn chatcut(
        &self,
        req: rust_form::openchatcut::OpenChatCutRequest,
    ) -> Result<rust_form::openchatcut::OpenChatCutResult, VideoError>;
    /// motlab (Rust-form, merged by Agent W): video-as-code shape —
    /// brief -> canvas scene pages (`renderAt(t)`) -> frame check
    /// (measured values only) -> review notes -> revise -> render
    /// plan (MP4 or ProRes 4444 with alpha) -> deliver, versions
    /// side by side. Depth/matte models refused `Unsupported`
    /// (not downloaded). Real render runs the published
    /// `@motlab/cli`, never vendored here.
    async fn motlab(
        &self,
        req: rust_form::motlab::MotlabRequest,
    ) -> Result<rust_form::motlab::MotlabResult, VideoError>;
    /// hypit-clone (Rust-form, merged by Agent W): Hypit clone
    /// shape — reference analysis -> brief -> word-anchored script
    /// -> storyboard (A-roll, B-roll, captions, motion, sound) ->
    /// variants by 8 transformation lenses -> render plan ->
    /// verify -> deliver. Face-swap / identity generation and
    /// copying reference footage are refused `Unsupported`; paid
    /// generation services are refused, never called. Hypit is a
    /// modified Apache-2.0 (no multi-tenant SaaS, no commercial
    /// redistribution without a licence): original re-expression
    /// only.
    async fn hypit_clone(
        &self,
        req: rust_form::hypit::HypitRequest,
    ) -> Result<rust_form::hypit::HypitResult, VideoError>;
    /// baocut (Rust-form, merged by Agent W): BaoCut shape — media
    /// -> transcript -> subtitles -> talking-head cut (fillers,
    /// pauses, retakes, false starts; original media untouched) ->
    /// style bundles -> approval review (max 3 rounds, decline goes
    /// back to Cut) -> export (mp4 / srt / vtt / chapters / shorts)
    /// -> deliver, every edit one undoable step with a receipt.
    /// BaoCut is a source-available Community License (commercialising
    /// the software itself needs a separate licence): original
    /// re-expression only.
    async fn baocut(
        &self,
        req: rust_form::baocut::BaoCutRequest,
    ) -> Result<rust_form::baocut::BaoCutResult, VideoError>;
    /// kinetograph (Rust-form, merged by Agent W): Lane K, a third
    /// render lane — `init` -> select composition -> plan render
    /// (Remotion TSX or HyperFrames HTML through one engine, no
    /// browser, GPU compositor) -> verify from caller-supplied
    /// measurements -> deliver. Real render stays `Unsupported`
    /// until the kinetograph binary is installed AND a GPU
    /// compositor is available; plans are commands as data, never
    /// executed.
    async fn kinetograph(
        &self,
        req: rust_form::kinetograph::KinetographRequest,
    ) -> Result<rust_form::kinetograph::KinetographResult, VideoError>;
    /// storyline (Rust-form, merged by Agent X, round 6):
    /// intention-driven editing — intention -> caller-supplied media
    /// understanding -> script -> edit plan -> review gate -> render
    /// plan -> deliver, plus optional rough cut / skill / refine
    /// sections. LLM generation stays `Unsupported`.
    async fn storyline(
        &self,
        req: rust_form::firered::StorylineRequest,
    ) -> Result<rust_form::firered::StorylineResult, VideoError>;
    /// pireel (Rust-form, merged by Agent X, round 6): editor
    /// workbench — import media -> caller-supplied transcript ->
    /// rough cut -> fillers -> captions -> graphics -> review ->
    /// export -> deliver. `transcribe` stays `Unsupported`.
    async fn pireel(
        &self,
        req: rust_form::pireel::PireelRequest,
    ) -> Result<rust_form::pireel::PireelResult, VideoError>;
    /// gsap-timeline (Rust-form, merged by Agent X, round 6):
    /// GSAP-shaped timeline/tween/ease plan as pure functions of
    /// frame, rendered by Ali Studio's Lane A driver. The GSAP
    /// runtime itself is never vendored or executed (proprietary
    /// licence) — `Unsupported`.
    async fn gsap_timeline(
        &self,
        req: rust_form::gsap::GsapTimelineRequest,
    ) -> Result<rust_form::gsap::GsapTimelineResult, VideoError>;
    /// opentake (Rust-form, merged by Agent X, round 6): project
    /// flow — import media -> analyse (genre from caller-supplied
    /// evidence) -> edit -> review -> export -> deliver, plus the
    /// capability-filtered tool routing. Generation, transcription,
    /// semantic search and the wgpu compositor stay `Unsupported`;
    /// timeline edits need an authenticated session.
    async fn opentake(
        &self,
        req: rust_form::opentake::OpenTakeRequest,
    ) -> Result<rust_form::opentake::OpenTakeResult, VideoError>;
    /// lossless-cut (Rust-form, merged by Agent X, round 6):
    /// stream-copy cut plans from caller-supplied segments and
    /// keyframes, verified against measured durations. Smart cut
    /// and effects stay `Unsupported`; nothing executes ffmpeg.
    async fn lossless_cut(
        &self,
        req: rust_form::lossless_cut::LosslessCutRequest,
    ) -> Result<rust_form::lossless_cut::LosslessCutResult, VideoError>;
    /// oxframe (Rust-form, merged by Agent X, round 6): **Lane C**,
    /// the Rust-native render lane — brief -> script -> scenes
    /// (ordered steps, tweens as pure functions of frame) -> check
    /// -> render plan -> mark rendered (only with caller-supplied
    /// ffprobe measurements) -> verify -> deliver. The actual render,
    /// voice synthesis and GPU/3D render stay `Unsupported`.
    async fn oxframe(
        &self,
        req: rust_form::oxframe::OxframeRequest,
    ) -> Result<rust_form::oxframe::OxframeResult, VideoError>;
    /// concat-project (Rust-form, merged by Agent Z, round 7): the
    /// Concat command-model shape — import clips -> validated commands
    /// (split/trim/ripple/merge, frame-boundary rule, keyframes) ->
    /// review -> render plan -> export -> deliver. Transcribe, TTS /
    /// voice cloning, background removal / chroma key, enhance /
    /// stabilize and voice isolation stay `Unsupported`; speed != 1.0
    /// and non-cross_dissolve transitions refuse the render plan.
    /// The CLI / MCP name is `concat-project`: plain `concat` is
    /// already the engine multi-file concat command.
    async fn concat_project(
        &self,
        req: rust_form::concat::ConcatProjectRequest,
    ) -> Result<rust_form::concat::ConcatProjectResult, VideoError>;
    /// picasso-suite (Rust-form, merged by Agent Z, round 7): the
    /// eight-page NLE shape — Media/Photo/Cut/Edit/Fusion/Color/
    /// Fairlight/Deliver, blade/trim/ripple/roll/slip/slide, grade and
    /// Fairlight mix as data, render queue, interchange plans. Real
    /// colour grading, real per-track mixing, `.drp` import and FCP
    /// XML / AAF / EDL export stay `Unsupported` (OTIO is a plan);
    /// speed != 1.0 and multicam stay `Unsupported`.
    async fn picasso_suite(
        &self,
        req: rust_form::picasso::PicassoSuiteRequest,
    ) -> Result<rust_form::picasso::PicassoSuiteResult, VideoError>;
    /// autosubs (Rust-form, merged by Agent Z, round 7): the AutoSubs
    /// subtitle pipeline over a caller-supplied transcript — model
    /// selection from the published table, density/case/punctuation
    /// shaping, SRT/VTT/JSON/text rendering, re-time after free-form
    /// edit. `transcribe`, diarization, translation and `send_to_editor`
    /// stay `Unsupported` (no model weights, no editor); MMS word
    /// alignment stays `Unsupported` (CC BY-NC weights, never
    /// downloaded).
    async fn autosubs(
        &self,
        req: rust_form::autosubs::AutoSubsRequest,
    ) -> Result<rust_form::autosubs::AutoSubsResult, VideoError>;
    /// lottie-author (Rust-form, merged by Agent AA, round 8): the
    /// diffusionstudio/lottie shape — author a Lottie scene (validated
    /// doc + scene spec) -> scan the JSON for expressions / remote
    /// assets -> frame check on caller-measured frames -> review (bar
    /// 8/10) -> deliver -> export zip plan + Lane A render plan (light
    /// build only). Expressions are refused `Unsupported`, remote
    /// assets `Input`, unmeasured frames `NotMeasured`.
    async fn lottie_author(
        &self,
        req: rust_form::lottie_author::LottieAuthorRequest,
    ) -> Result<rust_form::lottie_author::LottieAuthorResult, VideoError>;
    /// stickman (Rust-form, merged by Agent AA, round 8): the
    /// stickman-video-director shape — brief -> script (3-second hook
    /// first) -> storyboard (tiles the timeline exactly) -> approve ->
    /// Code Engine: 20 s sample, render plan (Lane A), review (bar
    /// 8/10 every axis, max 3 rounds), verify, deliver; Model Engine:
    /// deliver standalone per-scene prompts. Voiceover, image /
    /// video-model generation and the SFX library stay `Unsupported`.
    async fn stickman(
        &self,
        req: rust_form::stickman::StickmanRequest,
    ) -> Result<rust_form::stickman::StickmanResult, VideoError>;
    /// musetalk (Rust-form, merged by Agent AA, round 8): the MuseTalk
    /// lip-sync shape, Lane D (model-inference lane) — consent hard
    /// gate first (a real person without valid written consent is
    /// refused `Cancelled`) -> preprocess plan -> render plan (first-
    /// frame tuning) -> model pass (refused `Unsupported`, recorded as
    /// a plan) -> sync check on caller-supplied measurements -> deliver.
    /// Inference, training, face detection and realtime stay
    /// `Unsupported`; unmeasured sync is `NotMeasured`.
    async fn musetalk(
        &self,
        req: rust_form::musetalk::MuseTalkRequest,
    ) -> Result<rust_form::musetalk::MuseTalkResult, VideoError>;
    /// eyes-index (Rust-form, merged by Agent AA, round 8): the
    /// claude-eyes video indexer shape — load a local file -> build
    /// the five tracks from caller-supplied measurements -> optional
    /// search (words said AND shown) -> editing DNA -> optional
    /// reference-vs-candidate comparison. `transcribe` and OCR stay
    /// `Unsupported`; URL indexing stays `Unsupported` (yt-dlp is
    /// invoke-only, legal review pending).
    async fn eyes_index(
        &self,
        req: rust_form::eyes::EyesIndexRequest,
    ) -> Result<rust_form::eyes::EyesIndexResult, VideoError>;
    /// whisperx (Rust-form, merged by Agent AA, round 8): the WhisperX
    /// word-timestamp + diarization shape — load audio -> VAD intervals
    /// (caller-measured) -> segments from a real ASR engine elsewhere
    /// -> forced alignment (or `--no_align`, segment-level rough
    /// timing) -> optional diarization (gated on token + agreement) ->
    /// deliver -> export SRT / VTT / JSON. `transcribe` stays
    /// `Unsupported` (no engine, no weights); fa word timings are
    /// refused `NotMeasured` until the listed HF candidate model is
    /// tested on real Persian speech.
    async fn whisperx(
        &self,
        req: rust_form::whisperx::WhisperXRequest,
    ) -> Result<rust_form::whisperx::WhisperXResult, VideoError>;
    /// hyperframes (Rust-form, merged by Agent AB, round 9): the
    /// heygen-com/hyperframes shape (Apache-2.0) — brief -> HTML
    /// composition with `data-*` timing -> seek adapters -> lint ->
    /// preview -> frame check -> review (7 axes, bar 8/10, max 3
    /// rounds) -> Lane A render plan -> deliver. Wall-clock animation
    /// and render-time CDN fetches are refused by lint as input
    /// errors; cloud / Lambda render, Studio Pro and `share` stay
    /// `Unsupported`.
    async fn hyperframes(
        &self,
        req: rust_form::hyperframes::HyperframesRequest,
    ) -> Result<rust_form::hyperframes::HyperframesResult, VideoError>;
    /// shotcut (Rust-form, merged by Agent AB, round 9): the Shotcut
    /// shape (GPL-3.0 — original re-expression only) — playlist ->
    /// multitrack timeline (edit verbs, filter catalog, keyframes as a
    /// pure function of time) -> cross-dissolve only -> review (bar
    /// 8/10, max 3 rounds) -> export plan (exact ffmpeg command as
    /// data) -> CMX3600 EDL -> verify -> deliver. Speed != 1.0, MLT
    /// render, GPU effects, wipes and multicam stay `Unsupported`.
    async fn shotcut(
        &self,
        req: rust_form::shotcut::ShotcutRequest,
    ) -> Result<rust_form::shotcut::ShotcutResult, VideoError>;
    /// kdenlive (Rust-form, merged by Agent AB, round 9): the Kdenlive
    /// shape (GPL-3.0 — original re-expression only) — bin -> proxy
    /// plan -> multitrack timeline -> 3-point edit -> effects ->
    /// transitions -> SRT subtitles from a caller-supplied transcript
    /// -> review (bar 8/10, max 3 rounds) -> render plan -> verify ->
    /// deliver. Speed != 1.0, MLT render, wipes, multicam and
    /// transcribe stay `Unsupported` (no weights).
    async fn kdenlive(
        &self,
        req: rust_form::kdenlive::KdenliveRequest,
    ) -> Result<rust_form::kdenlive::KdenliveResult, VideoError>;
    /// motion (Rust-form, merged by Agent AB, round 9): the
    /// motiondivision/motion core shape (MIT core) — paused timeline,
    /// springs time-integrated at 240 Hz, seek contract
    /// `controls.time = frame / fps` -> frame check -> review (bar
    /// 8/10, max 3 rounds) -> render plan -> seek -> deliver.
    /// Wall-clock loops, `Date.now()`, unseeded randomness and
    /// network fetches at render time are refused `Input` by
    /// `SceneSpec` validation; Motion+ stays `Unsupported`.
    async fn motion(
        &self,
        req: rust_form::motion::MotionRequest,
    ) -> Result<rust_form::motion::MotionResult, VideoError>;
    /// lottie-render (Rust-form, merged by Agent AB, round 9): the
    /// airbnb/lottie-web player shape (MIT) — load a Lottie JSON ->
    /// seekable player (`goToAndStop`, light build only) -> frame
    /// check on caller-measured frames -> Lane A render plan -> review
    /// (bar 8/10, max 3 rounds) -> deliver. The full build is refused
    /// `Unsupported` (it contains one `eval(`, the light build zero);
    /// expressions and remote assets are refused; a frame check whose
    /// measurements do not match the plan delivers nothing.
    async fn lottie_render(
        &self,
        req: rust_form::lottie_player::LottiePlayerRequest,
    ) -> Result<rust_form::lottie_player::LottiePlayerResult, VideoError>;
    /// threejs (Rust-form, merged by Agent AB, round 9): the
    /// CloudAI-X/threejs-skills shape (MIT) — 13 skills as data ->
    /// seekable scene spec (three@0.186, vendored locally) -> source
    /// scan for wall-clock patterns -> frame check on caller-measured
    /// frames -> Lane A render plan -> review (bar 8/10, max 3 rounds)
    /// -> deliver. The real WebGL2 render stays in the work dir (no
    /// GPU / SwiftShader here); the crate produces the plan only.
    async fn threejs(
        &self,
        req: rust_form::threejs::ThreeJsRequest,
    ) -> Result<rust_form::threejs::ThreeJsResult, VideoError>;
    /// olive (Rust-form, merged by Agent AC, round 10): the Olive
    /// shape (GPL-3.0 — original re-expression only) — media ->
    /// timeline -> razor / ripple / slide / slip -> node graph ->
    /// audio mix -> review (bar 8/10, max 3 rounds) -> export plan
    /// (ffmpeg command as data) -> verify -> deliver. The node
    /// graph renders only the flat subset (Read/Transform/Colour/
    /// Blend/Text/Watermark); audio and VST stay `Unsupported`.
    async fn olive(
        &self,
        req: rust_form::olive::OliveRequest,
    ) -> Result<rust_form::olive::OliveResult, VideoError>;
    /// natron (Rust-form, merged by Agent AC, round 10): the Natron
    /// shape (GPL-2.0 — original re-expression only) — node graph
    /// (Kahn topo order, exactly one Write node) -> keyframe curves
    /// (pure function of frame) -> review (bar 8/10, max 3 rounds)
    /// -> render plan (ffmpeg mux command as data, or headless
    /// `Natron -w` as data, never executed) -> deliver. OpenFx and
    /// keyer nodes stay `Unsupported`.
    async fn natron(
        &self,
        req: rust_form::natron::NatronRequest,
    ) -> Result<rust_form::natron::NatronResult, VideoError>;
    /// blender-vse (Rust-form, merged by Agent AC, round 10): the
    /// Blender VSE shape (GPL-3.0 — original re-expression only) —
    /// strips on channels -> soft / hard cut -> effect strips
    /// routed (Cross -> cross_dissolve; Transform -> overlay; Text
    /// -> overlay drawtext; Color -> render colour clip; speed !=
    /// 1.0 refused) -> proxy plan -> review (bar 8/10, max 3
    /// rounds) -> render plan -> verify -> deliver.
    async fn blender_vse(
        &self,
        req: rust_form::blender_vse::BlenderVseRequest,
    ) -> Result<rust_form::blender_vse::BlenderVseResult, VideoError>;
    /// obs (Rust-form, merged by Agent AC, round 10): the OBS
    /// Studio shape (GPL-2.0 — original re-expression only) —
    /// scene collection -> sources (12 kinds) -> filter chain
    /// (expressible-in-ffmpeg filters only) -> session (Studio
    /// Mode, preview, transition, hotkeys, replay buffer) ->
    /// recording plan (exact ffmpeg argv as data) -> verify ->
    /// stream plan recorded as refused. Streaming / go_live and
    /// live capture stay `Unsupported`.
    async fn obs(
        &self,
        req: rust_form::obs::ObsRequest,
    ) -> Result<rust_form::obs::ObsResult, VideoError>;
    /// openshot (Rust-form, merged by Agent AC, round 10): the
    /// OpenShot shape (GPL-3.0 — original re-expression only) —
    /// media -> frame-accurate razor cuts -> curve-based keyframes
    /// (Bezier) -> effects -> titles + SRT subtitles -> review
    /// (bar 8/10, max 3 rounds) -> export plan (ffmpeg command as
    /// data) -> audio mix plan -> deliver. Speed != 1.0, chroma
    /// key, 3D animated titles and hardware encoding stay
    /// `Unsupported`; transcribe stays `Unsupported` (no weights).
    async fn openshot(
        &self,
        req: rust_form::openshot::OpenShotRequest,
    ) -> Result<rust_form::openshot::OpenShotResult, VideoError>;
    /// flowblade (Rust-form, merged by Agent AC, round 10): the
    /// Flowblade shape (GPL-3.0 — original re-expression only) —
    /// insert editing (Insert / Overwrite / Append / Lift) ->
    /// Range Log -> compositors (19 blend modes) / wipes / filters
    /// (catalog as data) -> batch queue -> review (bar 8/10, max 3
    /// rounds) -> render plan (ffmpeg argv as data, never
    /// executed) -> deliver. MLT render, GPU encoding, generators
    /// and G'Mic stay `Unsupported`.
    async fn flowblade(
        &self,
        req: rust_form::flowblade::FlowbladeRequest,
    ) -> Result<rust_form::flowblade::FlowbladeResult, VideoError>;
    /// pitivi (Rust-form, merged by Agent AC, round 10): the Pitivi
    /// shape (LGPL-2.1 — original re-expression only) — media ->
    /// layers -> linked clips -> magnetic snap -> frame-exact split
    /// -> transitions (CrossDissolve only renders) -> titles ->
    /// Ken Burns -> audio curves -> review (bar 8/10, max 3 rounds)
    /// -> render preset -> render plan (steps as data) -> verify ->
    /// deliver. Object tracking, beat detection, auto-align,
    /// nested timelines and GES render stay `Unsupported`.
    async fn pitivi(
        &self,
        req: rust_form::pitivi::PitiviRequest,
    ) -> Result<rust_form::pitivi::PitiviResult, VideoError>;
    /// manim (Rust-form, merged by Agent AD, round 11): the Manim
    /// Community Edition shape (MIT) — Scene -> construct (play /
    /// wait) -> review (bar 8/10, max 3 rounds) -> Lane A render
    /// plan (exact ffmpeg command as data) -> deliver, verified
    /// only from a caller-supplied measurement. Tex / MathTex and
    /// 3-D / OpenGL stay `Unsupported` (no TeX, no GPU here).
    async fn manim(
        &self,
        req: rust_form::manim::ManimRequest,
    ) -> Result<rust_form::manim::ManimResult, VideoError>;
    /// animejs (Rust-form, merged by Agent AD, round 11): the
    /// Anime.js v5 shape (MIT) — tweens (31 easings, stagger,
    /// loops) on a timeline, every value a pure function of frame
    /// -> frame check -> Lane A render plan -> deliver. Wall-clock
    /// playback, draggable, scroll observers and live randomness
    /// stay `Unsupported`.
    async fn animejs(
        &self,
        req: rust_form::animejs::AnimejsRequest,
    ) -> Result<rust_form::animejs::AnimejsResult, VideoError>;
    /// rive (Rust-form, merged by Agent AD, round 11): the Rive
    /// runtime shape (MIT) — artboard + state machine driven by an
    /// ahead-of-time input schedule, a pure function of frame ->
    /// frame check -> Lane A render plan -> review -> deliver. Live
    /// inputs, `.riv` decoding and GPU vector rendering stay
    /// `Unsupported`.
    async fn rive(
        &self,
        req: rust_form::rive::RiveRequest,
    ) -> Result<rust_form::rive::RiveResult, VideoError>;
    /// kokoro-tts (Rust-form, merged by Agent AD, round 11): the
    /// Kokoro-82M shape (Apache-2.0 code + weights) — text -> chunks
    /// -> synthesis plan -> audio plan (24 kHz mono, mix under
    /// video at -14 LUFS). `synthesize()` stays `Unsupported` (no
    /// ~325 MB weights downloaded, no model runs); Persian (fa) is
    /// refused `Input` (Kokoro has no fa language).
    async fn kokoro_tts(
        &self,
        req: rust_form::kokoro::KokoroRequest,
    ) -> Result<rust_form::kokoro::KokoroResult, VideoError>;
    /// openvideogen (Rust-form, merged by Agent AD, round 11): the
    /// OpenVideoGen job-queue shape ONLY (Apache-2.0 code) — validate
    /// a request -> queue a job -> Loading -> Generating (only when
    /// the caller attests the weights licence was verified) ->
    /// Completed only from a caller-supplied, already-generated
    /// file. `generate()` stays `Unsupported`; there is deliberately
    /// NO MCP tool for this one (generation must not be reachable
    /// from the MCP server).
    async fn openvideogen(
        &self,
        req: rust_form::openvideogen::OpenVideoGenRequest,
    ) -> Result<rust_form::openvideogen::OpenVideoGenResult, VideoError>;
    /// diffusion-editor (Rust-form, merged by Agent AD, round 11):
    /// the diffusionstudio/editor shape (MPL-2.0) — open a JSX
    /// stage/scene project -> canvas write-back edits -> structural
    /// check -> review (bar 8/10, max 3 rounds) -> export plan
    /// (container-codec swap rules) -> deliver. The running app,
    /// `transcribe`, `generate` / `job`, `listen`, `segment` and
    /// `fonts` stay `Unsupported`.
    async fn diffusion_editor(
        &self,
        req: rust_form::diffusion_editor::DiffusionEditorRequest,
    ) -> Result<rust_form::diffusion_editor::DiffusionEditorResult, VideoError>;
    /// opencut (Rust-form, merged by Agent AE, round 12): the
    /// OpenCut-app/OpenCut shape (MIT) — project -> media import ->
    /// multitrack timeline edit (split/trim/ripple, text overlays,
    /// cross-dissolve transitions) -> review (bar 8/10, max 3
    /// rounds) -> export plan (reels/shorts/tiktok) -> deliver.
    /// Plugins are declarations routed to Ali Studio ops or refused;
    /// `transcribe` and AI generation (paid fal.ai) stay
    /// `Unsupported`.
    async fn opencut(
        &self,
        req: rust_form::opencut::OpenCutRequest,
    ) -> Result<rust_form::opencut::OpenCutResult, VideoError>;
    /// vsdc (Rust-form workflow shape, merged round 13, NOT a port):
    /// see rust_form::vsdc module header for shape + refusals.
    async fn vsdc(
        &self,
        req: rust_form::vsdc::VsdcRequest,
    ) -> Result<rust_form::vsdc::VsdcResult, VideoError>;
    /// davinci-resolve (Rust-form workflow shape, merged round 13, NOT a port):
    /// see rust_form::davinci_resolve module header for shape + refusals.
    async fn davinci_resolve(
        &self,
        req: rust_form::davinci_resolve::DavinciResolveRequest,
    ) -> Result<rust_form::davinci_resolve::DavinciResolveResult, VideoError>;
    /// avid (Rust-form workflow shape, merged round 13, NOT a port):
    /// see rust_form::avid module header for shape + refusals.
    async fn avid(
        &self,
        req: rust_form::avid::AvidRequest,
    ) -> Result<rust_form::avid::AvidResult, VideoError>;
    /// grease-pencil (Rust-form workflow shape, merged round 13, NOT a port):
    /// see rust_form::grease_pencil module header for shape + refusals.
    async fn grease_pencil(
        &self,
        req: rust_form::grease_pencil::GreasePencilRequest,
    ) -> Result<rust_form::grease_pencil::GreasePencilResult, VideoError>;
    /// krita-animation (Rust-form workflow shape, merged round 13, NOT a port):
    /// see rust_form::krita_animation module header for shape + refusals.
    async fn krita_animation(
        &self,
        req: rust_form::krita_animation::KritaAnimationRequest,
    ) -> Result<rust_form::krita_animation::KritaAnimationResult, VideoError>;
    /// opentoonz (Rust-form workflow shape, merged round 13, NOT a port):
    /// see rust_form::opentoonz module header for shape + refusals.
    async fn opentoonz(
        &self,
        req: rust_form::opentoonz::OpenToonzRequest,
    ) -> Result<rust_form::opentoonz::OpenToonzResult, VideoError>;
    /// synfig (Rust-form workflow shape, merged round 13, NOT a port):
    /// see rust_form::synfig module header for shape + refusals.
    async fn synfig(
        &self,
        req: rust_form::synfig::SynfigRequest,
    ) -> Result<rust_form::synfig::SynfigResult, VideoError>;
    /// pencil2d (Rust-form workflow shape, merged round 13, NOT a port):
    /// see rust_form::pencil2d module header for shape + refusals.
    async fn pencil2d(
        &self,
        req: rust_form::pencil2d::Pencil2dRequest,
    ) -> Result<rust_form::pencil2d::Pencil2dResult, VideoError>;
    /// tupitube (Rust-form workflow shape, merged round 13, NOT a port):
    /// see rust_form::tupitube module header for shape + refusals.
    async fn tupitube(
        &self,
        req: rust_form::tupitube::TupiTubeRequest,
    ) -> Result<rust_form::tupitube::TupiTubeResult, VideoError>;
    /// wick (Rust-form workflow shape, merged round 13, NOT a port):
    /// see rust_form::wick module header for shape + refusals.
    async fn wick(
        &self,
        req: rust_form::wick::WickRequest,
    ) -> Result<rust_form::wick::WickResult, VideoError>;
    /// enve (Rust-form workflow shape, merged round 13, NOT a port):
    /// see rust_form::enve module header for shape + refusals.
    async fn enve(
        &self,
        req: rust_form::enve::EnveRequest,
    ) -> Result<rust_form::enve::EnveResult, VideoError>;
    /// glaxnimate (Rust-form workflow shape, merged round 13, NOT a port):
    /// see rust_form::glaxnimate module header for shape + refusals.
    async fn glaxnimate(
        &self,
        req: rust_form::glaxnimate::GlaxnimateRequest,
    ) -> Result<rust_form::glaxnimate::GlaxnimateResult, VideoError>;
    /// tahoma2d (Rust-form workflow shape, merged round 13, NOT a port):
    /// see rust_form::tahoma2d module header for shape + refusals.
    async fn tahoma2d(
        &self,
        req: rust_form::tahoma2d::Tahoma2dRequest,
    ) -> Result<rust_form::tahoma2d::Tahoma2dResult, VideoError>;
    /// aseprite (Rust-form workflow shape, merged round 13, NOT a port):
    /// see rust_form::aseprite module header for shape + refusals.
    async fn aseprite(
        &self,
        req: rust_form::aseprite::AsepriteRequest,
    ) -> Result<rust_form::aseprite::AsepriteResult, VideoError>;
    /// piskel (Rust-form workflow shape, merged round 13, NOT a port):
    /// see rust_form::piskel module header for shape + refusals.
    async fn piskel(
        &self,
        req: rust_form::piskel::PiskelRequest,
    ) -> Result<rust_form::piskel::PiskelResult, VideoError>;
    /// libresprite (Rust-form workflow shape, merged round 13, NOT a port):
    /// see rust_form::libresprite module header for shape + refusals.
    async fn libresprite(
        &self,
        req: rust_form::libresprite::LibreSpriteRequest,
    ) -> Result<rust_form::libresprite::LibreSpriteResult, VideoError>;
    /// pipeline (Rust-form workflow shape, merged round 13, NOT a port):
    /// see rust_form::pipeline module header for shape + refusals.
    async fn pipeline(
        &self,
        req: rust_form::pipeline::PipelineRequest,
    ) -> Result<rust_form::pipeline::PipelineResult, VideoError>;
    fn capabilities(&self) -> CapabilityReport;
    fn doctor(&self) -> CapabilityReport {
        self.capabilities()
    }
}

// ---------------------------------------------------------------------------
// FfmpegEngine — subprocess driver (Agent A contract, std process calls)
// ---------------------------------------------------------------------------

/// FFmpeg subprocess driver. No FFmpeg code is linked; `ffmpeg` /
/// `ffprobe` are invoked as external processes. Blocking process calls
/// run on `tokio::task::spawn_blocking` so async callers never block
/// the runtime.
#[derive(Debug, Clone, Default)]
pub struct FfmpegEngine;

pub(crate) fn run_capture(cmd: &str, args: &[String]) -> Result<(i32, String, String), VideoError> {
    let out = std::process::Command::new(cmd)
        .args(args)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .map_err(|e| VideoError::MissingTool(format!("failed to spawn {cmd}: {e}")))?;
    Ok((
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    ))
}

fn first_line(text: &str) -> Option<String> {
    text.lines().next().map(|s| s.trim().to_string())
}

/// Parse `ffprobe -of json` output into a MediaReport.
fn parse_ffprobe_json(path: &PathBuf, json_text: &str) -> Result<MediaReport, VideoError> {
    let v: serde_json::Value = serde_json::from_str(json_text)
        .map_err(|e| VideoError::ProbeFailed(format!("ffprobe JSON unparsable: {e}")))?;
    let format = &v["format"];
    // Still images have no format.duration; 0.0 is honest there
    // (media round thumbnail/image import). No streams at all is
    // still a probe failure.
    let duration_s = format["duration"]
        .as_str()
        .and_then(|s| s.parse::<f64>().ok())
        .unwrap_or(0.0);
    if v["streams"].as_array().map(|a| a.is_empty()).unwrap_or(true) {
        return Err(VideoError::ProbeFailed(
            "ffprobe JSON has no streams".into()));
    }
    let format_name = format["format_name"].as_str().map(|s| s.to_string());
    let mut report = MediaReport {
        path: path.clone(),
        duration_s,
        format_name,
        raw_json: json_text.to_string(),
        ..Default::default()
    };
    if let Some(streams) = v["streams"].as_array() {
        for s in streams {
            match s["codec_type"].as_str() {
                Some("video") if report.video_codec.is_none() => {
                    report.video_codec = s["codec_name"].as_str().map(|x| x.to_string());
                    report.width = s["width"].as_u64().map(|x| x as u32);
                    report.height = s["height"].as_u64().map(|x| x as u32);
                    if let Some(fr) = s["avg_frame_rate"].as_str() {
                        if let Some((n, d)) = fr.split_once('/') {
                            if let (Ok(n), Ok(d)) = (n.parse::<f64>(), d.parse::<f64>()) {
                                if d != 0.0 {
                                    report.fps = Some(n / d);
                                }
                            }
                        }
                    }
                }
                Some("audio") if report.audio_codec.is_none() => {
                    report.audio_codec = s["codec_name"].as_str().map(|x| x.to_string());
                    report.channels = s["channels"].as_u64().map(|x| x as u32);
                }
                _ => {}
            }
        }
    }
    Ok(report)
}

pub fn probe_sync(path: &PathBuf) -> Result<MediaReport, VideoError> {
    if !path.exists() {
        return Err(VideoError::InputNotFound(path.clone()));
    }
    let args = vec![
        "-v".to_string(),
        "error".to_string(),
        "-show_format".to_string(),
        "-show_streams".to_string(),
        "-of".to_string(),
        "json".to_string(),
        path.to_string_lossy().into_owned(),
    ];
    let (code, stdout, stderr) = run_capture("ffprobe", &args)?;
    if code != 0 {
        return Err(VideoError::ProbeFailed(format!(
            "ffprobe exit {code} for {}: {stderr}",
            path.display()
        )));
    }
    parse_ffprobe_json(path, &stdout)
}

fn cut_sync(req: &CutRequest) -> Result<CutResult, VideoError> {
    req.validate()?;
    if !req.input.exists() {
        return Err(VideoError::InputNotFound(req.input.clone()));
    }
    let start = req.start_s.to_string();
    let dur = req.duration_s().to_string();
    let mut args: Vec<String> = vec![
        "-y".into(),
        "-ss".into(),
        start,
        "-i".into(),
        req.input.to_string_lossy().into_owned(),
        "-t".into(),
        dur,
    ];
    if req.accurate {
        args.extend([
            "-c:v".into(),
            "libx264".into(),
            "-pix_fmt".into(),
            "yuv420p".into(),
            "-c:a".into(),
            "aac".into(),
        ]);
    } else {
        args.extend(["-c".into(), "copy".into()]);
    }
    args.push(req.output.to_string_lossy().into_owned());
    let t = Instant::now();
    let (code, _out, stderr) = run_capture("ffmpeg", &args)?;
    if code != 0 {
        return Err(VideoError::CutFailed(format!(
            "ffmpeg cut exit {code}: {stderr}"
        )));
    }
    let _ = t;
    let report = probe_sync(&req.output)?;
    Ok(CutResult {
        output: req.output.clone(),
        duration_s: report.duration_s,
        accurate: req.accurate,
    })
}

fn verify_sync(
    path: &std::path::Path,
    expected_s: Option<f64>,
    tolerance_s: f64,
) -> Result<VerifyReport, VideoError> {
    let path_buf = path.to_path_buf();
    let report = probe_sync(&path_buf)?;
    let duration_ok = match expected_s {
        Some(exp) => (report.duration_s - exp).abs() <= tolerance_s,
        None => true,
    };
    if let Some(exp) = expected_s {
        if !duration_ok {
            return Err(VideoError::VerifyFailed(format!(
                "duration {:.3}s differs from expected {:.3}s by {:.3}s > tol {:.3}s",
                report.duration_s,
                exp,
                (report.duration_s - exp).abs(),
                tolerance_s
            )));
        }
    }
    // Full decode with error detection.
    let args = vec![
        "-v".into(),
        "error".into(),
        "-i".into(),
        path.to_string_lossy().into_owned(),
        "-f".into(),
        "null".into(),
        "-".into(),
    ];
    let (code, _out, stderr) = run_capture("ffmpeg", &args)?;
    if code != 0 {
        return Err(VideoError::VerifyFailed(format!(
            "decode check exit {code}: {stderr}"
        )));
    }
    Ok(VerifyReport {
        path: path_buf,
        duration_s: report.duration_s,
        expected_s,
        duration_ok,
        decodes_cleanly: true,
    })
}

fn capabilities_sync() -> CapabilityReport {
    let ffmpeg_version = match run_capture("ffmpeg", &["-version".into()]) {
        Ok((0, out, _)) => first_line(&out),
        _ => None,
    };
    let ffprobe_version = match run_capture("ffprobe", &["-version".into()]) {
        Ok((0, out, _)) => first_line(&out),
        _ => None,
    };
    // Scene/silence driver availability = the resolved tool files
    // actually exist (cheap existence checks only; no subprocess runs).
    let tools = driver_tool_paths();
    let skill = ffmpeg_skill_dir();
    let ffmpeg_available = ffmpeg_version.is_some();
    let caption_script = skill.join(tools::caption::CAPTION_SCRIPT);
    let loudness_script = skill.join(tools::loudness::LOUDNESS_SCRIPT);
    let export_script = skill.join(tools::export::EXPORT_SCRIPT);
    CapabilityReport {
        ffmpeg_available,
        ffprobe_available: ffprobe_version.is_some(),
        ffmpeg_version,
        ffprobe_version,
        backends: vec!["ffmpeg-subprocess".to_string()],
        scene_detect_available: tools.python.is_file(),
        silence_trim_available: tools.python.is_file()
            && tools.auto_editor.is_file()
            && tools.vad_sidecar.is_file()
            && tools.vad_model.is_file(),
        ffmpeg_skill_available: caption_script.is_file()
            && loudness_script.is_file()
            && export_script.is_file(),
        caption_available: caption_script.is_file(),
        loudness_available: loudness_script.is_file(),
        export_available: export_script.is_file(),
        // Overlay is direct ffmpeg drawtext: available iff ffmpeg is.
        overlay_available: ffmpeg_available,
    }
}

/// Shared concat implementation: concat-demuxer list + re-encode.
/// Re-encode (not stream copy) because inputs may differ in codec/params.
/// The list file lives next to the output and is removed afterwards.
fn concat_sync(inputs: &[PathBuf], output: &PathBuf) -> Result<CutResult, VideoError> {
    if inputs.len() < 2 {
        return Err(VideoError::InvalidInput(
            "concat needs at least 2 inputs".to_string(),
        ));
    }
    if inputs.iter().any(|p| p == output) {
        return Err(VideoError::InvalidInput(
            "concat must never overwrite an input".to_string(),
        ));
    }
    for p in inputs {
        if !p.exists() {
            return Err(VideoError::InputNotFound(p.clone()));
        }
    }
    let list_path = output.with_extension("concat-list.txt");
    let mut list = String::new();
    for p in inputs {
        // Absolute paths: the concat demuxer resolves `file '...'` relative
        // to the LIST file's directory, not the process CWD — relative
        // paths broke end-to-end concat when the list lived in another
        // dir (found by Agent I's first concat test, 2026-12-02).
        let abs = std::fs::canonicalize(p).unwrap_or_else(|_| {
            std::env::current_dir()
                .map(|d| d.join(p))
                .unwrap_or_else(|_| p.clone())
        });
        list.push_str(&crate::driver_common::ffmpeg_concat_entry(&abs));
    }
    std::fs::write(&list_path, list)?;
    let args: Vec<String> = vec![
        "-y".into(),
        "-f".into(),
        "concat".into(),
        "-safe".into(),
        "0".into(),
        "-i".into(),
        list_path.to_string_lossy().into_owned(),
        "-c:v".into(),
        "libx264".into(),
        "-pix_fmt".into(),
        "yuv420p".into(),
        "-c:a".into(),
        "aac".into(),
        output.to_string_lossy().into_owned(),
    ];
    let (code, _out, stderr) = run_capture("ffmpeg", &args)?;
    let _ = std::fs::remove_file(&list_path);
    if code != 0 {
        return Err(VideoError::CutFailed(format!(
            "ffmpeg concat exit {code}: {stderr}"
        )));
    }
    let report = probe_sync(output)?;
    Ok(CutResult {
        output: output.clone(),
        duration_s: report.duration_s,
        accurate: true,
    })
}

/// Generate a black-video + silent-audio segment of `duration_s` seconds,
/// matching `width`×`height` at `fps`. Used for Timeline Gaps (Agent I
/// decision: gaps render as black + silence, never as a hard error —
/// a gap on the timeline is intentional empty time, and refusing it
/// would make a leading gap / pause impossible to render).
fn black_segment_sync(
    duration_s: f64,
    width: u32,
    height: u32,
    fps: i32,
    output: &PathBuf,
) -> Result<(), VideoError> {
    let args: Vec<String> = vec![
        "-y".into(),
        "-f".into(),
        "lavfi".into(),
        "-i".into(),
        format!("color=black:size={width}x{height}:rate={fps}:duration={duration_s}"),
        "-f".into(),
        "lavfi".into(),
        "-i".into(),
        format!("anullsrc=channel_layout=mono:sample_rate=44100:duration={duration_s}"),
        "-c:v".into(),
        "libx264".into(),
        "-pix_fmt".into(),
        "yuv420p".into(),
        "-c:a".into(),
        "aac".into(),
        "-shortest".into(),
        output.to_string_lossy().into_owned(),
    ];
    let (code, _out, stderr) = run_capture("ffmpeg", &args)?;
    if code != 0 {
        return Err(VideoError::RenderFailed(format!(
            "ffmpeg black-gap segment exit {code}: {stderr}"
        )));
    }
    Ok(())
}

/// Where the scene/silence subprocess drivers live (Agent K).
///
/// Resolution order per tool: `ALI_STUDIO_*` env var first, then the
/// dev-time default under the project tree (Agent E's venv / Agent J's
/// work dir, resolved from this crate's manifest dir at compile time).
/// These are dev-machine paths, not release packaging: a release must
/// set the env vars (or install the tools on PATH) — the Silero ONNX
/// model is deliberately NOT vendored into this crate, because the
/// model file's own terms were not separately checked (Agent J).
#[derive(Debug, Clone)]
pub struct DriverToolPaths {
    pub python: PathBuf,
    pub auto_editor: PathBuf,
    pub vad_sidecar: PathBuf,
    pub vad_model: PathBuf,
}

fn driver_tool_paths() -> DriverToolPaths {
    let manifest = env!("CARGO_MANIFEST_DIR");
    let venv_dir = std::path::PathBuf::from(format!("{manifest}/../../work/install-audio-scene/venv"));
    let drivers = format!("{manifest}/../../work/drivers-scene-silence");
    let env_or = |var: &str, fallback: String| {
        std::env::var(var)
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from(fallback))
    };
    DriverToolPaths {
        python: env_or("ALI_STUDIO_PYTHON", crate::driver_common::venv_program(&venv_dir, "python").to_string_lossy().into_owned()),
        auto_editor: env_or("ALI_STUDIO_AUTO_EDITOR", crate::driver_common::venv_program(&venv_dir, "auto-editor").to_string_lossy().into_owned()),
        vad_sidecar: env_or(
            "ALI_STUDIO_VAD_SIDECAR",
            format!("{drivers}/vad_sidecar.py"),
        ),
        vad_model: env_or("ALI_STUDIO_VAD_MODEL", format!("{drivers}/silero_vad.onnx")),
    }
}

/// Where the ffmpeg-skill repo lives (Agent M).
///
/// Resolution order: `ALI_STUDIO_FFMPEG_SKILL_DIR` env var first, then
/// the dev-time default — the read-only clone Agent H made under the
/// project tree (`work/install-ffmpeg-skill/repo`, resolved from this
/// crate's manifest dir at compile time). Agent L's work-dir path is
/// NOT hard-coded anywhere: that path was only a test fixture in L's
/// `tests/integration.rs` / `examples/demo.rs`. A release must set the
/// env var (or install the repo elsewhere and point at it). The repo is
/// used read-only: only `scripts/caption.py`, `loudness.py` and
/// `export.py` are invoked; overlay calls ffmpeg directly.
pub fn ffmpeg_skill_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("ALI_STUDIO_FFMPEG_SKILL_DIR") {
        return PathBuf::from(dir);
    }
    let manifest = env!("CARGO_MANIFEST_DIR");
    PathBuf::from(format!(
        "{manifest}/../../work/install-ffmpeg-skill/repo"
    ))
}

/// Unique temp dir for one driver run (removed by the caller after).
fn driver_temp_dir(tag: &str) -> Result<PathBuf, VideoError> {
    let dir = std::env::temp_dir().join(format!(
        "ali-studio-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// Timeline-Pro: resolve nested-sequence clips by rendering each
/// referenced sequence recursively (depth cap + cycle refusal),
/// substituting the rendered file as the clip source, then run
/// the normal render. Temp files removed either way.
async fn render_depth(
engine: &FfmpegEngine,
mut request: RenderRequest,
    depth: usize,
    stack: Vec<String>,
) -> Result<RenderResult, VideoError> {
    timeline_pro::check_sequence_graph(&request.project)?;
    let refs = timeline_pro::sequence_refs(&request.project.timeline);
    if refs.is_empty() {
        return render_resolved(engine, request).await;
    }
    if depth >= timeline_pro::MAX_SEQUENCE_DEPTH {
        return Err(VideoError::Unsupported(format!(
            "nested sequence depth exceeds {}",
            timeline_pro::MAX_SEQUENCE_DEPTH
        )));
    }
    let tmp = driver_temp_dir("sequence")?;
    let result = async {
        let mut rendered: std::collections::BTreeMap<String, PathBuf> =
            std::collections::BTreeMap::new();
        for r in &refs {
            if stack.contains(r) {
                return Err(VideoError::Unsupported(format!(
                    "nested sequence cycle: {} -> {r}",
                    stack.join(" -> ")
                )));
            }
            let seq = request.project.sequences.get(r).cloned().ok_or_else(|| {
                VideoError::InvalidInput(format!("unknown sequence {r:?}"))
            })?;
            let sub = Project {
                name: r.clone(),
                timeline: seq,
                sequences: request.project.sequences.clone(),
            };
            let out = tmp.join(format!("seq-{}.mp4", rendered.len()));
            // Perf/cache render cache: unchanged sequence (full
            // spec + source fingerprints) reuses the prior render.
            let render_key = crate::cache::render_cache_key(&sub);
            if let Some(hit) = crate::cache::lookup("render", &render_key, "mp4") {
                if std::fs::copy(&hit, &out).is_ok() {
                    if let Some(cb) = &request.progress {
                        cb(RenderProgress {
                            step: format!(
                                "sequence {r:?} unchanged — render cache hit"
                            ),
                            fraction: None,
                        });
                    }
                    rendered.insert(r.clone(), out);
                    continue;
                }
            }
            let mut next_stack = stack.clone();
            next_stack.push(r.clone());
            Box::pin(render_depth(
                    engine,
                RenderRequest {
                    project: sub,
                    output: out.clone(),
                    progress: request.progress.clone(),
                    cancel: request.cancel.clone(),
                },
                depth + 1,
                next_stack,
            ))
            .await?;
            let _ = crate::cache::store("render", &render_key, "mp4", &out);
            rendered.insert(r.clone(), out);
        }
        for track in &mut request.project.timeline.tracks {
            if track.kind == TrackKind::Adjustment {
                continue;
            }
            for item in &mut track.items {
                if let TimelineItem::Clip(c) = item {
                    if let Some(r) = c.sequence_ref.take() {
                        let seq_dur = request
                            .project
                            .sequences
                            .get(&r)
                            .map(|t| t.duration_seconds())
                            .unwrap_or(0.0);
                        if c.source_range.seconds_end() > seq_dur + 0.15 {
                            return Err(VideoError::InvalidInput(format!(
                                "sequence clip {:?} trims to {:.3}s but sequence {r:?} is {seq_dur:.3}s",
                                c.name,
                                c.source_range.seconds_end()
                            )));
                        }
                        c.source = rendered.get(&r).cloned().ok_or_else(|| {
                            VideoError::InvalidInput(format!(
                                "sequence {r:?} was not rendered (disabled?)"
                            ))
                        })?;
                    }
                }
            }
        }
        render_resolved(engine, request).await
    }
    .await;
    let _ = std::fs::remove_dir_all(&tmp);
    result
}

async fn render_resolved(
engine: &FfmpegEngine,
request: RenderRequest,
) -> Result<RenderResult, VideoError> {
    if let Some(flag) = &request.cancel {
        if flag.load(Ordering::SeqCst) {
            return Err(VideoError::Cancelled);
        }
    }
    // Multi-clip render (Agent I, 2026-12-02; transitions + audio
    // mixing added by Agent Y): one video track, 2-3+ clips, gaps
    // rendered as black + silence. Cross-dissolve transitions
    // between clips are rendered with xfade/acrossfade; one
    // audio track is mixed under the video audio afterwards
    // (amix + loudnorm to -14 LUFS). Refused, with a clear error
    // naming the cause:
    // - more than one non-empty video track,
    // - more than one non-empty audio track,
    // - a transition that is not a cross_dissolve, has zero
    //   duration, sits at a track end, sits next to another
    //   transition, or is longer than a neighbour (see
    //   `validate_transitions`),
    // - a clip with speed != 1.0 (no retiming yet).
    let timeline = &request.project.timeline;
    let video_tracks = timeline_pro::effective_video_tracks(timeline);
    if video_tracks.len() > 2 {
        return Err(VideoError::Unsupported(format!(
            "render supports up to two video tracks (base + PiP overlay), got {}",
            video_tracks.len()
        )));
    }
    // Audio-track mixing (Agent Y): at most ONE non-empty audio
    // track; its clips are mixed under the video audio after the
    // base render (amix + loudnorm to -14 LUFS). A track holding
    // only gaps / disabled clips mixes nothing.
    let audio_tracks = timeline_pro::effective_audio_tracks(timeline);
    if audio_tracks.len() > 2 {
        return Err(VideoError::Unsupported(format!(
            "render supports up to two audio tracks, got {}",
            audio_tracks.len()
        )));
    }
    let mut audio_plan: Vec<AudioMixItem> = Vec::new();
    for track in &audio_tracks { audio_plan.extend(audio_mix_plan(track, timeline.fps)?); }
    // Second video track = PiP overlay plan (image or video clips).
    let pip_plan: Vec<PipItem> = match video_tracks.get(1) {
        Some(track) => {
            for item in &track.items {
                if let TimelineItem::Clip(c) = item {
                    if c.enabled && !timeline_pro::clip_real_effects(c)?.is_empty() {
                        return Err(VideoError::Unsupported(format!(
                            "PiP clip {:?}: real_effects do not render on the PiP track (base-track clips and adjustment layers do)",
                            c.name
                        )));
                    }
                }
            }
            pip_plan(track, timeline.fps)?
        }
        None => Vec::new(),
    };
    let adjustment = timeline_pro::adjustment_plan(timeline)?;
    let track = video_tracks.first().ok_or_else(|| {
        VideoError::Unsupported(
            "render needs at least one visible video track with items (hidden/solo may exclude all)"
                .to_string(),
        )
    })?;
    validate_mixer(
        track.volume_db,
        track.pan,
        &format!("video track {:?}", track.name),
    )?;
    // Base-clip real_effects (keyframe editor): video kinds run as
    // a pass before PiP/adjustment; volume kinds join the audio
    // pass. Mixer/volume on the base forces the audio pass even
    // with no audio tracks.
    let (clip_fx, clip_volume) = timeline_pro::clip_effects_plan(timeline, track)?;
    let audio_mix_plan = AudioMixPlan {
        items: audio_plan,
        base_volume_db: track.volume_db,
        base_pan: track.pan,
        base_volume_filters: clip_volume
            .into_iter()
            .flat_map(|v| v.filters)
            .collect(),
    };
    let audio_mix: Option<AudioMixPlan> = if audio_mix_plan.is_noop() {
        None
    } else {
        Some(audio_mix_plan)
    };
    // Base-track clip masks (timeline-pro): position from item
    // durations, minus cumulative transition overlap.
    let mut base_masks: Vec<timeline_pro::BaseMaskItem> = Vec::new();
    {
        let mut pos_frames: i64 = 0;
        let mut overlap_s = 0.0f64;
        for item in &track.items {
            match item {
                TimelineItem::Clip(c) => {
                    if c.enabled {
                        if let Some(mask) = c.mask {
                            mask.validate(&c.name)?;
                            base_masks.push(timeline_pro::BaseMaskItem {
                                name: c.name.clone(),
                                start_s: (pos_frames as f64 / timeline.fps as f64
                                    - overlap_s)
                                    .max(0.0),
                                duration_s: c.effective_seconds(),
                                mask,
                            });
                        }
                    }
                    pos_frames += c.duration_frames();
                }
                TimelineItem::Gap { duration } => pos_frames += duration.value,
                TimelineItem::Transition(t) => {
                    overlap_s += t.in_offset.seconds() + t.out_offset.seconds();
                }
            }
        }
    }
    for item in &track.items {
        if let TimelineItem::Clip(c) = item {
            if c.enabled { validate_speed(c.speed)?; }
        }
    }
    let items: Vec<TimelineItem> = track
        .items
        .iter()
        .filter(|i| !matches!(i, TimelineItem::Clip(c) if !c.enabled))
        .cloned()
        .collect();
    // Transitions are validated against the filtered item list
    // (disabled clips are gone, so the neighbours here are the
    // real neighbours in the render).
    validate_transitions(&items, timeline.fps)?;
    if items.is_empty() {
        return Err(VideoError::Unsupported(
            "render needs at least one enabled clip".to_string(),
        ));
    }
    // When an audio mix follows, the base video is rendered to a
    // temp file first and mixed into the requested output after;
    // otherwise the base render writes straight to the requested
    // output (unchanged behaviour).
    let mix_tmp: Option<PathBuf> = if audio_mix.is_some() || !pip_plan.is_empty() || !base_masks.is_empty() || !clip_fx.is_empty() || !adjustment.is_empty() {
        let d = std::env::temp_dir().join(format!(
            "ali-studio-mix-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&d)?;
        Some(d)
    } else {
        None
    };
    let base_output = mix_tmp
        .as_ref()
        .map(|d| d.join("base.mp4"))
        .unwrap_or_else(|| request.output.clone());
    let base_request = RenderRequest {
        project: request.project.clone(),
        output: base_output.clone(),
        progress: request.progress.clone(),
        cancel: request.cancel.clone(),
    };
    // Single-clip fast path (Agent G): one cut, no temp files.
    let base_result: Result<RenderResult, VideoError> = if items.len() == 1 {
        match &items[0] {
            TimelineItem::Clip(clip) => {
                let clip = clip.clone();
                if let Some(cb) = &base_request.progress {
                    cb(RenderProgress {
                        step: format!("cut {} [{:.3}..{:.3}]", clip.source.display(), clip.source_range.seconds_start(), clip.source_range.seconds_end()),
                        fraction: Some(0.0),
                    });
                }
                let speed = clip.speed;
                let cut_out = if (speed - 1.0).abs() > 1e-9 {
                    base_request.output.with_extension("speed-raw.mp4")
                } else { base_request.output.clone() };
                let mut cut = engine
                    .cut(CutRequest {
                        input: clip.source.clone(),
                        start_s: clip.source_range.seconds_start(),
                        end_s: clip.source_range.seconds_end(),
                        output: cut_out.clone(),
                        accurate: true,
                    })
                    .await?;
                if (speed - 1.0).abs() > 1e-9 {
                    let (r2, o2) = (cut_out.clone(), base_request.output.clone());
                    let fps = timeline.fps;
                    tokio::task::spawn_blocking(move || retime_sync(&r2, &o2, speed, fps)).await
                        .map_err(|e| VideoError::EngineUnavailable(format!("retime task failed: {e}")))??;
                    let _ = std::fs::remove_file(&cut_out);
                    cut.duration_s = probe_sync(&base_request.output)?.duration_s;
                }
                if let Some(cb) = &base_request.progress {
                    cb(RenderProgress {
                        step: "verify".to_string(),
                        fraction: Some(1.0),
                    });
                }
                let _ = engine
                    .verify(&base_request.output, Some(cut.duration_s), 0.05)
                    .await?;
                Ok(RenderResult {
                    output: base_request.output.clone(),
                    duration_s: cut.duration_s,
                })
            }
            // A lone gap (or a lone transition, already refused
            // above): the multi-clip path refuses < 2 segments.
            _ => Err(VideoError::Unsupported(
                "multi-clip render needs at least 2 segments".to_string(),
            )),
        }
    } else {
        // Multi-clip path: cut each clip to a temp segment, generate a
        // black+silent segment per gap, crossfade where the timeline
        // says so, then concat (or xfade) all segments.
        // Temp dir is unique per render (pid + nanos) and removed after.
        let first_clip = items.iter().find_map(|i| match i {
            TimelineItem::Clip(c) => Some(c.clone()),
            _ => None,
        });
        let (width, height) = match &first_clip {
            Some(c) => {
                let probe = engine
                    .inspect(&MediaInput {
                        path: c.source.clone(),
                    })
                    .await?;
                (probe.width.unwrap_or(1280), probe.height.unwrap_or(720))
            }
            None => (1280, 720),
        };
        let fps = timeline.fps;
        let tmp = std::env::temp_dir().join(format!(
            "ali-studio-render-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&tmp)?;
        let r = engine
            .render_multiclip_segments(&items, &tmp, width, height, fps, &base_request)
            .await;
        let _ = std::fs::remove_dir_all(&tmp);
        r
    };
    let base_result = match base_result {
        Ok(r) => r,
        Err(e) => {
            if let Some(d) = &mix_tmp {
                let _ = std::fs::remove_dir_all(d);
            }
            return Err(e);
        }
    };
    engine.finish_render(
        base_result,
        audio_mix,
        pip_plan,
        base_masks,
        clip_fx,
        adjustment,
        mix_tmp,
        &request.output,
    )
    .await
}

impl VideoEngine for FfmpegEngine {
    async fn inspect(&self, input: &MediaInput) -> Result<MediaReport, VideoError> {
        let path = input.path.clone();
        tokio::task::spawn_blocking(move || probe_sync(&path))
            .await
            .map_err(|e| VideoError::EngineUnavailable(format!("inspect task failed: {e}")))?
    }

    async fn analyze(&self, input: &MediaInput) -> Result<AnalysisReport, VideoError> {
        let media = self.inspect(input).await?;
        Ok(AnalysisReport {
            has_video: media.video_codec.is_some(),
            has_audio: media.audio_codec.is_some(),
            media,
        })
    }

    async fn cut(&self, req: CutRequest) -> Result<CutResult, VideoError> {
        tokio::task::spawn_blocking(move || cut_sync(&req))
            .await
            .map_err(|e| VideoError::EngineUnavailable(format!("cut task failed: {e}")))?
    }

    async fn concat(&self, req: ConcatRequest) -> Result<CutResult, VideoError> {
        let inputs = req.inputs.clone();
        let output = req.output.clone();
        tokio::task::spawn_blocking(move || concat_sync(&inputs, &output))
            .await
            .map_err(|e| VideoError::EngineUnavailable(format!("concat task failed: {e}")))?
    }

    async fn verify(
        &self,
        path: &std::path::Path,
        expected_s: Option<f64>,
        tolerance_s: f64,
    ) -> Result<VerifyReport, VideoError> {
        let path = path.to_path_buf();
        tokio::task::spawn_blocking(move || verify_sync(&path, expected_s, tolerance_s))
            .await
            .map_err(|e| VideoError::EngineUnavailable(format!("verify task failed: {e}")))?
    }

    async fn render(&self, request: RenderRequest) -> Result<RenderResult, VideoError> {
        Box::pin(render_depth(self, request, 0, Vec::new())).await
    }
    async fn export_otio(
        &self,
        project: Project,
        output: &std::path::Path,
    ) -> Result<OtioExportResult, VideoError> {
        let output = output.to_path_buf();
        tokio::task::spawn_blocking(move || {
            let clips = project.timeline.clip_count();
            let tracks = project.timeline.tracks.len();
            let duration_s = project.timeline.duration_seconds();
            let json = project.to_otio_json()?;
            // The caller names the output file; its parent may not
            // exist yet (fresh export folder). Create it instead of
            // failing with a bare io NotFound (CI wave-17 root cause).
            if let Some(parent) = output.parent().filter(|p| !p.as_os_str().is_empty()) {
                std::fs::create_dir_all(parent).map_err(|e| {
                    VideoError::Io(std::io::Error::new(
                        e.kind(),
                        format!("export-otio: cannot create output directory {}: {e}", parent.display()),
                    ))
                })?;
            }
            std::fs::write(&output, &json).map_err(|e| {
                VideoError::Io(std::io::Error::new(
                    e.kind(),
                    format!("export-otio: cannot write {}: {e}", output.display()),
                ))
            })?;
            Ok(OtioExportResult {
                output,
                clips,
                tracks,
                duration_s,
            })
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("export-otio task failed: {e}")))?
    }

    async fn scene_detect(
        &self,
        input: &std::path::Path,
    ) -> Result<scene_detect::SceneList, VideoError> {
        let input = input.to_path_buf();
        tokio::task::spawn_blocking(move || {
            let tools = driver_tool_paths();
            if !tools.python.is_file() {
                return Err(VideoError::MissingTool(format!(
                    "scene-detect python not found at {} (set ALI_STUDIO_PYTHON)",
                    tools.python.display()
                )));
            }
            let work = driver_temp_dir("scene-detect")?;
            let result = scene_detect::detect_scenes(
                &input,
                &tools.python,
                scene_detect::Detector::Content,
                &work,
                300,
                None,
            )
            .map_err(|e| e.to_video_error());
            let _ = std::fs::remove_dir_all(&work);
            result
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("scene-detect task failed: {e}")))?
    }

    async fn silence_trim(
        &self,
        input: &std::path::Path,
        output: &std::path::Path,
    ) -> Result<silence_trim::SilenceTrimResult, VideoError> {
        let input = input.to_path_buf();
        let output = output.to_path_buf();
        tokio::task::spawn_blocking(move || {
            let tools = driver_tool_paths();
            for (what, p) in [
                ("python", &tools.python),
                ("auto-editor", &tools.auto_editor),
                ("VAD sidecar", &tools.vad_sidecar),
                ("VAD model", &tools.vad_model),
            ] {
                if !p.is_file() {
                    return Err(VideoError::MissingTool(format!(
                        "silence-trim {what} not found at {}",
                        p.display()
                    )));
                }
            }
            let work = driver_temp_dir("silence-trim")?;
            let opts = silence_trim::SilenceTrimOptions::new(
                tools.python,
                tools.vad_sidecar,
                tools.vad_model,
                tools.auto_editor,
                work.clone(),
            );
            let result =
                silence_trim::trim_silence(&input, &output, &opts, None)
                    .map_err(|e| e.to_video_error());
            let _ = std::fs::remove_dir_all(&work);
            result
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("silence-trim task failed: {e}")))?
    }

    async fn caption(
        &self,
        req: tools::caption::CaptionRequest,
    ) -> Result<tools::caption::CaptionResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            tools::caption::run_caption(&req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("caption task failed: {e}")))?
    }

    async fn overlay(
        &self,
        req: tools::overlay::OverlayRequest,
    ) -> Result<tools::overlay::OverlayResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            tools::overlay::run_overlay(&req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("overlay task failed: {e}")))?
    }

    async fn loudness(
        &self,
        req: tools::loudness::LoudnessRequest,
    ) -> Result<tools::loudness::LoudnessResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            tools::loudness::run_loudness(&req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("loudness task failed: {e}")))?
    }

    async fn export(
        &self,
        req: tools::export::ExportRequest,
    ) -> Result<tools::export::ExportResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            tools::export::run_export(&req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("export task failed: {e}")))?
    }

    async fn shorts(
        &self,
        req: rust_form::shorts::ShortsRequest,
    ) -> Result<rust_form::shorts::ShortsExport, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::shorts::run_shorts(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("shorts task failed: {e}")))?
    }

    async fn transcript_edit(
        &self,
        req: rust_form::transcript_edit::TranscriptEditRequest,
    ) -> Result<rust_form::transcript_edit::TranscriptEditResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::transcript_edit::run_transcript_edit(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| {
            VideoError::EngineUnavailable(format!("transcript-edit task failed: {e}"))
        })?
    }

    async fn talking_head(
        &self,
        req: rust_form::talking_head::TalkingHeadRequest,
    ) -> Result<rust_form::talking_head::ReelRender, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::talking_head::run_talking_head(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| {
            VideoError::EngineUnavailable(format!("talking-head task failed: {e}"))
        })?
    }

    async fn take_one(
        &self,
        req: rust_form::take_one::TakeOneRequest,
    ) -> Result<rust_form::take_one::TakeOneResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::take_one::run_take_one(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("take-one task failed: {e}")))?
    }

    async fn herk_edit(
        &self,
        req: rust_form::herk_edit::HerkEditRequest,
    ) -> Result<rust_form::herk_edit::HerkEditResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::herk_edit::run_herk_edit(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("herk-edit task failed: {e}")))?
    }

    async fn motion_skills(
        &self,
        req: rust_form::motion_skills::MotionSkillsRequest,
    ) -> Result<rust_form::motion_skills::MotionSkillsResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::motion_skills::run_motion_skills(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| {
            VideoError::EngineUnavailable(format!("motion-skills task failed: {e}"))
        })?
    }

    async fn promo_film(
        &self,
        req: rust_form::promo_film::PromoFilmRequest,
    ) -> Result<rust_form::promo_film::PromoFilmResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::promo_film::run_promo_film(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("promo-film task failed: {e}")))?
    }

    async fn resolve_adapter(
        &self,
        call: rust_form::resolve_adapter::ResolveCall,
    ) -> Result<rust_form::resolve_adapter::Dispatch, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::resolve_adapter::dispatch(&call).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| {
            VideoError::EngineUnavailable(format!("resolve-adapter task failed: {e}"))
        })?
    }

    async fn uncut_edit(
        &self,
        req: rust_form::uncut::UncutRequest,
    ) -> Result<rust_form::uncut::UncutResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::uncut::run_uncut_edit(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("uncut-edit task failed: {e}")))?
    }

    async fn declarative_edit(
        &self,
        req: rust_form::declarative_edit::DeclarativeEditRequest,
    ) -> Result<rust_form::declarative_edit::DeclarativeEditResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::declarative_edit::run_declarative_edit(req)
                .map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| {
            VideoError::EngineUnavailable(format!("declarative-edit task failed: {e}"))
        })?
    }

    async fn motion_plan(
        &self,
        req: rust_form::motion_design::MotionPlanRequest,
    ) -> Result<rust_form::motion_design::MotionPlanResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::motion_design::run_motion_plan(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("motion-plan task failed: {e}")))?
    }

    async fn yap_studio(
        &self,
        req: rust_form::yap::YapRequest,
    ) -> Result<rust_form::yap::YapResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::yap::run_yap(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("yap-studio task failed: {e}")))?
    }

    async fn transcribe_cpp(
        &self,
        req: rust_form::whisper_cpp::TranscribeCppRequest,
    ) -> Result<rust_form::whisper_cpp::TranscribeCppResult, VideoError> {
        let timeout_secs = req.opts.timeout_secs;
        let timeout = if timeout_secs == 0 { 600 } else { timeout_secs };
        let handle = tokio::task::spawn_blocking(move || {
            rust_form::whisper_cpp::run_transcribe_cpp(req).map_err(|e| e.to_video_error())
        });
        match tokio::time::timeout(std::time::Duration::from_secs(timeout), handle).await {
            Ok(joined) => joined.map_err(|e| {
                VideoError::EngineUnavailable(format!("transcribe-cpp task failed: {e}"))
            })?,
            Err(_) => Err(VideoError::Timeout(format!(
                "transcribe-cpp exceeded timeout_seconds={timeout}"
            ))),
        }
    }

    async fn vawe_render(
        &self,
        req: rust_form::vawe::VaweRequest,
    ) -> Result<rust_form::vawe::RenderReport, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::vawe::run_vawe_render(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("vawe-render task failed: {e}")))?
    }

    async fn frame_motion(
        &self,
        req: rust_form::frame_motion::FrameMotionRequest,
    ) -> Result<rust_form::frame_motion::FrameMotionResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::frame_motion::run_frame_motion(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("frame-motion task failed: {e}")))?
    }

    async fn remotion_render(
        &self,
        req: rust_form::remotion::RemotionRequest,
    ) -> Result<rust_form::remotion::RemotionResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::remotion::run_remotion_render(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| {
            VideoError::EngineUnavailable(format!("remotion-render task failed: {e}"))
        })?
    }

    async fn thumbnail(
        &self,
        req: rust_form::thumbforge::ThumbnailRequest,
    ) -> Result<rust_form::thumbforge::ThumbnailResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::thumbforge::run_thumbnail(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("thumbnail task failed: {e}")))?
    }

    async fn explainer_canvas(
        &self,
        req: rust_form::motion_canvas::ExplainerCanvasRequest,
    ) -> Result<rust_form::motion_canvas::ExplainerCanvasResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::motion_canvas::run_explainer_canvas(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("explainer-canvas task failed: {e}")))?
    }

    async fn vedit_edit(
        &self,
        req: rust_form::vedit::VeditRequest,
    ) -> Result<rust_form::vedit::VeditResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::vedit::run_vedit_edit(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("vedit-edit task failed: {e}")))?
    }

    async fn ripclips(
        &self,
        req: rust_form::ripclips::RipClipsRequest,
    ) -> Result<rust_form::ripclips::RipClipsResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::ripclips::run_ripclips(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("ripclips task failed: {e}")))?
    }

    async fn explainroo(
        &self,
        req: rust_form::explainroo::ExplainrooRequest,
    ) -> Result<rust_form::explainroo::ExplainrooResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::explainroo::run_explainroo(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("explainroo task failed: {e}")))?
    }

    async fn makemyclip(
        &self,
        req: rust_form::makemyclip::MakeMyClipRequest,
    ) -> Result<rust_form::makemyclip::MakeMyClipResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::makemyclip::run_makemyclip(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("makemyclip task failed: {e}")))?
    }

    async fn rank_clips(
        &self,
        req: rust_form::autoclip::RankClipsRequest,
    ) -> Result<rust_form::autoclip::RankClipsResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::autoclip::run_rank_clips(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("rank-clips task failed: {e}")))?
    }

    async fn html_anim(
        &self,
        req: rust_form::html_animation::HtmlAnimRequest,
    ) -> Result<rust_form::html_animation::HtmlAnimResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::html_animation::run_html_anim(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("html-anim task failed: {e}")))?
    }

    async fn transcribe_fast(
        &self,
        req: rust_form::faster_whisper::TranscribeFastRequest,
    ) -> Result<rust_form::faster_whisper::TranscribeFastResult, VideoError> {
        let timeout_secs = req.timeout_secs;
        let timeout = if timeout_secs == 0 { 600 } else { timeout_secs };
        let handle = tokio::task::spawn_blocking(move || {
            rust_form::faster_whisper::run_transcribe_fast(req).map_err(|e| e.to_video_error())
        });
        match tokio::time::timeout(std::time::Duration::from_secs(timeout), handle).await {
            Ok(joined) => joined.map_err(|e| {
                VideoError::EngineUnavailable(format!("transcribe-fast task failed: {e}"))
            })?,
            Err(_) => Err(VideoError::Timeout(format!(
                "transcribe-fast exceeded timeout_seconds={timeout}"
            ))),
        }
    }

    async fn montage(
        &self,
        req: rust_form::openmontage::MontageRequest,
    ) -> Result<rust_form::openmontage::MontageResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::openmontage::run_montage(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("montage task failed: {e}")))?
    }

    async fn openmotion(
        &self,
        req: rust_form::openmotion::OpenMotionRequest,
    ) -> Result<rust_form::openmotion::OpenMotionResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::openmotion::run_openmotion(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("openmotion task failed: {e}")))?
    }

    async fn chatcut(
        &self,
        req: rust_form::openchatcut::OpenChatCutRequest,
    ) -> Result<rust_form::openchatcut::OpenChatCutResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::openchatcut::run_openchatcut(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("chatcut task failed: {e}")))?
    }

    async fn motlab(
        &self,
        req: rust_form::motlab::MotlabRequest,
    ) -> Result<rust_form::motlab::MotlabResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::motlab::run_motlab(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("motlab task failed: {e}")))?
    }

    async fn hypit_clone(
        &self,
        req: rust_form::hypit::HypitRequest,
    ) -> Result<rust_form::hypit::HypitResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::hypit::run_hypit_clone(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("hypit-clone task failed: {e}")))?
    }

    async fn baocut(
        &self,
        req: rust_form::baocut::BaoCutRequest,
    ) -> Result<rust_form::baocut::BaoCutResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::baocut::run_baocut(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("baocut task failed: {e}")))?
    }

    async fn kinetograph(
        &self,
        req: rust_form::kinetograph::KinetographRequest,
    ) -> Result<rust_form::kinetograph::KinetographResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::kinetograph::run_kinetograph(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("kinetograph task failed: {e}")))?
    }

    async fn storyline(
        &self,
        req: rust_form::firered::StorylineRequest,
    ) -> Result<rust_form::firered::StorylineResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::firered::run_storyline(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("storyline task failed: {e}")))?
    }

    async fn pireel(
        &self,
        req: rust_form::pireel::PireelRequest,
    ) -> Result<rust_form::pireel::PireelResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::pireel::run_pireel(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("pireel task failed: {e}")))?
    }

    async fn gsap_timeline(
        &self,
        req: rust_form::gsap::GsapTimelineRequest,
    ) -> Result<rust_form::gsap::GsapTimelineResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::gsap::run_gsap_timeline(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("gsap-timeline task failed: {e}")))?
    }

    async fn opentake(
        &self,
        req: rust_form::opentake::OpenTakeRequest,
    ) -> Result<rust_form::opentake::OpenTakeResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::opentake::run_opentake(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("opentake task failed: {e}")))?
    }

    async fn lossless_cut(
        &self,
        req: rust_form::lossless_cut::LosslessCutRequest,
    ) -> Result<rust_form::lossless_cut::LosslessCutResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::lossless_cut::run_lossless_cut(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("lossless-cut task failed: {e}")))?
    }

    async fn oxframe(
        &self,
        req: rust_form::oxframe::OxframeRequest,
    ) -> Result<rust_form::oxframe::OxframeResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::oxframe::run_oxframe(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("oxframe task failed: {e}")))?
    }

    async fn concat_project(
        &self,
        req: rust_form::concat::ConcatProjectRequest,
    ) -> Result<rust_form::concat::ConcatProjectResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::concat::run_concat_project(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("concat-project task failed: {e}")))?
    }

    async fn picasso_suite(
        &self,
        req: rust_form::picasso::PicassoSuiteRequest,
    ) -> Result<rust_form::picasso::PicassoSuiteResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::picasso::run_picasso_suite(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("picasso-suite task failed: {e}")))?
    }

    async fn autosubs(
        &self,
        req: rust_form::autosubs::AutoSubsRequest,
    ) -> Result<rust_form::autosubs::AutoSubsResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::autosubs::run_autosubs(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("autosubs task failed: {e}")))?
    }

    async fn lottie_author(
        &self,
        req: rust_form::lottie_author::LottieAuthorRequest,
    ) -> Result<rust_form::lottie_author::LottieAuthorResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::lottie_author::run_lottie_author(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("lottie-author task failed: {e}")))?
    }

    async fn stickman(
        &self,
        req: rust_form::stickman::StickmanRequest,
    ) -> Result<rust_form::stickman::StickmanResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::stickman::run_stickman(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("stickman task failed: {e}")))?
    }

    async fn musetalk(
        &self,
        req: rust_form::musetalk::MuseTalkRequest,
    ) -> Result<rust_form::musetalk::MuseTalkResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::musetalk::run_musetalk(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("musetalk task failed: {e}")))?
    }

    async fn eyes_index(
        &self,
        req: rust_form::eyes::EyesIndexRequest,
    ) -> Result<rust_form::eyes::EyesIndexResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::eyes::run_eyes_index(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("eyes-index task failed: {e}")))?
    }

    async fn whisperx(
        &self,
        req: rust_form::whisperx::WhisperXRequest,
    ) -> Result<rust_form::whisperx::WhisperXResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::whisperx::run_whisperx(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("whisperx task failed: {e}")))?
    }

    async fn hyperframes(
        &self,
        req: rust_form::hyperframes::HyperframesRequest,
    ) -> Result<rust_form::hyperframes::HyperframesResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::hyperframes::run_hyperframes(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("hyperframes task failed: {e}")))?
    }

    async fn shotcut(
        &self,
        req: rust_form::shotcut::ShotcutRequest,
    ) -> Result<rust_form::shotcut::ShotcutResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::shotcut::run_shotcut(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("shotcut task failed: {e}")))?
    }

    async fn kdenlive(
        &self,
        req: rust_form::kdenlive::KdenliveRequest,
    ) -> Result<rust_form::kdenlive::KdenliveResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::kdenlive::run_kdenlive(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("kdenlive task failed: {e}")))?
    }

    async fn motion(
        &self,
        req: rust_form::motion::MotionRequest,
    ) -> Result<rust_form::motion::MotionResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::motion::run_motion(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("motion task failed: {e}")))?
    }

    async fn lottie_render(
        &self,
        req: rust_form::lottie_player::LottiePlayerRequest,
    ) -> Result<rust_form::lottie_player::LottiePlayerResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::lottie_player::run_lottie_player(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("lottie-render task failed: {e}")))?
    }

    async fn threejs(
        &self,
        req: rust_form::threejs::ThreeJsRequest,
    ) -> Result<rust_form::threejs::ThreeJsResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::threejs::run_threejs(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("threejs task failed: {e}")))?
    }

    async fn olive(
        &self,
        req: rust_form::olive::OliveRequest,
    ) -> Result<rust_form::olive::OliveResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::olive::run_olive(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("olive task failed: {e}")))?
    }

    async fn natron(
        &self,
        req: rust_form::natron::NatronRequest,
    ) -> Result<rust_form::natron::NatronResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::natron::run_natron(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("natron task failed: {e}")))?
    }

    async fn blender_vse(
        &self,
        req: rust_form::blender_vse::BlenderVseRequest,
    ) -> Result<rust_form::blender_vse::BlenderVseResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::blender_vse::run_blender_vse(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("blender_vse task failed: {e}")))?
    }

    async fn obs(
        &self,
        req: rust_form::obs::ObsRequest,
    ) -> Result<rust_form::obs::ObsResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::obs::run_obs(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("obs task failed: {e}")))?
    }

    async fn openshot(
        &self,
        req: rust_form::openshot::OpenShotRequest,
    ) -> Result<rust_form::openshot::OpenShotResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::openshot::run_openshot(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("openshot task failed: {e}")))?
    }

    async fn flowblade(
        &self,
        req: rust_form::flowblade::FlowbladeRequest,
    ) -> Result<rust_form::flowblade::FlowbladeResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::flowblade::run_flowblade(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("flowblade task failed: {e}")))?
    }

    async fn pitivi(
        &self,
        req: rust_form::pitivi::PitiviRequest,
    ) -> Result<rust_form::pitivi::PitiviResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::pitivi::run_pitivi(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("pitivi task failed: {e}")))?
    }

    async fn manim(
        &self,
        req: rust_form::manim::ManimRequest,
    ) -> Result<rust_form::manim::ManimResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::manim::run_manim(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("manim task failed: {e}")))?
    }

    async fn animejs(
        &self,
        req: rust_form::animejs::AnimejsRequest,
    ) -> Result<rust_form::animejs::AnimejsResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::animejs::run_animejs(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("animejs task failed: {e}")))?
    }

    async fn rive(
        &self,
        req: rust_form::rive::RiveRequest,
    ) -> Result<rust_form::rive::RiveResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::rive::run_rive(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("rive task failed: {e}")))?
    }

    async fn kokoro_tts(
        &self,
        req: rust_form::kokoro::KokoroRequest,
    ) -> Result<rust_form::kokoro::KokoroResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::kokoro::run_kokoro(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("kokoro-tts task failed: {e}")))?
    }

    async fn openvideogen(
        &self,
        req: rust_form::openvideogen::OpenVideoGenRequest,
    ) -> Result<rust_form::openvideogen::OpenVideoGenResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::openvideogen::run_openvideogen(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("openvideogen task failed: {e}")))?
    }

    async fn diffusion_editor(
        &self,
        req: rust_form::diffusion_editor::DiffusionEditorRequest,
    ) -> Result<rust_form::diffusion_editor::DiffusionEditorResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::diffusion_editor::run_diffusion_editor(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("diffusion-editor task failed: {e}")))?
    }

    async fn opencut(
        &self,
        req: rust_form::opencut::OpenCutRequest,
    ) -> Result<rust_form::opencut::OpenCutResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::opencut::run_opencut(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("opencut task failed: {e}")))?
    }

    async fn vsdc(
        &self,
        req: rust_form::vsdc::VsdcRequest,
    ) -> Result<rust_form::vsdc::VsdcResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::vsdc::run_vsdc(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("vsdc task failed: {e}")))?
    }

    async fn davinci_resolve(
        &self,
        req: rust_form::davinci_resolve::DavinciResolveRequest,
    ) -> Result<rust_form::davinci_resolve::DavinciResolveResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::davinci_resolve::run_davinci_resolve(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("davinci-resolve task failed: {e}")))?
    }

    async fn avid(
        &self,
        req: rust_form::avid::AvidRequest,
    ) -> Result<rust_form::avid::AvidResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::avid::run_avid(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("avid task failed: {e}")))?
    }

    async fn grease_pencil(
        &self,
        req: rust_form::grease_pencil::GreasePencilRequest,
    ) -> Result<rust_form::grease_pencil::GreasePencilResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::grease_pencil::run_grease_pencil(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("grease-pencil task failed: {e}")))?
    }

    async fn krita_animation(
        &self,
        req: rust_form::krita_animation::KritaAnimationRequest,
    ) -> Result<rust_form::krita_animation::KritaAnimationResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::krita_animation::run_krita_animation(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("krita-animation task failed: {e}")))?
    }

    async fn opentoonz(
        &self,
        req: rust_form::opentoonz::OpenToonzRequest,
    ) -> Result<rust_form::opentoonz::OpenToonzResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::opentoonz::run_opentoonz(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("opentoonz task failed: {e}")))?
    }

    async fn synfig(
        &self,
        req: rust_form::synfig::SynfigRequest,
    ) -> Result<rust_form::synfig::SynfigResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::synfig::run_synfig(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("synfig task failed: {e}")))?
    }

    async fn pencil2d(
        &self,
        req: rust_form::pencil2d::Pencil2dRequest,
    ) -> Result<rust_form::pencil2d::Pencil2dResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::pencil2d::run_pencil2d(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("pencil2d task failed: {e}")))?
    }

    async fn tupitube(
        &self,
        req: rust_form::tupitube::TupiTubeRequest,
    ) -> Result<rust_form::tupitube::TupiTubeResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::tupitube::run_tupitube(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("tupitube task failed: {e}")))?
    }

    async fn wick(
        &self,
        req: rust_form::wick::WickRequest,
    ) -> Result<rust_form::wick::WickResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::wick::run_wick(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("wick task failed: {e}")))?
    }

    async fn enve(
        &self,
        req: rust_form::enve::EnveRequest,
    ) -> Result<rust_form::enve::EnveResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::enve::run_enve(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("enve task failed: {e}")))?
    }

    async fn glaxnimate(
        &self,
        req: rust_form::glaxnimate::GlaxnimateRequest,
    ) -> Result<rust_form::glaxnimate::GlaxnimateResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::glaxnimate::run_glaxnimate(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("glaxnimate task failed: {e}")))?
    }

    async fn tahoma2d(
        &self,
        req: rust_form::tahoma2d::Tahoma2dRequest,
    ) -> Result<rust_form::tahoma2d::Tahoma2dResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::tahoma2d::run_tahoma2d(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("tahoma2d task failed: {e}")))?
    }

    async fn aseprite(
        &self,
        req: rust_form::aseprite::AsepriteRequest,
    ) -> Result<rust_form::aseprite::AsepriteResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::aseprite::run_aseprite(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("aseprite task failed: {e}")))?
    }

    async fn piskel(
        &self,
        req: rust_form::piskel::PiskelRequest,
    ) -> Result<rust_form::piskel::PiskelResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::piskel::run_piskel(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("piskel task failed: {e}")))?
    }

    async fn libresprite(
        &self,
        req: rust_form::libresprite::LibreSpriteRequest,
    ) -> Result<rust_form::libresprite::LibreSpriteResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::libresprite::run_libresprite(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("libresprite task failed: {e}")))?
    }

    async fn pipeline(
        &self,
        req: rust_form::pipeline::PipelineRequest,
    ) -> Result<rust_form::pipeline::PipelineResult, VideoError> {
        tokio::task::spawn_blocking(move || {
            rust_form::pipeline::run_pipeline(req).map_err(|e| e.to_video_error())
        })
        .await
        .map_err(|e| VideoError::EngineUnavailable(format!("pipeline task failed: {e}")))?
    }

    async fn transcribe(&self, _req: TranscribeRequest) -> Result<Transcript, VideoError> {
        // No transcription engine is installed in this VM and no model
        // weights were downloaded (Agent C). Never invent a transcript.
        Err(VideoError::Unsupported(
            "transcribe: no local engine installed (Whisper/WhisperX missing, no model weights downloaded). Install WhisperX and download weights with owner approval first.".to_string(),
        ))
    }

    fn capabilities(&self) -> CapabilityReport {
        capabilities_sync()
    }
}

/// Validate the Transition items of one (already disabled-clip
/// filtered) video track for rendering (Agent Y).
///
/// Only `cross_dissolve` is rendered (xfade `fade` + acrossfade).
/// A transition must have a positive duration (in_offset +
/// out_offset), sit between two segments (never first, last, or
/// next to another transition), and be strictly shorter than both
/// neighbours — xfade/acrossfade need the dissolve to fit inside
/// each neighbour. Durations are checked against the timeline
/// values; the renderer re-checks against the probed segment files.

pub fn atempo_chain(speed: f64) -> String {
    // Factors capped [0.5,2.0]: atempo=100 emits zero frames (lane B2).
    let mut rest=speed; let mut parts=Vec::new();
    while rest>2.0 { parts.push("atempo=2.0".to_string()); rest/=2.0; }
    while rest<0.5 { parts.push("atempo=0.5".to_string()); rest/=0.5; }
    parts.push(format!("atempo={rest:.6}"));
    parts.join(",")
}
pub fn validate_speed(speed:f64)->Result<(),VideoError>{
    if !speed.is_finite() || !(0.1..=10.0).contains(&speed) {
        return Err(VideoError::Unsupported(format!("clip speed {speed} outside proven range 0.1..=10.0")));
    } Ok(())
}
/// Retime a cut segment by speed (setpts + atempo chain + atrim,
/// lane B2 exact durations). No-op copy avoided by caller.
fn retime_sync(input:&PathBuf,output:&PathBuf,speed:f64,fps:i32)->Result<(),VideoError>{
    validate_speed(speed)?;
    let rep=probe_sync(input)?;
    let dur=rep.duration_s/speed;
    let mut graph=format!("[0:v]setpts=(PTS-STARTPTS)/{speed:.6},fps={fps},format=yuv420p[v]");
    let mut args:Vec<String>=vec!["-y".into(),"-i".into(),input.to_string_lossy().into_owned()];
    if rep.audio_codec.is_some() {
        graph.push_str(&format!(";[0:a]aresample=44100,{},atrim=0:{dur:.6},asetpts=PTS-STARTPTS[a]",atempo_chain(speed)));
    }
    args.extend(["-filter_complex".into(),graph,"-map".into(),"[v]".into()]);
    if rep.audio_codec.is_some() { args.extend(["-map".into(),"[a]".into(),"-c:a".into(),"aac".into()]); }
    args.extend(["-c:v".into(),"libx264".into(),"-pix_fmt".into(),"yuv420p".into(),output.to_string_lossy().into_owned()]);
    let (code,_o,err)=run_capture("ffmpeg",&args)?;
    if code!=0 { return Err(VideoError::RenderFailed(format!("ffmpeg retime exit {code}: {err}"))); }
    Ok(())
}

pub fn xfade_name(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "cross_dissolve" | "fade" => "fade",
        "wipe" | "wipe_left" => "wipeleft",
        "wipe_right" => "wiperight",
        "wipe_up" => "wipeup",
        "wipe_down" => "wipedown",
        "slide" | "slide_left" => "slideleft",
        "slide_right" => "slideright",
        "slide_up" => "slideup",
        "slide_down" => "slidedown",
        "fade_black" => "fadeblack",
        "dissolve" => "dissolve",
        _ => return None,
    })
}
fn validate_transitions(items: &[TimelineItem], _fps: i32) -> Result<(), VideoError> {
    let mut prev_was_transition = false;
    for (i, item) in items.iter().enumerate() {
        match item {
            TimelineItem::Transition(t) => {
                if xfade_name(&t.kind).is_none() {
                    return Err(VideoError::Unsupported(format!(
                        "render transition kind {:?} unsupported (cross_dissolve/wipe/slide/fade_black/dissolve render via xfade)",
                        t.kind
                    )));
                }
                let dur_s = t.in_offset.seconds() + t.out_offset.seconds();
                if dur_s <= 0.0 {
                    return Err(VideoError::InvalidInput(
                        "transition has zero duration (in_offset + out_offset == 0); a crossfade needs a duration, e.g. in_offset 0.25s + out_offset 0.25s".to_string(),
                    ));
                }
                if i == 0 {
                    return Err(VideoError::InvalidInput(
                        "transition at the start of the track has no preceding clip".to_string(),
                    ));
                }
                if i + 1 >= items.len() {
                    return Err(VideoError::InvalidInput(
                        "transition at the end of the track has no following clip".to_string(),
                    ));
                }
                if prev_was_transition {
                    return Err(VideoError::InvalidInput(
                        "two transitions in a row are not supported (a transition needs a clip on each side)".to_string(),
                    ));
                }
                let prev_dur = neighbour_duration(&items[i - 1]);
                let next_dur = neighbour_duration(&items[i + 1]);
                if let (Some(p), Some(n)) = (prev_dur, next_dur) {
                    if dur_s >= p || dur_s >= n {
                        return Err(VideoError::InvalidInput(format!(
                            "transition duration {dur_s:.3}s must be shorter than both neighbours ({p:.3}s and {n:.3}s)",
                        )));
                    }
                }
                prev_was_transition = true;
            }
            _ => {
                prev_was_transition = false;
            }
        }
    }
    Ok(())
}

fn neighbour_duration(item: &TimelineItem) -> Option<f64> {
    match item {
        TimelineItem::Clip(c) => Some(c.effective_seconds()),
        TimelineItem::Gap { duration } => Some(duration.seconds()),
        TimelineItem::Transition(_) => None,
    }
}

/// One audio-track clip to mix under the video audio (Agent Y).
/// `position_s` is the clip's derived start on the timeline
/// (cumulative sum of preceding audio-track items); `volume` comes
/// from the clip's metadata key `"volume"` (0.0..=1.0, default 0.5
/// — a music bed under dialogue, not a second full-volume track).
#[derive(Debug, Clone)]
pub struct AudioMixItem {
    pub source: PathBuf,
    pub start_s: f64,
    pub duration_s: f64,
    pub position_s: f64,
    pub volume: f64,
    pub speed: f64,
    /// Track mixer (mixer round): gain dB + stereo pan, applied
    /// per item before amix so track balance is preserved through
    /// loudnorm.
    pub track_volume_db: f64,
    pub track_pan: f64,
    /// Clip volume/volume_keyframes filters (clip-relative time,
    /// applied after asetpts, before adelay).
    pub volume_filters: Vec<String>,
}

/// Everything the final audio pass needs: audio-track items plus
/// the base (video track) mixer + clip volume effects.
#[derive(Debug, Clone, Default)]
pub struct AudioMixPlan {
    pub items: Vec<AudioMixItem>,
    pub base_volume_db: f64,
    pub base_pan: f64,
    pub base_volume_filters: Vec<String>,
}

impl AudioMixPlan {
    fn is_noop(&self) -> bool {
        self.items.is_empty()
            && self.base_volume_db == 0.0
            && self.base_pan == 0.0
            && self.base_volume_filters.is_empty()
    }
}

/// Build the mix plan for one audio track: enabled clips only
/// (disabled clips are removed, like on the video track), each
/// trimmed to its `source_range` and placed at its derived timeline
/// position. Gaps advance the position (silence). Transitions on
/// an audio track and clip speed != 1.0 are refused.
fn audio_mix_plan(track: &Track, fps: i32) -> Result<Vec<AudioMixItem>, VideoError> {
    validate_mixer(
        track.volume_db,
        track.pan,
        &format!("audio track {:?}", track.name),
    )?;
    let mut items: Vec<AudioMixItem> = Vec::new();
    let mut position_frames: i64 = 0;
    for item in &track.items {
        match item {
            TimelineItem::Clip(c) => {
                if !c.enabled {
                    continue;
                }
                validate_speed(c.speed)?;
                let volume = match c.metadata.get("volume") {
                    Some(v) => v.as_f64().ok_or_else(|| {
                        VideoError::InvalidInput(format!(
                            "audio clip {:?}: metadata \"volume\" must be a number 0.0..=1.0",
                            c.name
                        ))
                    })?,
                    None => 0.5,
                };
                if !(0.0..=1.0).contains(&volume) {
                    return Err(VideoError::InvalidInput(format!(
                        "audio clip {:?}: metadata \"volume\" {volume} out of range 0.0..=1.0",
                        c.name
                    )));
                }
                let effects = timeline_pro::clip_real_effects(c)?;
                let volume_filters = if effects.is_empty() {
                    Vec::new()
                } else {
                    timeline_pro::volume_effect_filters(
                        &c.name,
                        &effects,
                        0.0,
                        c.effective_seconds(),
                        false,
                    )?
                };
                items.push(AudioMixItem {
                    source: c.source.clone(),
                    start_s: c.source_range.seconds_start(),
                    duration_s: c.effective_seconds(),
                    position_s: position_frames as f64 / fps as f64,
                    volume,
                    speed: c.speed,
                    track_volume_db: track.volume_db,
                    track_pan: track.pan,
                    volume_filters,
                });
                position_frames += c.duration_frames();
            }
            TimelineItem::Gap { duration } => {
                position_frames += duration.value;
            }
            TimelineItem::Transition(t) => {
                return Err(VideoError::Unsupported(format!(
                    "audio track transition {:?} is not supported (transitions render on the video track only)",
                    t.kind
                )));
            }
        }
    }
    Ok(items)
}

/// Mix the audio-track clips under the base render's audio
/// (Agent Y, sync — runs on a blocking thread).
///
/// One ffmpeg pass: base video + each music clip (input-seeked to
/// its `source_range`), music delayed to its timeline position
/// (`adelay`), everything normalised to stereo 44.1 kHz, mixed with
/// `amix` (`duration=first` so the mix ends with the video), then a
/// single-pass `loudnorm` to -14 LUFS / -1 dBTP / LRA 11. Video is
/// stream-copied; audio is re-encoded AAC. Output is cut to
/// `total_s` (the base duration) so a longer music bed never
/// extends the video. A music source with no audio stream is
/// refused `Unsupported` — silence is never substituted silently.
/// If the base has no audio stream, the mix is just the music
/// (still loudnormed); if there is only one audio input in total,
/// `amix` is skipped.

#[derive(Debug, Clone)]
pub struct PipItem { pub source: PathBuf, pub start_s: f64, pub duration_s: f64,
    pub position_s: f64, pub speed: f64, pub is_image: bool,
    pub x: Option<i64>, pub y: Option<i64>, pub w: Option<i64>, pub h: Option<i64>,
    pub mask: Option<ClipMask> }
fn pip_plan(track:&Track,fps:i32)->Result<Vec<PipItem>,VideoError>{
    let mut items=Vec::new(); let mut pos: i64=0;
    for item in &track.items { match item {
        TimelineItem::Clip(c)=>{ if !c.enabled {continue;} validate_speed(c.speed)?;
            let ext=c.source.extension().map(|e|e.to_string_lossy().to_lowercase()).unwrap_or_default();
            let is_image=matches!(ext.as_str(),"png"|"jpg"|"jpeg"|"webp"|"bmp");
            let m=|k:&str| c.metadata.get(k).and_then(|v|v.as_i64());
            items.push(PipItem{source:c.source.clone(),start_s:c.source_range.seconds_start(),
                duration_s:c.effective_seconds(),position_s:pos as f64/fps as f64,speed:c.speed,
                is_image,x:m("pip_x"),y:m("pip_y"),w:m("pip_w"),h:m("pip_h"),mask:c.mask});
            pos+=c.duration_frames(); }
        TimelineItem::Gap{duration}=>{pos+=duration.value;}
        TimelineItem::Transition(t)=>return Err(VideoError::Unsupported(format!("PiP track transition {:?} unsupported",t.kind))),
    }}
    Ok(items)
}
fn apply_pip_sync(base:&PathBuf,items:&[PipItem],output:&PathBuf,total_s:f64)->Result<(),VideoError>{
    let brep=probe_sync(base)?;
    let bw=brep.width.unwrap_or(1280) as i64; let bh=brep.height.unwrap_or(720) as i64;
    let mut args:Vec<String>=vec!["-y".into(),"-i".into(),base.to_string_lossy().into_owned()];
    for it in items {
        if !it.source.exists() { return Err(VideoError::InputNotFound(it.source.clone())); }
        if it.is_image { args.extend(["-loop".into(),"1".into(),"-t".into(),format!("{:.6}",it.duration_s),"-i".into(),it.source.to_string_lossy().into_owned()]); }
        else { args.extend(["-ss".into(),it.start_s.to_string(),"-t".into(),format!("{:.6}",it.duration_s*it.speed),"-i".into(),it.source.to_string_lossy().into_owned()]); }
    }
    let mut graph=String::new(); let mut cur="0:v".to_string();
    for (n,it) in items.iter().enumerate() {
        let w=it.w.unwrap_or((bw/4)&!1).max(2); let h=it.h.unwrap_or((bh/4)&!1).max(2);
        let fmt=if it.is_image || it.mask.is_some() {"rgba"} else {"yuv420p"};
        let mask_fx=match &it.mask { Some(m)=>{ m.validate("pip")?; format!(",geq=r='r(X\\,Y)':g='g(X\\,Y)':b='b(X\\,Y)':a='255*({})'",m.factor_expr()) }, None=>String::new() };
        graph.push_str(&format!("[{}:v]scale={w}:{h},format={fmt}{mask_fx},setpts=(PTS-STARTPTS)/{:.6}+{:.6}/TB[p{n}];",n+1,it.speed,it.position_s));
        let x=it.x.map(|v|v.to_string()).unwrap_or_else(||"W-w-10".into());
        let y=it.y.map(|v|v.to_string()).unwrap_or_else(||"H-h-10".into());
        graph.push_str(&format!("[{cur}][p{n}]overlay=x={x}:y={y}:eof_action=pass:enable='between(t,{:.6},{:.6})'[o{n}];",it.position_s,it.position_s+it.duration_s));
        cur=format!("o{n}");
    }
    graph.pop();
    args.extend(["-filter_complex".into(),graph,"-map".into(),format!("[{cur}]")]);
    if brep.audio_codec.is_some() { args.extend(["-map".into(),"0:a".into(),"-c:a".into(),"copy".into()]); }
    args.extend(["-c:v".into(),"libx264".into(),"-pix_fmt".into(),"yuv420p".into(),"-t".into(),format!("{total_s:.3}"),output.to_string_lossy().into_owned()]);
    let (code,_o,err)=run_capture("ffmpeg",&args)?;
    if code!=0 { return Err(VideoError::RenderFailed(format!("ffmpeg pip overlay exit {code}: {err}"))); }
    Ok(())
}

fn mix_audio_sync(
    base: &PathBuf,
    plan: &AudioMixPlan,
    output: &PathBuf,
    total_s: f64,
) -> Result<(), VideoError> {
    let items = &plan.items;
    if !base.exists() {
        return Err(VideoError::InputNotFound(base.clone()));
    }
    let base_rep = probe_sync(base)?;
    let mut args: Vec<String> = vec![
        "-y".into(),
        "-i".into(),
        base.to_string_lossy().into_owned(),
    ];
    for it in items {
        if !it.source.exists() {
            return Err(VideoError::InputNotFound(it.source.clone()));
        }
        let rep = probe_sync(&it.source)?;
        if rep.audio_codec.is_none() {
            return Err(VideoError::Unsupported(format!(
                "audio mix: {} has no audio stream (a music/voiceover file must contain audio)",
                it.source.display()
            )));
        }
        args.extend([
            "-ss".into(),
            it.start_s.to_string(),
            "-t".into(),
            (it.duration_s * it.speed).to_string(),
            "-i".into(),
            it.source.to_string_lossy().into_owned(),
        ]);
    }
    let mut graph = String::new();
    let mut mixed_inputs: Vec<String> = Vec::new();
    if base_rep.audio_codec.is_some() {
        let mut chain = "[0:a]aresample=44100,aformat=channel_layouts=stereo".to_string();
        if let Some(f) = mixer_filter(plan.base_volume_db, plan.base_pan) {
            chain.push(',');
            chain.push_str(&f);
        }
        for f in &plan.base_volume_filters {
            chain.push(',');
            chain.push_str(f);
        }
        chain.push_str("[base];");
        graph.push_str(&chain);
        mixed_inputs.push("base".to_string());
    } else if !plan.base_volume_filters.is_empty()
        || plan.base_volume_db != 0.0
        || plan.base_pan != 0.0
    {
        return Err(VideoError::Unsupported(
            "base track mixer/volume effects set but the base render has no audio stream to apply them to"
                .to_string(),
        ));
    }
    for (n, it) in items.iter().enumerate() {
        let ms = (it.position_s * 1000.0).round() as i64;
        let mixer = mixer_filter(it.track_volume_db, it.track_pan)
            .map(|f| format!(",{f}"))
            .unwrap_or_default();
        let vol_fx = if it.volume_filters.is_empty() {
            String::new()
        } else {
            format!(",{}", it.volume_filters.join(","))
        };
        graph.push_str(&format!(
            "[{}:a]volume={:.3},aresample=44100,aformat=channel_layouts=stereo{mixer},{},atrim=0:{:.6},asetpts=PTS-STARTPTS{vol_fx},adelay={ms}|{ms}:all=1[m{n}];",
            n + 1,
            it.volume,
            atempo_chain(it.speed),
            it.duration_s
        ));
        mixed_inputs.push(format!("m{n}"));
    }
    let mixed = if mixed_inputs.len() == 1 {
        mixed_inputs[0].clone()
    } else {
        let list = mixed_inputs
            .iter()
            .map(|s| format!("[{s}]"))
            .collect::<String>();
        let dur_mode = if base_rep.audio_codec.is_some() {
            "first"
        } else {
            "longest"
        };
        graph.push_str(&format!(
            "{list}amix=inputs={}:duration={dur_mode}:normalize=0[amix];",
            mixed_inputs.len()
        ));
        "amix".to_string()
    };
    // Loudnorm only when audio-track items are mixed in (existing
    // behaviour). A base-only mixer/volume pass must not change
    // overall loudness — the user asked for gain/pan, not -14 LUFS.
    if items.is_empty() {
        graph.push_str(&format!("[{mixed}]aresample=44100[aout]"));
    } else {
        graph.push_str(&format!(
            "[{mixed}]loudnorm=I=-14:TP=-1:LRA=11,aresample=44100[aout]"
        ));
    }
    args.extend([
        "-filter_complex".into(),
        graph,
        "-map".into(),
        "0:v".into(),
        "-map".into(),
        "[aout]".into(),
        "-c:v".into(),
        "copy".into(),
        "-c:a".into(),
        "aac".into(),
        "-t".into(),
        format!("{total_s:.3}"),
        output.to_string_lossy().into_owned(),
    ]);
    let (code, _out, stderr) = run_capture("ffmpeg", &args)?;
    if code != 0 {
        return Err(VideoError::RenderFailed(format!(
            "ffmpeg audio mix exit {code}: {stderr}"
        )));
    }
    Ok(())
}

impl FfmpegEngine {
    /// Finish a render: without an audio mix the base result IS the
    /// result; with one, mix the audio-track clips under the base
    /// audio into the final output, verify the final file (tol 0.15,
    /// the multi-clip tolerance), and remove the mix temp dir either
    /// way. Never returns an unmixed file when a mix was requested.
    async fn finish_render(
        &self,
        base: RenderResult,
        audio_mix: Option<AudioMixPlan>,
        pip: Vec<PipItem>,
        base_masks: Vec<timeline_pro::BaseMaskItem>,
        clip_fx: Vec<timeline_pro::AdjustmentItem>,
        adjustment: Vec<timeline_pro::AdjustmentItem>,
        mix_tmp: Option<PathBuf>,
        final_output: &std::path::Path,
    ) -> Result<RenderResult, VideoError> {
        // Pass order: base masks -> base clip effects -> PiP
        // overlay (masked alpha) -> adjustment layers over the
        // composite -> audio mix. Each pass writes temp unless it
        // is the last one, which writes the final output.
        let total_s = base.duration_s;
        let mut current = base;
        let mut step = 0usize;
        let passes_left = |masks: usize, clip_fx: usize, pip: bool, adj: usize, audio: bool| {
            masks + clip_fx + pip as usize + adj + audio as usize
        };
        let mut remaining = passes_left(
            base_masks.len(),
            clip_fx.len(),
            !pip.is_empty(),
            adjustment.len(),
            audio_mix.is_some(),
        );
        macro_rules! run_pass {
            ($label:expr, $work:expr) => {{
                remaining -= 1;
                step += 1;
                let out = if remaining == 0 {
                    final_output.to_path_buf()
                } else {
                    mix_tmp
                        .as_ref()
                        .map(|d| d.join(format!("pass-{step}.mp4")))
                        .unwrap_or_else(|| final_output.to_path_buf())
                };
                let bp = current.output.clone();
                let po = out.clone();
                let work = $work;
                let r = tokio::task::spawn_blocking(move || work(&bp, &po))
                    .await
                    .map_err(|e| {
                        VideoError::EngineUnavailable(format!("{} task failed: {e}", $label))
                    })?;
                if let Err(e) = r {
                    if let Some(d) = &mix_tmp {
                        let _ = std::fs::remove_dir_all(d);
                    }
                    return Err(e);
                }
                let v = self.verify(&out, Some(total_s), 0.15).await?;
                current = RenderResult {
                    output: out,
                    duration_s: v.duration_s,
                };
            }};
        }
        for item in base_masks {
            run_pass!("mask", move |bp: &PathBuf, po: &PathBuf| {
                timeline_pro::apply_base_mask_sync(bp, &item, po, total_s)
            });
        }
        for item in clip_fx {
            run_pass!("clip effects", move |bp: &PathBuf, po: &PathBuf| {
                timeline_pro::apply_adjustment_sync(bp, &item, po, total_s).map(|_| ())
            });
        }
        if !pip.is_empty() {
            run_pass!("pip", move |bp: &PathBuf, po: &PathBuf| {
                apply_pip_sync(bp, &pip, po, total_s)
            });
        }
        for item in adjustment {
            run_pass!("adjustment", move |bp: &PathBuf, po: &PathBuf| {
                timeline_pro::apply_adjustment_sync(bp, &item, po, total_s).map(|_| ())
            });
        }
        if let Some(plan) = audio_mix {
            run_pass!("audio mix", move |bp: &PathBuf, po: &PathBuf| {
                mix_audio_sync(bp, &plan, po, total_s)
            });
        }
        if let Some(d) = &mix_tmp {
            let _ = std::fs::remove_dir_all(d);
        }
        Ok(RenderResult {
            output: final_output.to_path_buf(),
            duration_s: current.duration_s,
        })
    }

    /// Multi-clip render worker (called with a fresh temp dir owned by

    /// the caller, removed by the caller after this returns).
    async fn render_multiclip_segments(
        &self,
        items: &[TimelineItem],
        tmp: &std::path::Path,
        width: u32,
        height: u32,
        fps: i32,
        request: &RenderRequest,
    ) -> Result<RenderResult, VideoError> {
        let total = items.len();
        let mut segments: Vec<PathBuf> = Vec::new();
        // Probed duration + audio presence per segment, in order.
        // Durations come from the files (not the timeline) so the
        // xfade offsets match what ffmpeg actually encoded.
        let mut seg_info: Vec<(f64, bool)> = Vec::new();
        // Transitions, in order: (index of the segment the dissolve
        // leads INTO, duration in seconds).
        let mut transitions: Vec<(usize, f64, String)> = Vec::new();
        for (i, item) in items.iter().enumerate() {
            if let Some(flag) = &request.cancel {
                if flag.load(Ordering::SeqCst) {
                    return Err(VideoError::Cancelled);
                }
            }
            let seg = tmp.join(format!("seg-{i:03}.mp4"));
            match item {
                TimelineItem::Clip(clip) => {
                    if let Some(cb) = &request.progress {
                        cb(RenderProgress {
                            step: format!(
                                "cut {}/{} {} [{:.3}..{:.3}]",
                                i + 1,
                                total,
                                clip.source.display(),
                                clip.source_range.seconds_start(),
                                clip.source_range.seconds_end()
                            ),
                            fraction: Some(i as f64 / total as f64),
                        });
                    }
                    self.cut(CutRequest {
                        input: clip.source.clone(),
                        start_s: clip.source_range.seconds_start(),
                        end_s: clip.source_range.seconds_end(),
                        output: seg.clone(),
                        accurate: true,
                    })
                    .await?;
                    if (clip.speed - 1.0).abs() > 1e-9 {
                        let raw = tmp.join(format!("seg-{i:03}-raw.mp4"));
                        std::fs::rename(&seg, &raw)?;
                        let (r2, s2, sp) = (raw.clone(), seg.clone(), clip.speed);
                        tokio::task::spawn_blocking(move || retime_sync(&r2, &s2, sp, fps)).await
                            .map_err(|e| VideoError::EngineUnavailable(format!("retime task failed: {e}")))??;
                        let _ = std::fs::remove_file(&raw);
                    }
                    let rep = probe_sync(&seg)?;
                    seg_info.push((rep.duration_s, rep.audio_codec.is_some()));
                    segments.push(seg);
                }
                TimelineItem::Gap { duration } => {
                    if let Some(cb) = &request.progress {
                        cb(RenderProgress {
                            step: format!(
                                "gap {}/{} black+silence {:.3}s",
                                i + 1,
                                total,
                                duration.seconds()
                            ),
                            fraction: Some(i as f64 / total as f64),
                        });
                    }
                    let seg2 = seg.clone();
                    let gap_s = duration.seconds();
                    tokio::task::spawn_blocking(move || {
                        black_segment_sync(gap_s, width, height, fps, &seg2)
                    })
                    .await
                    .map_err(|e| {
                        VideoError::EngineUnavailable(format!("gap task failed: {e}"))
                    })??;
                    let rep = probe_sync(&seg)?;
                    seg_info.push((rep.duration_s, rep.audio_codec.is_some()));
                    segments.push(seg);
                }
                TimelineItem::Transition(t) => {
                    // render() already validated kind, duration and
                    // position; this is the defensive second check in
                    // case the worker is reused.
                    if xfade_name(&t.kind).is_none() {
                        return Err(VideoError::Unsupported(format!(
                            "render does not support transition kind {:?}",
                            t.kind
                        )));
                    }
                    let dur_s = t.in_offset.seconds() + t.out_offset.seconds();
                    if dur_s <= 0.0 {
                        return Err(VideoError::InvalidInput(
                            "transition has zero duration (in_offset + out_offset == 0)".to_string(),
                        ));
                    }
                    if segments.is_empty() {
                        return Err(VideoError::InvalidInput(
                            "transition at the start of the track has no preceding segment".to_string(),
                        ));
                    }
                    if let Some((last_idx, _, _)) = transitions.last() {
                        if *last_idx == segments.len() {
                            return Err(VideoError::InvalidInput(
                                "two transitions in a row are not supported".to_string(),
                            ));
                        }
                    }
                    if let Some(cb) = &request.progress {
                        cb(RenderProgress {
                            step: format!(
                                "crossfade {}/{} {:.3}s",
                                i + 1,
                                total,
                                dur_s
                            ),
                            fraction: Some(i as f64 / total as f64),
                        });
                    }
                    transitions.push((segments.len(), dur_s, t.kind.clone()));
                }
            }
        }
        if let Some((idx, _, _)) = transitions.last() {
            if *idx == segments.len() {
                return Err(VideoError::InvalidInput(
                    "transition at the end of the track has no following segment".to_string(),
                ));
            }
        }
        if segments.len() < 2 {
            return Err(VideoError::Unsupported(
                "multi-clip render needs at least 2 segments".to_string(),
            ));
        }
        if !transitions.is_empty() {
            return self
                .render_xfade_segments(
                    &segments,
                    &seg_info,
                    &transitions,
                    width,
                    height,
                    fps,
                    request,
                )
                .await;
        }
        if let Some(cb) = &request.progress {
            cb(RenderProgress {
                step: "concat segments".to_string(),
                fraction: Some(0.9),
            });
        }
        let output = request.output.clone();
        let result = tokio::task::spawn_blocking(move || concat_sync(&segments, &output))
            .await
            .map_err(|e| VideoError::EngineUnavailable(format!("concat task failed: {e}")))?;
        let result = result?;
        if let Some(cb) = &request.progress {
            cb(RenderProgress {
                step: "verify".to_string(),
                fraction: Some(1.0),
            });
        }
        let _ = self
            .verify(&request.output, Some(result.duration_s), 0.05)
            .await?;
        Ok(RenderResult {
            output: request.output.clone(),
            duration_s: result.duration_s,
        })
    }

    /// Crossfade render worker (Agent Y): one ffmpeg filter_complex
    /// run chaining `xfade` (video, `fade`) and `acrossfade`
    /// (audio) between consecutive segments. Offsets are computed
    /// from the PROBED segment durations: the k-th dissolve starts
    /// at (sum of the durations of the segments before its second
    /// segment) minus (the transition durations up to and including
    /// it), so each dissolve ends exactly where its first input
    /// ends. Every segment is normalised to the first clip's
    /// WxH/fps/yuv420p and to stereo 44.1 kHz audio first, so
    /// mismatched sources dissolve together instead of failing the
    /// filter. Expected output duration = sum(segments) -
    /// sum(transitions); verified at the multi-clip tolerance 0.15.
    async fn render_xfade_segments(
        &self,
        segments: &[PathBuf],
        seg_info: &[(f64, bool)],
        transitions: &[(usize, f64, String)],
        width: u32,
        height: u32,
        fps: i32,
        request: &RenderRequest,
    ) -> Result<RenderResult, VideoError> {
        for (i, (_, has_audio)) in seg_info.iter().enumerate() {
            if !has_audio {
                return Err(VideoError::Unsupported(format!(
                    "crossfade needs an audio stream in every segment; segment {} ({}) has none",
                    i,
                    segments[i].display()
                )));
            }
        }
        let seg_durations: Vec<f64> = seg_info.iter().map(|(d, _)| *d).collect();
        for (idx, dur, _kind) in transitions {
            let prev = seg_durations[idx - 1];
            let next = seg_durations[*idx];
            if *dur >= prev || *dur >= next {
                return Err(VideoError::InvalidInput(format!(
                    "transition duration {dur:.3}s must be shorter than both neighbouring segments ({prev:.3}s and {next:.3}s)",
                )));
            }
        }
        if let Some(cb) = &request.progress {
            cb(RenderProgress {
                step: format!("xfade {} transition(s)", transitions.len()),
                fraction: Some(0.9),
            });
        }
        let mut graph = String::new();
        for (i, _) in segments.iter().enumerate() {
            graph.push_str(&format!(
                "[{i}:v]scale={width}:{height}:force_original_aspect_ratio=disable,setsar=1,fps={fps},format=yuv420p[v{i}];"
            ));
            graph.push_str(&format!(
                "[{i}:a]aresample=44100,aformat=channel_layouts=stereo[a{i}];"
            ));
        }
        let mut vcur = "v0".to_string();
        let mut acur = "a0".to_string();
        let mut trans_so_far = 0.0f64;
        for (n, (idx, dur, kind)) in transitions.iter().enumerate() {
            let before: f64 = seg_durations[..*idx].iter().sum();
            let offset = before - (trans_so_far + dur);
            let vnext = format!("x{n}");
            let anext = format!("y{n}");
            graph.push_str(&format!(
                "[{vcur}][v{idx}]xfade=transition={}:duration={dur:.6}:offset={offset:.6}[{vnext}];", xfade_name(kind).unwrap_or("fade")
            ));
            graph.push_str(&format!(
                "[{acur}][a{idx}]acrossfade=d={dur:.6}[{anext}];"
            ));
            vcur = vnext;
            acur = anext;
            trans_so_far += dur;
        }
        graph.pop(); // trailing ';'
        let expected_s: f64 = seg_durations.iter().sum::<f64>() - trans_so_far;
        let mut args: Vec<String> = vec!["-y".into()];
        for seg in segments {
            args.push("-i".into());
            args.push(seg.to_string_lossy().into_owned());
        }
        let output = request.output.clone();
        let out2 = output.clone();
        args.extend([
            "-filter_complex".into(),
            graph,
            "-map".into(),
            format!("[{vcur}]"),
            "-map".into(),
            format!("[{acur}]"),
            "-c:v".into(),
            "libx264".into(),
            "-pix_fmt".into(),
            "yuv420p".into(),
            "-c:a".into(),
            "aac".into(),
            out2.to_string_lossy().into_owned(),
        ]);
        let result = tokio::task::spawn_blocking(move || run_capture("ffmpeg", &args))
            .await
            .map_err(|e| VideoError::EngineUnavailable(format!("xfade task failed: {e}")))?;
        let (code, _out, stderr) = result?;
        if code != 0 {
            return Err(VideoError::RenderFailed(format!(
                "ffmpeg xfade exit {code}: {stderr}"
            )));
        }
        if let Some(cb) = &request.progress {
            cb(RenderProgress {
                step: "verify".to_string(),
                fraction: Some(1.0),
            });
        }
        let v = self.verify(&output, Some(expected_s), 0.15).await?;
        Ok(RenderResult {
            output,
            duration_s: v.duration_s,
        })
    }
}

/// Shared progress / cancellation helpers for the CLI.
pub fn new_cancel_flag() -> CancelFlag {
    Arc::new(AtomicBool::new(false))
}

/// Human-readable one-line summary of a MediaReport (Skill report format).
pub fn report_line(r: &MediaReport) -> String {
    format!(
        "{} — {:.3}s, {}x{}, {:.2} fps, video {}, audio {}",
        r.path.display(),
        r.duration_s,
        r.width.map(|w| w.to_string()).unwrap_or_else(|| "?".into()),
        r.height.map(|h| h.to_string()).unwrap_or_else(|| "?".into()),
        r.fps.unwrap_or(0.0),
        r.video_codec.clone().unwrap_or_else(|| "none".into()),
        r.audio_codec.clone().unwrap_or_else(|| "none".into()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rational_time_seconds() {
        let t = RationalTime::from_seconds(1.5, 30).unwrap();
        assert_eq!(t.value, 45);
        assert!((t.seconds() - 1.5).abs() < 1e-9);
    }

    #[test]
    fn rational_time_rejects_bad_rate() {
        assert!(RationalTime::new(0, 0).is_err());
        assert!(RationalTime::from_seconds(1.0, 0).is_err());
    }

    #[test]
    fn time_range_end() {
        let start = RationalTime::new(45, 30).unwrap();
        let dur = RationalTime::new(60, 30).unwrap();
        let r = TimeRange::new(start, dur).unwrap();
        assert_eq!(r.end().value, 105);
        assert!((r.seconds_duration() - 2.0).abs() < 1e-9);
    }

    #[test]
    fn timeline_position_is_derived() {
        let fps = 30;
        let c1 = Clip::from_legacy_ms("a.mp4".into(), 0, 2000, fps).unwrap();
        let c2 = Clip::from_legacy_ms("b.mp4".into(), 0, 1000, fps).unwrap();
        let tl = Timeline::single_track(fps, vec![c1, c2]);
        assert_eq!(tl.duration_frames(), 90);
        assert!((tl.duration_seconds() - 3.0).abs() < 1e-9);
        // Second clip starts after the first: 60 frames in.
        assert_eq!(tl.tracks[0].item_position_frames(1), 60);
        assert_eq!(tl.clip_count(), 2);
        assert!(tl.single_clip().is_none()); // two clips -> no single clip
    }

    #[test]
    fn timeline_single_clip() {
        let fps = 30;
        let c = Clip::from_legacy_ms("a.mp4".into(), 1500, 2000, fps).unwrap();
        let tl = Timeline::single_track(fps, vec![c]);
        let clip = tl.single_clip().unwrap();
        assert!((clip.source_range.seconds_start() - 1.5).abs() < 1e-9);
        assert!((clip.source_range.seconds_duration() - 2.0).abs() < 1e-9);
    }

    #[test]
    fn cut_request_validation() {
        let ok = CutRequest {
            input: "in.mp4".into(),
            start_s: 1.5,
            end_s: 3.5,
            output: "out.mp4".into(),
            accurate: true,
        };
        assert!(ok.validate().is_ok());
        let bad = CutRequest {
            end_s: 1.0,
            ..ok.clone()
        };
        assert!(bad.validate().is_err());
        let same = CutRequest {
            output: "in.mp4".into(),
            ..ok
        };
        assert!(same.validate().is_err());
    }

    #[test]
    fn ffprobe_json_parsing() {
        let json = r#"{"streams":[{"codec_type":"video","codec_name":"h264","width":1280,"height":720,"avg_frame_rate":"30/1"},{"codec_type":"audio","codec_name":"aac","channels":1}],"format":{"duration":"5.000000","format_name":"mov,mp4,m4a,3gp,3g2,mj2"}}"#;
        let r = parse_ffprobe_json(&PathBuf::from("input.mp4"), json).unwrap();
        assert!((r.duration_s - 5.0).abs() < 1e-9);
        assert_eq!(r.video_codec.as_deref(), Some("h264"));
        assert_eq!(r.width, Some(1280));
        assert_eq!(r.fps, Some(30.0));
        assert_eq!(r.audio_codec.as_deref(), Some("aac"));
    }

    #[test]
    fn otio_import_minimal_subset() {
        let json = r#"{
            "OTIO_SCHEMA": "Timeline.1", "name": "otio-test",
            "tracks": {"OTIO_SCHEMA": "Stack.1", "children": [
                {"OTIO_SCHEMA": "Track.1", "kind": "Video", "name": "V1", "children": [
                    {"OTIO_SCHEMA": "Clip.2", "name": "a",
                     "source_range": {"OTIO_SCHEMA": "TimeRange.1",
                        "start_time": {"OTIO_SCHEMA": "RationalTime.1", "rate": 30, "value": 0},
                        "duration": {"OTIO_SCHEMA": "RationalTime.1", "rate": 30, "value": 60}},
                     "media_references": {"DEFAULT_MEDIA": {"OTIO_SCHEMA": "ExternalReference.1",
                        "target_url": "a.mp4",
                        "available_range": {"OTIO_SCHEMA": "TimeRange.1",
                            "start_time": {"OTIO_SCHEMA": "RationalTime.1", "rate": 30, "value": 0},
                            "duration": {"OTIO_SCHEMA": "RationalTime.1", "rate": 30, "value": 150}}}},
                     "enabled": true, "metadata": {"shot": "1"}},
                    {"OTIO_SCHEMA": "Gap.1",
                     "source_range": {"OTIO_SCHEMA": "TimeRange.1",
                        "start_time": {"OTIO_SCHEMA": "RationalTime.1", "rate": 30, "value": 0},
                        "duration": {"OTIO_SCHEMA": "RationalTime.1", "rate": 30, "value": 30}}},
                    {"OTIO_SCHEMA": "Clip.2", "name": "b",
                     "source_range": null,
                     "media_references": {"DEFAULT_MEDIA": {"OTIO_SCHEMA": "ExternalReference.1",
                        "target_url": "b.mp4",
                        "available_range": {"OTIO_SCHEMA": "TimeRange.1",
                            "start_time": {"OTIO_SCHEMA": "RationalTime.1", "rate": 30, "value": 0},
                            "duration": {"OTIO_SCHEMA": "RationalTime.1", "rate": 30, "value": 90}}}},
                     "enabled": true}
                ]}
            ]}
        }"#;
        let v: serde_json::Value = serde_json::from_str(json).unwrap();
        let imp = OtioImport::from_value(&v).unwrap();
        assert_eq!(imp.project.name, "otio-test");
        assert_eq!(imp.project.timeline.fps, 30);
        // 2s clip + 1s gap + 3s clip (source_range None -> full available_range)
        assert!((imp.project.timeline.duration_seconds() - 6.0).abs() < 1e-9);
        assert_eq!(imp.project.timeline.clip_count(), 2);
        let clips = imp.project.timeline.enabled_video_clips();
        assert_eq!(clips[0].source.to_str().unwrap(), "a.mp4");
        assert_eq!(clips[0].metadata.get("shot").unwrap(), "1");
        assert_eq!(clips[1].source.to_str().unwrap(), "b.mp4");
        assert!((clips[1].source_range.seconds_duration() - 3.0).abs() < 1e-9);
    }

    #[test]
    fn otio_import_rejects_unknown_transition() {
        let json = r#"{
            "OTIO_SCHEMA": "Timeline.1", "name": "t",
            "tracks": {"OTIO_SCHEMA": "Stack.1", "children": [
                {"OTIO_SCHEMA": "Track.1", "kind": "Video", "children": [
                    {"OTIO_SCHEMA": "Transition.1", "transition_type": "SMPTE_Wipe",
                     "in_offset": {"OTIO_SCHEMA": "RationalTime.1", "rate": 30, "value": 15},
                     "out_offset": {"OTIO_SCHEMA": "RationalTime.1", "rate": 30, "value": 15}}
                ]}
            ]}
        }"#;
        let v: serde_json::Value = serde_json::from_str(json).unwrap();
        assert!(OtioImport::from_value(&v).is_err());
    }

    #[test]
    fn otio_import_rejects_clip_without_any_range() {
        let json = r#"{
            "OTIO_SCHEMA": "Timeline.1", "name": "t",
            "tracks": {"OTIO_SCHEMA": "Stack.1", "children": [
                {"OTIO_SCHEMA": "Track.1", "kind": "Video", "children": [
                    {"OTIO_SCHEMA": "Clip.2", "name": "x",
                     "media_references": {"DEFAULT_MEDIA": {"OTIO_SCHEMA": "ExternalReference.1",
                        "target_url": "x.mp4"}}, "enabled": true}
                ]}
            ]}
        }"#;
        let v: serde_json::Value = serde_json::from_str(json).unwrap();
        assert!(OtioImport::from_value(&v).is_err());
    }

    #[test]
    fn otio_import_dissolve_maps_to_cross_dissolve() {
        let json = r#"{
            "OTIO_SCHEMA": "Timeline.1", "name": "t",
            "tracks": {"OTIO_SCHEMA": "Stack.1", "children": [
                {"OTIO_SCHEMA": "Track.1", "kind": "Video", "children": [
                    {"OTIO_SCHEMA": "Transition.1", "transition_type": "SMPTE_Dissolve",
                     "in_offset": {"OTIO_SCHEMA": "RationalTime.1", "rate": 30, "value": 15},
                     "out_offset": {"OTIO_SCHEMA": "RationalTime.1", "rate": 30, "value": 15}}
                ]}
            ]}
        }"#;
        let v: serde_json::Value = serde_json::from_str(json).unwrap();
        let imp = OtioImport::from_value(&v).unwrap();
        match &imp.project.timeline.tracks[0].items[0] {
            TimelineItem::Transition(t) => assert_eq!(t.kind, "cross_dissolve"),
            other => panic!("expected Transition, got {other:?}"),
        }
    }

    #[test]
    fn project_json_round_trip() {
        let fps = 30;
        let c = Clip::from_legacy_ms("a.mp4".into(), 1500, 2000, fps).unwrap();
        let p = Project {
            name: "test".into(),
            timeline: Timeline::single_track(fps, vec![c]),
         ..Default::default() };
        let json = p.to_json().unwrap();
        let back: Project = serde_json::from_str(&json).unwrap();
        assert_eq!(back.name, "test");
        assert_eq!(back.timeline.duration_frames(), 60);
    }

    fn otio_round_trip_project() -> Project {
        // 2 s clip + 1 s gap + 3 s clip with a 0.5 s cross-dissolve
        // between the clips, one marker, one metadata entry.
        let fps = 30;
        let a = Clip::from_legacy_ms("a.mp4".into(), 0, 2000, fps).unwrap();
        let mut b = Clip::from_legacy_ms("b.mp4".into(), 0, 3000, fps).unwrap();
        b.metadata.insert(
            "shot".to_string(),
            serde_json::Value::String("2".to_string()),
        );
        let mut tl = Timeline::new(fps);
        tl.tracks.push(Track {
            kind: TrackKind::Video,
            name: "V1".to_string(),
            items: vec![
                TimelineItem::Clip(a),
                TimelineItem::Gap {
                    duration: RationalTime::new(30, fps).unwrap(),
                },
                TimelineItem::Transition(Transition {
                    kind: "cross_dissolve".to_string(),
                    in_offset: RationalTime::new(8, fps).unwrap(),
                    out_offset: RationalTime::new(7, fps).unwrap(),
                }),
                TimelineItem::Clip(b),
            ],
         ..Default::default() });
        tl.markers.push(Marker {
            time: RationalTime::new(60, fps).unwrap(),
            comment: "second clip starts".to_string(),
        });
        Project {
            name: "round-trip".into(),
            timeline: tl,
         ..Default::default() }
    }

    #[test]
    fn otio_export_import_round_trip() {
        let p = otio_round_trip_project();
        let json = p.to_otio_json().unwrap();
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(v["OTIO_SCHEMA"], "Timeline.1");
        assert_eq!(v["name"], "round-trip");
        let imp = OtioImport::from_value(&v).unwrap();
        // The only warnings are the honest ones: from_legacy_ms clips
        // carry no available_range, so the importer says duration is
        // unverified (it still imports from source_range).
        assert_eq!(imp.warnings.len(), 2, "warnings: {:?}", imp.warnings);
        assert!(
            imp.warnings.iter().all(|w| w.contains("no available_range")),
            "warnings: {:?}",
            imp.warnings
        );
        assert_eq!(imp.project.name, "round-trip");
        assert_eq!(imp.project.timeline.fps, 30);
        assert_eq!(imp.project.timeline.clip_count(), 2);
        // 2 s clip + 1 s gap + 3 s clip; the transition adds no length.
        assert!((imp.project.timeline.duration_seconds() - 6.0).abs() < 1e-9);
        let items = &imp.project.timeline.tracks[0].items;
        assert_eq!(items.len(), 4);
        match &items[2] {
            TimelineItem::Transition(t) => {
                assert_eq!(t.kind, "cross_dissolve");
                assert_eq!(t.in_offset.value, 8);
                assert_eq!(t.out_offset.value, 7);
            }
            other => panic!("expected Transition, got {other:?}"),
        }
        assert_eq!(imp.project.timeline.markers.len(), 1);
        assert_eq!(
            imp.project.timeline.markers[0].comment,
            "second clip starts"
        );
        assert!((imp.project.timeline.markers[0].time.seconds() - 2.0).abs() < 1e-9);
        let clips = imp.project.timeline.enabled_video_clips();
        assert_eq!(clips[1].metadata.get("shot").unwrap(), "2");
        assert_eq!(clips[0].source.to_str().unwrap(), "a.mp4");
        // Exporting the imported project again is stable (idempotent).
        let json2 = imp.project.to_otio_json().unwrap();
        let imp2 = OtioImport::from_value(&serde_json::from_str::<serde_json::Value>(&json2).unwrap()).unwrap();
        assert_eq!(imp2.project.timeline.clip_count(), 2);
        assert!((imp2.project.timeline.duration_seconds() - 6.0).abs() < 1e-9);
    }

    #[test]
    fn otio_export_refuses_speed() {
        let fps = 30;
        let mut c = Clip::from_legacy_ms("a.mp4".into(), 0, 2000, fps).unwrap();
        c.speed = 2.0;
        let p = Project {
            name: "fast".into(),
            timeline: Timeline::single_track(fps, vec![c]),
         ..Default::default() };
        let err = p.to_otio_json().unwrap_err();
        assert!(err.to_string().contains("speed"), "{err}");
    }

    #[test]
    fn otio_export_refuses_audio_track() {
        let fps = 30;
        let c = Clip::from_legacy_ms("a.mp4".into(), 0, 2000, fps).unwrap();
        let m = Clip::from_legacy_ms("music.mp3".into(), 0, 2000, fps).unwrap();
        let mut tl = Timeline::single_track(fps, vec![c]);
        tl.tracks.push(Track {
            kind: TrackKind::Audio,
            name: "A1".to_string(),
            items: vec![TimelineItem::Clip(m)],
         ..Default::default() });
        let p = Project {
            name: "with-music".into(),
            timeline: tl,
         ..Default::default() };
        let err = p.to_otio_json().unwrap_err();
        assert!(err.to_string().contains("audio"), "{err}");
    }

    #[test]
    fn otio_export_refuses_multiple_video_tracks() {
        let fps = 30;
        let a = Clip::from_legacy_ms("a.mp4".into(), 0, 2000, fps).unwrap();
        let b = Clip::from_legacy_ms("b.mp4".into(), 0, 2000, fps).unwrap();
        let mut tl = Timeline::single_track(fps, vec![a]);
        tl.tracks.push(Track {
            kind: TrackKind::Video,
            name: "V2".to_string(),
            items: vec![TimelineItem::Clip(b)],
         ..Default::default() });
        let p = Project {
            name: "two-tracks".into(),
            timeline: tl,
         ..Default::default() };
        let err = p.to_otio_json().unwrap_err();
        assert!(err.to_string().contains("video tracks"), "{err}");
    }

    #[test]
    fn otio_export_refuses_other_transition_kind() {
        let fps = 30;
        let a = Clip::from_legacy_ms("a.mp4".into(), 0, 2000, fps).unwrap();
        let b = Clip::from_legacy_ms("b.mp4".into(), 0, 2000, fps).unwrap();
        let mut tl = Timeline::new(fps);
        tl.tracks.push(Track {
            kind: TrackKind::Video,
            name: "V1".to_string(),
            items: vec![
                TimelineItem::Clip(a),
                TimelineItem::Transition(Transition {
                    kind: "wipe".to_string(),
                    in_offset: RationalTime::new(15, fps).unwrap(),
                    out_offset: RationalTime::new(15, fps).unwrap(),
                }),
                TimelineItem::Clip(b),
            ],
         ..Default::default() });
        let p = Project {
            name: "wipe".into(),
            timeline: tl,
         ..Default::default() };
        let err = p.to_otio_json().unwrap_err();
        assert!(err.to_string().contains("wipe"), "{err}");
    }

    #[test]
    fn otio_export_lists_every_unsupported_item() {
        // Speed + audio track + wipe at once: one error, all listed.
        let fps = 30;
        let mut a = Clip::from_legacy_ms("a.mp4".into(), 0, 2000, fps).unwrap();
        a.speed = 0.5;
        let b = Clip::from_legacy_ms("b.mp4".into(), 0, 2000, fps).unwrap();
        let m = Clip::from_legacy_ms("music.mp3".into(), 0, 2000, fps).unwrap();
        let mut tl = Timeline::new(fps);
        tl.tracks.push(Track {
            kind: TrackKind::Video,
            name: "V1".to_string(),
            items: vec![
                TimelineItem::Clip(a),
                TimelineItem::Transition(Transition {
                    kind: "wipe".to_string(),
                    in_offset: RationalTime::new(15, fps).unwrap(),
                    out_offset: RationalTime::new(15, fps).unwrap(),
                }),
                TimelineItem::Clip(b),
            ],
         ..Default::default() });
        tl.tracks.push(Track {
            kind: TrackKind::Audio,
            name: "A1".to_string(),
            items: vec![TimelineItem::Clip(m)],
         ..Default::default() });
        let p = Project {
            name: "everything".into(),
            timeline: tl,
         ..Default::default() };
        let err = p.to_otio_json().unwrap_err().to_string();
        assert!(err.contains("speed"), "{err}");
        assert!(err.contains("audio"), "{err}");
        assert!(err.contains("wipe"), "{err}");
    }

    #[test]
    fn validate_transitions_accepts_crossfade_between_clips() {
        let fps = 30;
        let a = Clip::from_legacy_ms("a.mp4".into(), 0, 2000, fps).unwrap();
        let b = Clip::from_legacy_ms("b.mp4".into(), 0, 2000, fps).unwrap();
        let items = vec![
            TimelineItem::Clip(a),
            TimelineItem::Transition(Transition {
                kind: "cross_dissolve".to_string(),
                in_offset: RationalTime::new(8, fps).unwrap(),
                out_offset: RationalTime::new(7, fps).unwrap(),
            }),
            TimelineItem::Clip(b),
        ];
        assert!(validate_transitions(&items, fps).is_ok());
    }

    #[test]
    fn validate_transitions_refuses_bad_cases() {
        let fps = 30;
        let a = Clip::from_legacy_ms("a.mp4".into(), 0, 2000, fps).unwrap();
        let b = Clip::from_legacy_ms("b.mp4".into(), 0, 2000, fps).unwrap();
        let xf = |kind: &str, in_off: i64, out_off: i64| TimelineItem::Transition(Transition {
            kind: kind.to_string(),
            in_offset: RationalTime::new(in_off, fps).unwrap(),
            out_offset: RationalTime::new(out_off, fps).unwrap(),
        });
        // Wrong kind.
        assert!(validate_transitions(
            &[
                TimelineItem::Clip(a.clone()),
                xf("bogus_kind", 8, 7),
                TimelineItem::Clip(b.clone())
            ],
            fps
        )
        .is_err());
        // Wipe/slide now render via xfade.
        assert!(validate_transitions(&[TimelineItem::Clip(a.clone()), xf("wipe",8,7), TimelineItem::Clip(b.clone())], fps).is_ok());
        assert!(validate_transitions(&[TimelineItem::Clip(a.clone()), xf("slide",8,7), TimelineItem::Clip(b.clone())], fps).is_ok());
        // Zero duration.
        assert!(validate_transitions(
            &[
                TimelineItem::Clip(a.clone()),
                xf("cross_dissolve", 0, 0),
                TimelineItem::Clip(b.clone())
            ],
            fps
        )
        .is_err());
        // At the start / at the end.
        assert!(validate_transitions(&[xf("cross_dissolve", 8, 7), TimelineItem::Clip(a.clone())], fps).is_err());
        assert!(validate_transitions(&[TimelineItem::Clip(a.clone()), xf("cross_dissolve", 8, 7)], fps).is_err());
        // Two in a row.
        assert!(validate_transitions(
            &[
                TimelineItem::Clip(a.clone()),
                xf("cross_dissolve", 8, 7),
                xf("cross_dissolve", 8, 7),
                TimelineItem::Clip(b.clone())
            ],
            fps
        )
        .is_err());
        // Longer than a neighbour (60 frames = 2.0 s clip; 61+61 > 60).
        assert!(validate_transitions(
            &[
                TimelineItem::Clip(a),
                xf("cross_dissolve", 61, 61),
                TimelineItem::Clip(b)
            ],
            fps
        )
        .is_err());
    }

    #[test]
    fn audio_mix_plan_positions_and_volume() {
        let fps = 30;
        let mut m = Clip::from_legacy_ms("music.mp3".into(), 0, 4000, fps).unwrap();
        m.metadata.insert(
            "volume".to_string(),
            serde_json::Value::from(0.25),
        );
        let track = Track {
            kind: TrackKind::Audio,
            name: "A1".to_string(),
            items: vec![
                TimelineItem::Gap {
                    duration: RationalTime::new(30, fps).unwrap(),
                },
                TimelineItem::Clip(m),
            ],
         ..Default::default() };
        let plan = audio_mix_plan(&track, fps).unwrap();
        assert_eq!(plan.len(), 1);
        assert!((plan[0].position_s - 1.0).abs() < 1e-9);
        assert!((plan[0].volume - 0.25).abs() < 1e-9);
        assert!((plan[0].duration_s - 4.0).abs() < 1e-9);
    }

    #[test]
    fn audio_mix_plan_defaults_volume_and_refuses_bad() {
        let fps = 30;
        let m = Clip::from_legacy_ms("music.mp3".into(), 0, 2000, fps).unwrap();
        let track = Track {
            kind: TrackKind::Audio,
            name: "A1".to_string(),
            items: vec![TimelineItem::Clip(m)],
         ..Default::default() };
        let plan = audio_mix_plan(&track, fps).unwrap();
        assert!((plan[0].volume - 0.5).abs() < 1e-9); // default music-bed volume
        let mut loud = Clip::from_legacy_ms("music.mp3".into(), 0, 2000, fps).unwrap();
        loud.metadata.insert(
            "volume".to_string(),
            serde_json::Value::from(1.5),
        );
        let bad = Track {
            kind: TrackKind::Audio,
            name: "A1".to_string(),
            items: vec![TimelineItem::Clip(loud)],
         ..Default::default() };
        assert!(audio_mix_plan(&bad, fps).is_err());
        let fast = {
            let mut c = Clip::from_legacy_ms("music.mp3".into(), 0, 2000, fps).unwrap();
            c.speed = 2.0;
            Track {
                kind: TrackKind::Audio,
                name: "A1".to_string(),
                items: vec![TimelineItem::Clip(c)],
             ..Default::default() }
        };
        let fast_plan = audio_mix_plan(&fast, fps).unwrap();
        assert!((fast_plan[0].duration_s - 1.0).abs() < 1e-9); // 2s at 2x
    }
}
pub mod event;
pub mod news;
pub mod education;
pub mod gaming;
pub mod cooking;
pub mod fitness;
pub mod subtitle_editor;
pub mod color_match;
pub mod export_farm;
pub mod privacy;
pub mod visualizer;
pub mod intro_outro;
pub mod stopmotion;
pub mod timelapse;
pub mod docscan;
pub mod music_video;
pub mod interview;
pub mod travel_vlog;
pub mod anim_studio;
pub mod comic;
pub mod audiobook;
pub mod live_stream;
pub mod repair;
pub mod library;
pub mod presentation;
pub mod kids_story;
pub mod ad_product;
pub mod documentary;
pub mod music_practice;
pub mod language;
pub mod shop_live;
pub mod sermon;
pub mod security_cam;
pub mod karaoke_party;
pub mod weather_cards;
pub mod family_archive;
pub mod code_tutorial;
pub mod finance;
pub mod health;
pub mod virtual_bg;
pub mod product_spin;
pub mod event_promo;
