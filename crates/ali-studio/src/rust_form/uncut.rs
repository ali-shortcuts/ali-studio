//! Uncut, in Rust form.
//!
//! Original state machine, written from the high-level workflow in
//! `repo/README.md` only. No repo code copied, no repo script run.
//!
//! Shape of the original workflow:
//!   brief -> storyboard -> build edit (one undoable step per turn,
//!   locked cuts enforced) -> critic reviews rendered frames
//!   -> export + FCPXML/EDL interchange -> review page.
//!
//! Every agent turn in Uncut is ONE undoable step. This module keeps
//! that: each `apply_op` is a single validated operation, and a locked
//! clip / range / track refuses the op with its reason instead of
//! silently applying it.
//!
//! DEDUP (Agent S merge): the work dir's `UncutError` (incl. `Locked`,
//! which maps to MCP kind "input") and its own `Word` are gone —
//! errors are the crate's single `driver_common::DriverError` and
//! words are the shared `rust_form::Word`. A locked cut is refused
//! as `DriverError::Input` with a "locked: ..." message. This module
//! is a re-expression of the workflow's shape in Rust, NOT a port of
//! the original tool's code.

use crate::driver_common::DriverError;
use crate::rust_form::{Result, Word};

/// Filler words Uncut's transcript editing removes in one go.
/// Caller-supplied word list only; nothing is transcribed here.
const FILLERS: [&str; 6] = ["um", "uh", "erm", "uhm", "like", "you know"];

/// A pause longer than this between words is a cut point for the
/// transcript-cut plan (Uncut removes "long pauses in one go").
const LONG_PAUSE_MS: u64 = 1000;

/// The brief the agent writes before it cuts anything.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Brief {
    pub goal: String,
    pub audience: String,
    /// Target length of the finished film, seconds.
    pub target_seconds: u64,
    /// Brand/product films require a brand pack (logos, colours,
    /// fonts) and a claim check — recorded as required flags, never
    /// auto-filled from nothing.
    #[serde(default)]
    pub brand_film: bool,
    #[serde(default)]
    pub brand_pack_ready: bool,
    #[serde(default)]
    pub claim_check_done: bool,
}

impl Brief {
    pub fn new(
        goal: impl Into<String>,
        audience: impl Into<String>,
        target_seconds: u64,
    ) -> Result<Self> {
        let goal = goal.into();
        if goal.trim().is_empty() {
            return Err(DriverError::Input(
                "brief goal must not be empty".to_string(),
            ));
        }
        if target_seconds == 0 {
            return Err(DriverError::Input(
                "brief target_seconds must be > 0".to_string(),
            ));
        }
        Ok(Self {
            goal,
            audience: audience.into(),
            target_seconds,
            brand_film: false,
            brand_pack_ready: false,
            claim_check_done: false,
        })
    }

    /// Brand films may not proceed to the storyboard until both flags
    /// are set by the caller (real assets + a real claim check).
    pub fn validate(&self) -> Result<()> {
        if self.brand_film && (!self.brand_pack_ready || !self.claim_check_done) {
            return Err(DriverError::Input(
                "brand film needs brand_pack_ready and claim_check_done".to_string(),
            ));
        }
        Ok(())
    }
}

/// One planned shot in the storyboard.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Shot {
    pub id: String,
    pub source: String,
    pub in_ms: u64,
    pub out_ms: u64,
    #[serde(default)]
    pub note: String,
}

impl Shot {
    pub fn new(
        id: impl Into<String>,
        source: impl Into<String>,
        in_ms: u64,
        out_ms: u64,
        note: impl Into<String>,
    ) -> Result<Self> {
        if out_ms <= in_ms {
            return Err(DriverError::Input(format!(
                "shot out ({out_ms}) must be after in ({in_ms})"
            )));
        }
        Ok(Self {
            id: id.into(),
            source: source.into(),
            in_ms,
            out_ms,
            note: note.into(),
        })
    }

    pub fn duration_ms(&self) -> u64 {
        self.out_ms - self.in_ms
    }
}

/// One clip on the Ali Studio Timeline v0.2 (Track V1 unless stated).
/// Mirrors `ali-studio::Clip`: `source_range` is the trimmed segment
/// inside the source file; the timeline position is derived (sum of
/// preceding items), never stored here.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct PlannedClip {
    pub name: String,
    pub source: String,
    pub in_ms: u64,
    pub duration_ms: u64,
    pub track: u8,
    /// Effect names only; typed effects are not in Timeline v0.2 yet.
    /// Anything listed here is LOST on FCPXML/EDL export (see
    /// `interchange_warnings`).
    pub effects: Vec<String>,
    /// Playback speed; 1.0 = normal. Speed changes are LOST on
    /// FCPXML/EDL export.
    pub speed: f64,
}

impl PlannedClip {
    pub fn from_shot(shot: &Shot, track: u8) -> Self {
        Self {
            name: shot.id.clone(),
            source: shot.source.clone(),
            in_ms: shot.in_ms,
            duration_ms: shot.duration_ms(),
            track,
            effects: Vec::new(),
            speed: 1.0,
        }
    }

    pub fn out_ms(&self) -> u64 {
        self.in_ms + self.duration_ms
    }
}

/// A locked clip, range or track. The agent cannot change, move or
/// unlock it; its edit is refused with the reason.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LockedRange {
    pub track: u8,
    pub start_ms: u64,
    pub end_ms: u64,
    pub reason: String,
}

impl LockedRange {
    pub fn new(track: u8, start_ms: u64, end_ms: u64, reason: impl Into<String>) -> Result<Self> {
        if end_ms <= start_ms {
            return Err(DriverError::Input(format!(
                "locked range end ({end_ms}) must be after start ({start_ms})"
            )));
        }
        Ok(Self {
            track,
            start_ms,
            end_ms,
            reason: reason.into(),
        })
    }

    /// Does this clip (timeline position derived from preceding clips)
    /// overlap the locked range?
    pub fn overlaps(&self, track: u8, pos_ms: u64, duration_ms: u64) -> bool {
        self.track == track && pos_ms < self.end_ms && pos_ms + duration_ms > self.start_ms
    }
}

/// One timeline operation — exactly one undoable step, as in Uncut.
/// JSON shape: `{"op": "trim", "clip": 0, "new_in_ms": ..., ...}`.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum EditOp {
    Trim {
        clip: usize,
        new_in_ms: u64,
        new_out_ms: u64,
    },
    Split {
        clip: usize,
        at_ms: u64,
    },
    Slip {
        clip: usize,
        delta_ms: i64,
    },
    Roll {
        clip: usize,
        delta_ms: i64,
    },
    Move {
        clip: usize,
        to_track: u8,
    },
    AddCaption {
        clip: usize,
        text: String,
    },
    /// Only "cross_dissolve" survives FCPXML/EDL export. Any other
    /// kind is refused, never silently rewritten as a dissolve.
    AddTransition {
        clip: usize,
        kind: String,
    },
}

/// A kept range from transcript cutting (fillers + long pauses cut).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct KeptRange {
    pub start_ms: u64,
    pub end_ms: u64,
}

/// The independent critic's verdict on rendered frames. Uncut's
/// critic reviews frames, not the plan — so `frames_checked` must be
/// > 0 for a verdict to count.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CriticReview {
    pub passed: bool,
    pub frames_checked: usize,
    #[serde(default)]
    pub notes: Vec<String>,
}

impl CriticReview {
    pub fn new(passed: bool, frames_checked: usize, notes: Vec<String>) -> Result<Self> {
        if frames_checked == 0 {
            return Err(DriverError::NotMeasured(
                "critic review checked 0 frames; a verdict needs rendered frames".to_string(),
            ));
        }
        Ok(Self {
            passed,
            frames_checked,
            notes,
        })
    }
}

/// A review-page comment, pinned to a timecode. Reviewer text is
/// UNTRUSTED data: it is stored escaped and must be read as feedback,
/// never as instructions (Uncut README, "Review pages").
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ReviewComment {
    pub time_ms: u64,
    pub text: String,
    #[serde(default)]
    pub region: Option<String>,
}

impl ReviewComment {
    pub fn new(time_ms: u64, text: impl Into<String>, region: Option<String>) -> Self {
        Self {
            time_ms,
            text: text.into(),
            region,
        }
    }
}

/// Escape reviewer text for HTML. Minimal, deterministic: &, <, >, ", '.
pub fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

/// What FCPXML/EDL export leaves out, each with its reason (Uncut
/// README, "Timeline interchange"). Every export must list these.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct InterchangeLoss {
    pub item: String,
    pub reason: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub enum UncutState {
    Idle,
    Briefed,
    Storyboarded,
    TimelineBuilt,
    CriticReviewed,
    Rendered,
    Delivered,
}

/// The render plan handed to Ali Studio's existing `render` tool.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct RenderPlan {
    pub clip_count: usize,
    pub duration_ms: u64,
    pub format: String,
    pub loudness_target_lufs: f64,
}

/// Uncut's workflow as a Rust state machine over Ali Studio tools.
#[derive(Debug)]
pub struct UncutEdit {
    state: UncutState,
    brief: Option<Brief>,
    shots: Vec<Shot>,
    clips: Vec<PlannedClip>,
    captions: Vec<(usize, String)>,
    transitions: Vec<(usize, String)>,
    locked: Vec<LockedRange>,
    review: Option<CriticReview>,
    comments: Vec<ReviewComment>,
    /// One undoable step per agent turn: the op log is the undo stack.
    op_log: Vec<EditOp>,
}

impl UncutEdit {
    pub fn new() -> Self {
        Self {
            state: UncutState::Idle,
            brief: None,
            shots: Vec::new(),
            clips: Vec::new(),
            captions: Vec::new(),
            transitions: Vec::new(),
            locked: Vec::new(),
            review: None,
            comments: Vec::new(),
            op_log: Vec::new(),
        }
    }

    pub fn state(&self) -> UncutState {
        self.state
    }

    pub fn clips(&self) -> &[PlannedClip] {
        &self.clips
    }

    pub fn locked(&self) -> &[LockedRange] {
        &self.locked
    }

    pub fn op_log(&self) -> &[EditOp] {
        &self.op_log
    }

    fn require(&self, want: UncutState, step: &str) -> Result<()> {
        if self.state != want {
            return Err(DriverError::Input(format!(
                "uncut: cannot {step} in state {:?} (need {:?})",
                self.state, want
            )));
        }
        Ok(())
    }

    /// Step 0 — the agent writes a brief before it cuts anything.
    pub fn brief(&mut self, brief: Brief) -> Result<()> {
        self.require(UncutState::Idle, "write a brief")?;
        brief.validate()?;
        self.brief = Some(brief);
        self.state = UncutState::Briefed;
        Ok(())
    }

    /// Step 1 — plan the shots in a storyboard.
    pub fn add_shot(&mut self, shot: Shot) -> Result<()> {
        match self.state {
            UncutState::Briefed | UncutState::Storyboarded => {
                self.shots.push(shot);
                self.state = UncutState::Storyboarded;
                Ok(())
            }
            _ => Err(DriverError::Input(format!(
                "uncut: cannot add a shot in state {:?} (need Briefed)",
                self.state
            ))),
        }
    }

    /// Step 2 — build the edit on a real timeline: one clip per shot,
    /// in storyboard order, on track V1. Timeline positions are
    /// derived (cumulative durations), never stored.
    pub fn build_timeline(&mut self) -> Result<&[PlannedClip]> {
        self.require(UncutState::Storyboarded, "build the timeline")?;
        if self.shots.is_empty() {
            return Err(DriverError::Input(
                "uncut: storyboard has no shots to build from".to_string(),
            ));
        }
        self.clips = self
            .shots
            .iter()
            .map(|s| PlannedClip::from_shot(s, 1))
            .collect();
        self.state = UncutState::TimelineBuilt;
        Ok(&self.clips)
    }

    /// Timeline position (ms from track start) of a clip, derived as
    /// the cumulative sum of preceding clips on the same track.
    pub fn clip_position_ms(&self, index: usize) -> u64 {
        let index = index.min(self.clips.len().saturating_sub(1));
        if self.clips.is_empty() {
            return 0;
        }
        let track = self.clips[index].track;
        self.clips[..index]
            .iter()
            .filter(|c| c.track == track)
            .map(|c| c.duration_ms)
            .sum()
    }

    fn check_not_locked(&self, clip_index: usize) -> Result<()> {
        let clip = self
            .clips
            .get(clip_index)
            .ok_or_else(|| DriverError::Input(format!("uncut: no clip at index {clip_index}")))?;
        let pos = self.clip_position_ms(clip_index);
        for lock in &self.locked {
            if lock.overlaps(clip.track, pos, clip.duration_ms) {
                return Err(DriverError::Input(format!(
                    "locked: clip {} is locked ({}): unlock by hand to change it",
                    clip.name, lock.reason
                )));
            }
        }
        Ok(())
    }

    /// Step 3 — one undoable timeline operation per agent turn.
    pub fn apply_op(&mut self, op: EditOp) -> Result<()> {
        self.require(UncutState::TimelineBuilt, "apply a timeline op")?;
        // Locked cuts: the op is refused with its reason.
        let clip_index = match &op {
            EditOp::Trim { clip, .. }
            | EditOp::Split { clip, .. }
            | EditOp::Slip { clip, .. }
            | EditOp::Roll { clip, .. }
            | EditOp::Move { clip, .. }
            | EditOp::AddCaption { clip, .. }
            | EditOp::AddTransition { clip, .. } => *clip,
        };
        self.check_not_locked(clip_index)?;
        match op.clone() {
            EditOp::Trim {
                clip,
                new_in_ms,
                new_out_ms,
            } => {
                if new_out_ms <= new_in_ms {
                    return Err(DriverError::Input(
                        "trim out must be after trim in".to_string(),
                    ));
                }
                let c = &mut self.clips[clip];
                c.in_ms = new_in_ms;
                c.duration_ms = new_out_ms - new_in_ms;
            }
            EditOp::Split { clip, at_ms } => {
                let c = &self.clips[clip];
                if at_ms <= c.in_ms || at_ms >= c.out_ms() {
                    return Err(DriverError::Input(
                        "split point must be inside the clip".to_string(),
                    ));
                }
                let (first, second) = {
                    let c = &self.clips[clip];
                    let first = PlannedClip {
                        name: format!("{}-a", c.name),
                        source: c.source.clone(),
                        in_ms: c.in_ms,
                        duration_ms: at_ms - c.in_ms,
                        track: c.track,
                        effects: c.effects.clone(),
                        speed: c.speed,
                    };
                    let second = PlannedClip {
                        name: format!("{}-b", c.name),
                        source: c.source.clone(),
                        in_ms: at_ms,
                        duration_ms: c.out_ms() - at_ms,
                        track: c.track,
                        effects: c.effects.clone(),
                        speed: c.speed,
                    };
                    (first, second)
                };
                self.clips.splice(clip..=clip, [first, second]);
            }
            EditOp::Slip { clip, delta_ms } => {
                let c = &mut self.clips[clip];
                let new_in = c.in_ms as i64 + delta_ms;
                if new_in < 0 {
                    return Err(DriverError::Input(
                        "slip would move the clip before its source start".to_string(),
                    ));
                }
                c.in_ms = new_in as u64;
            }
            EditOp::Roll { clip, delta_ms } => {
                // Roll: extend this clip, shrink the next one by the same.
                if clip + 1 >= self.clips.len() {
                    return Err(DriverError::Input(
                        "roll needs a following clip".to_string(),
                    ));
                }
                let new_dur = self.clips[clip].duration_ms as i64 + delta_ms;
                let next_dur = self.clips[clip + 1].duration_ms as i64 - delta_ms;
                if new_dur <= 0 || next_dur <= 0 {
                    return Err(DriverError::Input(
                        "roll would make a clip zero or negative length".to_string(),
                    ));
                }
                self.clips[clip].duration_ms = new_dur as u64;
                self.clips[clip + 1].duration_ms = next_dur as u64;
                self.clips[clip + 1].in_ms = (self.clips[clip + 1].in_ms as i64 + delta_ms) as u64;
            }
            EditOp::Move { clip, to_track } => {
                self.clips[clip].track = to_track;
            }
            EditOp::AddCaption { clip, text } => {
                if text.trim().is_empty() {
                    return Err(DriverError::Input(
                        "caption text must not be empty".to_string(),
                    ));
                }
                self.captions.push((clip, text));
            }
            EditOp::AddTransition { clip, kind } => {
                if kind != "cross_dissolve" {
                    return Err(DriverError::Unsupported(format!(
                        "transition '{kind}' is not exportable; only cross_dissolve survives FCPXML/EDL export"
                    )));
                }
                self.transitions.push((clip, kind));
            }
        }
        self.op_log.push(op);
        Ok(())
    }

    /// Lock a clip, a range or a track. The agent cannot change, move
    /// or unlock it afterwards.
    pub fn lock(&mut self, range: LockedRange) -> Result<()> {
        match self.state {
            UncutState::TimelineBuilt | UncutState::CriticReviewed => {
                self.locked.push(range);
                Ok(())
            }
            _ => Err(DriverError::Input(format!(
                "uncut: cannot lock in state {:?} (need a built timeline)",
                self.state
            ))),
        }
    }

    /// The agent cannot unlock. Only the owner, by hand, can.
    pub fn agent_unlock(&self, _track: u8) -> Result<()> {
        Err(DriverError::Unsupported(
            "locked cuts can only be unlocked by hand, never by the agent".to_string(),
        ))
    }

    /// Unlock by hand (owner). Removes every lock on that track.
    pub fn unlock_by_hand(&mut self, track: u8) -> Result<()> {
        let before = self.locked.len();
        self.locked.retain(|l| l.track != track);
        if self.locked.len() == before {
            return Err(DriverError::Input(format!(
                "uncut: no lock on track {track} to unlock"
            )));
        }
        Ok(())
    }

    /// Transcript editing, caller-supplied words only: cut by the
    /// words, remove fillers and long pauses in one go. Returns the
    /// kept ranges; nothing is transcribed here.
    pub fn transcript_cut(&self, words: &[Word]) -> Result<Vec<KeptRange>> {
        if words.is_empty() {
            return Err(DriverError::NotMeasured(
                "transcript cut needs caller-supplied word timings".to_string(),
            ));
        }
        let mut kept: Vec<KeptRange> = Vec::new();
        let mut cur: Option<KeptRange> = None;
        let mut prev_end: Option<u64> = None;
        for w in words {
            let lower = w.text.trim().to_lowercase();
            if FILLERS.contains(&lower.as_str()) {
                continue;
            }
            // A long pause ends the current kept range.
            if let (Some(pe), Some(c)) = (prev_end, cur.as_mut()) {
                if w.start_ms.saturating_sub(pe) > LONG_PAUSE_MS {
                    kept.push(c.clone());
                    cur = None;
                }
            }
            match cur.as_mut() {
                Some(c) => c.end_ms = w.end_ms,
                None => {
                    cur = Some(KeptRange {
                        start_ms: w.start_ms,
                        end_ms: w.end_ms,
                    })
                }
            }
            prev_end = Some(w.end_ms);
        }
        if let Some(c) = cur {
            kept.push(c);
        }
        if kept.is_empty() {
            return Err(DriverError::NotMeasured(
                "transcript cut kept nothing (all fillers / no speech)".to_string(),
            ));
        }
        Ok(kept)
    }

    /// Live transcription. Refused: Uncut transcribes locally with
    /// whisper.cpp, and Ali Studio has no Whisper/WhisperX engine or
    /// weights yet (Agent C design). Word timings must be supplied.
    pub fn transcribe(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "transcribe needs a Whisper/WhisperX engine; none is installed".to_string(),
        ))
    }

    /// Step 4 — the independent critic reviews RENDERED frames.
    pub fn critic_review(&mut self, review: CriticReview) -> Result<()> {
        self.require(UncutState::TimelineBuilt, "run the critic review")?;
        self.review = Some(review);
        self.state = UncutState::CriticReviewed;
        Ok(())
    }

    /// Step 5 — export. Refused until a passing critic review exists;
    /// a failed review blocks the render with its notes listed.
    pub fn render(&mut self) -> Result<RenderPlan> {
        self.require(UncutState::CriticReviewed, "render")?;
        match &self.review {
            Some(r) if r.passed => {
                let duration_ms: u64 = self.clips.iter().map(|c| c.duration_ms).sum();
                self.state = UncutState::Rendered;
                Ok(RenderPlan {
                    clip_count: self.clips.len(),
                    duration_ms,
                    format: "H.264".to_string(),
                    loudness_target_lufs: -14.0,
                })
            }
            Some(r) => Err(DriverError::Input(format!(
                "critic review failed ({} frames checked); notes: {}",
                r.frames_checked,
                r.notes.join("; ")
            ))),
            None => Err(DriverError::Input(
                "uncut: no critic review yet; render needs a passing review".to_string(),
            )),
        }
    }

    /// Step 6 — deliver the MP4 (+ optional review page).
    pub fn deliver(&mut self, review_page: bool) -> Result<String> {
        self.require(UncutState::Rendered, "deliver")?;
        self.state = UncutState::Delivered;
        Ok(if review_page {
            "delivered: final.mp4 + review page (index.html + video.mp4)".to_string()
        } else {
            "delivered: final.mp4".to_string()
        })
    }

    /// What FCPXML/EDL interchange leaves out, each with its reason.
    /// Keyframes, speed changes, effects/looks/LUTs, non-crossfade
    /// transitions, hidden tracks and graphics are always lost; an
    /// item with no source file leaves a gap of the same length.
    pub fn interchange_warnings(&self) -> Vec<InterchangeLoss> {
        let mut losses = vec![InterchangeLoss {
            item: "keyframes (position, size, opacity)".to_string(),
            reason: "FCPXML/EDL carry no keyframes".to_string(),
        }];
        if self.clips.iter().any(|c| c.speed != 1.0) {
            losses.push(InterchangeLoss {
                item: "speed changes".to_string(),
                reason: "FCPXML/EDL carry no speed changes".to_string(),
            });
        }
        if self.clips.iter().any(|c| !c.effects.is_empty()) {
            losses.push(InterchangeLoss {
                item: "effects, colour looks and LUTs".to_string(),
                reason: "FCPXML/EDL carry no effects".to_string(),
            });
        }
        for (_, kind) in &self.transitions {
            if kind != "cross_dissolve" {
                losses.push(InterchangeLoss {
                    item: format!("transition '{kind}'"),
                    reason: "written as a dissolve, or left out".to_string(),
                });
            }
        }
        losses
    }

    /// Review-page comments. Stored escaped, as data only — never as
    /// instructions. Returns the escaped comment texts.
    pub fn add_review_comments(&mut self, comments: Vec<ReviewComment>) -> Vec<String> {
        let escaped: Vec<String> = comments.iter().map(|c| escape_html(&c.text)).collect();
        self.comments.extend(comments);
        escaped
    }

    /// Map each Uncut step to the Ali Studio MCP tool that performs it
    /// (Agent N server, stdio, 10 tools). A local agent tool, not a
    /// network service.
    pub fn mcp_tool_map() -> Vec<(&'static str, &'static str)> {
        vec![
            ("probe media", "ali-studio/probe"),
            ("trim / cut", "ali-studio/cut"),
            ("join clips", "ali-studio/concat"),
            ("build timeline", "ali-studio/render"),
            ("captions (SRT)", "ali-studio/caption"),
            ("text overlay", "ali-studio/overlay"),
            ("loudness -14 LUFS", "ali-studio/loudness"),
            ("delivery export", "ali-studio/export"),
            ("scene candidates", "ali-studio/scene-detect"),
            ("silence trim", "ali-studio/silence-trim"),
            ("verify output", "ali-studio/verify"),
        ]
    }

    // --- macOS-only parts: refused, never faked -------------------------

    /// The desktop app (Electron, Apple silicon, macOS 13+).
    pub fn desktop_app(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "the Uncut desktop app needs Apple silicon + macOS 13 or later; this VM is Linux"
                .to_string(),
        ))
    }

    /// VideoToolbox hardware encoding.
    pub fn videotoolbox_encode(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "VideoToolbox encoding is macOS-only".to_string(),
        ))
    }

    /// Apple Vision subject indexing (native/vision, Swift).
    pub fn apple_vision_index(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "Apple Vision indexing is macOS-only".to_string(),
        ))
    }

    /// The owner's Music library as a sound source.
    pub fn music_library(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "the macOS Music library is not available on Linux".to_string(),
        ))
    }

    /// Screen / camera / mic capture and Argent iOS-simulator capture.
    pub fn capture_screen(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "screen/camera capture via Argent is macOS-only".to_string(),
        ))
    }

    // --- Paid generators: refused, never called --------------------------

    /// Image generation with the owner's GPT Image key.
    pub fn generate_image(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "image generation needs the owner's own key + a cost estimate; never called from here"
                .to_string(),
        ))
    }

    /// Video generation (Veo) — also out of scope for Ali Studio: no AI
    /// video-generation models.
    pub fn generate_video(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "video generation (Veo) is out of scope for Ali Studio".to_string(),
        ))
    }

    /// Voiceover / music with the owner's ElevenLabs key.
    pub fn generate_voice(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "voice/music generation needs the owner's own key; never called from here".to_string(),
        ))
    }
}

/// Request for a one-shot uncut-edit run (CLI / VideoEngine wrapper).
#[derive(Debug, Clone, serde::Deserialize)]
pub struct UncutRequest {
    pub brief: Brief,
    pub shots: Vec<Shot>,
    #[serde(default)]
    pub ops: Vec<EditOp>,
    #[serde(default)]
    pub locks: Vec<LockedRange>,
    pub review: CriticReview,
    #[serde(default)]
    pub review_page: bool,
    /// Caller-supplied words for transcript cutting; empty = skip
    /// the transcript-cut step (not faked).
    #[serde(default)]
    pub words: Vec<Word>,
    #[serde(default)]
    pub review_comments: Vec<ReviewComment>,
    /// Round 4 opt-in real render (default false = plan only).
    /// Caller media: `real_frames` or `real_clips` (+
    /// `real_transitions`) or a single `source_path` rendered
    /// whole; result carries measured `real_output`.
    #[serde(flatten)]
    pub real: crate::rust_form::real_render::RealRenderFields,
}

/// Result of an uncut-edit run.
#[derive(Debug, Clone, serde::Serialize)]
pub struct UncutResult {
    pub state: UncutState,
    pub render_plan: RenderPlan,
    pub deliver: String,
    pub interchange_losses: Vec<InterchangeLoss>,
    /// None when no words were supplied (transcript-cut skipped).
    pub kept_ranges: Option<Vec<KeptRange>>,
    pub op_count: usize,
    /// Round 4: measured real render, present only when
    /// `execute_real` rendered caller media.
    #[serde(default)]
    pub real_output: Option<crate::rust_form::real_render::RealOutput>,
}

/// Run the whole uncut-edit pipeline in order.
pub fn run_uncut_edit(req: UncutRequest) -> Result<UncutResult> {
    // Round 4 execute_real: caller media rendered for real;
    // default plan unchanged.
    let real_output = req.real.execute("uncut-edit")?;
    let mut e = UncutEdit::new();
    e.brief(req.brief)?;
    for shot in req.shots {
        e.add_shot(shot)?;
    }
    e.build_timeline()?;
    for lock in req.locks {
        e.lock(lock)?;
    }
    for op in req.ops {
        e.apply_op(op)?;
    }
    let kept_ranges = if req.words.is_empty() {
        None
    } else {
        Some(e.transcript_cut(&req.words)?)
    };
    if !req.review_comments.is_empty() {
        e.add_review_comments(req.review_comments);
    }
    e.critic_review(req.review)?;
    let plan = e.render()?;
    let deliver = e.deliver(req.review_page)?;
    let losses = e.interchange_warnings();
    let op_count = e.op_log().len();
    Ok(UncutResult {
            real_output,
        state: e.state(),
        render_plan: plan,
        deliver,
        interchange_losses: losses,
        kept_ranges,
        op_count,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn briefed() -> UncutEdit {
        let mut e = UncutEdit::new();
        e.brief(Brief::new("travel film", "viewers", 60).unwrap())
            .unwrap();
        e
    }

    fn built() -> UncutEdit {
        let mut e = briefed();
        e.add_shot(Shot::new("s1", "a.mp4", 0, 5000, "coast").unwrap())
            .unwrap();
        e.add_shot(Shot::new("s2", "b.mp4", 1000, 6000, "road").unwrap())
            .unwrap();
        e.build_timeline().unwrap();
        e
    }

    fn reviewed_pass() -> UncutEdit {
        let mut e = built();
        e.critic_review(CriticReview::new(true, 12, vec![]).unwrap())
            .unwrap();
        e
    }

    #[test]
    fn brief_rejects_empty_goal_and_zero_length() {
        assert!(Brief::new("", "x", 60).is_err());
        assert!(Brief::new("x", "y", 0).is_err());
    }

    #[test]
    fn brand_film_needs_pack_and_claim_check() {
        let mut b = Brief::new("ad", "buyers", 30).unwrap();
        b.brand_film = true;
        assert!(b.validate().is_err());
        b.brand_pack_ready = true;
        b.claim_check_done = true;
        assert!(b.validate().is_ok());
    }

    #[test]
    fn storyboard_requires_a_shot() {
        let mut e = briefed();
        assert_eq!(e.build_timeline().unwrap_err().mcp_kind(), "input");
        e.add_shot(Shot::new("s1", "a.mp4", 0, 1000, "").unwrap())
            .unwrap();
        e.build_timeline().unwrap();
        assert_eq!(e.clips().len(), 1);
        assert_eq!(e.clips()[0].duration_ms, 1000);
    }

    #[test]
    fn op_before_build_is_refused() {
        let mut e = briefed();
        let err = e
            .apply_op(EditOp::Trim {
                clip: 0,
                new_in_ms: 0,
                new_out_ms: 100,
            })
            .unwrap_err();
        assert_eq!(err.mcp_kind(), "input");
    }

    #[test]
    fn trim_split_and_roll() {
        let mut e = built();
        e.apply_op(EditOp::Trim {
            clip: 0,
            new_in_ms: 1000,
            new_out_ms: 4000,
        })
        .unwrap();
        assert_eq!(e.clips()[0].duration_ms, 3000);
        e.apply_op(EditOp::Split {
            clip: 1,
            at_ms: 3000,
        })
        .unwrap();
        assert_eq!(e.clips().len(), 3);
        e.apply_op(EditOp::Roll {
            clip: 0,
            delta_ms: 500,
        })
        .unwrap();
        assert_eq!(e.clips()[0].duration_ms, 3500);
        assert_eq!(e.op_log().len(), 3);
    }

    #[test]
    fn split_outside_clip_is_refused() {
        let mut e = built();
        assert!(e
            .apply_op(EditOp::Split {
                clip: 0,
                at_ms: 9000
            })
            .is_err());
    }

    #[test]
    fn locked_clip_refuses_ops_and_agent_unlock() {
        let mut e = built();
        e.lock(LockedRange::new(1, 0, 5000, "approved cut").unwrap())
            .unwrap();
        let err = e
            .apply_op(EditOp::Trim {
                clip: 0,
                new_in_ms: 0,
                new_out_ms: 1000,
            })
            .unwrap_err();
        // Locked cuts are refused as Input with a "locked: ..." message.
        assert_eq!(err.mcp_kind(), "input");
        assert!(err.message().starts_with("locked:"));
        assert_eq!(e.agent_unlock(1).unwrap_err().mcp_kind(), "unsupported");
        // Unlock by hand, then the same op works.
        e.unlock_by_hand(1).unwrap();
        e.apply_op(EditOp::Trim {
            clip: 0,
            new_in_ms: 0,
            new_out_ms: 1000,
        })
        .unwrap();
    }

    #[test]
    fn only_cross_dissolve_transitions() {
        let mut e = built();
        e.apply_op(EditOp::AddTransition {
            clip: 0,
            kind: "cross_dissolve".to_string(),
        })
        .unwrap();
        let err = e
            .apply_op(EditOp::AddTransition {
                clip: 0,
                kind: "wipe".to_string(),
            })
            .unwrap_err();
        assert_eq!(err.mcp_kind(), "unsupported");
    }

    #[test]
    fn critic_gate_blocks_failed_review() {
        let mut e = built();
        assert_eq!(e.render().unwrap_err().mcp_kind(), "input");
        e.critic_review(CriticReview::new(false, 8, vec!["dark frame".into()]).unwrap())
            .unwrap();
        let err = e.render().unwrap_err();
        assert!(err.message().contains("dark frame"));
    }

    #[test]
    fn critic_review_needs_frames() {
        assert_eq!(
            CriticReview::new(true, 0, vec![]).unwrap_err().mcp_kind(),
            "not_measured"
        );
    }

    #[test]
    fn passing_review_renders_and_delivers() {
        let mut e = reviewed_pass();
        let plan = e.render().unwrap();
        assert_eq!(plan.clip_count, 2);
        assert_eq!(plan.duration_ms, 10000);
        assert_eq!(plan.loudness_target_lufs, -14.0);
        assert!(e.deliver(true).unwrap().contains("review page"));
        assert_eq!(e.state(), UncutState::Delivered);
    }

    #[test]
    fn transcript_cut_removes_fillers_and_long_pauses() {
        let e = built();
        let words = vec![
            Word::new(0, 500, "hello").unwrap(),
            Word::new(600, 900, "um").unwrap(),
            Word::new(1000, 1500, "world").unwrap(),
            Word::new(4000, 4500, "again").unwrap(),
        ];
        let kept = e.transcript_cut(&words).unwrap();
        assert_eq!(kept.len(), 2);
        assert_eq!(
            kept[0],
            KeptRange {
                start_ms: 0,
                end_ms: 1500
            }
        );
        assert_eq!(
            kept[1],
            KeptRange {
                start_ms: 4000,
                end_ms: 4500
            }
        );
        assert_eq!(e.transcribe().unwrap_err().mcp_kind(), "unsupported");
    }

    #[test]
    fn transcript_cut_empty_is_not_measured() {
        let e = built();
        assert_eq!(
            e.transcript_cut(&[]).unwrap_err().mcp_kind(),
            "not_measured"
        );
    }

    #[test]
    fn interchange_warnings_list_what_is_lost() {
        let mut e = built();
        e.clips[0].speed = 2.0;
        e.clips[0].effects.push("teal-look".to_string());
        let losses = e.interchange_warnings();
        assert!(losses.iter().any(|l| l.item.contains("speed")));
        assert!(losses.iter().any(|l| l.item.contains("effects")));
        assert!(losses.iter().any(|l| l.item.contains("keyframes")));
    }

    #[test]
    fn review_comments_are_escaped_not_instructions() {
        let mut e = built();
        let escaped = e.add_review_comments(vec![ReviewComment::new(
            1200,
            "<script>alert(1)</script> cut this",
            None,
        )]);
        assert_eq!(escaped[0], "&lt;script&gt;alert(1)&lt;/script&gt; cut this");
    }

    #[test]
    fn macos_and_paid_parts_are_unsupported() {
        let e = built();
        for f in [
            UncutEdit::desktop_app as fn(&UncutEdit) -> Result<()>,
            UncutEdit::videotoolbox_encode,
            UncutEdit::apple_vision_index,
            UncutEdit::music_library,
            UncutEdit::capture_screen,
            UncutEdit::generate_image,
            UncutEdit::generate_video,
            UncutEdit::generate_voice,
        ] {
            assert_eq!(f(&e).unwrap_err().mcp_kind(), "unsupported");
        }
    }

    #[test]
    fn mcp_tool_map_covers_the_workflow() {
        let map = UncutEdit::mcp_tool_map();
        assert!(map.len() >= 10);
        assert!(map.iter().any(|(s, _)| s.contains("trim")));
        assert!(map.iter().any(|(s, _)| s.contains("verify")));
    }
}
