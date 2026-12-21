//! Rust-form re-expression of the MakeMyClip/editor workflow shape.
//!
//! MakeMyClip/editor (MIT, v0.6.0 per its README, package version
//! "0.0.0-development") is a TypeScript/Node local AI video editor: a
//! `clip` CLI, an MCP server over stdio, a browser timeline UI, and a
//! Claude Code skill, all driving FFmpeg plus a local whisper.cpp.
//!
//! This module re-expresses ONLY the workflow's shape in original Rust:
//! timeline -> transcribe -> silence / cut-words / remove-retakes ->
//! captions -> reframe -> loudness -> short -> check -> export, with an
//! undo/redo op log. It is NOT a port of MakeMyClip's code.
//!
//! Ali Studio mapping (what already exists in the crate vs what is new):
//!   silence        -> merged silence-trim
//!   cut-words      -> merged rust_form/transcript_edit
//!   captions       -> merged tools/caption (SRT)
//!   loudness       -> merged tools/loudness (-14 / -16)
//!   short          -> merged rust_form/shorts (generic shape)
//!   reframe        -> NEW: Ali Studio has no reframe tool yet
//!   check          -> NEW: cut-boundary check (verify + self-evaluate exist)
//!   export fcpxml  -> NEW: Ali Studio has OTIO import only, no export
//!   undo/redo log  -> NEW: Ali Studio has no op log yet
//!   transcribe     -> Unsupported: no whisper.cpp binary or model weights

/// DEDUP (Agent U merge): the work-dir `ErrorKind` enum (in the
/// work-dir lib.rs) and the `McError` struct (`{kind, message}` +
/// `new`/`input`/`unsupported`/`not_measured` constructors) are
/// dropped — errors are the crate's single `driver_common::DriverError`
/// (7 MCP kinds). `McError` is kept as an alias so existing call sites
/// keep working after the mechanical rename below (`McError::Input(`
/// -> `McError::Input(`, etc.). `McResult` is the shared
/// `rust_form::Result` under its old name. The work-dir `TimeRangeMs`
/// (which allowed empty ranges) is dropped too — the shared
/// `rust_form::TimeRangeMs` is used; it gained `contains_ms()` for
/// the pause-edge check this module needs, and no makemyclip path
/// builds an empty range. The work-dir `McWord` (usize index +
/// `ends_sentence`) is a genuinely different shape from the shared
/// `McWord`, so it is kept under its own name, `McWord`.
pub use crate::driver_common::DriverError as McError;
pub type McResult<T> = super::Result<T>;
pub use super::TimeRangeMs;

/// Subtract `remove` windows from `kept` windows. Pure function, tested.
pub fn subtract_windows(kept: &[TimeRangeMs], remove: &[TimeRangeMs]) -> Vec<TimeRangeMs> {
    let mut out: Vec<TimeRangeMs> = kept.to_vec();
    for r in remove {
        let mut next: Vec<TimeRangeMs> = Vec::new();
        for k in &out {
            if r.end_ms <= k.start_ms || r.start_ms >= k.end_ms {
                next.push(*k);
            } else {
                if r.start_ms > k.start_ms {
                    next.push(TimeRangeMs {
                        start_ms: k.start_ms,
                        end_ms: r.start_ms,
                    });
                }
                if r.end_ms < k.end_ms {
                    next.push(TimeRangeMs {
                        start_ms: r.end_ms,
                        end_ms: k.end_ms,
                    });
                }
            }
        }
        out = next;
    }
    out.retain(|w| w.duration_ms() > 0);
    out
}

/// One caller-supplied transcript word. Indices are the transcript's own
/// word indices and are never renumbered after a cut.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct McWord {
    pub index: usize,
    pub text: String,
    pub start_ms: u64,
    pub end_ms: u64,
}

impl McWord {
    pub fn new(index: usize, text: impl Into<String>, start_ms: u64, end_ms: u64) -> Self {
        McWord {
            index,
            text: text.into(),
            start_ms,
            end_ms,
        }
    }

    pub fn ends_sentence(&self) -> bool {
        self.text.ends_with('.') || self.text.ends_with('!') || self.text.ends_with('?')
    }
}

/// A phrase said twice in a row: the earlier take is the one to cut.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Retake {
    /// Inclusive word-index range of the earlier take (cut this).
    pub earlier: (usize, usize),
    /// Inclusive word-index range of the later take (keep this).
    pub later: (usize, usize),
    pub phrase: String,
}

/// Caller-supplied transcript. Transcribe itself is Unsupported — no
/// whisper.cpp binary or model weights exist in this VM.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Transcript {
    pub words: Vec<McWord>,
    pub retakes: Vec<Retake>,
}

impl Transcript {
    pub fn new(words: Vec<McWord>, retakes: Vec<Retake>) -> Self {
        Transcript { words, retakes }
    }

    pub fn words_in(&self, from_idx: usize, to_idx: usize) -> Vec<&McWord> {
        self.words
            .iter()
            .filter(|w| w.index >= from_idx && w.index <= to_idx)
            .collect()
    }

    pub fn text_of(&self, from_idx: usize, to_idx: usize) -> String {
        self.words_in(from_idx, to_idx)
            .iter()
            .map(|w| w.text.as_str())
            .collect::<Vec<_>>()
            .join(" ")
    }

    pub fn time_of(&self, from_idx: usize, to_idx: usize) -> Option<TimeRangeMs> {
        let ws = self.words_in(from_idx, to_idx);
        if ws.is_empty() {
            return None;
        }
        Some(TimeRangeMs {
            start_ms: ws.iter().map(|w| w.start_ms).min().unwrap_or(0),
            end_ms: ws.iter().map(|w| w.end_ms).max().unwrap_or(0),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Clip {
    pub id: String,
    pub path: String,
    pub duration_ms: u64,
    pub transcript: Option<Transcript>,
}

/// One caption cue: a short phrase with its time range.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Caption {
    pub text: String,
    pub range: TimeRangeMs,
}

/// Group words into caption phrases: at most `words_per_caption` words,
/// broken early at a sentence end. Mirrors MakeMyClip's "up to 7 words,
/// broken at pauses and sentence ends" rule.
pub fn group_captions(words: &[McWord], words_per_caption: usize) -> McResult<Vec<Caption>> {
    if words_per_caption == 0 || words_per_caption > 7 {
        return Err(McError::Input(
            "words_per_caption must be 1..=7 (MakeMyClip caps phrases at 7 words)".to_string(),
        ));
    }
    let mut out: Vec<Caption> = Vec::new();
    let mut cur: Vec<&McWord> = Vec::new();
    for w in words {
        cur.push(w);
        if cur.len() >= words_per_caption || w.ends_sentence() {
            let range = TimeRangeMs {
                start_ms: cur.first().map(|x| x.start_ms).unwrap_or(0),
                end_ms: cur.last().map(|x| x.end_ms).unwrap_or(0),
            };
            let text = cur
                .iter()
                .map(|x| x.text.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            out.push(Caption { text, range });
            cur.clear();
        }
    }
    if !cur.is_empty() {
        let range = TimeRangeMs {
            start_ms: cur.first().map(|x| x.start_ms).unwrap_or(0),
            end_ms: cur.last().map(|x| x.end_ms).unwrap_or(0),
        };
        let text = cur
            .iter()
            .map(|x| x.text.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        out.push(Caption { text, range });
    }
    Ok(out)
}

/// Output canvas shape. Dimensions keep the short side, like MakeMyClip's
/// reframe (1920x1080 becomes 1080x1920 for 9:16).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Aspect {
    Widescreen,
    Vertical,
    Square,
    Feed,
}

impl Aspect {
    pub fn from_name(name: &str) -> McResult<Self> {
        match name {
            "16:9" | "widescreen" => Ok(Aspect::Widescreen),
            "9:16" | "vertical" => Ok(Aspect::Vertical),
            "1:1" | "square" => Ok(Aspect::Square),
            "4:5" | "feed" => Ok(Aspect::Feed),
            other => Err(McError::Input(format!("unknown aspect '{other}'"))),
        }
    }

    pub fn dimensions(&self) -> (u32, u32) {
        match self {
            Aspect::Widescreen => (1920, 1080),
            Aspect::Vertical => (1080, 1920),
            Aspect::Square => (1080, 1080),
            Aspect::Feed => (1080, 1350),
        }
    }

    pub fn name(&self) -> &'static str {
        match self {
            Aspect::Widescreen => "16:9",
            Aspect::Vertical => "9:16",
            Aspect::Square => "1:1",
            Aspect::Feed => "4:5",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Fit {
    Cover,
    Contain,
}

impl Fit {
    pub fn from_name(name: &str) -> McResult<Self> {
        match name {
            "cover" => Ok(Fit::Cover),
            "contain" => Ok(Fit::Contain),
            other => Err(McError::Input(format!("unknown fit '{other}'"))),
        }
    }
}

/// A vertical short cut from the main timeline: a timeline of its own.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ShortTimeline {
    pub id: String,
    pub aspect: Aspect,
    pub loudness_lufs: i32,
    pub kept: Vec<TimeRangeMs>,
    pub captions: Vec<Caption>,
    /// Warnings, never silent: mid-sentence edges, edges with no clear pause.
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
pub enum State {
    New,
    MediaAdded,
    Transcribed,
    Cleaned,
    Captioned,
    Reframed,
    Checked,
    Exported,
}

/// The composition document: the source of truth for the assembled edit.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Timeline {
    pub clips: Vec<Clip>,
    /// Kept source windows after silence / cut-words / remove-retakes.
    pub kept: Vec<TimeRangeMs>,
    pub captions: Vec<Caption>,
    pub aspect: Aspect,
    pub fit: Fit,
    pub frame_x: f64,
    pub frame_y: f64,
    pub loudness_lufs: Option<i32>,
    pub shorts: Vec<ShortTimeline>,
}

impl Timeline {
    fn new() -> Self {
        Timeline {
            clips: Vec::new(),
            kept: Vec::new(),
            captions: Vec::new(),
            aspect: Aspect::Widescreen,
            fit: Fit::Cover,
            frame_x: 0.5,
            frame_y: 0.5,
            loudness_lufs: None,
            shorts: Vec::new(),
        }
    }

    pub fn total_kept_ms(&self) -> u64 {
        self.kept.iter().map(|w| w.duration_ms()).sum()
    }

    fn transcript(&self) -> Option<&Transcript> {
        self.clips.iter().find_map(|c| c.transcript.as_ref())
    }

    fn transcript_mut(&mut self) -> Option<&mut Transcript> {
        self.clips.iter_mut().find_map(|c| c.transcript.as_mut())
    }
}

/// Cut-check report: joins where the audio is loud right at the cut.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct CheckReport {
    pub flagged_joins: Vec<usize>,
    pub total_joins: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ExportFormat {
    Mp4,
    Fcpxml,
    Xmeml,
}

impl ExportFormat {
    pub fn from_name(name: &str) -> McResult<Self> {
        match name {
            "mp4" => Ok(ExportFormat::Mp4),
            "fcpxml" => Ok(ExportFormat::Fcpxml),
            "xmeml" | "xml" => Ok(ExportFormat::Xmeml),
            other => Err(McError::Input(format!("unknown export format '{other}'"))),
        }
    }

    pub fn extension(&self) -> &'static str {
        match self {
            ExportFormat::Mp4 => "mp4",
            ExportFormat::Fcpxml => "fcpxml",
            ExportFormat::Xmeml => "xml",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ExportPlan {
    pub format: ExportFormat,
    pub output: String,
    pub notes: Vec<String>,
}

/// The editor: one timeline, one op log, undo/redo over full snapshots.
pub struct Editor {
    pub state: State,
    pub timeline: Timeline,
    undo_stack: Vec<(State, Timeline)>,
    redo_stack: Vec<(State, Timeline)>,
}

impl Editor {
    pub fn new() -> Self {
        Editor {
            state: State::New,
            timeline: Timeline::new(),
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
        }
    }

    fn push_history(&mut self) {
        self.undo_stack.push((self.state, self.timeline.clone()));
        self.redo_stack.clear();
    }

    fn require(&self, min: State, step: &str) -> McResult<()> {
        if self.state < min {
            return Err(McError::Input(format!(
                "{} requires state {:?} or later (current: {:?})",
                step, min, self.state
            )));
        }
        Ok(())
    }

    pub fn add_media(&mut self, id: &str, path: &str, duration_ms: u64) -> McResult<()> {
        if self.state == State::Exported {
            return Err(McError::Input("cannot add media after export".to_string()));
        }
        self.push_history();
        self.timeline.clips.push(Clip {
            id: id.to_string(),
            path: path.to_string(),
            duration_ms,
            transcript: None,
        });
        if self.timeline.kept.is_empty() {
            self.timeline.kept.push(TimeRangeMs {
                start_ms: 0,
                end_ms: duration_ms,
            });
        }
        if self.state == State::New {
            self.state = State::MediaAdded;
        }
        Ok(())
    }

    /// Transcription runs a local whisper.cpp with a user-downloaded model.
    /// Neither the binary nor any model weights exist here, so this is
    /// refused as Unsupported — never a faked transcript.
    pub fn transcribe(&self) -> McResult<Transcript> {
        Err(McError::Unsupported(
            "transcribe needs whisper.cpp and a model file (MAKEMYCLIP_WHISPER_MODEL); \
             no binary or weights are installed here, so transcribe is Unsupported"
                .to_string(),
        ))
    }

    /// Caller-supplied transcript (the only way words enter the editor).
    pub fn load_transcript(&mut self, clip_id: &str, transcript: Transcript) -> McResult<()> {
        self.require(State::MediaAdded, "load_transcript")?;
        let idx = self
            .timeline
            .clips
            .iter()
            .position(|c| c.id == clip_id)
            .ok_or_else(|| McError::Input(format!("no clip with id {}", clip_id)))?;
        self.push_history();
        self.timeline.clips[idx].transcript = Some(transcript);
        if self.state == State::MediaAdded {
            self.state = State::Transcribed;
        }
        Ok(())
    }

    /// Silence removal: kept windows = current kept minus the silence
    /// windows. Sensitivity 0..=1 (0.5 is MakeMyClip's default).
    pub fn silence(&mut self, silence_windows: &[TimeRangeMs], sensitivity: f64) -> McResult<()> {
        self.require(State::MediaAdded, "silence")?;
        if !(0.0..=1.0).contains(&sensitivity) {
            return Err(McError::Input("sensitivity must be 0..=1".to_string()));
        }
        let kept = subtract_windows(&self.timeline.kept, silence_windows);
        self.push_history();
        self.timeline.kept = kept;
        if self.state < State::Cleaned {
            self.state = State::Cleaned;
        }
        Ok(())
    }

    /// Dry run: what silence would remove, without changing the document.
    pub fn silence_dry_run(&self, silence_windows: &[TimeRangeMs]) -> McResult<Vec<TimeRangeMs>> {
        self.require(State::MediaAdded, "silence_dry_run")?;
        Ok(subtract_windows(&self.timeline.kept, silence_windows))
    }

    /// Cut words by transcript index (inclusive). The cut is refused if
    /// the range names no words.
    pub fn cut_words(&mut self, from_idx: usize, to_idx: usize) -> McResult<TimeRangeMs> {
        self.require(State::Transcribed, "cut_words")?;
        if from_idx > to_idx {
            return Err(McError::Input("from_idx must be <= to_idx".to_string()));
        }
        let removed = {
            let t = self
                .timeline
                .transcript()
                .ok_or_else(|| McError::Input("no transcript loaded".to_string()))?;
            t.time_of(from_idx, to_idx)
                .ok_or_else(|| McError::Input("word range names no words".to_string()))?
        };
        self.push_history();
        self.timeline.kept = subtract_windows(&self.timeline.kept, &[removed]);
        if let Some(t) = self.timeline.transcript_mut() {
            t.words.retain(|w| w.index < from_idx || w.index > to_idx);
        }
        if self.state < State::Cleaned {
            self.state = State::Cleaned;
        }
        Ok(removed)
    }

    /// Remove the earlier take of each repeated phrase. Dry run lists
    /// them without changing the document.
    pub fn remove_retakes(&mut self, dry_run: bool) -> McResult<Vec<Retake>> {
        self.require(State::Transcribed, "remove_retakes")?;
        let retakes = {
            let t = self
                .timeline
                .transcript()
                .ok_or_else(|| McError::Input("no transcript loaded".to_string()))?;
            t.retakes.clone()
        };
        if dry_run {
            return Ok(retakes);
        }
        let mut remove: Vec<TimeRangeMs> = Vec::new();
        {
            let t = self.timeline.transcript().unwrap();
            for r in &retakes {
                if let Some(w) = t.time_of(r.earlier.0, r.earlier.1) {
                    remove.push(w);
                }
            }
        }
        self.push_history();
        self.timeline.kept = subtract_windows(&self.timeline.kept, &remove);
        if let Some(t) = self.timeline.transcript_mut() {
            let idxs: Vec<usize> = retakes
                .iter()
                .flat_map(|r| r.earlier.0..=r.earlier.1)
                .collect();
            t.words.retain(|w| !idxs.contains(&w.index));
            t.retakes.clear();
        }
        if self.state < State::Cleaned {
            self.state = State::Cleaned;
        }
        Ok(retakes)
    }

    /// Captions from the stored transcript: short phrases, at most
    /// `words_per_caption` words (MakeMyClip caps at 7).
    pub fn captions(&mut self, words_per_caption: usize) -> McResult<Vec<Caption>> {
        self.require(State::Transcribed, "captions")?;
        let words = {
            let t = self
                .timeline
                .transcript()
                .ok_or_else(|| McError::Input("no transcript loaded".to_string()))?;
            t.words.clone()
        };
        let caps = group_captions(&words, words_per_caption)?;
        self.push_history();
        self.timeline.captions = caps.clone();
        if self.state < State::Captioned {
            self.state = State::Captioned;
        }
        Ok(caps)
    }

    /// Reframe the canvas. x/y pick which part of the source shows
    /// (0 = left/top edge, 0.5 = center, 1 = right/bottom edge).
    pub fn reframe(&mut self, aspect: Aspect, fit: Fit, x: f64, y: f64) -> McResult<()> {
        self.require(State::MediaAdded, "reframe")?;
        if !(0.0..=1.0).contains(&x) || !(0.0..=1.0).contains(&y) {
            return Err(McError::Input("frame x and y must be 0..=1".to_string()));
        }
        self.push_history();
        self.timeline.aspect = aspect;
        self.timeline.fit = fit;
        self.timeline.frame_x = x;
        self.timeline.frame_y = y;
        if self.state < State::Reframed {
            self.state = State::Reframed;
        }
        Ok(())
    }

    /// Loudness target for the exported mp4: -14 (YouTube/Shorts/Reels/
    /// TikTok) or -16 (podcasts). Anything else is rejected, not rounded.
    pub fn loudness(&mut self, target_lufs: i32) -> McResult<()> {
        self.require(State::MediaAdded, "loudness")?;
        if target_lufs != -14 && target_lufs != -16 {
            return Err(McError::Input(
                "loudness target must be -14 (social) or -16 (podcast)".to_string(),
            ));
        }
        self.push_history();
        self.timeline.loudness_lufs = Some(target_lufs);
        Ok(())
    }

    /// Cut a vertical short from word ranges. The short is a timeline of
    /// its own: 9:16, -14 LUFS, captioned. Edges should fall inside a
    /// pause (caller-supplied `pauses`); an edge with no clear pause and
    /// a range that starts/ends mid-sentence are recorded as warnings,
    /// never silently fixed.
    pub fn short(
        &mut self,
        id: &str,
        ranges: &[(usize, usize)],
        pauses: &[TimeRangeMs],
    ) -> McResult<ShortTimeline> {
        self.require(State::Transcribed, "short")?;
        if ranges.is_empty() {
            return Err(McError::Input(
                "short needs at least one word range".to_string(),
            ));
        }
        let transcript = self
            .timeline
            .transcript()
            .ok_or_else(|| McError::Input("no transcript loaded".to_string()))?
            .clone();
        let mut kept: Vec<TimeRangeMs> = Vec::new();
        let mut warnings: Vec<String> = Vec::new();
        let mut short_words: Vec<McWord> = Vec::new();
        for (from, to) in ranges {
            let range = transcript
                .time_of(*from, *to)
                .ok_or_else(|| McError::Input("short range names no words".to_string()))?;
            kept.push(range);
            let ws = transcript.words_in(*from, *to);
            // Whole-sentence check: range must start at a sentence start
            // and end at a sentence end.
            let starts_sentence = *from == 0
                || transcript
                    .words
                    .iter()
                    .find(|w| w.index == from.saturating_sub(1))
                    .map(|w| w.ends_sentence())
                    .unwrap_or(true);
            let ends_sentence = ws.last().map(|w| w.ends_sentence()).unwrap_or(false);
            if !starts_sentence || !ends_sentence {
                warnings.push(format!("range {}-{} starts or ends mid-sentence", from, to));
            }
            // Pause check at both edges.
            for edge in [range.start_ms, range.end_ms] {
                if !pauses.iter().any(|p| p.contains_ms(edge)) {
                    warnings.push(format!("edge {} ms has no clear pause in the audio", edge));
                }
            }
            short_words.extend(ws.into_iter().cloned());
        }
        let captions = group_captions(&short_words, 7)?;
        let short = ShortTimeline {
            id: id.to_string(),
            aspect: Aspect::Vertical,
            loudness_lufs: -14,
            kept,
            captions,
            warnings,
        };
        self.push_history();
        self.timeline.shorts.push(short.clone());
        Ok(short)
    }

    /// Cut check: `join_loud[i]` says whether the audio is loud right at
    /// join i. An empty list means nothing was measured — NotMeasured,
    /// never a fake pass.
    pub fn check(&mut self, join_loud: &[bool]) -> McResult<CheckReport> {
        self.require(State::MediaAdded, "check")?;
        if join_loud.is_empty() {
            return Err(McError::NotMeasured(
                "no joins measured — check needs one loudness reading per join".to_string(),
            ));
        }
        let flagged: Vec<usize> = join_loud
            .iter()
            .enumerate()
            .filter(|(_, loud)| **loud)
            .map(|(i, _)| i)
            .collect();
        let report = CheckReport {
            flagged_joins: flagged,
            total_joins: join_loud.len(),
        };
        self.push_history();
        if self.state < State::Checked {
            self.state = State::Checked;
        }
        Ok(report)
    }

    /// Export plan. FCPXML / Premiere XML cannot hold a reframe's cover
    /// fill — that is refused with the fix, exactly like MakeMyClip.
    pub fn export(&mut self, format: ExportFormat, stem: &str) -> McResult<ExportPlan> {
        self.require(State::MediaAdded, "export")?;
        if format != ExportFormat::Mp4
            && self.timeline.aspect != Aspect::Widescreen
            && self.timeline.fit == Fit::Cover
        {
            return Err(McError::Unsupported(
                "editor-project export cannot hold a reframe cover fill — \
                 set fit contain and reset clip framing, then export again"
                    .to_string(),
            ));
        }
        let mut notes: Vec<String> = Vec::new();
        if format != ExportFormat::Mp4 {
            notes.push(
                "references source files by absolute path; keep them where they are".to_string(),
            );
        }
        if let Some(lufs) = self.timeline.loudness_lufs {
            notes.push(format!(
                "loudness normalized to {} LUFS on mp4 export",
                lufs
            ));
        }
        let plan = ExportPlan {
            format,
            output: format!("{}.{}", stem, format.extension()),
            notes,
        };
        self.push_history();
        self.state = State::Exported;
        Ok(plan)
    }

    /// One undoable step back. Restores the exact state + timeline from
    /// before the last op.
    pub fn undo(&mut self) -> McResult<()> {
        let prev = self
            .undo_stack
            .pop()
            .ok_or_else(|| McError::Input("nothing to undo".to_string()))?;
        self.redo_stack.push((self.state, self.timeline.clone()));
        self.state = prev.0;
        self.timeline = prev.1;
        Ok(())
    }

    pub fn redo(&mut self) -> McResult<()> {
        let next = self
            .redo_stack
            .pop()
            .ok_or_else(|| McError::Input("nothing to redo".to_string()))?;
        self.undo_stack.push((self.state, self.timeline.clone()));
        self.state = next.0;
        self.timeline = next.1;
        Ok(())
    }

    /// Snapshot id for the current op-log position (audit trail).
    pub fn snapshot(&self, label: &str) -> String {
        format!("{}#{}", label, self.undo_stack.len())
    }

    pub fn op_count(&self) -> usize {
        self.undo_stack.len()
    }
}

impl Default for Editor {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words() -> Vec<McWord> {
        vec![
            McWord::new(0, "Hello", 0, 400),
            McWord::new(1, "world.", 400, 900),
            McWord::new(2, "Hello", 1000, 1400),
            McWord::new(3, "world", 1400, 1800),
            McWord::new(4, "again.", 1800, 2400),
            McWord::new(5, "Let", 3000, 3300),
            McWord::new(6, "us", 3300, 3600),
            McWord::new(7, "go.", 3600, 4000),
        ]
    }

    fn transcript() -> Transcript {
        Transcript::new(
            words(),
            vec![Retake {
                earlier: (0, 1),
                later: (2, 3),
                phrase: "Hello world".to_string(),
            }],
        )
    }

    fn editor_with_transcript() -> Editor {
        let mut e = Editor::new();
        e.add_media("clip_a", "/tmp/talk.mp4", 10_000).unwrap();
        e.load_transcript("clip_a", transcript()).unwrap();
        e
    }

    #[test]
    fn add_media_moves_to_media_added() {
        let mut e = Editor::new();
        assert_eq!(e.state, State::New);
        e.add_media("clip_a", "/tmp/talk.mp4", 10_000).unwrap();
        assert_eq!(e.state, State::MediaAdded);
        assert_eq!(e.timeline.total_kept_ms(), 10_000);
    }

    #[test]
    fn transcribe_is_unsupported() {
        let e = Editor::new();
        let err = e.transcribe().unwrap_err();
        assert_eq!(err.mcp_kind(), "unsupported");
    }

    #[test]
    fn silence_removes_windows_and_dry_run_does_not_mutate() {
        let mut e = editor_with_transcript();
        let dry = e
            .silence_dry_run(&[TimeRangeMs::new(2000, 3000).unwrap()])
            .unwrap();
        assert_eq!(dry.len(), 2); // 0-2000, 3000-10000
        assert_eq!(e.timeline.total_kept_ms(), 10_000);
        e.silence(&[TimeRangeMs::new(2000, 3000).unwrap()], 0.5)
            .unwrap();
        assert_eq!(e.timeline.total_kept_ms(), 9_000);
        assert_eq!(e.state, State::Cleaned);
    }

    #[test]
    fn silence_rejects_bad_sensitivity() {
        let mut e = editor_with_transcript();
        assert!(e
            .silence(&[TimeRangeMs::new(0, 100).unwrap()], 1.5)
            .is_err());
    }

    #[test]
    fn cut_words_removes_range_and_words() {
        let mut e = editor_with_transcript();
        let removed = e.cut_words(5, 6).unwrap();
        assert_eq!(removed.start_ms, 3000);
        assert_eq!(removed.end_ms, 3600);
        assert_eq!(e.timeline.total_kept_ms(), 10_000 - 600);
        let t = e.timeline.transcript().unwrap();
        assert_eq!(t.words.len(), 6);
        assert!(!t.words.iter().any(|w| w.index == 5));
    }

    #[test]
    fn cut_words_rejects_empty_range() {
        let mut e = editor_with_transcript();
        assert!(e.cut_words(50, 60).is_err());
    }

    #[test]
    fn remove_retakes_dry_run_lists_then_applies() {
        let mut e = editor_with_transcript();
        let listed = e.remove_retakes(true).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(e.timeline.total_kept_ms(), 10_000); // unchanged
        let applied = e.remove_retakes(false).unwrap();
        assert_eq!(applied.len(), 1);
        // Earlier take 0-900 ms removed.
        assert_eq!(e.timeline.total_kept_ms(), 10_000 - 900);
        assert!(e.timeline.transcript().unwrap().retakes.is_empty());
    }

    #[test]
    fn captions_group_to_seven_words_and_break_at_sentence_end() {
        let mut e = editor_with_transcript();
        let caps = e.captions(7).unwrap();
        // "Hello world." ends a sentence -> own caption; "Hello world again."
        // -> own caption; "Let us go." -> own caption.
        assert_eq!(caps.len(), 3);
        assert_eq!(caps[0].text, "Hello world.");
        assert_eq!(caps[1].text, "Hello world again.");
        assert_eq!(caps[2].text, "Let us go.");
        assert_eq!(e.state, State::Captioned);
    }

    #[test]
    fn captions_reject_more_than_seven_words() {
        let mut e = editor_with_transcript();
        assert!(e.captions(8).is_err());
    }

    #[test]
    fn reframe_vertical_is_1080x1920() {
        let mut e = editor_with_transcript();
        e.reframe(Aspect::Vertical, Fit::Cover, 0.4, 0.5).unwrap();
        assert_eq!(e.timeline.aspect.dimensions(), (1080, 1920));
        assert_eq!(e.timeline.aspect, Aspect::Vertical);
        assert_eq!(e.state, State::Reframed);
    }

    #[test]
    fn loudness_accepts_only_14_or_16() {
        let mut e = editor_with_transcript();
        e.loudness(-14).unwrap();
        assert_eq!(e.timeline.loudness_lufs, Some(-14));
        assert!(e.loudness(-12).is_err());
    }

    #[test]
    fn short_builds_vertical_timeline_with_warnings() {
        let mut e = editor_with_transcript();
        // Range 0-4 is whole sentences; pauses cover both edges.
        let pauses = vec![
            TimeRangeMs::new(0, 50).unwrap(),
            TimeRangeMs::new(2350, 2450).unwrap(),
        ];
        let s = e.short("best-1", &[(0, 4)], &pauses).unwrap();
        assert_eq!(s.aspect, Aspect::Vertical);
        assert_eq!(s.loudness_lufs, -14);
        assert!(s.warnings.is_empty());
        assert_eq!(s.captions.len(), 2);
        // Mid-sentence range warns.
        let s2 = e.short("best-2", &[(2, 3)], &pauses).unwrap();
        assert!(!s2.warnings.is_empty());
    }

    #[test]
    fn check_flags_loud_joins_and_empty_is_not_measured() {
        let mut e = editor_with_transcript();
        let r = e.check(&[false, true, false]).unwrap();
        assert_eq!(r.flagged_joins, vec![1]);
        assert_eq!(r.total_joins, 3);
        let err = e.check(&[]).unwrap_err();
        assert_eq!(err.mcp_kind(), "not_measured");
    }

    #[test]
    fn export_fcpxml_refuses_reframe_cover() {
        let mut e = editor_with_transcript();
        e.reframe(Aspect::Vertical, Fit::Cover, 0.5, 0.5).unwrap();
        let err = e.export(ExportFormat::Fcpxml, "cut").unwrap_err();
        assert_eq!(err.mcp_kind(), "unsupported");
        // mp4 is fine, and fit contain is fine for fcpxml.
        let plan = e.export(ExportFormat::Mp4, "cut").unwrap();
        assert_eq!(plan.output, "cut.mp4");
    }

    #[test]
    fn export_fcpxml_ok_with_fit_contain() {
        let mut e = editor_with_transcript();
        e.reframe(Aspect::Vertical, Fit::Contain, 0.5, 0.5).unwrap();
        let plan = e.export(ExportFormat::Fcpxml, "cut").unwrap();
        assert_eq!(plan.output, "cut.fcpxml");
        assert_eq!(e.state, State::Exported);
    }

    #[test]
    fn undo_redo_round_trip() {
        let mut e = editor_with_transcript();
        e.silence(&[TimeRangeMs::new(2000, 3000).unwrap()], 0.5)
            .unwrap();
        assert_eq!(e.timeline.total_kept_ms(), 9_000);
        e.undo().unwrap();
        assert_eq!(e.timeline.total_kept_ms(), 10_000);
        assert_eq!(e.state, State::Transcribed);
        e.redo().unwrap();
        assert_eq!(e.timeline.total_kept_ms(), 9_000);
        assert_eq!(e.state, State::Cleaned);
        // Undo past the start is an error, not a panic.
        let mut e2 = Editor::new();
        assert!(e2.undo().is_err());
        assert!(e2.redo().is_err());
    }

    #[test]
    fn subtract_windows_edge_cases() {
        let kept = vec![TimeRangeMs::new(0, 1000).unwrap()];
        // No overlap.
        assert_eq!(
            subtract_windows(&kept, &[TimeRangeMs::new(2000, 3000).unwrap()]),
            kept
        );
        // Full cover.
        assert!(subtract_windows(&kept, &[TimeRangeMs::new(0, 1000).unwrap()]).is_empty());
        // Split in the middle.
        assert_eq!(
            subtract_windows(&kept, &[TimeRangeMs::new(400, 600).unwrap()]),
            vec![
                TimeRangeMs::new(0, 400).unwrap(),
                TimeRangeMs::new(600, 1000).unwrap()
            ]
        );
    }
}

/// One media file as JSON.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct MediaInput {
    pub id: String,
    pub path: String,
    pub duration_ms: u64,
}

/// A word range (inclusive transcript indices) for a short.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct ShortInput {
    pub id: String,
    pub ranges: Vec<(usize, usize)>,
    #[serde(default)]
    pub pauses: Vec<TimeRangeMs>,
}

/// CLI request for one makemyclip run. The transcript is always
/// caller-supplied (transcribe stays `Unsupported`). Steps run in
/// workflow order and only the steps present in the request run;
/// the result reports the state reached.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct MakeMyClipRequest {
    pub media: Vec<MediaInput>,
    /// Transcript for `clip_id`, if any.
    #[serde(default)]
    pub clip_id: Option<String>,
    #[serde(default)]
    pub transcript: Option<Transcript>,
    #[serde(default)]
    pub silence_windows: Vec<TimeRangeMs>,
    #[serde(default = "default_sensitivity")]
    pub silence_sensitivity: f64,
    #[serde(default)]
    pub cut_words: Vec<(usize, usize)>,
    #[serde(default)]
    pub remove_retakes: bool,
    #[serde(default)]
    pub words_per_caption: Option<usize>,
    #[serde(default)]
    pub reframe: Option<ReframeInput>,
    #[serde(default)]
    pub loudness_lufs: Option<i32>,
    #[serde(default)]
    pub short: Option<ShortInput>,
    #[serde(default)]
    pub join_loud: Option<Vec<bool>>,
    #[serde(default)]
    pub export_format: Option<String>,
    #[serde(default = "default_stem")]
    pub export_stem: String,
    /// Round 4 opt-in real render (default false = plan only).
    /// Caller media: `real_frames` or `real_clips` (+
    /// `real_transitions`) or a single `source_path` rendered
    /// whole; result carries measured `real_output`.
    #[serde(flatten)]
    pub real: crate::rust_form::real_render::RealRenderFields,
}

fn default_sensitivity() -> f64 {
    0.5
}

fn default_stem() -> String {
    "cut".to_string()
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct ReframeInput {
    pub aspect: String,
    pub fit: String,
    #[serde(default = "default_half")]
    pub x: f64,
    #[serde(default = "default_half")]
    pub y: f64,
}

fn default_half() -> f64 {
    0.5
}

/// Result of a makemyclip run.
#[derive(Debug, Clone, serde::Serialize)]
pub struct MakeMyClipResult {
    pub state: State,
    pub total_kept_ms: u64,
    pub captions: Vec<Caption>,
    pub shorts: Vec<ShortTimeline>,
    pub check: Option<CheckReport>,
    pub export_plan: Option<ExportPlan>,
    pub op_count: usize,
    pub snapshot: String,
    /// Round 4: measured real render, present only when
    /// `execute_real` rendered caller media.
    #[serde(default)]
    pub real_output: Option<crate::rust_form::real_render::RealOutput>,
}

/// Run the makemyclip shape end to end on caller-supplied data:
/// add media -> load transcript -> silence / cut-words /
/// remove-retakes -> captions -> reframe -> loudness -> short ->
/// check -> export. Transcribe is refused `Unsupported` (no
/// whisper.cpp binary or model weights); FCPXML/XMEML export with
/// a cover-fill reframe is refused with the fix. Undo/redo is
/// available on the `Editor` itself, not in this one-shot wrapper.
/// Rust-form workflow shape, NOT a port of MakeMyClip's code.
pub fn run_makemyclip(req: MakeMyClipRequest) -> McResult<MakeMyClipResult> {
    // Round 4 execute_real: caller media rendered for real;
    // default plan unchanged.
    let real_output = req.real.execute("makemyclip")?;
    let mut e = Editor::new();
    for m in &req.media {
        e.add_media(&m.id, &m.path, m.duration_ms)?;
    }
    if let (Some(clip_id), Some(transcript)) = (&req.clip_id, req.transcript) {
        e.load_transcript(clip_id, transcript)?;
    }
    if !req.silence_windows.is_empty() {
        e.silence(&req.silence_windows, req.silence_sensitivity)?;
    }
    for (from, to) in &req.cut_words {
        e.cut_words(*from, *to)?;
    }
    if req.remove_retakes {
        e.remove_retakes(false)?;
    }
    let mut captions = Vec::new();
    if let Some(n) = req.words_per_caption {
        captions = e.captions(n)?;
    }
    if let Some(r) = &req.reframe {
        e.reframe(
            Aspect::from_name(&r.aspect)?,
            Fit::from_name(&r.fit)?,
            r.x,
            r.y,
        )?;
    }
    if let Some(lufs) = req.loudness_lufs {
        e.loudness(lufs)?;
    }
    let mut shorts = Vec::new();
    if let Some(s) = &req.short {
        shorts.push(e.short(&s.id, &s.ranges, &s.pauses)?);
    }
    let check = match &req.join_loud {
        Some(joins) => Some(e.check(joins)?),
        None => None,
    };
    let export_plan = match &req.export_format {
        Some(fmt) => Some(e.export(ExportFormat::from_name(fmt)?, &req.export_stem)?),
        None => None,
    };
    Ok(MakeMyClipResult {
            real_output,
        state: e.state,
        total_kept_ms: e.timeline.total_kept_ms(),
        captions,
        shorts,
        check,
        export_plan,
        op_count: e.op_count(),
        snapshot: e.snapshot("makemyclip"),
    })
}
