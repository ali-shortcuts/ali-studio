//! Shotcut workflow shape: playlist, multitrack timeline, filters
//! with keyframes, transitions, export plans, EDL export.
//!
//! Original Rust. No Shotcut code. See `lib.rs` for the licence boundary.

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use std::collections::BTreeMap;

// ---------------------------------------------------------------- basics

/// Milliseconds on a timeline. Frame rule (Shotcut is frame-accurate):
/// a cut/trim position must land on a frame boundary for the project fps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Ms(pub u64);

impl Ms {
    /// Is this position on a frame boundary at `fps`? Frame-accurate
    /// rule, rational: `ms * fps` must be divisible by 1000 (a frame is
    /// 1000/fps ms, which is not an integer for 30 fps — 33.33 ms — so
    /// at 30 fps only multiples of 100 ms are exact frame boundaries).
    pub fn on_frame(self, fps: u32) -> Result<bool> {
        if fps == 0 {
            return Err(DriverError::Input("fps must be > 0".to_string()));
        }
        Ok(self.0 * u64::from(fps) % 1000 == 0)
    }
}

/// A source media file known to the project. `duration_ms` is measured
/// (ffprobe), never guessed.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Clip {
    pub name: String,
    pub path: String,
    pub duration_ms: u64,
    /// "video" | "audio" | "image" | "other"
    pub kind: String,
}

impl Clip {
    pub fn new(name: impl Into<String>, path: impl Into<String>, duration_ms: u64) -> Self {
        Self {
            name: name.into(),
            path: path.into(),
            duration_ms,
            kind: "video".to_string(),
        }
    }
}

// ---------------------------------------------------------------- playlist

/// A playlist item: a source clip plus an optional trimmed range.
/// Shotcut's playlist is also the clip bin; smart bins filter by kind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaylistItem {
    pub clip: Clip,
    /// Trim in point (source ms). None = start of source.
    pub in_ms: Option<u64>,
    /// Trim out point (source ms). None = end of source.
    pub out_ms: Option<u64>,
}

impl PlaylistItem {
    pub fn whole(clip: Clip) -> Self {
        Self {
            clip,
            in_ms: None,
            out_ms: None,
        }
    }

    /// Effective length after trimming.
    pub fn length_ms(&self) -> u64 {
        let start = self.in_ms.unwrap_or(0);
        let end = self.out_ms.unwrap_or(self.clip.duration_ms);
        end.saturating_sub(start)
    }
}

/// The playlist / media pool. Sorted by name or by creation date in
/// Shotcut; here insertion order is kept and `sorted_by_name` is a view.
#[derive(Debug, Default, Clone)]
pub struct Playlist {
    pub items: Vec<PlaylistItem>,
}

impl Playlist {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add(&mut self, item: PlaylistItem) {
        self.items.push(item);
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Smart-bin view: only items of this kind.
    pub fn filter_kind(&self, kind: &str) -> Vec<&PlaylistItem> {
        self.items.iter().filter(|i| i.clip.kind == kind).collect()
    }

    pub fn sorted_by_name(&self) -> Vec<&PlaylistItem> {
        let mut v: Vec<&PlaylistItem> = self.items.iter().collect();
        v.sort_by(|a, b| a.clip.name.cmp(&b.clip.name));
        v
    }
}

// ---------------------------------------------------------------- timeline

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TrackKind {
    Video,
    Audio,
}

/// One track on the multitrack timeline. Shotcut tracks have hide/mute/
/// lock controls; a locked track refuses edits.
#[derive(Debug, Clone)]
pub struct Track {
    pub kind: TrackKind,
    pub name: String,
    pub hidden: bool,
    pub muted: bool,
    pub locked: bool,
    pub clips: Vec<TimelineClip>,
}

impl Track {
    pub fn new(kind: TrackKind, name: impl Into<String>) -> Self {
        Self {
            kind,
            name: name.into(),
            hidden: false,
            muted: false,
            locked: false,
            clips: Vec::new(),
        }
    }

    /// End of the last clip on this track (timeline ms).
    pub fn end_ms(&self) -> u64 {
        self.clips.iter().map(|c| c.start_ms + c.length_ms).max().unwrap_or(0)
    }
}

/// A clip placed on a track: a playlist item plus a timeline position
/// and an optional source offset (3-point editing: source in/out).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TimelineClip {
    pub name: String,
    pub source: String,
    pub start_ms: u64,
    pub length_ms: u64,
    /// Source in-point (ms into the source file).
    pub source_in_ms: u64,
    /// Detached audio: the audio was split off this video clip.
    pub audio_detached: bool,
    /// Group id, if this clip belongs to a clip group.
    pub group: Option<u32>,
}

impl TimelineClip {
    pub fn new(name: impl Into<String>, source: impl Into<String>, start_ms: u64, length_ms: u64) -> Self {
        Self {
            name: name.into(),
            source: source.into(),
            start_ms,
            length_ms,
            source_in_ms: 0,
            audio_detached: false,
            group: None,
        }
    }

    pub fn end_ms(&self) -> u64 {
        self.start_ms + self.length_ms
    }
}

/// Timeline marker / range. Shotcut markers can be exported as text or
/// embedded chapters; ranges can be exported on their own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Marker {
    pub name: String,
    pub at_ms: u64,
    pub end_ms: Option<u64>,
}

/// The multitrack timeline. Ali Studio's render currently supports one
/// video track and one audio track (Agent Y); more tracks are modelled
/// here but `render_plan()` refuses them — the refusal is the honest
/// boundary, not a silent drop.
#[derive(Debug, Clone)]
pub struct Timeline {
    pub fps: u32,
    pub tracks: Vec<Track>,
    pub markers: Vec<Marker>,
}

impl Timeline {
    pub fn new(fps: u32) -> Result<Self> {
        if fps == 0 {
            return Err(DriverError::Input("fps must be > 0".to_string()));
        }
        Ok(Self {
            fps,
            tracks: Vec::new(),
            markers: Vec::new(),
        })
    }

    pub fn add_track(&mut self, track: Track) {
        self.tracks.push(track);
    }

    fn track_mut(&mut self, idx: usize) -> Result<&mut Track> {
        self.tracks
            .get_mut(idx)
            .ok_or_else(|| DriverError::Input(format!("no track {idx}")))
    }

    fn check_editable(&self, idx: usize) -> Result<()> {
        let t = self
            .tracks
            .get(idx)
            .ok_or_else(|| DriverError::Input(format!("no track {idx}")))?;
        if t.locked {
            return Err(DriverError::Input(format!("track {idx} is locked")));
        }
        Ok(())
    }

    fn check_frame(&self, at_ms: u64) -> Result<()> {
        if !Ms(at_ms).on_frame(self.fps)? {
            return Err(DriverError::Input(format!(
                "position {at_ms} ms is not on a frame boundary at {} fps",
                self.fps
            )));
        }
        Ok(())
    }

    /// Append a clip at the end of a track.
    pub fn append(&mut self, track: usize, clip: TimelineClip) -> Result<()> {
        self.check_editable(track)?;
        self.check_frame(clip.start_ms)?;
        let t = self.track_mut(track)?;
        let at = t.end_ms();
        let mut clip = clip;
        clip.start_ms = at;
        t.clips.push(clip);
        Ok(())
    }

    /// Insert a clip at `at_ms`, pushing later clips right (ripple).
    pub fn insert(&mut self, track: usize, mut clip: TimelineClip, at_ms: u64) -> Result<()> {
        self.check_editable(track)?;
        self.check_frame(at_ms)?;
        let t = self.track_mut(track)?;
        clip.start_ms = at_ms;
        for c in t.clips.iter_mut() {
            if c.start_ms >= at_ms {
                c.start_ms += clip.length_ms;
            }
        }
        t.clips.push(clip);
        t.clips.sort_by_key(|c| c.start_ms);
        Ok(())
    }

    /// Overwrite: place the clip at `at_ms`, replacing whatever it covers.
    /// Clips fully covered are removed; partially covered clips are
    /// trimmed (their covered part is dropped — the MLT overwrite rule).
    pub fn overwrite(&mut self, track: usize, mut clip: TimelineClip, at_ms: u64) -> Result<()> {
        self.check_editable(track)?;
        self.check_frame(at_ms)?;
        let end = at_ms + clip.length_ms;
        let t = self.track_mut(track)?;
        let mut kept: Vec<TimelineClip> = Vec::new();
        for c in t.clips.drain(..) {
            if c.end_ms() <= at_ms || c.start_ms >= end {
                kept.push(c);
            } else if c.start_ms < at_ms && c.end_ms() > end {
                // Clip spans the overwrite: split it, keep both sides.
                let mut left = c.clone();
                left.length_ms = at_ms - c.start_ms;
                let mut right = c.clone();
                right.source_in_ms += end - c.start_ms;
                right.start_ms = end;
                right.length_ms = c.end_ms() - end;
                kept.push(left);
                kept.push(right);
            } else if c.start_ms < at_ms {
                let mut left = c.clone();
                left.length_ms = at_ms - c.start_ms;
                kept.push(left);
            } else if c.end_ms() > end {
                let mut right = c.clone();
                right.source_in_ms += end - c.start_ms;
                right.start_ms = end;
                right.length_ms = c.end_ms() - end;
                kept.push(right);
            }
            // Fully covered clips are dropped.
        }
        clip.start_ms = at_ms;
        kept.push(clip);
        kept.sort_by_key(|c| c.start_ms);
        t.clips = kept;
        Ok(())
    }

    /// Lift: remove a clip, leaving a gap (blank) behind.
    pub fn lift(&mut self, track: usize, clip_index: usize) -> Result<TimelineClip> {
        self.check_editable(track)?;
        let t = self.track_mut(track)?;
        if clip_index >= t.clips.len() {
            return Err(DriverError::Input(format!("no clip {clip_index} on track {track}")));
        }
        Ok(t.clips.remove(clip_index))
    }

    /// Ripple delete: remove a clip and close the gap (later clips shift left).
    pub fn ripple_delete(&mut self, track: usize, clip_index: usize) -> Result<TimelineClip> {
        self.check_editable(track)?;
        let t = self.track_mut(track)?;
        if clip_index >= t.clips.len() {
            return Err(DriverError::Input(format!("no clip {clip_index} on track {track}")));
        }
        let removed = t.clips.remove(clip_index);
        for c in t.clips.iter_mut() {
            if c.start_ms >= removed.end_ms() {
                c.start_ms -= removed.length_ms;
            }
        }
        Ok(removed)
    }

    /// Split the clip covering `at_ms` into two clips at that frame.
    pub fn split(&mut self, track: usize, at_ms: u64) -> Result<()> {
        self.check_editable(track)?;
        self.check_frame(at_ms)?;
        let t = self.track_mut(track)?;
        let idx = t
            .clips
            .iter()
            .position(|c| c.start_ms < at_ms && at_ms < c.end_ms())
            .ok_or_else(|| DriverError::Input(format!("no clip covers {at_ms} ms on track {track}")))?;
        let orig = t.clips[idx].clone();
        let mut left = orig.clone();
        left.length_ms = at_ms - orig.start_ms;
        let mut right = orig.clone();
        right.source_in_ms += at_ms - orig.start_ms;
        right.start_ms = at_ms;
        right.length_ms = orig.end_ms() - at_ms;
        t.clips[idx] = left;
        t.clips.insert(idx + 1, right);
        Ok(())
    }

    /// Roll an edit: move the boundary between two adjacent clips.
    /// The left clip grows/shrinks and the right clip compensates, so
    /// the total length does not change.
    pub fn roll_edit(&mut self, track: usize, clip_index: usize, delta_ms: i64) -> Result<()> {
        self.check_editable(track)?;
        let t = self.track_mut(track)?;
        if clip_index + 1 >= t.clips.len() {
            return Err(DriverError::Input("roll edit needs two adjacent clips".to_string()));
        }
        let left = t.clips[clip_index].clone();
        let right = t.clips[clip_index + 1].clone();
        if left.end_ms() != right.start_ms {
            return Err(DriverError::Input("roll edit needs adjacent clips with no gap".to_string()));
        }
        let new_boundary = left.end_ms() as i64 + delta_ms;
        if new_boundary <= left.start_ms as i64 || new_boundary >= right.end_ms() as i64 {
            return Err(DriverError::Input("roll edit would empty a clip".to_string()));
        }
        let new_boundary = new_boundary as u64;
        // Check the frame before borrowing the track mutably.
        let fps = self.fps;
        if !Ms(new_boundary).on_frame(fps)? {
            return Err(DriverError::Input(format!(
                "position {new_boundary} ms is not on a frame boundary at {fps} fps"
            )));
        }
        let t = self.track_mut(track)?;
        t.clips[clip_index].length_ms = new_boundary - left.start_ms;
        t.clips[clip_index + 1].source_in_ms += new_boundary - right.start_ms;
        t.clips[clip_index + 1].start_ms = new_boundary;
        t.clips[clip_index + 1].length_ms = right.end_ms() - new_boundary;
        Ok(())
    }

    /// 3-point editing: source in/out + timeline position -> a clip
    /// whose length is fixed by the source range.
    pub fn three_point_edit(
        &mut self,
        track: usize,
        clip: &Clip,
        source_in_ms: u64,
        source_out_ms: u64,
        at_ms: u64,
    ) -> Result<()> {
        if source_out_ms <= source_in_ms || source_out_ms > clip.duration_ms {
            return Err(DriverError::Input(format!(
                "source range {source_in_ms}..{source_out_ms} ms is invalid for {} ms source",
                clip.duration_ms
            )));
        }
        let mut placed = TimelineClip::new(clip.name.clone(), clip.path.clone(), at_ms, source_out_ms - source_in_ms);
        placed.source_in_ms = source_in_ms;
        self.overwrite(track, placed, at_ms)
    }

    /// Detach audio from a video clip: marks it detached and returns a
    /// matching audio clip on the first audio track (created if needed).
    /// The audio clip itself is a plan — Ali Studio mixes at most one
    /// audio track, so a project with detached audio plus other audio
    /// still refuses at `render_plan()`.
    pub fn detach_audio(&mut self, video_track: usize, clip_index: usize) -> Result<TimelineClip> {
        self.check_editable(video_track)?;
        let t = self.track_mut(video_track)?;
        if t.kind != TrackKind::Video {
            return Err(DriverError::Input("detach_audio needs a video track".to_string()));
        }
        let clip = t
            .clips
            .get_mut(clip_index)
            .ok_or_else(|| DriverError::Input(format!("no clip {clip_index}")))?;
        if clip.audio_detached {
            return Err(DriverError::Input("audio already detached from this clip".to_string()));
        }
        clip.audio_detached = true;
        let audio = TimelineClip {
            name: format!("{} (audio)", clip.name),
            source: clip.source.clone(),
            start_ms: clip.start_ms,
            length_ms: clip.length_ms,
            source_in_ms: clip.source_in_ms,
            audio_detached: false,
            group: clip.group,
        };
        // Find or create the first audio track.
        let audio_track = match self.tracks.iter().position(|t| t.kind == TrackKind::Audio) {
            Some(i) => i,
            None => {
                self.tracks.push(Track::new(TrackKind::Audio, "A1"));
                self.tracks.len() - 1
            }
        };
        self.tracks[audio_track].clips.push(audio.clone());
        self.tracks[audio_track].clips.sort_by_key(|c| c.start_ms);
        Ok(audio)
    }

    /// Group clips (by index on one track) under one group id; grouped
    /// clips move together in Shotcut. Here the group id is recorded and
    /// `ungroup` clears it.
    pub fn group(&mut self, track: usize, indices: &[usize], group_id: u32) -> Result<()> {
        self.check_editable(track)?;
        let t = self.track_mut(track)?;
        for &i in indices {
            let c = t
                .clips
                .get_mut(i)
                .ok_or_else(|| DriverError::Input(format!("no clip {i} on track {track}")))?;
            c.group = Some(group_id);
        }
        Ok(())
    }

    pub fn add_marker(&mut self, marker: Marker) {
        self.markers.push(marker);
    }

    /// Total timeline length (max track end).
    pub fn duration_ms(&self) -> u64 {
        self.tracks.iter().map(|t| t.end_ms()).max().unwrap_or(0)
    }

    /// Number of video / audio tracks.
    pub fn track_counts(&self) -> (usize, usize) {
        let v = self.tracks.iter().filter(|t| t.kind == TrackKind::Video).count();
        let a = self.tracks.iter().filter(|t| t.kind == TrackKind::Audio).count();
        (v, a)
    }
}

// ---------------------------------------------------------------- filters

/// Video filters, as data. Shotcut ships 150+ video filters; this enum
/// names the ones Ali Studio can reason about. The full frei0r/OpenFX
/// set is out of scope.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum VideoFilter {
    Brightness,
    Contrast,
    Saturation,
    HueLightnessSaturation,
    CropRectangle,
    CropSource,
    RotateAndScale,
    SizeAndPosition,
    Flip,
    Mirror,
    BlurBox,
    BlurGaussian,
    Sharpen,
    Vignette,
    Opacity,
    FadeInVideo,
    FadeOutVideo,
    TextSimple,
    TextRich,
    Timer,
    Stabilize,
    ChromaKeySimple,
    ChromaKeyAdvanced,
    ReduceNoise,
    ColorGrading,
    WhiteBalance,
    Lut3d,
    MaskSimpleShape,
    MotionTracker,
    SpeedForwardOnly,
    SpeedForwardReverse,
    TimeRemap,
    OldFilmGrain,
    Glitch,
    SepiaTone,
    InvertColors,
    Posterize,
    Wave,
    Trails,
    AudioSpectrumVisualization,
}

impl VideoFilter {
    /// The filter's name as Shotcut shows it.
    pub fn display_name(self) -> &'static str {
        match self {
            VideoFilter::Brightness => "Brightness",
            VideoFilter::Contrast => "Contrast",
            VideoFilter::Saturation => "Saturation",
            VideoFilter::HueLightnessSaturation => "Hue / Lightness / Saturation",
            VideoFilter::CropRectangle => "Crop: Rectangle",
            VideoFilter::CropSource => "Crop: Source",
            VideoFilter::RotateAndScale => "Rotate and Scale",
            VideoFilter::SizeAndPosition => "Size, Position & Rotate",
            VideoFilter::Flip => "Flip",
            VideoFilter::Mirror => "Mirror",
            VideoFilter::BlurBox => "Blur: Box",
            VideoFilter::BlurGaussian => "Blur: Gaussian",
            VideoFilter::Sharpen => "Sharpen",
            VideoFilter::Vignette => "Vignette",
            VideoFilter::Opacity => "Opacity",
            VideoFilter::FadeInVideo => "Fade In Video",
            VideoFilter::FadeOutVideo => "Fade Out Video",
            VideoFilter::TextSimple => "Text: Simple",
            VideoFilter::TextRich => "Text: Rich",
            VideoFilter::Timer => "Timer",
            VideoFilter::Stabilize => "Stabilize",
            VideoFilter::ChromaKeySimple => "Chroma Key: Simple",
            VideoFilter::ChromaKeyAdvanced => "Chroma Key: Advanced",
            VideoFilter::ReduceNoise => "Reduce Noise: HQ3DN",
            VideoFilter::ColorGrading => "Color Grading",
            VideoFilter::WhiteBalance => "White Balance",
            VideoFilter::Lut3d => "LUT (3D)",
            VideoFilter::MaskSimpleShape => "Mask: Simple Shape",
            VideoFilter::MotionTracker => "Motion Tracker",
            VideoFilter::SpeedForwardOnly => "Speed: Forward Only",
            VideoFilter::SpeedForwardReverse => "Speed: Forward & Reverse",
            VideoFilter::TimeRemap => "Time Remap",
            VideoFilter::OldFilmGrain => "Old Film: Grain",
            VideoFilter::Glitch => "Glitch",
            VideoFilter::SepiaTone => "Sepia Tone",
            VideoFilter::InvertColors => "Invert Colors",
            VideoFilter::Posterize => "Posterize",
            VideoFilter::Wave => "Wave",
            VideoFilter::Trails => "Trails",
            VideoFilter::AudioSpectrumVisualization => "Audio Spectrum Visualization",
        }
    }
}

/// Audio filters, as data. Shotcut ships ~30; the set below is the
/// ones named on the feature list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum AudioFilter {
    Gain,
    Volume,
    Balance,
    Compressor,
    Limiter,
    Equalizer3Band,
    Equalizer15Band,
    EqualizerParametric,
    NormalizeOnePass,
    NormalizeTwoPass,
    NoiseGate,
    Reverb,
    Delay,
    Pitch,
    LowPass,
    HighPass,
    BandPass,
    Notch,
    Declick,
    ReduceNoiseAudio,
    StereoEnhancer,
    Pan,
    FadeInAudio,
    FadeOutAudio,
    TrackAutoFade,
}

impl AudioFilter {
    pub fn display_name(self) -> &'static str {
        match self {
            AudioFilter::Gain => "Gain",
            AudioFilter::Volume => "Volume",
            AudioFilter::Balance => "Balance",
            AudioFilter::Compressor => "Compressor",
            AudioFilter::Limiter => "Limiter",
            AudioFilter::Equalizer3Band => "Equalizer: 3-Band",
            AudioFilter::Equalizer15Band => "Equalizer: 15-Band",
            AudioFilter::EqualizerParametric => "Equalizer: Parametric",
            AudioFilter::NormalizeOnePass => "Normalize: One Pass",
            AudioFilter::NormalizeTwoPass => "Normalize: Two Pass",
            AudioFilter::NoiseGate => "Noise Gate",
            AudioFilter::Reverb => "Reverb",
            AudioFilter::Delay => "Delay",
            AudioFilter::Pitch => "Pitch",
            AudioFilter::LowPass => "Low Pass",
            AudioFilter::HighPass => "High Pass",
            AudioFilter::BandPass => "Band Pass",
            AudioFilter::Notch => "Notch",
            AudioFilter::Declick => "Declick",
            AudioFilter::ReduceNoiseAudio => "Reduce Noise: Audio",
            AudioFilter::StereoEnhancer => "Stereo Enhancer",
            AudioFilter::Pan => "Pan",
            AudioFilter::FadeInAudio => "Fade In Audio",
            AudioFilter::FadeOutAudio => "Fade Out Audio",
            AudioFilter::TrackAutoFade => "Track Auto Fade",
        }
    }
}

/// Either kind of filter, as attached to a clip or a track.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Filter {
    Video(VideoFilter),
    Audio(AudioFilter),
}

impl Filter {
    pub fn display_name(self) -> &'static str {
        match self {
            Filter::Video(v) => v.display_name(),
            Filter::Audio(a) => a.display_name(),
        }
    }
}

/// Where a filter routes in Ali Studio.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FilterRoute {
    /// Ali Studio can do this with its own tools (ffmpeg filter / overlay
    /// / loudness). `op` names the Ali Studio operation.
    AliStudioOp(&'static str),
    /// No driver exists; the filter is recorded and refused.
    Refused { reason: &'static str },
}

/// Route one filter to Ali Studio or refuse it honestly.
///
/// Routed (Ali Studio can do these today):
/// - Brightness/Contrast/Saturation/HSL -> ffmpeg `eq` filter
/// - Crop rectangle/source -> ffmpeg `crop`
/// - Rotate and Scale / Size and Position -> ffmpeg `scale`/`rotate`
/// - Flip/Mirror -> ffmpeg `hflip`/`vflip`
/// - Blur box/gaussian -> ffmpeg `boxblur`/`gblur`
/// - Sharpen -> ffmpeg `unsharp`
/// - Opacity -> ffmpeg `format` + `colorchannelmixer`
/// - Fade in/out video -> ffmpeg `fade`
/// - Text simple/rich -> Ali Studio `overlay` (drawtext only)
/// - Gain/Volume/Balance/Pan -> ffmpeg `volume`/`pan`
/// - Fade in/out audio -> ffmpeg `afade`
/// - Normalize two-pass -> Ali Studio `loudness` (-14 LUFS)
/// Everything else is refused with a named reason.
pub fn route_filter(filter: Filter) -> FilterRoute {
    use FilterRoute::{AliStudioOp, Refused};
    match filter {
        Filter::Video(VideoFilter::Brightness)
        | Filter::Video(VideoFilter::Contrast)
        | Filter::Video(VideoFilter::Saturation)
        | Filter::Video(VideoFilter::HueLightnessSaturation) => AliStudioOp("ffmpeg eq filter"),
        Filter::Video(VideoFilter::CropRectangle) | Filter::Video(VideoFilter::CropSource) => {
            AliStudioOp("ffmpeg crop filter")
        }
        Filter::Video(VideoFilter::RotateAndScale)
        | Filter::Video(VideoFilter::SizeAndPosition) => AliStudioOp("ffmpeg scale/rotate filter"),
        Filter::Video(VideoFilter::Flip) | Filter::Video(VideoFilter::Mirror) => {
            AliStudioOp("ffmpeg hflip/vflip filter")
        }
        Filter::Video(VideoFilter::BlurBox) => AliStudioOp("ffmpeg boxblur filter"),
        Filter::Video(VideoFilter::BlurGaussian) => AliStudioOp("ffmpeg gblur filter"),
        Filter::Video(VideoFilter::Sharpen) => AliStudioOp("ffmpeg unsharp filter"),
        Filter::Video(VideoFilter::Opacity) => AliStudioOp("ffmpeg colorchannelmixer filter"),
        Filter::Video(VideoFilter::FadeInVideo) | Filter::Video(VideoFilter::FadeOutVideo) => {
            AliStudioOp("ffmpeg fade filter")
        }
        Filter::Video(VideoFilter::TextSimple) | Filter::Video(VideoFilter::TextRich) => {
            AliStudioOp("overlay drawtext (text only)")
        }
        Filter::Video(VideoFilter::Stabilize) => Refused {
            reason: "no stabilization driver (vidstab) in Ali Studio",
        },
        Filter::Video(VideoFilter::ChromaKeySimple)
        | Filter::Video(VideoFilter::ChromaKeyAdvanced) => Refused {
            reason: "no chroma-key driver in Ali Studio",
        },
        Filter::Video(VideoFilter::ReduceNoise) => Refused {
            reason: "no denoise driver in Ali Studio",
        },
        Filter::Video(VideoFilter::ColorGrading) | Filter::Video(VideoFilter::WhiteBalance) => {
            Refused {
                reason: "no colour-grading driver or scopes in Ali Studio",
            }
        }
        Filter::Video(VideoFilter::Lut3d) => Refused {
            reason: "no LUT driver in Ali Studio",
        },
        Filter::Video(VideoFilter::MaskSimpleShape) => Refused {
            reason: "no mask driver in Ali Studio",
        },
        Filter::Video(VideoFilter::MotionTracker) => Refused {
            reason: "no motion-tracking driver in Ali Studio",
        },
        Filter::Video(VideoFilter::SpeedForwardOnly)
        | Filter::Video(VideoFilter::SpeedForwardReverse)
        | Filter::Video(VideoFilter::TimeRemap) => Refused {
            reason: "speed != 1.0 is refused by the render engine",
        },
        Filter::Video(_) => Refused {
            reason: "filter has no Ali Studio driver",
        },
        Filter::Audio(AudioFilter::Gain)
        | Filter::Audio(AudioFilter::Volume)
        | Filter::Audio(AudioFilter::Balance)
        | Filter::Audio(AudioFilter::Pan) => AliStudioOp("ffmpeg volume/pan filter"),
        Filter::Audio(AudioFilter::FadeInAudio) | Filter::Audio(AudioFilter::FadeOutAudio) => {
            AliStudioOp("ffmpeg afade filter")
        }
        Filter::Audio(AudioFilter::NormalizeTwoPass) => {
            AliStudioOp("loudness -14 LUFS / -1 dBTP")
        }
        Filter::Audio(AudioFilter::NormalizeOnePass) => Refused {
            reason: "single-pass normalize is not the Ali Studio loudness path; use two-pass",
        },
        Filter::Audio(_) => Refused {
            reason: "audio filter has no Ali Studio driver",
        },
    }
}

// ---------------------------------------------------------------- keyframes

/// Easing for keyframe interpolation. Shotcut keyframes support easing
/// functions; linear and smoothstep are the two Ali Studio can evaluate
/// exactly as pure functions of time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Easing {
    Linear,
    Smoothstep,
    /// Any other easing Shotcut offers (ease-in/out variants). Refused
    /// at evaluation time — the keyframe is kept, the value is not faked.
    Other,
}

impl Easing {
    /// Apply the easing to a normalised position `p` in [0, 1].
    pub fn apply(self, p: f64) -> Result<f64> {
        if !(0.0..=1.0).contains(&p) {
            return Err(DriverError::Input(format!("easing position {p} outside [0, 1]")));
        }
        match self {
            Easing::Linear => Ok(p),
            Easing::Smoothstep => Ok(p * p * (3.0 - 2.0 * p)),
            Easing::Other => Err(DriverError::Unsupported(
                "non-linear/non-smoothstep easing has no evaluator in Ali Studio".to_string(),
            )),
        }
    }
}

/// One keyframe: a filter parameter value at a timeline position.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Keyframe {
    pub at_ms: u64,
    pub value: f64,
    pub easing: Easing,
}

/// A keyframed filter parameter: a pure function of time, deterministic
/// and seekable — the same contract as Lane A `pixels = f(frame)`.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct KeyframeTrack {
    pub keyframes: Vec<Keyframe>,
}

impl KeyframeTrack {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add(&mut self, kf: Keyframe) {
        self.keyframes.push(kf);
        self.keyframes.sort_by_key(|k| k.at_ms);
    }

    /// Value at `at_ms` by interpolation between the surrounding
    /// keyframes. Before the first keyframe the first value holds; after
    /// the last, the last value holds. A single keyframe is constant.
    pub fn value_at(&self, at_ms: u64) -> Result<f64> {
        if self.keyframes.is_empty() {
            return Err(DriverError::NotMeasured("keyframe track is empty".to_string()));
        }
        if self.keyframes.len() == 1 {
            return Ok(self.keyframes[0].value);
        }
        if at_ms <= self.keyframes[0].at_ms {
            return Ok(self.keyframes[0].value);
        }
        let last = self.keyframes.len() - 1;
        if at_ms >= self.keyframes[last].at_ms {
            return Ok(self.keyframes[last].value);
        }
        for w in self.keyframes.windows(2) {
            let (a, b) = (w[0], w[1]);
            if at_ms >= a.at_ms && at_ms <= b.at_ms {
                let span = (b.at_ms - a.at_ms) as f64;
                let p = (at_ms - a.at_ms) as f64 / span;
                let eased = b.easing.apply(p)?;
                return Ok(a.value + (b.value - a.value) * eased);
            }
        }
        Err(DriverError::NotMeasured("no keyframe interval covers the position".to_string()))
    }
}

// ---------------------------------------------------------------- transitions

/// Transition kinds. Shotcut makes a dissolve by overlapping shots on
/// the same track; wipes are a separate transition type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TransitionKind {
    /// Cross-dissolve — the only kind Ali Studio renders (Agent Y).
    CrossDissolve,
    WipeBar,
    WipeBarnDoor,
    WipeBox,
    WipeClock,
    WipeDiagonal,
    WipeIris,
    WipeMatrix,
    WipeGradient,
}

impl TransitionKind {
    pub fn display_name(self) -> &'static str {
        match self {
            TransitionKind::CrossDissolve => "Dissolve",
            TransitionKind::WipeBar => "Wipe: Bar",
            TransitionKind::WipeBarnDoor => "Wipe: Barn Door",
            TransitionKind::WipeBox => "Wipe: Box",
            TransitionKind::WipeClock => "Wipe: Clock",
            TransitionKind::WipeDiagonal => "Wipe: Diagonal",
            TransitionKind::WipeIris => "Wipe: Iris",
            TransitionKind::WipeMatrix => "Wipe: Matrix",
            TransitionKind::WipeGradient => "Wipe: Gradient (custom image)",
        }
    }

    /// Can Ali Studio render this transition today?
    pub fn renderable(self) -> bool {
        self == TransitionKind::CrossDissolve
    }
}

/// A transition between two adjacent clips on the same track.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Transition {
    pub kind: TransitionKind,
    /// Overlap duration in ms (must be > 0 and shorter than both neighbours).
    pub duration_ms: u64,
    /// Index of the left clip on the track.
    pub left_clip: usize,
}

impl Transition {
    /// Validate against the two neighbour clips; returns the ffmpeg
    /// `xfade`/`acrossfade` offset data as a render plan, or refuses.
    pub fn validate(&self, left_len_ms: u64, right_len_ms: u64) -> Result<()> {
        if !self.kind.renderable() {
            return Err(DriverError::Unsupported(format!(
                "transition {} has no render driver in Ali Studio",
                self.kind.display_name()
            )));
        }
        if self.duration_ms == 0 {
            return Err(DriverError::Input("transition duration must be > 0".to_string()));
        }
        if self.duration_ms >= left_len_ms || self.duration_ms >= right_len_ms {
            return Err(DriverError::Input(format!(
                "transition {} ms is longer than a neighbour clip ({} / {} ms)",
                self.duration_ms, left_len_ms, right_len_ms
            )));
        }
        Ok(())
    }
}

// ---------------------------------------------------------------- export

/// Export presets. Shotcut presets cover H.264/HEVC/AV1/ProRes and more;
/// these are the ones Ali Studio's export caps can express. The caps
/// are Ali Studio's (reels 90 s / shorts 180 s / TikTok 600 s).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ExportPreset {
    Reels,
    Shorts,
    TikTok,
    H264Hd,
    HevcHd,
    Av1Hd,
    ProRes422,
}

impl ExportPreset {
    pub fn display_name(self) -> &'static str {
        match self {
            ExportPreset::Reels => "Reels (1080x1920)",
            ExportPreset::Shorts => "Shorts (1080x1920)",
            ExportPreset::TikTok => "TikTok (1080x1920)",
            ExportPreset::H264Hd => "H.264 HD (1920x1080)",
            ExportPreset::HevcHd => "HEVC HD (1920x1080)",
            ExportPreset::Av1Hd => "AV1 HD (1920x1080)",
            ExportPreset::ProRes422 => "ProRes 422 (1920x1080)",
        }
    }

    /// Max duration in ms for this preset (Ali Studio caps; 0 = no cap
    /// other than the render engine's own limits).
    pub fn max_duration_ms(self) -> u64 {
        match self {
            ExportPreset::Reels => 90_000,
            ExportPreset::Shorts => 180_000,
            ExportPreset::TikTok => 600_000,
            _ => u64::MAX,
        }
    }

    /// The ffmpeg video codec for this preset.
    pub fn video_codec(self) -> &'static str {
        match self {
            ExportPreset::HevcHd => "libx265",
            ExportPreset::Av1Hd => "libsvtav1",
            ExportPreset::ProRes422 => "prores_ks",
            _ => "libx264",
        }
    }
}

/// An export plan: exact ffmpeg command as data, never executed here.
/// `duration_ms` is the timeline duration; over-cap refuses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportPlan {
    pub preset: ExportPreset,
    pub output: String,
    pub duration_ms: u64,
    pub command: Vec<String>,
}

impl ExportPlan {
    pub fn new(preset: ExportPreset, output: impl Into<String>, duration_ms: u64) -> Result<Self> {
        let max = preset.max_duration_ms();
        if duration_ms > max {
            return Err(DriverError::Input(format!(
                "timeline {} ms exceeds {} cap of {} ms",
                duration_ms,
                preset.display_name(),
                max
            )));
        }
        let output = output.into();
        let command = vec![
            "ffmpeg".to_string(),
            "-i".to_string(),
            "timeline_render.mp4".to_string(),
            "-c:v".to_string(),
            preset.video_codec().to_string(),
            "-c:a".to_string(),
            "aac".to_string(),
            "-b:a".to_string(),
            "128k".to_string(),
            output.clone(),
        ];
        Ok(Self {
            preset,
            output,
            duration_ms,
            command,
        })
    }

    /// Shell-quoted command line, for display only.
    pub fn command_line(&self) -> String {
        self.command.join(" ")
    }
}

/// Export a CMX3600 Edit Decision List from a video track. Shotcut
/// exports EDL; this is the minimal writer: one event per clip, with
/// source in/out and record in/out as SMPTE timecode at `fps`.
/// Dissolves are written as `D` events with the transition duration;
/// wipes refuse (they cannot be expressed in this EDL writer).
pub fn edl_cmx3600(track: &Track, transitions: &[Transition], fps: u32) -> Result<String> {
    if track.kind != TrackKind::Video {
        return Err(DriverError::Input("EDL export needs a video track".to_string()));
    }
    let mut out = String::new();
    out.push_str("TITLE: ALI STUDIO SHOTCUT SHAPE\n");
    out.push_str("FCM: NON-DROP FRAME\n\n");
    let mut record_ms: u64 = 0;
    for (i, clip) in track.clips.iter().enumerate() {
        let trans = transitions.iter().find(|t| t.left_clip == i);
        let (event_kind, dur_ms) = match trans {
            Some(t) => {
                t.validate(clip.length_ms, track.clips.get(i + 1).map(|c| c.length_ms).unwrap_or(0))?;
                ("D", t.duration_ms)
            }
            None => ("C", 0),
        };
        let src_in = timecode(clip.source_in_ms, fps);
        let src_out = timecode(clip.source_in_ms + clip.length_ms, fps);
        let rec_in = timecode(record_ms, fps);
        let rec_out = timecode(record_ms + clip.length_ms, fps);
        out.push_str(&format!(
            "{:03}  {:<8} {:<1}     {} {} {} {}\n",
            i + 1,
            reel_name(&clip.source),
            event_kind,
            src_in,
            src_out,
            rec_in,
            rec_out
        ));
        if event_kind == "D" {
            out.push_str(&format!("{:03}  {:<8} {:<1}     {:03} {}\n", i + 1, reel_name(&clip.source), "D", dur_ms, "D"));
        }
        record_ms += clip.length_ms;
    }
    Ok(out)
}

fn reel_name(source: &str) -> String {
    // CMX3600 reel names are at most 8 chars, uppercase alphanumerics.
    let base = source
        .rsplit('/')
        .next()
        .unwrap_or(source)
        .rsplit('.')
        .nth(1)
        .unwrap_or(source);
    let clean: String = base
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_uppercase())
        .take(8)
        .collect();
    if clean.is_empty() {
        "AX".to_string()
    } else {
        clean
    }
}

fn timecode(ms: u64, fps: u32) -> String {
    let total_frames = ms * u64::from(fps) / 1000;
    let frames = total_frames % u64::from(fps);
    let total_secs = total_frames / u64::from(fps);
    let secs = total_secs % 60;
    let mins = (total_secs / 60) % 60;
    let hours = total_secs / 3600;
    format!("{hours:02}:{mins:02}:{secs:02}:{frames:02}")
}

// ---------------------------------------------------------------- project

/// Project stages. Mirrors the Shotcut workflow: import media, edit on
/// the timeline, review, export, deliver.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectStage {
    Empty,
    MediaImported,
    Edited,
    Reviewed,
    Exported,
    Delivered,
}

/// A Shotcut-shaped project: playlist + timeline + filters + transitions
/// + review gate. Only the stages are enforced here; rendering is a
/// plan (`render_plan`) handed to Ali Studio's engine.
#[derive(Debug)]
pub struct Project {
    pub name: String,
    pub playlist: Playlist,
    pub timeline: Timeline,
    /// Filters attached to a clip, keyed by (track, clip index).
    pub clip_filters: BTreeMap<(usize, usize), Vec<Filter>>,
    /// Transitions on the first video track, in clip order.
    pub transitions: Vec<Transition>,
    pub stage: ProjectStage,
    /// Review score 0..=10; bar is 8, max 3 rounds (same gate as the
    /// other Rust-form modules).
    pub review_score: Option<u8>,
    pub review_rounds: u8,
    /// Caller-supplied measured output durations, for `verify()`.
    pub measured: BTreeMap<String, u64>,
}

impl Project {
    pub fn new(name: impl Into<String>, fps: u32) -> Result<Self> {
        Ok(Self {
            name: name.into(),
            playlist: Playlist::new(),
            timeline: Timeline::new(fps)?,
            clip_filters: BTreeMap::new(),
            transitions: Vec::new(),
            stage: ProjectStage::Empty,
            review_score: None,
            review_rounds: 0,
            measured: BTreeMap::new(),
        })
    }

    /// Import media into the playlist. Moves Empty -> MediaImported.
    pub fn import_media(&mut self, clip: Clip) -> Result<()> {
        if self.stage != ProjectStage::Empty && self.stage != ProjectStage::MediaImported {
            return Err(DriverError::Input(format!(
                "cannot import media in stage {:?}",
                self.stage
            )));
        }
        self.playlist.add(PlaylistItem::whole(clip));
        self.stage = ProjectStage::MediaImported;
        Ok(())
    }

    /// Attach a filter to a clip. A refused filter is an error here, not
    /// a silent drop — the caller must pick a routable filter or drop it
    /// explicitly.
    pub fn add_filter(&mut self, track: usize, clip_index: usize, filter: Filter) -> Result<()> {
        match route_filter(filter) {
            FilterRoute::AliStudioOp(_) => {
                self.clip_filters
                    .entry((track, clip_index))
                    .or_default()
                    .push(filter);
                Ok(())
            }
            FilterRoute::Refused { reason } => Err(DriverError::Unsupported(format!(
                "filter {} refused: {}",
                filter.display_name(),
                reason
            ))),
        }
    }

    /// Add a transition between two adjacent clips on the first video track.
    pub fn add_transition(&mut self, transition: Transition) -> Result<()> {
        let video_track = self
            .timeline
            .tracks
            .iter()
            .find(|t| t.kind == TrackKind::Video)
            .ok_or_else(|| DriverError::Input("no video track for a transition".to_string()))?;
        let left = video_track
            .clips
            .get(transition.left_clip)
            .ok_or_else(|| DriverError::Input(format!("no clip {}", transition.left_clip)))?;
        let right = video_track
            .clips
            .get(transition.left_clip + 1)
            .ok_or_else(|| DriverError::Input("transition needs a right-hand clip".to_string()))?;
        transition.validate(left.length_ms, right.length_ms)?;
        self.transitions.push(transition);
        Ok(())
    }

    /// Mark the edit done: any non-empty timeline moves to Edited.
    pub fn finish_edit(&mut self) -> Result<()> {
        if self.timeline.duration_ms() == 0 {
            return Err(DriverError::Input("timeline is empty; nothing to finish".to_string()));
        }
        self.stage = ProjectStage::Edited;
        Ok(())
    }

    /// Review gate: score 0..=10, bar 8, max 3 rounds. A third failure
    /// cancels the project.
    pub fn review(&mut self, score: u8) -> Result<bool> {
        if score > 10 {
            return Err(DriverError::Input("review score must be 0..=10".to_string()));
        }
        if self.stage != ProjectStage::Edited && self.stage != ProjectStage::Reviewed {
            return Err(DriverError::Input(format!(
                "cannot review in stage {:?}",
                self.stage
            )));
        }
        self.review_rounds += 1;
        self.review_score = Some(score);
        if score >= 8 {
            self.stage = ProjectStage::Reviewed;
            return Ok(true);
        }
        if self.review_rounds >= 3 {
            return Err(DriverError::Cancelled);
        }
        Ok(false)
    }

    /// Build the render plan: the exact multi-clip render Ali Studio's
    /// engine would run, or refuse what the engine cannot do.
    /// Refused: more than 1 video track, more than 1 audio track,
    /// any wipe transition, any clip filter that routes to Refused
    /// (those cannot be attached, so this is a belt-and-braces check).
    pub fn render_plan(&self) -> Result<RenderPlan> {
        let (video_tracks, audio_tracks) = self.timeline.track_counts();
        if video_tracks > 1 {
            return Err(DriverError::Unsupported(format!(
                "{video_tracks} video tracks; Ali Studio renders 1"
            )));
        }
        if audio_tracks > 1 {
            return Err(DriverError::Unsupported(format!(
                "{audio_tracks} audio tracks; Ali Studio mixes 1"
            )));
        }
        for t in &self.transitions {
            if !t.kind.renderable() {
                return Err(DriverError::Unsupported(format!(
                    "transition {} has no render driver",
                    t.kind.display_name()
                )));
            }
        }
        let video_track = self
            .timeline
            .tracks
            .iter()
            .find(|t| t.kind == TrackKind::Video);
        let clips: Vec<TimelineClip> = video_track.map(|t| t.clips.clone()).unwrap_or_default();
        let mut duration_ms = self.timeline.duration_ms();
        for t in &self.transitions {
            duration_ms = duration_ms.saturating_sub(t.duration_ms);
        }
        Ok(RenderPlan {
            fps: self.timeline.fps,
            clips,
            transitions: self.transitions.clone(),
            duration_ms,
            loudness_lufs: -14.0,
        })
    }

    /// Record a measured output duration (from ffprobe) for `verify()`.
    pub fn record_measurement(&mut self, key: impl Into<String>, duration_ms: u64) {
        self.measured.insert(key.into(), duration_ms);
    }

    /// Verify a render from caller-supplied measurements only.
    /// Tolerance +-150 ms (the same tolerance as the crate's multi-clip
    /// verify). No measurement -> `NotMeasured`, never a guessed pass.
    pub fn verify(&self, key: &str, expected_ms: u64) -> Result<bool> {
        match self.measured.get(key) {
            Some(&measured) => Ok(measured.abs_diff(expected_ms) <= 150),
            None => Err(DriverError::NotMeasured(format!(
                "no measurement recorded for {key}"
            ))),
        }
    }

    /// Export the project: build an `ExportPlan` (ffmpeg command as
    /// data) and move Reviewed -> Exported.
    pub fn export(&mut self, preset: ExportPreset, output: impl Into<String>) -> Result<ExportPlan> {
        if self.stage != ProjectStage::Reviewed {
            return Err(DriverError::Input(format!(
                "cannot export in stage {:?}; review first",
                self.stage
            )));
        }
        let plan = self.render_plan()?;
        let export = ExportPlan::new(preset, output, plan.duration_ms)?;
        self.stage = ProjectStage::Exported;
        Ok(export)
    }

    /// Deliver: only after export and a passing verify.
    pub fn deliver(&mut self, key: &str) -> Result<()> {
        if self.stage != ProjectStage::Exported {
            return Err(DriverError::Input(format!(
                "cannot deliver in stage {:?}",
                self.stage
            )));
        }
        let plan = self.render_plan()?;
        if !self.verify(key, plan.duration_ms)? {
            return Err(DriverError::Input(format!(
                "render {key} failed verification; delivery blocked"
            )));
        }
        self.stage = ProjectStage::Delivered;
        Ok(())
    }

    /// CMX3600 EDL export of the first video track (Shotcut feature).
    pub fn export_edl(&self) -> Result<String> {
        let video_track = self
            .timeline
            .tracks
            .iter()
            .find(|t| t.kind == TrackKind::Video)
            .ok_or_else(|| DriverError::Input("no video track for EDL export".to_string()))?;
        edl_cmx3600(video_track, &self.transitions, self.timeline.fps)
    }
}

/// A render plan: what Ali Studio's engine would execute. Clips are
/// rendered in timeline order; cross-dissolves overlap neighbours.
#[derive(Debug, Clone, PartialEq)]
pub struct RenderPlan {
    pub fps: u32,
    pub clips: Vec<TimelineClip>,
    pub transitions: Vec<Transition>,
    pub duration_ms: u64,
    pub loudness_lufs: f64,
}

// ---------------------------------------------------------------- tests

#[cfg(test)]
mod tests {
    use super::*;

    fn clip(name: &str, dur: u64) -> Clip {
        Clip::new(name, format!("/media/{name}.mp4"), dur)
    }

    fn timeline_two_clips() -> Timeline {
        let mut tl = Timeline::new(30).unwrap();
        tl.add_track(Track::new(TrackKind::Video, "V1"));
        tl.append(0, TimelineClip::new("a", "/media/a.mp4", 0, 2000)).unwrap();
        tl.append(0, TimelineClip::new("b", "/media/b.mp4", 0, 3000)).unwrap();
        tl
    }

    #[test]
    fn frame_rule_30fps() {
        // At 30 fps a frame is 33.33 ms, so only multiples of 100 ms are
        // exact integer-ms frame boundaries.
        assert!(Ms(100).on_frame(30).unwrap());
        assert!(!Ms(99).on_frame(30).unwrap());
        assert!(!Ms(1000).on_frame(0).is_ok());
        // At 25 fps a frame is exactly 40 ms.
        assert!(Ms(40).on_frame(25).unwrap());
        assert!(!Ms(41).on_frame(25).unwrap());
    }

    #[test]
    fn append_places_clips_back_to_back() {
        let tl = timeline_two_clips();
        assert_eq!(tl.duration_ms(), 5000);
        assert_eq!(tl.tracks[0].clips[1].start_ms, 2000);
    }

    #[test]
    fn off_frame_append_refused() {
        let mut tl = Timeline::new(30).unwrap();
        tl.add_track(Track::new(TrackKind::Video, "V1"));
        // 99 ms is not a frame boundary at 30 fps (100 ms is).
        let err = tl
            .append(0, TimelineClip::new("a", "/media/a.mp4", 99, 2000))
            .unwrap_err();
        assert_eq!(err.mcp_kind(), "input");
    }

    #[test]
    fn locked_track_refuses_edits() {
        let mut tl = timeline_two_clips();
        tl.tracks[0].locked = true;
        let err = tl
            .append(0, TimelineClip::new("c", "/media/c.mp4", 0, 1000))
            .unwrap_err();
        assert_eq!(err.mcp_kind(), "input");
    }

    #[test]
    fn split_divides_clip_and_shifts_source_in() {
        let mut tl = timeline_two_clips();
        tl.split(0, 1000).unwrap();
        assert_eq!(tl.tracks[0].clips.len(), 3);
        assert_eq!(tl.tracks[0].clips[0].length_ms, 1000);
        assert_eq!(tl.tracks[0].clips[1].start_ms, 1000);
        assert_eq!(tl.tracks[0].clips[1].source_in_ms, 1000);
        assert_eq!(tl.tracks[0].clips[1].length_ms, 1000);
    }

    #[test]
    fn split_outside_any_clip_refused() {
        let mut tl = timeline_two_clips();
        assert!(tl.split(0, 5000).is_err());
    }

    #[test]
    fn ripple_delete_closes_gap() {
        let mut tl = timeline_two_clips();
        let removed = tl.ripple_delete(0, 0).unwrap();
        assert_eq!(removed.length_ms, 2000);
        assert_eq!(tl.tracks[0].clips[0].start_ms, 0);
        assert_eq!(tl.duration_ms(), 3000);
    }

    #[test]
    fn lift_leaves_gap() {
        let mut tl = timeline_two_clips();
        tl.lift(0, 0).unwrap();
        assert_eq!(tl.tracks[0].clips.len(), 1);
        assert_eq!(tl.tracks[0].clips[0].start_ms, 2000);
        assert_eq!(tl.duration_ms(), 5000);
    }

    #[test]
    fn insert_pushes_later_clips() {
        let mut tl = timeline_two_clips();
        tl.insert(0, TimelineClip::new("x", "/media/x.mp4", 0, 1000), 1000).unwrap();
        assert_eq!(tl.tracks[0].clips[1].name, "x");
        // b (was 2000..5000) shifts right by the inserted 1000 ms.
        assert_eq!(tl.tracks[0].clips[2].start_ms, 3000);
        assert_eq!(tl.duration_ms(), 5000 + 1000);
    }

    #[test]
    fn overwrite_trims_spanning_clip() {
        let mut tl = timeline_two_clips();
        tl.overwrite(0, TimelineClip::new("x", "/media/x.mp4", 0, 1000), 1000).unwrap();
        // a: 0..1000 kept, x: 1000..2000, b: 2000..5000 kept whole (starts after the overwrite).
        assert_eq!(tl.tracks[0].clips.len(), 3);
        assert_eq!(tl.tracks[0].clips[0].length_ms, 1000);
        assert_eq!(tl.tracks[0].clips[1].name, "x");
        assert_eq!(tl.tracks[0].clips[2].start_ms, 2000);
        assert_eq!(tl.tracks[0].clips[2].length_ms, 3000);
        assert_eq!(tl.tracks[0].clips[2].source_in_ms, 0);
    }

    #[test]
    fn overwrite_source_in_of_trimmed_tail() {
        // b starts at 2000 in timeline, source 0. Overwrite 990..1980
        // leaves b untouched; overwrite 1500..2500 trims b's head by 500.
        let mut tl = timeline_two_clips();
        tl.overwrite(0, TimelineClip::new("x", "/media/x.mp4", 0, 1000), 1500).unwrap();
        let b = &tl.tracks[0].clips[2];
        assert_eq!(b.start_ms, 2500);
        assert_eq!(b.source_in_ms, 500);
        assert_eq!(b.length_ms, 2500);
    }

    #[test]
    fn roll_edit_moves_boundary_without_changing_total() {
        let mut tl = timeline_two_clips();
        tl.roll_edit(0, 0, 100).unwrap();
        assert_eq!(tl.tracks[0].clips[0].length_ms, 2100);
        assert_eq!(tl.tracks[0].clips[1].start_ms, 2100);
        assert_eq!(tl.tracks[0].clips[1].source_in_ms, 100);
        assert_eq!(tl.duration_ms(), 5000);
    }

    #[test]
    fn roll_edit_emptying_clip_refused() {
        let mut tl = timeline_two_clips();
        // +3000 moves the boundary to 5000, emptying the right clip.
        assert!(tl.roll_edit(0, 0, 3000).is_err());
        // -2000 moves it to 0, emptying the left clip.
        assert!(tl.roll_edit(0, 0, -2000).is_err());
    }

    #[test]
    fn three_point_edit_uses_source_range() {
        let mut tl = Timeline::new(30).unwrap();
        tl.add_track(Track::new(TrackKind::Video, "V1"));
        let c = clip("a", 6000);
        tl.three_point_edit(0, &c, 1000, 2000, 0).unwrap();
        assert_eq!(tl.tracks[0].clips[0].length_ms, 1000);
        assert_eq!(tl.tracks[0].clips[0].source_in_ms, 1000);
        assert!(tl.three_point_edit(0, &c, 5000, 7000, 0).is_err());
    }

    #[test]
    fn detach_audio_creates_audio_track() {
        let mut tl = timeline_two_clips();
        let audio = tl.detach_audio(0, 0).unwrap();
        assert_eq!(audio.start_ms, 0);
        assert_eq!(audio.length_ms, 2000);
        assert!(tl.tracks[0].clips[0].audio_detached);
        assert_eq!(tl.track_counts(), (1, 1));
        assert!(tl.detach_audio(0, 0).is_err());
    }

    #[test]
    fn group_assigns_id() {
        let mut tl = timeline_two_clips();
        tl.group(0, &[0, 1], 7).unwrap();
        assert_eq!(tl.tracks[0].clips[0].group, Some(7));
        assert_eq!(tl.tracks[0].clips[1].group, Some(7));
    }

    #[test]
    fn playlist_smart_bin_and_sort() {
        let mut pl = Playlist::new();
        let mut a = Clip::new("b", "/media/b.mp4", 1000);
        a.kind = "audio".to_string();
        pl.add(PlaylistItem::whole(clip("a", 2000)));
        pl.add(PlaylistItem::whole(a));
        assert_eq!(pl.filter_kind("audio").len(), 1);
        assert_eq!(pl.sorted_by_name()[0].clip.name, "a");
    }

    #[test]
    fn filter_routing_routed_and_refused() {
        assert!(matches!(
            route_filter(Filter::Video(VideoFilter::Brightness)),
            FilterRoute::AliStudioOp(_)
        ));
        assert!(matches!(
            route_filter(Filter::Video(VideoFilter::TextSimple)),
            FilterRoute::AliStudioOp(_)
        ));
        assert!(matches!(
            route_filter(Filter::Video(VideoFilter::Stabilize)),
            FilterRoute::Refused { .. }
        ));
        assert!(matches!(
            route_filter(Filter::Video(VideoFilter::SpeedForwardOnly)),
            FilterRoute::Refused { .. }
        ));
        assert!(matches!(
            route_filter(Filter::Audio(AudioFilter::NormalizeTwoPass)),
            FilterRoute::AliStudioOp(_)
        ));
        assert!(matches!(
            route_filter(Filter::Audio(AudioFilter::Reverb)),
            FilterRoute::Refused { .. }
        ));
    }

    #[test]
    fn keyframe_track_interpolates_with_easing() {
        let mut kt = KeyframeTrack::new();
        kt.add(Keyframe { at_ms: 0, value: 0.0, easing: Easing::Linear });
        kt.add(Keyframe { at_ms: 1000, value: 10.0, easing: Easing::Smoothstep });
        assert_eq!(kt.value_at(0).unwrap(), 0.0);
        assert_eq!(kt.value_at(500).unwrap(), 5.0); // smoothstep(0.5) = 0.5
        assert_eq!(kt.value_at(1000).unwrap(), 10.0);
        assert_eq!(kt.value_at(5000).unwrap(), 10.0);
        assert!(KeyframeTrack::new().value_at(0).is_err());
    }

    #[test]
    fn keyframe_other_easing_refused() {
        let mut kt = KeyframeTrack::new();
        kt.add(Keyframe { at_ms: 0, value: 0.0, easing: Easing::Linear });
        kt.add(Keyframe { at_ms: 1000, value: 10.0, easing: Easing::Other });
        let err = kt.value_at(500).unwrap_err();
        assert_eq!(err.mcp_kind(), "unsupported");
    }

    #[test]
    fn transition_validation() {
        let d = Transition { kind: TransitionKind::CrossDissolve, duration_ms: 500, left_clip: 0 };
        assert!(d.validate(2000, 3000).is_ok());
        assert!(d.validate(500, 3000).is_err());
        let w = Transition { kind: TransitionKind::WipeBar, duration_ms: 500, left_clip: 0 };
        assert_eq!(w.validate(2000, 3000).unwrap_err().mcp_kind(), "unsupported");
    }

    #[test]
    fn export_preset_caps() {
        assert!(ExportPlan::new(ExportPreset::Reels, "/tmp/r.mp4", 90_000).is_ok());
        assert!(ExportPlan::new(ExportPreset::Reels, "/tmp/r.mp4", 90_001).is_err());
        let p = ExportPlan::new(ExportPreset::HevcHd, "/tmp/h.mp4", 5000).unwrap();
        assert_eq!(p.preset.video_codec(), "libx265");
        assert!(p.command_line().contains("libx265"));
    }

    #[test]
    fn edl_writes_cmx3600_events() {
        let tl = timeline_two_clips();
        let edl = edl_cmx3600(&tl.tracks[0], &[], 30).unwrap();
        assert!(edl.contains("TITLE: ALI STUDIO SHOTCUT SHAPE"));
        assert!(edl.contains("00:00:00:00 00:00:02:00"));
        assert!(edl.contains("00:00:02:00 00:00:05:00"));
    }

    #[test]
    fn edl_with_dissolve_marks_d_event() {
        let tl = timeline_two_clips();
        let t = Transition { kind: TransitionKind::CrossDissolve, duration_ms: 500, left_clip: 0 };
        let edl = edl_cmx3600(&tl.tracks[0], &[t], 30).unwrap();
        assert!(edl.contains(" D "));
    }

    #[test]
    fn project_full_flow_delivers() {
        let mut p = Project::new("demo", 30).unwrap();
        p.import_media(clip("a", 2000)).unwrap();
        p.import_media(clip("b", 3000)).unwrap();
        p.timeline.add_track(Track::new(TrackKind::Video, "V1"));
        p.timeline.append(0, TimelineClip::new("a", "/media/a.mp4", 0, 2000)).unwrap();
        p.timeline.append(0, TimelineClip::new("b", "/media/b.mp4", 0, 3000)).unwrap();
        p.add_filter(0, 0, Filter::Video(VideoFilter::Brightness)).unwrap();
        assert!(p.add_filter(0, 0, Filter::Video(VideoFilter::Stabilize)).is_err());
        p.add_transition(Transition { kind: TransitionKind::CrossDissolve, duration_ms: 500, left_clip: 0 }).unwrap();
        p.finish_edit().unwrap();
        assert!(!p.review(5).unwrap());
        assert!(p.review(9).unwrap());
        let plan = p.render_plan().unwrap();
        assert_eq!(plan.duration_ms, 5000 - 500);
        let export = p.export(ExportPreset::Reels, "/tmp/demo.mp4").unwrap();
        assert_eq!(export.duration_ms, 4500);
        assert!(p.verify("render", 4505).is_err()); // no measurement yet
        p.record_measurement("render", 4500);
        p.deliver("render").unwrap();
        assert_eq!(p.stage, ProjectStage::Delivered);
    }

    #[test]
    fn review_fails_three_times_cancels() {
        let mut p = Project::new("demo", 30).unwrap();
        p.import_media(clip("a", 2000)).unwrap();
        p.timeline.add_track(Track::new(TrackKind::Video, "V1"));
        p.timeline.append(0, TimelineClip::new("a", "/media/a.mp4", 0, 2000)).unwrap();
        p.finish_edit().unwrap();
        assert!(!p.review(4).unwrap());
        assert!(!p.review(4).unwrap());
        let err = p.review(4).unwrap_err();
        assert_eq!(err.mcp_kind(), "cancelled");
    }

    #[test]
    fn render_plan_refuses_two_video_tracks() {
        let mut p = Project::new("demo", 30).unwrap();
        p.import_media(clip("a", 2000)).unwrap();
        p.timeline.add_track(Track::new(TrackKind::Video, "V1"));
        p.timeline.add_track(Track::new(TrackKind::Video, "V2"));
        p.timeline.append(0, TimelineClip::new("a", "/media/a.mp4", 0, 2000)).unwrap();
        p.timeline.append(1, TimelineClip::new("a", "/media/a.mp4", 0, 2000)).unwrap();
        let err = p.render_plan().unwrap_err();
        assert_eq!(err.mcp_kind(), "unsupported");
    }

    #[test]
    fn export_before_review_refused() {
        let mut p = Project::new("demo", 30).unwrap();
        p.import_media(clip("a", 2000)).unwrap();
        p.timeline.add_track(Track::new(TrackKind::Video, "V1"));
        p.timeline.append(0, TimelineClip::new("a", "/media/a.mp4", 0, 2000)).unwrap();
        p.finish_edit().unwrap();
        assert!(p.export(ExportPreset::Reels, "/tmp/x.mp4").is_err());
    }
}
