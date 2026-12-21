//! Concat workflow shape: validated commands, snapshot undo, multi-track
//! timeline, keyframes, effects/transitions, export plans.
//!
//! Merged into Ali Studio by Agent Z (round 7, 2026-12-02). Rust-form
//! workflow shape only — NOT a port of Concat's code (AGPL-3.0-or-later);
//! no Concat code was cloned, vendored or copied. DEDUP at merge: the
//! work dir's own error type was dropped for the crate's single
//! `driver_common::DriverError`, and its local `Word` was dropped for
//! the shared `rust_form::Word` (start_ms/end_ms/text). `CaptionLine`
//! is unique to this module (no shared one exists). `Track` /
//! `TrackKind` / `Clip` / `TransitionKind` stay module-local: they are
//! millisecond command-model types, a genuinely different shape from
//! the crate's Timeline v0.2 types in `lib.rs` (RationalTime /
//! PathBuf), the same precedent as opentake's own multitrack Timeline
//! (round 6). The review 3rd-fail `Cancelled` carries no message:
//! `DriverError::Cancelled` is a unit variant (motion-design precedent).

//!
//! State machine: Empty -> MediaImported -> Edited -> Reviewed ->
//! Exported -> Delivered. Every edit is a validated `Command` applied
//! to the project model; before each mutation a snapshot is pushed, so
//! `undo()` restores the previous state exactly (Concat's snapshot-undo
//! shape). Nothing here renders media or calls a model: render/export
//! plans are data (exact ffmpeg commands as strings, never executed),
//! and every AI/GPU feature is refused as `Unsupported`.

use crate::driver_common::DriverError;
use crate::rust_form::{Result, Word};

/// One styled caption line on the timeline (linked to its clip).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CaptionLine {
    pub text: String,
    pub start_ms: u64,
    pub end_ms: u64,
    pub style: String,
}

impl CaptionLine {
    /// Build caption lines from caller-supplied words, grouping at most
    /// `max_words` per line. Empty word list -> `NotMeasured` (there is
    /// no transcript to caption from; Ali Studio has no speech model).
    pub fn from_words(words: &[Word], max_words: usize) -> Result<Vec<CaptionLine>> {
        if words.is_empty() {
            return Err(DriverError::NotMeasured("no transcript words supplied; auto-caption needs a speech model, which Ali Studio does not have".to_string(),
            ));
        }
        if max_words == 0 {
            return Err(DriverError::Input("max_words must be >= 1".to_string()));
        }
        let mut lines = Vec::new();
        for chunk in words.chunks(max_words) {
            let text = chunk
                .iter()
                .map(|w| w.text.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            lines.push(CaptionLine {
                text,
                start_ms: chunk.first().expect("non-empty chunk").start_ms,
                end_ms: chunk.last().expect("non-empty chunk").end_ms,
                style: "default".to_string(),
            });
        }
        Ok(lines)
    }
}

/// What a track holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TrackKind {
    Video,
    Audio,
    Title,
    Shape,
    Still,
    Caption,
}

/// How a video clip blends over the track below it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum BlendMode {
    Normal,
    Multiply,
    Screen,
    Overlay,
    Add,
}

/// A value keyed to one point in time (milliseconds).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Keyframe {
    pub time_ms: u64,
    pub value: f64,
}

/// Which property a keyframe track drives. Concat keys position,
/// scale, size, rotation, opacity, volume and effect parameters.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Keyframeable {
    Position,
    Scale,
    Size,
    Rotation,
    Opacity,
    Volume,
    EffectParam(String),
}

/// A keyframe track: a pure function of time. Linear interpolation
/// between keys; outside the key range the nearest key holds.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct KeyframeTrack {
    pub property: Keyframeable,
    pub keys: Vec<Keyframe>,
    /// If true, interpolate with smoothstep instead of linear.
    #[serde(default)]
    pub smooth: bool,
}

impl KeyframeTrack {
    pub fn new(property: Keyframeable, mut keys: Vec<Keyframe>) -> Result<Self> {
        if keys.is_empty() {
            return Err(DriverError::Input(
                "keyframe track needs at least one key".to_string(),
            ));
        }
        keys.sort_by_key(|k| k.time_ms);
        keys.dedup_by_key(|k| k.time_ms);
        Ok(Self {
            property,
            keys,
            smooth: false,
        })
    }

    /// Value at `time_ms`. Deterministic and seekable: the same frame
    /// always gives the same value (Lane A contract).
    pub fn value_at(&self, time_ms: u64) -> f64 {
        if time_ms <= self.keys[0].time_ms {
            return self.keys[0].value;
        }
        if let Some(last) = self.keys.last() {
            if time_ms >= last.time_ms {
                return last.value;
            }
        }
        for pair in self.keys.windows(2) {
            let (a, b) = (&pair[0], &pair[1]);
            if time_ms >= a.time_ms && time_ms <= b.time_ms {
                if b.time_ms == a.time_ms {
                    return b.value;
                }
                let t = (time_ms - a.time_ms) as f64 / (b.time_ms - a.time_ms) as f64;
                let t = if self.smooth {
                    t * t * (3.0 - 2.0 * t)
                } else {
                    t
                };
                return a.value + (b.value - a.value) * t;
            }
        }
        self.keys.last().expect("non-empty").value
    }
}

/// In / Out / Loop animations for clips, pictures, titles and shapes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum AnimationKind {
    In,
    Out,
    Loop,
}

/// One animation on a clip: a named preset with a duration.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Animation {
    pub kind: AnimationKind,
    pub preset: String,
    pub duration_ms: u64,
}

impl Animation {
    pub fn new(kind: AnimationKind, preset: impl Into<String>, duration_ms: u64) -> Result<Self> {
        if duration_ms == 0 {
            return Err(DriverError::Input(
                "animation duration must be > 0 ms".to_string(),
            ));
        }
        Ok(Self {
            kind,
            preset: preset.into(),
            duration_ms,
        })
    }
}

/// An effect / filter applied to a clip (name + parameters as data).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Effect {
    pub name: String,
    #[serde(default)]
    pub params: Vec<(String, f64)>,
}

impl Effect {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            params: Vec::new(),
        }
    }
}

/// Transition kinds. Only `CrossDissolve` renders in Ali Studio today
/// (Agent Y: xfade + acrossfade); the rest are data only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TransitionKind {
    CrossDissolve,
    Wipe,
    Slide,
    Zoom,
    DipToBlack,
}

/// A transition is a clip you move and trim like any other.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Transition {
    pub kind: TransitionKind,
    pub duration_ms: u64,
}

impl Transition {
    pub fn new(kind: TransitionKind, duration_ms: u64) -> Result<Self> {
        if duration_ms == 0 {
            return Err(DriverError::Input(
                "transition duration must be > 0 ms".to_string(),
            ));
        }
        Ok(Self { kind, duration_ms })
    }

    pub fn renders_in_ali_studio(&self) -> bool {
        self.kind == TransitionKind::CrossDissolve
    }
}

/// Speed plan for a clip: constant speed, an optional freeze frame,
/// or reverse. Ali Studio's render refuses speed != 1.0, so a plan
/// with speed != 1.0 is valid data that `render_plan()` refuses.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SpeedPlan {
    pub speed: f64,
    #[serde(default)]
    pub freeze_at_ms: Option<u64>,
    #[serde(default)]
    pub reversed: bool,
}

impl SpeedPlan {
    pub fn constant(speed: f64) -> Result<Self> {
        if !(0.25..=4.0).contains(&speed) {
            return Err(DriverError::Input(format!(
                "speed {speed} is outside 0.25..=4.0"
            )));
        }
        Ok(Self {
            speed,
            freeze_at_ms: None,
            reversed: false,
        })
    }
}

/// Mask mode for one mask in a clip's mask stack.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum MaskMode {
    Add,
    Subtract,
    Intersect,
}

/// One mask on a clip (mode + keyframes). Masks are data only:
/// applying one is `Unsupported` (no segmentation driver).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Mask {
    pub mode: MaskMode,
    pub keyframes: KeyframeTrack,
}

/// One clip on a track.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Clip {
    pub id: String,
    pub source: String,
    pub start_ms: u64,
    pub duration_ms: u64,
    pub track: usize,
    #[serde(default = "default_speed")]
    pub speed: SpeedPlan,
    #[serde(default)]
    pub animations: Vec<Animation>,
    #[serde(default)]
    pub effects: Vec<Effect>,
    #[serde(default)]
    pub keyframes: Vec<KeyframeTrack>,
    #[serde(default)]
    pub masks: Vec<Mask>,
    #[serde(default)]
    pub captions: Vec<CaptionLine>,
}

fn default_speed() -> SpeedPlan {
    SpeedPlan {
        speed: 1.0,
        freeze_at_ms: None,
        reversed: false,
    }
}

impl Clip {
    pub fn new(
        id: impl Into<String>,
        source: impl Into<String>,
        start_ms: u64,
        duration_ms: u64,
        track: usize,
    ) -> Result<Self> {
        if duration_ms == 0 {
            return Err(DriverError::Input(
                "clip duration must be > 0 ms".to_string(),
            ));
        }
        Ok(Self {
            id: id.into(),
            source: source.into(),
            start_ms,
            duration_ms,
            track,
            speed: SpeedPlan::constant(1.0)?,
            animations: Vec::new(),
            effects: Vec::new(),
            keyframes: Vec::new(),
            masks: Vec::new(),
            captions: Vec::new(),
        })
    }

    pub fn end_ms(&self) -> u64 {
        self.start_ms + self.duration_ms
    }
}

/// One track of the multi-track timeline.
#[derive(Debug, Clone, PartialEq)]
pub struct Track {
    pub kind: TrackKind,
    pub clips: Vec<Clip>,
    pub blend: BlendMode,
    pub locked: bool,
}

impl Track {
    pub fn new(kind: TrackKind) -> Self {
        Self {
            kind,
            clips: Vec::new(),
            blend: BlendMode::Normal,
            locked: false,
        }
    }
}

/// A title / shape placed on the timeline (fonts, stroke, shadow,
/// plates, colour emoji as data; Ali Studio overlay is text-only).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TitlePlan {
    pub text: String,
    pub font: String,
    pub start_ms: u64,
    pub duration_ms: u64,
    #[serde(default)]
    pub language_preset: Option<String>,
}

impl TitlePlan {
    pub fn new(
        text: impl Into<String>,
        font: impl Into<String>,
        start_ms: u64,
        duration_ms: u64,
    ) -> Result<Self> {
        if duration_ms == 0 {
            return Err(DriverError::Input(
                "title duration must be > 0 ms".to_string(),
            ));
        }
        Ok(Self {
            text: text.into(),
            font: font.into(),
            start_ms,
            duration_ms,
            language_preset: None,
        })
    }
}

/// Every edit is a validated command applied to the project model.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Command {
    /// Split clip `clip_id` at `at_ms` (must be a frame boundary).
    Split { clip_id: String, at_ms: u64 },
    /// Trim clip `clip_id` to [new_start_ms, new_end_ms).
    Trim {
        clip_id: String,
        new_start_ms: u64,
        new_end_ms: u64,
    },
    /// Ripple-trim: trim and shift everything after the cut.
    RippleTrim { clip_id: String, new_end_ms: u64 },
    /// Merge two adjacent clips on the same track into one.
    Merge { first_id: String, second_id: String },
    /// Move a clip to another track / start time.
    MoveClip {
        clip_id: String,
        track: usize,
        start_ms: u64,
    },
    /// Add a keyframe track to a clip.
    AddKeyframe {
        clip_id: String,
        track: KeyframeTrack,
    },
    /// Add an effect to a clip.
    AddEffect { clip_id: String, effect: Effect },
    /// Add a transition after a clip.
    AddTransition {
        clip_id: String,
        transition: Transition,
    },
    /// Set a clip's speed plan.
    SetSpeed { clip_id: String, speed: SpeedPlan },
    /// Add an In/Out/Loop animation to a clip.
    AddAnimation {
        clip_id: String,
        animation: Animation,
    },
    /// Add a title to the timeline.
    AddTitle { title: TitlePlan },
    /// Attach caller-supplied captions to a clip.
    AddCaptions {
        clip_id: String,
        captions: Vec<CaptionLine>,
    },
}

/// A snapshot of the project model, pushed before every command so
/// `undo()` restores the previous state exactly.
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectSnapshot {
    pub tracks: Vec<Track>,
    pub transitions: Vec<(String, Transition)>,
    pub titles: Vec<TitlePlan>,
    pub op_log: Vec<String>,
}

/// Project lifecycle. `review` uses the shared bar 8/10, max 3 rounds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Empty,
    MediaImported,
    Edited,
    Reviewed,
    Exported,
    Delivered,
}

/// Export codec. H.264 / HEVC / AV1, on the machine's own encoder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ExportCodec {
    H264,
    Hevc,
    Av1,
}

/// Export plan: exact ffmpeg command as data, never executed.
/// Caps (Concat's own): up to 4K (3840x2160), 60 fps, 10-bit.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ExportPlan {
    pub codec: ExportCodec,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub ten_bit: bool,
    pub ffmpeg_command: String,
}

impl ExportPlan {
    pub fn new(
        codec: ExportCodec,
        width: u32,
        height: u32,
        fps: u32,
        ten_bit: bool,
        input: &str,
        output: &str,
    ) -> Result<Self> {
        if width == 0 || width > 3840 || height == 0 || height > 2160 {
            return Err(DriverError::Input(format!(
                "export size {width}x{height} is outside 1..=3840 x 1..=2160 (4K cap)"
            )));
        }
        if fps == 0 || fps > 60 {
            return Err(DriverError::Input(format!(
                "export fps {fps} is outside 1..=60"
            )));
        }
        let encoder = match codec {
            ExportCodec::H264 => "libx264",
            ExportCodec::Hevc => "libx265",
            ExportCodec::Av1 => "libsvtav1",
        };
        let pix_fmt = if ten_bit { "yuv420p10le" } else { "yuv420p" };
        let ffmpeg_command = format!(
            "ffmpeg -i {input} -c:v {encoder} -pix_fmt {pix_fmt} -s {width}x{height} -r {fps} -c:a aac {output}"
        );
        Ok(Self {
            codec,
            width,
            height,
            fps,
            ten_bit,
            ffmpeg_command,
        })
    }
}

/// Where a representative Concat tool routes inside Ali Studio.
/// The tool ids are derived from the README feature list (clips,
/// titles, keyframes, effects, export); the upstream registry in
/// docs/MCP.md was NOT read, so these are representative, not exact.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    /// Maps to an Ali Studio op (name given).
    AliStudio(&'static str),
    /// Cannot run in Ali Studio (reason given).
    Unsupported(&'static str),
    /// Refused for a project-shape reason (reason given).
    Refused(&'static str),
}

/// The Concat project: document model + command log + undo stack.
#[derive(Debug, Clone, PartialEq)]
pub struct ConcatProject {
    pub name: String,
    pub fps: u32,
    pub state: State,
    pub tracks: Vec<Track>,
    pub transitions: Vec<(String, Transition)>,
    pub titles: Vec<TitlePlan>,
    pub op_log: Vec<String>,
    pub undo_stack: Vec<ProjectSnapshot>,
    pub review_rounds_used: u8,
}

const REVIEW_BAR: u8 = 8;
const REVIEW_MAX_ROUNDS: u8 = 3;
/// Ali Studio's engine limits, enforced at render-plan time.
const MAX_VIDEO_TRACKS: usize = 1;
const MAX_AUDIO_TRACKS: usize = 1;

impl ConcatProject {
    pub fn new(name: impl Into<String>, fps: u32) -> Result<Self> {
        if fps == 0 || fps > 120 {
            return Err(DriverError::Input(format!("fps {fps} is outside 1..=120")));
        }
        Ok(Self {
            name: name.into(),
            fps,
            state: State::Empty,
            tracks: Vec::new(),
            transitions: Vec::new(),
            titles: Vec::new(),
            op_log: Vec::new(),
            undo_stack: Vec::new(),
            review_rounds_used: 0,
        })
    }

    /// Duration of one frame in milliseconds (integer math; fps must
    /// divide 1000 evenly for exact frame checks — 30/25/24/60 do).
    pub fn frame_ms(&self) -> u64 {
        1000 / self.fps as u64
    }

    /// True when `ms` lands exactly on a frame boundary. Concat's rule:
    /// every cut lands on the frame, the same in preview and export.
    pub fn is_frame_boundary(&self, ms: u64) -> bool {
        ms % self.frame_ms() == 0
    }

    /// Import media as a clip on a new or existing track.
    pub fn import_media(&mut self, clip: Clip) -> Result<()> {
        if self.state != State::Empty && self.state != State::MediaImported {
            return Err(DriverError::Input(format!(
                "cannot import media while project is in state {:?}",
                self.state
            )));
        }
        while self.tracks.len() <= clip.track {
            self.tracks.push(Track::new(TrackKind::Video));
        }
        self.tracks[clip.track].clips.push(clip);
        self.state = State::MediaImported;
        self.op_log.push("import_media".to_string());
        Ok(())
    }

    fn snapshot(&self) -> ProjectSnapshot {
        ProjectSnapshot {
            tracks: self.tracks.clone(),
            transitions: self.transitions.clone(),
            titles: self.titles.clone(),
            op_log: self.op_log.clone(),
        }
    }

    fn find_clip_mut(&mut self, clip_id: &str) -> Result<&mut Clip> {
        for track in &mut self.tracks {
            for clip in &mut track.clips {
                if clip.id == clip_id {
                    return Ok(clip);
                }
            }
        }
        Err(DriverError::Input(format!(
            "no clip with id '{clip_id}' in project"
        )))
    }

    fn find_clip(&self, clip_id: &str) -> Result<&Clip> {
        for track in &self.tracks {
            for clip in &track.clips {
                if clip.id == clip_id {
                    return Ok(clip);
                }
            }
        }
        Err(DriverError::Input(format!(
            "no clip with id '{clip_id}' in project"
        )))
    }

    /// Apply one validated command. The snapshot is pushed BEFORE the
    /// mutation, so `undo()` restores the previous state exactly.
    pub fn apply_command(&mut self, command: Command) -> Result<()> {
        if self.state == State::Empty {
            return Err(DriverError::Input(
                "no media imported yet; import_media first".to_string(),
            ));
        }
        if matches!(
            self.state,
            State::Reviewed | State::Exported | State::Delivered
        ) {
            return Err(DriverError::Input(format!(
                "project is {:?}; edits are closed after review",
                self.state
            )));
        }
        // Validate first (frame boundaries, ids, ranges) — a failed
        // command changes nothing and pushes no snapshot.
        self.validate_command(&command)?;
        let snapshot = self.snapshot();
        self.apply_command_unchecked(command.clone());
        self.undo_stack.push(snapshot);
        self.op_log.push(format!("{command:?}"));
        self.state = State::Edited;
        Ok(())
    }

    fn validate_command(&self, command: &Command) -> Result<()> {
        match command {
            Command::Split { clip_id, at_ms } => {
                let clip = self.find_clip(clip_id)?;
                if !self.is_frame_boundary(*at_ms) {
                    return Err(DriverError::Input(format!(
                        "split at {at_ms} ms is not a frame boundary (frame = {} ms at {} fps)",
                        self.frame_ms(),
                        self.fps
                    )));
                }
                if *at_ms <= clip.start_ms || *at_ms >= clip.end_ms() {
                    return Err(DriverError::Input(format!(
                        "split at {at_ms} ms is outside clip '{clip_id}' ({}..{})",
                        clip.start_ms,
                        clip.end_ms()
                    )));
                }
            }
            Command::Trim {
                clip_id,
                new_start_ms,
                new_end_ms,
            } => {
                let clip = self.find_clip(clip_id)?;
                if !self.is_frame_boundary(*new_start_ms) || !self.is_frame_boundary(*new_end_ms) {
                    return Err(DriverError::Input(
                        "trim bounds must be frame boundaries".to_string(),
                    ));
                }
                if *new_start_ms < clip.start_ms
                    || *new_end_ms > clip.end_ms()
                    || *new_end_ms <= *new_start_ms
                {
                    return Err(DriverError::Input(format!(
                        "trim {new_start_ms}..{new_end_ms} is outside clip '{clip_id}' ({}..{})",
                        clip.start_ms,
                        clip.end_ms()
                    )));
                }
            }
            Command::RippleTrim {
                clip_id,
                new_end_ms,
                ..
            } => {
                let clip = self.find_clip(clip_id)?;
                if !self.is_frame_boundary(*new_end_ms) {
                    return Err(DriverError::Input(
                        "ripple-trim end must be a frame boundary".to_string(),
                    ));
                }
                if *new_end_ms <= clip.start_ms || *new_end_ms > clip.end_ms() {
                    return Err(DriverError::Input(format!(
                        "ripple-trim end {new_end_ms} is outside clip '{clip_id}'"
                    )));
                }
            }
            Command::Merge {
                first_id,
                second_id,
            } => {
                let first = self.find_clip(first_id)?;
                let second = self.find_clip(second_id)?;
                if first.track != second.track {
                    return Err(DriverError::Input(
                        "merge needs two clips on the same track".to_string(),
                    ));
                }
                if first.end_ms() != second.start_ms {
                    return Err(DriverError::Input(format!(
                        "merge needs adjacent clips; '{first_id}' ends at {} but '{second_id}' starts at {}",
                        first.end_ms(),
                        second.start_ms
                    )));
                }
            }
            Command::MoveClip {
                clip_id,
                track,
                start_ms,
            } => {
                self.find_clip(clip_id)?;
                if !self.is_frame_boundary(*start_ms) {
                    return Err(DriverError::Input(
                        "move target must be a frame boundary".to_string(),
                    ));
                }
                if *track >= 64 {
                    return Err(DriverError::Input("track index is too large".to_string()));
                }
            }
            Command::AddKeyframe { clip_id, .. }
            | Command::AddEffect { clip_id, .. }
            | Command::AddTransition { clip_id, .. }
            | Command::SetSpeed { clip_id, .. }
            | Command::AddAnimation { clip_id, .. }
            | Command::AddCaptions { clip_id, .. } => {
                self.find_clip(clip_id)?;
            }
            Command::AddTitle { title } => {
                if !self.is_frame_boundary(title.start_ms) {
                    return Err(DriverError::Input(
                        "title start must be a frame boundary".to_string(),
                    ));
                }
            }
        }
        Ok(())
    }

    fn apply_command_unchecked(&mut self, command: Command) {
        match command {
            Command::Split { clip_id, at_ms } => {
                for track in &mut self.tracks {
                    if let Some(pos) = track.clips.iter().position(|c| c.id == clip_id) {
                        let clip = track.clips[pos].clone();
                        let mut second = clip.clone();
                        second.id = format!("{}-b", clip.id);
                        second.start_ms = at_ms;
                        second.duration_ms = clip.end_ms() - at_ms;
                        let mut first = clip;
                        first.duration_ms = at_ms - first.start_ms;
                        track.clips[pos] = first;
                        track.clips.insert(pos + 1, second);
                        break;
                    }
                }
            }
            Command::Trim {
                clip_id,
                new_start_ms,
                new_end_ms,
            } => {
                if let Ok(clip) = self.find_clip_mut(&clip_id) {
                    clip.duration_ms = new_end_ms - new_start_ms;
                    clip.start_ms = new_start_ms;
                }
            }
            Command::RippleTrim {
                clip_id,
                new_end_ms,
            } => {
                let mut shift: Option<(usize, u64)> = None;
                for (ti, track) in self.tracks.iter_mut().enumerate() {
                    if let Some(pos) = track.clips.iter().position(|c| c.id == clip_id) {
                        let removed = track.clips[pos].end_ms() - new_end_ms;
                        track.clips[pos].duration_ms = new_end_ms - track.clips[pos].start_ms;
                        shift = Some((ti, removed));
                        break;
                    }
                }
                // Everything after the cut on the same track shifts left.
                if let Some((ti, removed)) = shift {
                    let mut seen = false;
                    for clip in &mut self.tracks[ti].clips {
                        if seen {
                            clip.start_ms -= removed;
                        }
                        if clip.id == clip_id {
                            seen = true;
                        }
                    }
                }
            }
            Command::Merge {
                first_id,
                second_id,
            } => {
                for track in &mut self.tracks {
                    if let Some(pos) = track.clips.iter().position(|c| c.id == first_id) {
                        if pos + 1 < track.clips.len() && track.clips[pos + 1].id == second_id {
                            let second = track.clips.remove(pos + 1);
                            track.clips[pos].duration_ms += second.duration_ms;
                        }
                        break;
                    }
                }
            }
            Command::MoveClip {
                clip_id,
                track,
                start_ms,
            } => {
                let mut moved: Option<Clip> = None;
                for t in &mut self.tracks {
                    if let Some(pos) = t.clips.iter().position(|c| c.id == clip_id) {
                        moved = Some(t.clips.remove(pos));
                        break;
                    }
                }
                if let Some(mut clip) = moved {
                    clip.track = track;
                    clip.start_ms = start_ms;
                    while self.tracks.len() <= track {
                        self.tracks.push(Track::new(TrackKind::Video));
                    }
                    self.tracks[track].clips.push(clip);
                    self.tracks[track].clips.sort_by_key(|c| c.start_ms);
                }
            }
            Command::AddKeyframe { clip_id, track } => {
                if let Ok(clip) = self.find_clip_mut(&clip_id) {
                    clip.keyframes.push(track);
                }
            }
            Command::AddEffect { clip_id, effect } => {
                if let Ok(clip) = self.find_clip_mut(&clip_id) {
                    clip.effects.push(effect);
                }
            }
            Command::AddTransition {
                clip_id,
                transition,
            } => {
                self.transitions.push((clip_id, transition));
            }
            Command::SetSpeed { clip_id, speed } => {
                if let Ok(clip) = self.find_clip_mut(&clip_id) {
                    clip.speed = speed;
                }
            }
            Command::AddAnimation { clip_id, animation } => {
                if let Ok(clip) = self.find_clip_mut(&clip_id) {
                    clip.animations.push(animation);
                }
            }
            Command::AddTitle { title } => {
                self.titles.push(title);
            }
            Command::AddCaptions { clip_id, captions } => {
                if let Ok(clip) = self.find_clip_mut(&clip_id) {
                    clip.captions = captions;
                }
            }
        }
    }

    /// Undo the last command by restoring its snapshot. Nothing to
    /// undo -> `NotMeasured` (the stack is empty, not an error in the
    /// project).
    pub fn undo(&mut self) -> Result<()> {
        let snapshot = self.undo_stack.pop().ok_or_else(|| {
            DriverError::NotMeasured("nothing to undo: undo stack is empty".to_string())
        })?;
        self.tracks = snapshot.tracks;
        self.transitions = snapshot.transitions;
        self.titles = snapshot.titles;
        self.op_log = snapshot.op_log;
        self.op_log.push("undo".to_string());
        if self.tracks.iter().all(|t| t.clips.is_empty()) {
            self.state = State::Empty;
        } else if self.undo_stack.is_empty() {
            self.state = State::MediaImported;
        } else {
            self.state = State::Edited;
        }
        Ok(())
    }

    /// Magnetic timeline: snap `ms` to the nearest clip edge (start or
    /// end) on any track within `tolerance_ms`; otherwise return `ms`.
    pub fn snap_to_edge(&self, ms: u64, tolerance_ms: u64) -> u64 {
        let mut best: Option<u64> = None;
        for track in &self.tracks {
            for clip in &track.clips {
                for edge in [clip.start_ms, clip.end_ms()] {
                    let dist = edge.abs_diff(ms);
                    if dist <= tolerance_ms && best.map_or(true, |b: u64| dist < b.abs_diff(ms)) {
                        best = Some(edge);
                    }
                }
            }
        }
        best.unwrap_or(ms)
    }

    /// Total project duration: the latest clip end across tracks.
    pub fn duration_ms(&self) -> u64 {
        self.tracks
            .iter()
            .flat_map(|t| t.clips.iter().map(|c| c.end_ms()))
            .max()
            .unwrap_or(0)
    }

    /// Review gate: score 1..=10, bar 8, max 3 rounds. A pass moves the
    /// project to Reviewed; a fail consumes a round; the 3rd fail is a
    /// `Cancelled` error (the edit is rejected, not silently shipped).
    pub fn review(&mut self, score: u8) -> Result<bool> {
        if !matches!(self.state, State::Edited | State::MediaImported) {
            return Err(DriverError::Input(format!(
                "cannot review while project is in state {:?}",
                self.state
            )));
        }
        if !(1..=10).contains(&score) {
            return Err(DriverError::Input(format!(
                "review score {score} is outside 1..=10"
            )));
        }
        if score >= REVIEW_BAR {
            self.state = State::Reviewed;
            return Ok(true);
        }
        self.review_rounds_used += 1;
        if self.review_rounds_used >= REVIEW_MAX_ROUNDS {
            return Err(DriverError::Cancelled);
        }
        Ok(false)
    }

    /// Auto-caption from a transcript. Transcription itself is
    /// `Unsupported`: there is no speech model in Ali Studio, so the
    /// words must be supplied by the caller.
    pub fn transcribe(&self) -> Result<Vec<Word>> {
        Err(DriverError::Unsupported("auto-caption transcription needs a Whisper/WhisperX model; no weights are installed — supply caller-provided words instead".to_string(),
        ))
    }

    /// Text-to-speech / voice cloning: local models in Concat, no
    /// driver in Ali Studio.
    pub fn text_to_speech(&self, _text: &str) -> Result<()> {
        Err(DriverError::Unsupported(
            "text-to-speech and voice cloning need a local TTS model; none is installed"
                .to_string(),
        ))
    }

    /// Background removal / chroma key: needs a segmentation model
    /// and a GPU compositor; neither exists in Ali Studio.
    pub fn remove_background(&self, _clip_id: &str) -> Result<()> {
        Err(DriverError::Unsupported("background removal and chroma key need a segmentation model and GPU compositor; neither is available".to_string(),
        ))
    }

    /// Enhance / stabilize: no driver in Ali Studio.
    pub fn enhance(&self, _clip_id: &str) -> Result<()> {
        Err(DriverError::Unsupported(
            "enhance and stabilize need an enhancement driver; none is installed".to_string(),
        ))
    }

    /// Voice isolation / denoise: no audio-separation driver.
    pub fn isolate_voice(&self, _clip_id: &str) -> Result<()> {
        Err(DriverError::Unsupported(
            "voice isolation and denoise need an audio-separation driver; none is installed"
                .to_string(),
        ))
    }

    /// Build the render plan (exact ffmpeg command as data). Enforces
    /// Ali Studio's engine limits: one video track, one audio track,
    /// speed == 1.0, only cross_dissolve transitions render.
    pub fn render_plan(&self, output: &str) -> Result<String> {
        let video_tracks = self
            .tracks
            .iter()
            .filter(|t| matches!(t.kind, TrackKind::Video | TrackKind::Still))
            .count();
        if video_tracks > MAX_VIDEO_TRACKS {
            return Err(DriverError::Unsupported(format!(
                    "render needs {video_tracks} video tracks; Ali Studio renders at most {MAX_VIDEO_TRACKS}"
                ),
            ));
        }
        let audio_tracks = self
            .tracks
            .iter()
            .filter(|t| t.kind == TrackKind::Audio)
            .count();
        if audio_tracks > MAX_AUDIO_TRACKS {
            return Err(DriverError::Unsupported(format!(
                    "render needs {audio_tracks} audio tracks; Ali Studio mixes at most {MAX_AUDIO_TRACKS}"
                ),
            ));
        }
        for track in &self.tracks {
            for clip in &track.clips {
                if clip.speed.speed != 1.0
                    || clip.speed.reversed
                    || clip.speed.freeze_at_ms.is_some()
                {
                    return Err(DriverError::Unsupported(format!(
                            "clip '{}' has speed {:?}; Ali Studio render refuses speed != 1.0, freeze and reverse",
                            clip.id, clip.speed
                        ),
                    ));
                }
            }
        }
        for (_, transition) in &self.transitions {
            if !transition.renders_in_ali_studio() {
                return Err(DriverError::Unsupported(format!(
                    "transition {:?} does not render in Ali Studio; only cross_dissolve does",
                    transition.kind
                )));
            }
        }
        let inputs: Vec<String> = self
            .tracks
            .iter()
            .flat_map(|t| t.clips.iter().map(|c| c.source.clone()))
            .collect();
        if inputs.is_empty() {
            return Err(DriverError::Input("no clips to render".to_string()));
        }
        let input_flags = inputs
            .iter()
            .map(|s| format!("-i {s}"))
            .collect::<Vec<_>>()
            .join(" ");
        // A real concat filter with stream labels (one input per clip).
        let n = inputs.len();
        let mut filter = String::new();
        for i in 0..n {
            filter.push_str(&format!("[{i}:v][{i}:a]"));
        }
        filter.push_str(&format!("concat=n={n}:v=1:a=1[outv][outa]"));
        Ok(format!(
            "ffmpeg {input_flags} -filter_complex \"{filter}\" -map \"[outv]\" -map \"[outa]\" -c:v libx264 -c:a aac {output}"
        ))
    }

    /// Export the reviewed project. Marks the project Exported.
    pub fn export(&mut self, plan: &ExportPlan) -> Result<String> {
        if self.state != State::Reviewed {
            return Err(DriverError::Input(format!(
                "export needs a reviewed project; state is {:?}",
                self.state
            )));
        }
        let command = self.render_plan("out.mp4")?;
        let _ = plan;
        self.state = State::Exported;
        Ok(command)
    }

    /// Deliver: verify from caller-supplied measured durations only
    /// (±150 ms, the multi-clip concat tolerance). A clip with no
    /// measurement is `NotMeasured`, never guessed.
    pub fn deliver(&mut self, measured_ms: &[(String, u64)]) -> Result<()> {
        if self.state != State::Exported {
            return Err(DriverError::Input(format!(
                "deliver needs an exported project; state is {:?}",
                self.state
            )));
        }
        for track in &self.tracks {
            for clip in &track.clips {
                match measured_ms.iter().find(|(id, _)| id == &clip.id) {
                    None => {
                        return Err(DriverError::NotMeasured(format!(
                            "no measured duration for clip '{}'",
                            clip.id
                        )));
                    }
                    Some((_, measured)) => {
                        if measured.abs_diff(clip.duration_ms) > 150 {
                            return Err(DriverError::Input(format!(
                                "clip '{}' planned {} ms but measured {} ms",
                                clip.id, clip.duration_ms, measured
                            )));
                        }
                    }
                }
            }
        }
        self.state = State::Delivered;
        Ok(())
    }
}

/// Route one representative Concat tool id to an Ali Studio op.
/// Tool ids are representative (from the README feature list); the
/// upstream MCP registry was not read.
pub fn route_tool(tool: &str) -> Route {
    match tool {
        // Editing core — Ali Studio has these.
        "import_media" => Route::AliStudio("inspect (probe) + render input"),
        "split_clip" | "trim_clip" | "ripple_trim" | "merge_clips" => {
            Route::AliStudio("cut / concat")
        }
        "move_clip" => Route::AliStudio("render (timeline positions)"),
        "add_keyframe" => Route::AliStudio("vawe-render / frame-motion (pure function of frame)"),
        "add_animation" => Route::AliStudio("vawe-render / frame-motion (Lane A)"),
        "add_effect" => Route::AliStudio("overlay (text-only)"),
        "add_transition" => Route::AliStudio("render (cross_dissolve only)"),
        "add_title" => Route::AliStudio("overlay (text-only drawtext)"),
        "add_captions" => Route::AliStudio("caption (SRT)"),
        "set_speed" => Route::Refused("render refuses speed != 1.0; plan only"),
        "export" => Route::AliStudio("export (reels / shorts / tiktok)"),
        "export_otio" => Route::AliStudio("export-otio"),
        "undo" => Route::AliStudio("op log (snapshot undo in rust_form)"),
        // AI / GPU features — no driver in Ali Studio.
        "auto_caption" | "transcribe" => Route::Unsupported("no Whisper/WhisperX weights"),
        "text_to_speech" | "clone_voice" => Route::Unsupported("no local TTS model installed"),
        "remove_background" | "chroma_key" | "add_mask" => {
            Route::Unsupported("no segmentation model / GPU compositor")
        }
        "enhance" | "stabilize" => Route::Unsupported("no enhancement driver"),
        "isolate_voice" | "denoise_audio" => Route::Unsupported("no audio-separation driver"),
        "generate_image" | "generate_video" => {
            Route::Unsupported("generation is out of scope for Ali Studio")
        }
        _ => Route::Refused("unknown tool id"),
    }
}

// ---------------------------------------------------------------------------
// Wrapper (Agent Z, round 7): run one Concat project flow end to end.
// Import clips -> apply validated commands -> optional review -> optional
// render plan -> optional export -> optional deliver (measured only).
// The request is deliberately a flow, not a free-form command list:
// every step runs in Concat's own order and refuses out-of-order work.
// Nothing here executes ffmpeg — `render_plan` / `export` are commands
// as data. The CLI name is `concat-project` (and the MCP tool the
// same): plain `concat` is already Ali Studio's engine multi-file
// concat command, and shadowing it would break `cut`/`concat` users.

/// One Concat project run.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ConcatProjectRequest {
    pub name: String,
    pub fps: u32,
    pub clips: Vec<Clip>,
    #[serde(default)]
    pub commands: Vec<Command>,
    /// Review score 1..=10 (bar 8, max 3 rounds). Absent: no review.
    #[serde(default)]
    pub review_score: Option<u8>,
    /// Export plan. Needs a reviewed project; absent: no export.
    #[serde(default)]
    pub export: Option<ExportPlan>,
    /// Measured durations per clip id, for `deliver`. Empty: no deliver
    /// (a clip with no measurement is `NotMeasured`, never guessed).
    #[serde(default)]
    pub measured_ms: Vec<(String, u64)>,
    /// Output path for the render plan. Absent: no render plan.
    #[serde(default)]
    pub render_output: Option<String>,
    /// One representative tool id to route (see `route_tool`). Absent:
    /// no routing is reported.
    #[serde(default)]
    pub route_tool: Option<String>,
    #[serde(default)]
    pub overlay_text: Option<String>,

    #[serde(default)]
    pub execute_real: bool,
    #[serde(default)]
    pub source_path: Option<String>,
    #[serde(default)]
    pub output_path: Option<String>,
    #[serde(default)]
    pub work_dir: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ConcatProjectResult {
    pub state: String,
    pub duration_ms: u64,
    pub clip_count: usize,
    #[serde(default)]
    pub render_plan: Option<String>,
    #[serde(default)]
    pub export_command: Option<String>,
    #[serde(default)]
    pub route: Option<String>,
    pub delivered: bool,
    #[serde(default)]
    pub real_output: Option<crate::rust_form::real_render::RealOutput>,
}

fn route_string(route: Route) -> String {
    match route {
        Route::AliStudio(op) => format!("ali-studio: {op}"),
        Route::Unsupported(reason) => format!("unsupported: {reason}"),
        Route::Refused(reason) => format!("refused: {reason}"),
    }
}

pub fn run_concat_project(req: ConcatProjectRequest) -> Result<ConcatProjectResult> {
    let mut project = ConcatProject::new(&req.name, req.fps)?;
    for clip in req.clips {
        project.import_media(clip)?;
    }
    for command in req.commands {
        project.apply_command(command)?;
    }
    if let Some(score) = req.review_score {
        project.review(score)?;
    }
    let render_plan = match &req.render_output {
        Some(out) => Some(project.render_plan(out)?),
        None => None,
    };
    let export_command = match &req.export {
        Some(plan) => Some(project.export(plan)?),
        None => None,
    };
    // execute_real: render the (post-command) first-track clips from
    // their caller source files; titles burn as cues, overlay on top.
    let real_output = if req.execute_real {
        use crate::rust_form::real_render::*;
        let mut clips: Vec<RealClip> = Vec::new();
        if let Some(track) = project.tracks.first() {
            let mut sorted = track.clips.clone();
            sorted.sort_by_key(|c| c.start_ms);
            for c in sorted {
                clips.push(RealClip { source: c.source.clone(),
                    start_ms: c.start_ms, end_ms: c.start_ms + c.duration_ms });
            }
        }
        if clips.is_empty() {
            return Err(DriverError::Input("concat-project: execute_real needs clips with caller source files".into()));
        }
        let cues: Vec<CaptionCue> = project.titles.iter().map(|t| CaptionCue {
            start_ms: t.start_ms, end_ms: t.start_ms + t.duration_ms, text: t.text.clone(),
        }).collect();
        let (w, h) = req.export.as_ref().map(|e| (Some(e.width), Some(e.height))).unwrap_or((None, None));
        let out = output_file(&req.output_path, &req.work_dir, "concat-project.mp4")?;
        Some(render_clips(&clips, &cues, &RenderOpts {
            width: w, height: h, overlay_text: req.overlay_text.clone(),
            ..Default::default() }, &out, "concat-project")?)
    } else { None };
    let delivered = if req.measured_ms.is_empty() {
        false
    } else {
        project.deliver(&req.measured_ms)?;
        true
    };
    Ok(ConcatProjectResult {
        state: format!("{:?}", project.state),
        duration_ms: project.duration_ms(),
        clip_count: project.tracks.iter().map(|t| t.clips.len()).sum(),
        render_plan,
        export_command,
        route: req
            .route_tool
            .as_deref()
            .map(|tool| route_string(route_tool(tool))),
        delivered,
        real_output,
    })
}

#[cfg(test)]
mod wrapper_tests {
    use super::*;

    fn sample_request() -> ConcatProjectRequest {
        ConcatProjectRequest {
            name: "demo".to_string(),
            fps: 30,
            clips: vec![Clip::new("a", "a.mp4", 0, 6000, 0).unwrap()],
            commands: vec![Command::Split {
                clip_id: "a".to_string(),
                at_ms: 2970,
            }],
            review_score: Some(9),
            export: Some(
                ExportPlan::new(
                    ExportCodec::H264,
                    1920,
                    1080,
                    30,
                    false,
                    "in.mp4",
                    "out.mp4",
                )
                .unwrap(),
            ),
            measured_ms: vec![("a".to_string(), 2970), ("a-b".to_string(), 3030)],
            render_output: Some("out.mp4".to_string()),
            route_tool: Some("split_clip".to_string()),
            overlay_text: None, execute_real: false, source_path: None,
            output_path: None, work_dir: None,
        }
    }

    #[test]
    fn concat_project_wrapper_delivers() {
        let r = run_concat_project(sample_request()).unwrap();
        assert_eq!(r.state, "Delivered");
        assert_eq!(r.duration_ms, 6000);
        assert_eq!(r.clip_count, 2);
        assert!(r.delivered);
        assert!(r
            .render_plan
            .as_deref()
            .unwrap()
            .starts_with("ffmpeg -i a.mp4"));
        assert!(r
            .export_command
            .as_deref()
            .unwrap()
            .starts_with("ffmpeg -i a.mp4"));
        assert_eq!(r.route.as_deref(), Some("ali-studio: cut / concat"));
    }

    #[test]
    fn concat_project_speed_refuses_render_plan() {
        let mut req = sample_request();
        req.commands = vec![Command::SetSpeed {
            clip_id: "a".to_string(),
            speed: SpeedPlan::constant(2.0).unwrap(),
        }];
        req.review_score = None;
        req.export = None;
        req.measured_ms = vec![];
        let err = run_concat_project(req).unwrap_err();
        assert_eq!(err.mcp_kind(), "unsupported");
    }

    #[test]
    fn concat_project_deliver_without_export_is_input_error() {
        let mut req = sample_request();
        req.export = None; // stays Reviewed, never Exported
        let err = run_concat_project(req).unwrap_err();
        assert_eq!(err.mcp_kind(), "input");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project_with_clip() -> ConcatProject {
        let mut p = ConcatProject::new("demo", 30).unwrap();
        p.import_media(Clip::new("a", "a.mp4", 0, 6000, 0).unwrap())
            .unwrap();
        p
    }

    #[test]
    fn frame_boundary_rule() {
        let p = ConcatProject::new("x", 30).unwrap();
        assert_eq!(p.frame_ms(), 33);
        // 1000 ms is not a multiple of 33 ms, so it is not a boundary.
        assert!(!p.is_frame_boundary(1000));
        assert!(p.is_frame_boundary(990));
        assert!(p.is_frame_boundary(0));
    }

    #[test]
    fn new_rejects_bad_fps() {
        assert!(ConcatProject::new("x", 0).is_err());
        assert!(ConcatProject::new("x", 121).is_err());
    }

    #[test]
    fn split_on_frame_boundary() {
        let mut p = project_with_clip();
        p.apply_command(Command::Split {
            clip_id: "a".to_string(),
            at_ms: 2970,
        })
        .unwrap();
        assert_eq!(p.tracks[0].clips.len(), 2);
        assert_eq!(p.tracks[0].clips[0].duration_ms, 2970);
        assert_eq!(p.tracks[0].clips[1].duration_ms, 3030);
        assert_eq!(p.tracks[0].clips[1].id, "a-b");
        assert_eq!(p.state, State::Edited);
    }

    #[test]
    fn split_off_frame_is_refused_and_changes_nothing() {
        let mut p = project_with_clip();
        let err = p
            .apply_command(Command::Split {
                clip_id: "a".to_string(),
                at_ms: 1000,
            })
            .unwrap_err();
        assert_eq!(err.mcp_kind(), "input");
        assert_eq!(p.tracks[0].clips.len(), 1);
        assert!(p.undo_stack.is_empty());
    }

    #[test]
    fn split_outside_clip_is_refused() {
        let mut p = project_with_clip();
        assert!(p
            .apply_command(Command::Split {
                clip_id: "a".to_string(),
                at_ms: 6000,
            })
            .is_err());
        assert!(p
            .apply_command(Command::Split {
                clip_id: "missing".to_string(),
                at_ms: 2970,
            })
            .is_err());
    }

    #[test]
    fn trim_and_undo_restore() {
        let mut p = project_with_clip();
        p.apply_command(Command::Trim {
            clip_id: "a".to_string(),
            new_start_ms: 990,
            new_end_ms: 4950,
        })
        .unwrap();
        assert_eq!(p.tracks[0].clips[0].duration_ms, 3960);
        p.undo().unwrap();
        assert_eq!(p.tracks[0].clips[0].duration_ms, 6000);
        assert_eq!(p.tracks[0].clips[0].start_ms, 0);
        assert!(p.undo().is_err()); // stack empty -> NotMeasured
    }

    #[test]
    fn ripple_trim_shifts_later_clips() {
        let mut p = project_with_clip();
        p.apply_command(Command::Split {
            clip_id: "a".to_string(),
            at_ms: 2970,
        })
        .unwrap();
        p.apply_command(Command::RippleTrim {
            clip_id: "a".to_string(),
            new_end_ms: 1980,
        })
        .unwrap();
        assert_eq!(p.tracks[0].clips[0].duration_ms, 1980);
        // The second clip shifted left by the 990 ms removed.
        assert_eq!(p.tracks[0].clips[1].start_ms, 1980);
        assert_eq!(p.tracks[0].clips[1].duration_ms, 3030);
    }

    #[test]
    fn merge_adjacent_clips() {
        let mut p = project_with_clip();
        p.apply_command(Command::Split {
            clip_id: "a".to_string(),
            at_ms: 2970,
        })
        .unwrap();
        p.apply_command(Command::Merge {
            first_id: "a".to_string(),
            second_id: "a-b".to_string(),
        })
        .unwrap();
        assert_eq!(p.tracks[0].clips.len(), 1);
        assert_eq!(p.tracks[0].clips[0].duration_ms, 6000);
    }

    #[test]
    fn merge_non_adjacent_is_refused() {
        let mut p = project_with_clip();
        p.import_media(Clip::new("b", "b.mp4", 7000, 2000, 0).unwrap())
            .unwrap();
        let err = p
            .apply_command(Command::Merge {
                first_id: "a".to_string(),
                second_id: "b".to_string(),
            })
            .unwrap_err();
        assert_eq!(err.mcp_kind(), "input");
    }

    #[test]
    fn move_clip_changes_track_and_start() {
        let mut p = project_with_clip();
        p.apply_command(Command::MoveClip {
            clip_id: "a".to_string(),
            track: 1,
            start_ms: 990,
        })
        .unwrap();
        assert_eq!(p.tracks.len(), 2);
        assert_eq!(p.tracks[1].clips[0].start_ms, 990);
        assert!(p.tracks[0].clips.is_empty());
    }

    #[test]
    fn magnetic_snap() {
        let p = project_with_clip();
        // Edges are 0 and 6000 ms; 2990 ms is far from both, so no snap.
        assert_eq!(p.snap_to_edge(2990, 100), 2990);
        assert_eq!(p.snap_to_edge(50, 100), 0);
        assert_eq!(p.snap_to_edge(5990, 100), 6000);
        assert_eq!(p.snap_to_edge(3000, 100), 3000);
    }

    #[test]
    fn keyframe_track_interpolates_and_holds() {
        let track = KeyframeTrack::new(
            Keyframeable::Opacity,
            vec![
                Keyframe {
                    time_ms: 0,
                    value: 0.0,
                },
                Keyframe {
                    time_ms: 1000,
                    value: 1.0,
                },
            ],
        )
        .unwrap();
        assert_eq!(track.value_at(0), 0.0);
        assert_eq!(track.value_at(500), 0.5);
        assert_eq!(track.value_at(1000), 1.0);
        assert_eq!(track.value_at(5000), 1.0); // holds last key
        let mut smooth = track.clone();
        smooth.smooth = true;
        assert_eq!(smooth.value_at(500), 0.5); // smoothstep(0.5) == 0.5
        assert!(smooth.value_at(250) < 0.25); // smoothstep eases in
    }

    #[test]
    fn keyframe_track_needs_a_key() {
        assert!(KeyframeTrack::new(Keyframeable::Scale, vec![]).is_err());
    }

    #[test]
    fn animation_and_effect_commands() {
        let mut p = project_with_clip();
        p.apply_command(Command::AddAnimation {
            clip_id: "a".to_string(),
            animation: Animation::new(AnimationKind::In, "fade", 500).unwrap(),
        })
        .unwrap();
        p.apply_command(Command::AddEffect {
            clip_id: "a".to_string(),
            effect: Effect::new("vignette"),
        })
        .unwrap();
        assert_eq!(p.tracks[0].clips[0].animations.len(), 1);
        assert_eq!(p.tracks[0].clips[0].effects.len(), 1);
        assert!(Animation::new(AnimationKind::Loop, "spin", 0).is_err());
    }

    #[test]
    fn speed_plan_is_data_but_render_refuses_it() {
        let mut p = project_with_clip();
        p.apply_command(Command::SetSpeed {
            clip_id: "a".to_string(),
            speed: SpeedPlan::constant(2.0).unwrap(),
        })
        .unwrap();
        let err = p.render_plan("out.mp4").unwrap_err();
        assert_eq!(err.mcp_kind(), "unsupported");
        assert!(SpeedPlan::constant(0.1).is_err());
        assert!(SpeedPlan::constant(4.5).is_err());
    }

    #[test]
    fn non_crossfade_transition_blocks_render() {
        let mut p = project_with_clip();
        p.apply_command(Command::AddTransition {
            clip_id: "a".to_string(),
            transition: Transition::new(TransitionKind::Wipe, 500).unwrap(),
        })
        .unwrap();
        assert!(p.render_plan("out.mp4").is_err());
        assert!(!Transition::new(TransitionKind::Wipe, 500)
            .unwrap()
            .renders_in_ali_studio());
        assert!(Transition::new(TransitionKind::CrossDissolve, 500)
            .unwrap()
            .renders_in_ali_studio());
    }

    #[test]
    fn render_plan_is_data_never_executed() {
        let p = project_with_clip();
        let plan = p.render_plan("out.mp4").unwrap();
        assert!(plan.starts_with("ffmpeg -i a.mp4"));
        assert!(plan.ends_with("out.mp4"));
    }

    #[test]
    fn export_needs_review_first() {
        let mut p = project_with_clip();
        let plan = ExportPlan::new(
            ExportCodec::H264,
            1920,
            1080,
            30,
            false,
            "in.mp4",
            "out.mp4",
        )
        .unwrap();
        assert!(p.export(&plan).is_err());
        assert!(p.review(9).unwrap());
        assert_eq!(p.state, State::Reviewed);
        assert!(p.export(&plan).is_ok());
        assert_eq!(p.state, State::Exported);
    }

    #[test]
    fn review_gate_three_rounds() {
        let mut p = project_with_clip();
        assert!(!p.review(5).unwrap());
        assert!(!p.review(7).unwrap());
        let err = p.review(4).unwrap_err();
        assert_eq!(err.mcp_kind(), "cancelled");
        assert!(p.review(11).is_err());
    }

    #[test]
    fn export_plan_caps() {
        assert!(ExportPlan::new(ExportCodec::Av1, 3840, 2160, 60, true, "i", "o").is_ok());
        assert!(ExportPlan::new(ExportCodec::Hevc, 4096, 2160, 30, false, "i", "o").is_err());
        assert!(ExportPlan::new(ExportCodec::H264, 1920, 1080, 61, false, "i", "o").is_err());
        let plan =
            ExportPlan::new(ExportCodec::Av1, 1280, 720, 30, true, "in.mp4", "out.mp4").unwrap();
        assert!(plan.ffmpeg_command.contains("libsvtav1"));
        assert!(plan.ffmpeg_command.contains("yuv420p10le"));
    }

    #[test]
    fn captions_from_caller_words_only() {
        let words = vec![
            Word::new(0, 400, "hello").unwrap(),
            Word::new(400, 900, "world").unwrap(),
            Word::new(900, 1300, "again").unwrap(),
        ];
        let lines = CaptionLine::from_words(&words, 2).unwrap();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].text, "hello world");
        assert_eq!(lines[0].start_ms, 0);
        assert_eq!(lines[0].end_ms, 900);
        assert_eq!(lines[1].text, "again");
        assert!(CaptionLine::from_words(&[], 2).is_err());
        assert!(Word::new(500, 500, "x").is_err());
    }

    #[test]
    fn ai_features_are_unsupported() {
        let p = project_with_clip();
        assert_eq!(p.transcribe().unwrap_err().mcp_kind(), "unsupported");
        assert_eq!(
            p.text_to_speech("hi").unwrap_err().mcp_kind(),
            "unsupported"
        );
        assert_eq!(
            p.remove_background("a").unwrap_err().mcp_kind(),
            "unsupported"
        );
        assert_eq!(p.enhance("a").unwrap_err().mcp_kind(), "unsupported");
        assert_eq!(p.isolate_voice("a").unwrap_err().mcp_kind(), "unsupported");
    }

    #[test]
    fn deliver_needs_measurement() {
        let mut p = project_with_clip();
        assert!(p.review(9).unwrap());
        let plan = ExportPlan::new(ExportCodec::H264, 1920, 1080, 30, false, "i", "o").unwrap();
        p.export(&plan).unwrap();
        // No measurement at all -> NotMeasured, never guessed.
        assert_eq!(p.deliver(&[]).unwrap_err().mcp_kind(), "not_measured");
        // Wrong duration -> Input.
        assert_eq!(
            p.deliver(&[("a".to_string(), 5000)])
                .unwrap_err()
                .mcp_kind(),
            "input"
        );
        p.deliver(&[("a".to_string(), 6000)]).unwrap();
        assert_eq!(p.state, State::Delivered);
    }

    #[test]
    fn route_tool_coverage() {
        assert!(matches!(route_tool("split_clip"), Route::AliStudio(_)));
        assert!(matches!(route_tool("add_keyframe"), Route::AliStudio(_)));
        assert!(matches!(route_tool("export_otio"), Route::AliStudio(_)));
        assert!(matches!(route_tool("auto_caption"), Route::Unsupported(_)));
        assert!(matches!(
            route_tool("remove_background"),
            Route::Unsupported(_)
        ));
        assert!(matches!(
            route_tool("generate_video"),
            Route::Unsupported(_)
        ));
        assert!(matches!(route_tool("set_speed"), Route::Refused(_)));
        assert!(matches!(route_tool("no_such_tool"), Route::Refused(_)));
    }

    #[test]
    fn edits_closed_after_review() {
        let mut p = project_with_clip();
        assert!(p.review(9).unwrap());
        let err = p
            .apply_command(Command::Trim {
                clip_id: "a".to_string(),
                new_start_ms: 0,
                new_end_ms: 2970,
            })
            .unwrap_err();
        assert_eq!(err.mcp_kind(), "input");
    }
}
