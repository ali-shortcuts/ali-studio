//! yap-studio workflow shape, as a Rust state machine.
//!
//! States: Idle -> FootageLoaded -> Transcribed -> StoryCut ->
//! Captioned -> Styled -> Reviewed -> Rendered -> Delivered.
//! Review notes send the project back to StoryCut for the next version;
//! approved notes become taste rules that apply to later videos.
//!
//! Mapping onto Ali Studio's merged tools:
//! - story cut        -> silence-trim + cut (kept intervals from words)
//! - captions         -> SRT caption (transcribe still Unsupported)
//! - look / cards     -> overlay (text) + export presets
//! - loudness         -> loudness (-14 LUFS, -1 dBTP)
//! - verify           -> verify (frame/sample counts, loudness, joins)
//! - phone review     -> review notes pinned to a time range
//! - taste rules      -> approved rules carried to the next project

use crate::driver_common::DriverError;
use crate::rust_form::{Result, TimeRangeMs, Word};

/// Which kind of video the project is. Voiceover is early in the source
/// tool and green screen is macOS-only; both are refused here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum VideoKind {
    /// Talking head, one or more takes to camera. The supported shape.
    TalkingHead,
    /// Voiceover from a voice memo + photos/clips. Early in the source
    /// tool; not implemented in this Rust form.
    Voiceover,
    /// Green screen cut-out over a page/photo/clip. macOS-only.
    GreenScreen,
    /// Screen recording. Not implemented in this Rust form.
    ScreenRecording,
}

/// Export shape. Vertical 9:16 is the default; horizontal 1920x1080
/// supports hard cuts, captions, cards and YouTube thumbnails.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Shape {
    Vertical,
    Horizontal,
}

impl Shape {
    pub fn dimensions(&self) -> (u32, u32) {
        match self {
            Shape::Vertical => (1080, 1920),
            Shape::Horizontal => (1920, 1080),
        }
    }
}

/// One of the card kinds timed to the words it is about. The source tool
/// has 30 card types; this enum names the portable ones. Cards are
/// rendered by HyperFrames in the source tool, so rendering them here is
/// `Unsupported` until the motion lane is unblocked — but the *plan*
/// (which card, when, with what text) is fully computed in Rust.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Card {
    pub kind: CardKind,
    pub range: TimeRangeMs,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CardKind {
    Title,
    Stat,
    Quote,
    Checklist,
    Steps,
    Chart,
    NameTag,
    Chapter,
    Broll,
}

impl CardKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            CardKind::Title => "title",
            CardKind::Stat => "stat",
            CardKind::Quote => "quote",
            CardKind::Checklist => "checklist",
            CardKind::Steps => "steps",
            CardKind::Chart => "chart",
            CardKind::NameTag => "name_tag",
            CardKind::Chapter => "chapter",
            CardKind::Broll => "broll",
        }
    }
}

/// A review note from the phone, pinned to a time range (or a frame).
/// The source tool's three actions are Cut this / Change this / Keep this.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ReviewAction {
    CutThis,
    ChangeThis(String),
    KeepThis,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ReviewNote {
    pub action: ReviewAction,
    pub range: TimeRangeMs,
    pub note: String,
}

/// A taste rule learned from an approved note. Rules the engine can
/// check (captions, cards, face clearance) are enforced; free-text rules
/// (pacing, filler words) are followed by the agent, unchecked — so this
/// form records them but never claims they were enforced.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TasteRule {
    pub text: String,
    /// True only when Ali Studio can measure/enforce the rule itself.
    pub enforceable: bool,
}

/// A verify finding. Every check is computed from measured values the
/// caller supplies; a check with no measurement reports `NotMeasured`,
/// never a fake pass.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct VerifyCheck {
    pub name: String,
    pub passed: bool,
    pub detail: String,
}

/// Measurements a caller supplies for `verify()`. Nothing is guessed.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RenderMeasurements {
    /// ffprobe duration of the rendered file, ms.
    pub duration_ms: Option<u64>,
    /// Expected duration from the render plan, ms.
    pub expected_duration_ms: Option<u64>,
    /// Integrated loudness, LUFS.
    pub loudness_lufs: Option<f64>,
    /// True peak, dBTP.
    pub true_peak_dbtp: Option<f64>,
    /// Frames decoded by a full decode pass.
    pub frames_decoded: Option<u64>,
    /// Expected frame count.
    pub frames_expected: Option<u64>,
    /// True when every join was checked for clicks / broken words.
    pub joins_checked: bool,
    /// Face boxes measured (x, y, w, h in 0..=1000); empty = not measured.
    pub face_boxes: Vec<(u32, u32, u32, u32)>,
    /// True when a caption/card overlaps a face box.
    pub text_covers_face: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum State {
    Idle,
    FootageLoaded,
    Transcribed,
    StoryCut,
    Captioned,
    Styled,
    Reviewed,
    Rendered,
    Delivered,
}

/// A talking-head project in the yap-studio shape.
#[derive(Debug)]
pub struct YapProject {
    pub name: String,
    pub kind: VideoKind,
    pub shape: Shape,
    pub state: State,
    pub takes: Vec<String>,
    pub words: Vec<Word>,
    /// Intervals kept after the story cut (source minus fillers,
    /// restarts and pauses longer than `pause_cut_ms`).
    pub kept: Vec<TimeRangeMs>,
    /// Long pauses removed, in ms.
    pub pause_cut_ms: u64,
    pub captions_srt: Option<String>,
    pub look: Option<String>,
    pub cards: Vec<Card>,
    pub notes: Vec<ReviewNote>,
    pub taste_rules: Vec<TasteRule>,
    /// How many review rounds have happened (max 3, like the source).
    pub review_rounds: u32,
    pub render_plan_ms: Option<u64>,
    pub checks: Vec<VerifyCheck>,
}

impl YapProject {
    pub fn new(name: impl Into<String>, kind: VideoKind, shape: Shape) -> Result<Self> {
        let name = name.into();
        if name.trim().is_empty() {
            return Err(DriverError::Input(
                "project name must not be empty".to_string(),
            ));
        }
        if kind != VideoKind::TalkingHead {
            return Err(DriverError::Unsupported(
                match kind {
                    VideoKind::Voiceover => {
                        "voiceover is early in yap-studio and not implemented in this Rust form"
                    }
                    VideoKind::GreenScreen => {
                        "green screen cut-outs need macOS (person cut-out, Xcode tools)"
                    }
                    VideoKind::ScreenRecording => {
                        "screen recording is not implemented in this Rust form"
                    }
                    VideoKind::TalkingHead => unreachable!(),
                }
                .to_string(),
            ));
        }
        Ok(Self {
            name,
            kind,
            shape,
            state: State::Idle,
            takes: Vec::new(),
            words: Vec::new(),
            kept: Vec::new(),
            pause_cut_ms: 1500,
            captions_srt: None,
            look: None,
            cards: Vec::new(),
            notes: Vec::new(),
            taste_rules: Vec::new(),
            review_rounds: 0,
            render_plan_ms: None,
            checks: Vec::new(),
        })
    }

    fn require(&self, state: State, what: &str) -> Result<()> {
        if self.state != state {
            return Err(DriverError::Input(format!(
                "{} requires state {:?}, project is {:?}",
                what, state, self.state
            )));
        }
        Ok(())
    }

    /// Drop raw takes in. Originals are never modified — the project only
    /// records their paths (the inbox copy is a file operation, not a
    /// state-machine step).
    pub fn load_footage(&mut self, takes: Vec<String>) -> Result<()> {
        self.require(State::Idle, "load_footage")?;
        if takes.is_empty() {
            return Err(DriverError::Input(
                "at least one take is required".to_string(),
            ));
        }
        self.takes = takes;
        self.state = State::FootageLoaded;
        Ok(())
    }

    /// Transcribe on the caller's own computer. There is NO speech model
    /// in this VM, so transcribing here is `Unsupported`. The caller must
    /// supply the word-level transcript instead — words are never invented.
    pub fn transcribe(&mut self) -> Result<()> {
        Err(DriverError::Unsupported(
            "transcribe: no Whisper/WhisperX speech model installed in this VM".to_string(),
        ))
    }

    /// Attach a caller-supplied word-level transcript.
    pub fn attach_transcript(&mut self, words: Vec<Word>) -> Result<()> {
        self.require(State::FootageLoaded, "attach_transcript")?;
        if words.is_empty() {
            return Err(DriverError::Input(
                "transcript must contain at least one word".to_string(),
            ));
        }
        for w in words.windows(2) {
            if w[1].start_ms < w[0].end_ms {
                return Err(DriverError::Input(
                    "transcript words must be in time order without overlap".to_string(),
                ));
            }
        }
        self.words = words;
        self.state = State::Transcribed;
        Ok(())
    }

    /// Story cut: fillers, restarts and pauses longer than `pause_cut_ms`
    /// come out. Kept intervals are source minus the removed spans.
    /// Every join is a kept-interval boundary and must be checked by
    /// `verify()` — the cut itself never claims the joins are clean.
    pub fn story_cut(&mut self) -> Result<()> {
        self.require(State::Transcribed, "story_cut")?;
        let mut kept: Vec<TimeRangeMs> = Vec::new();
        let mut cursor: Option<u64> = None;
        let mut prev_end: Option<u64> = None;
        for w in &self.words {
            if w.is_filler || w.is_restart {
                continue;
            }
            if let Some(pe) = prev_end {
                let gap = w.start_ms.saturating_sub(pe);
                if gap > self.pause_cut_ms {
                    if let Some(c) = cursor {
                        kept.push(TimeRangeMs {
                            start_ms: c,
                            end_ms: pe,
                        });
                    }
                    cursor = None;
                }
            }
            if cursor.is_none() {
                cursor = Some(w.start_ms);
            }
            prev_end = Some(w.end_ms);
        }
        if let (Some(c), Some(pe)) = (cursor, prev_end) {
            kept.push(TimeRangeMs {
                start_ms: c,
                end_ms: pe,
            });
        }
        if kept.is_empty() {
            return Err(DriverError::Input(
                "story cut removed everything: transcript is only fillers/restarts".to_string(),
            ));
        }
        self.kept = kept;
        self.state = State::StoryCut;
        Ok(())
    }

    /// Total kept duration in ms.
    pub fn kept_ms(&self) -> u64 {
        self.kept.iter().map(|r| r.duration_ms()).sum()
    }

    /// Attach SRT captions. Caption dialogue is never invented: the SRT
    /// must come from the transcript. Face clearance is `NotMeasured`
    /// unless face boxes are supplied at verify time.
    pub fn add_captions(&mut self, srt_path: impl Into<String>) -> Result<()> {
        self.require(State::StoryCut, "add_captions")?;
        let srt_path = srt_path.into();
        if srt_path.trim().is_empty() {
            return Err(DriverError::Input("SRT path must not be empty".to_string()));
        }
        self.captions_srt = Some(srt_path);
        self.state = State::Captioned;
        Ok(())
    }

    /// Pick a look (font, colours, highlight) on a still from the take.
    /// The look is a name only here; rendering it needs the motion lane.
    pub fn apply_look(&mut self, look: impl Into<String>) -> Result<()> {
        self.require(State::Captioned, "apply_look")?;
        let look = look.into();
        if look.trim().is_empty() {
            return Err(DriverError::Input(
                "look name must not be empty".to_string(),
            ));
        }
        self.look = Some(look);
        self.state = State::Styled;
        Ok(())
    }

    /// Add cards timed to the words they are about. A card whose range
    /// falls entirely outside the kept intervals is refused — cards must
    /// be about words that survived the cut.
    pub fn add_card(&mut self, card: Card) -> Result<()> {
        if self.state != State::Styled && self.state != State::Reviewed {
            return Err(DriverError::Input(format!(
                "add_card requires state Styled or Reviewed, project is {:?}",
                self.state
            )));
        }
        let inside = self.kept.iter().any(|k| k.overlaps(&card.range));
        if !inside {
            return Err(DriverError::Input(
                "card range falls outside the kept story intervals".to_string(),
            ));
        }
        self.cards.push(card);
        Ok(())
    }

    /// Phone review: notes pinned to a range. Cut/Change/Keep. After a
    /// review round the project goes back to StoryCut so the next version
    /// follows the notes; max 3 rounds.
    pub fn review(&mut self, notes: Vec<ReviewNote>) -> Result<()> {
        if self.state != State::Styled && self.state != State::Rendered {
            return Err(DriverError::Input(format!(
                "review requires state Styled or Rendered, project is {:?}",
                self.state
            )));
        }
        if self.review_rounds >= 3 {
            return Err(DriverError::Cancelled);
        }
        for note in &notes {
            if let ReviewAction::CutThis = note.action {
                // Apply the cut: remove the noted range from the kept list.
                let mut next: Vec<TimeRangeMs> = Vec::new();
                for k in &self.kept {
                    if !k.overlaps(&note.range) {
                        next.push(*k);
                    } else {
                        if note.range.start_ms > k.start_ms {
                            next.push(TimeRangeMs {
                                start_ms: k.start_ms,
                                end_ms: note.range.start_ms,
                            });
                        }
                        if note.range.end_ms < k.end_ms {
                            next.push(TimeRangeMs {
                                start_ms: note.range.end_ms,
                                end_ms: k.end_ms,
                            });
                        }
                    }
                }
                self.kept = next;
            }
        }
        self.notes.extend(notes);
        self.review_rounds += 1;
        self.state = State::Reviewed;
        Ok(())
    }

    /// Return to the story cut for the next version after review.
    pub fn next_version(&mut self) -> Result<()> {
        self.require(State::Reviewed, "next_version")?;
        if self.kept.is_empty() {
            return Err(DriverError::Input(
                "review cut everything: nothing left to render".to_string(),
            ));
        }
        self.state = State::StoryCut;
        Ok(())
    }

    /// Approve a note as a taste rule for the next video. Enforceable
    /// rules (captions, cards, face clearance) are applied by the engine;
    /// free-text rules (pacing, filler words) are recorded as
    /// unenforceable — the agent follows them, unchecked, and this form
    /// never claims otherwise.
    pub fn approve_taste_rule(&mut self, text: impl Into<String>, enforceable: bool) -> Result<()> {
        let text = text.into();
        if text.trim().is_empty() {
            return Err(DriverError::Input(
                "taste rule text must not be empty".to_string(),
            ));
        }
        self.taste_rules.push(TasteRule { text, enforceable });
        Ok(())
    }

    /// Render plan: kept duration, shape dimensions, -14 LUFS / -1 dBTP.
    /// The actual render needs the motion lane (HyperFrames) for cards
    /// and captions, so `render()` refuses when cards are present and
    /// there is no motion renderer — the plan itself is always computed.
    pub fn render_plan(&mut self) -> Result<u64> {
        if self.state != State::Reviewed && self.state != State::Styled {
            return Err(DriverError::Input(format!(
                "render_plan requires state Styled or Reviewed, project is {:?}",
                self.state
            )));
        }
        let ms = self.kept_ms();
        self.render_plan_ms = Some(ms);
        Ok(ms)
    }

    /// Render the final video. Cards need the HyperFrames motion lane,
    /// which is blocked (Agent F), so a project WITH cards refuses here
    /// with `Unsupported` instead of rendering without them. A project
    /// with no cards renders as a plain cut + captions plan.
    pub fn render(&mut self) -> Result<()> {
        if self.state != State::Reviewed && self.state != State::Styled {
            return Err(DriverError::Input(format!(
                "render requires state Styled or Reviewed, project is {:?}",
                self.state
            )));
        }
        if !self.cards.is_empty() {
            return Err(DriverError::Unsupported(
                "render with cards needs the HyperFrames motion lane (blocked, Agent F)"
                    .to_string(),
            ));
        }
        if self.render_plan_ms.is_none() {
            self.render_plan()?;
        }
        self.state = State::Rendered;
        Ok(())
    }

    /// Verify the render before anyone watches it. Every check is
    /// computed from the caller's measurements; unmeasured checks report
    /// `NotMeasured` and the whole verify reports them — never a fake pass.
    pub fn verify(&mut self, m: &RenderMeasurements) -> Result<Vec<VerifyCheck>> {
        if self.state != State::Rendered {
            return Err(DriverError::Input(format!(
                "verify requires state Rendered, project is {:?}",
                self.state
            )));
        }
        let mut checks: Vec<VerifyCheck> = Vec::new();
        let expected = self.render_plan_ms.unwrap_or(0);
        match (m.duration_ms, m.expected_duration_ms) {
            (Some(got), Some(_)) => {
                let diff = got.abs_diff(expected);
                checks.push(VerifyCheck {
                    name: "duration".into(),
                    passed: diff <= 150,
                    detail: format!(
                        "expected {} ms, got {} ms (diff {} ms)",
                        expected, got, diff
                    ),
                });
            }
            _ => checks.push(VerifyCheck {
                name: "duration".into(),
                passed: false,
                detail: "not measured: no ffprobe duration supplied".into(),
            }),
        }
        match (m.loudness_lufs, m.true_peak_dbtp) {
            (Some(lufs), Some(tp)) => checks.push(VerifyCheck {
                name: "loudness".into(),
                passed: (lufs - -14.0).abs() <= 1.0 && tp <= -1.0,
                detail: format!(
                    "{:.2} LUFS, {:.2} dBTP (target -14 LUFS, <= -1 dBTP)",
                    lufs, tp
                ),
            }),
            _ => checks.push(VerifyCheck {
                name: "loudness".into(),
                passed: false,
                detail: "not measured: no loudness values supplied".into(),
            }),
        }
        match (m.frames_decoded, m.frames_expected) {
            (Some(got), Some(exp)) => checks.push(VerifyCheck {
                name: "frames".into(),
                passed: got == exp,
                detail: format!("decoded {} frames, expected {}", got, exp),
            }),
            _ => checks.push(VerifyCheck {
                name: "frames".into(),
                passed: false,
                detail: "not measured: no frame counts supplied".into(),
            }),
        }
        checks.push(VerifyCheck {
            name: "joins".into(),
            passed: m.joins_checked,
            detail: if m.joins_checked {
                "every join checked for clicks / broken words".into()
            } else {
                "not measured: joins were not checked".into()
            },
        });
        if m.face_boxes.is_empty() {
            checks.push(VerifyCheck {
                name: "face_clearance".into(),
                passed: false,
                detail: "not measured: no face boxes supplied".into(),
            });
        } else {
            checks.push(VerifyCheck {
                name: "face_clearance".into(),
                passed: !m.text_covers_face,
                detail: if m.text_covers_face {
                    "FAIL: captions/cards cover a face".into()
                } else {
                    "captions/cards clear of all measured faces".into()
                },
            });
        }
        self.checks = checks.clone();
        Ok(checks)
    }

    /// Approve the final and deliver. All verify checks must have passed;
    /// any failing or unmeasured check blocks delivery.
    pub fn deliver(&mut self) -> Result<()> {
        self.require(State::Rendered, "deliver")?;
        if self.checks.is_empty() {
            return Err(DriverError::NotMeasured(
                "deliver requires verify() first".to_string(),
            ));
        }
        if self.checks.iter().any(|c| !c.passed) {
            let failed: Vec<&str> = self
                .checks
                .iter()
                .filter(|c| !c.passed)
                .map(|c| c.name.as_str())
                .collect();
            return Err(DriverError::Input(format!(
                "verify failed, cannot deliver: {}",
                failed.join(", ")
            )));
        }
        self.state = State::Delivered;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rust_form::Word;

    fn words() -> Vec<Word> {
        let mut ws = vec![
            Word::new(0, 500, "hello").unwrap(),
            Word::new(500, 900, "um").unwrap(),
            Word::new(1200, 1800, "world").unwrap(),
            Word::new(4000, 4400, "this").unwrap(),
            Word::new(4400, 4700, "is").unwrap(),
            Word::new(4700, 5200, "yap").unwrap(),
        ];
        ws[1].is_filler = true;
        ws
    }

    fn project() -> YapProject {
        let mut p = YapProject::new("test", VideoKind::TalkingHead, Shape::Vertical).unwrap();
        p.load_footage(vec!["take1.mp4".into()]).unwrap();
        p.attach_transcript(words()).unwrap();
        p
    }

    fn styled() -> YapProject {
        let mut p = project();
        p.story_cut().unwrap();
        p.add_captions("caps.srt").unwrap();
        p.apply_look("clean").unwrap();
        p
    }

    #[test]
    fn new_rejects_non_talking_head() {
        assert_eq!(
            YapProject::new("x", VideoKind::GreenScreen, Shape::Vertical)
                .unwrap_err()
                .mcp_kind(),
            "unsupported"
        );
        assert_eq!(
            YapProject::new("x", VideoKind::Voiceover, Shape::Vertical)
                .unwrap_err()
                .mcp_kind(),
            "unsupported"
        );
    }

    #[test]
    fn transcribe_is_unsupported() {
        let mut p = project();
        assert_eq!(p.transcribe().unwrap_err().mcp_kind(), "unsupported");
    }

    #[test]
    fn story_cut_removes_filler_and_long_pause() {
        let mut p = project();
        p.story_cut().unwrap();
        // hello(0-500) + world(1200-1800) kept as one interval 0-1800;
        // gap 1800->4000 is 2200ms > 1500ms pause cut, so second interval 4000-5200.
        assert_eq!(p.kept.len(), 2);
        assert_eq!(
            p.kept[0],
            TimeRangeMs {
                start_ms: 0,
                end_ms: 1800
            }
        );
        assert_eq!(
            p.kept[1],
            TimeRangeMs {
                start_ms: 4000,
                end_ms: 5200
            }
        );
        assert_eq!(p.kept_ms(), 3000);
    }

    #[test]
    fn card_outside_kept_intervals_is_refused() {
        let mut p = styled();
        let card = Card {
            kind: CardKind::Stat,
            range: TimeRangeMs {
                start_ms: 2000,
                end_ms: 3000,
            },
            text: "42%".into(),
        };
        assert_eq!(p.add_card(card).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn review_cut_this_removes_range_and_next_version_works() {
        let mut p = styled();
        p.review(vec![ReviewNote {
            action: ReviewAction::CutThis,
            range: TimeRangeMs {
                start_ms: 4000,
                end_ms: 5200,
            },
            note: "cut the ending".into(),
        }])
        .unwrap();
        assert_eq!(p.kept.len(), 1);
        assert_eq!(p.kept_ms(), 1800);
        assert_eq!(p.review_rounds, 1);
        p.next_version().unwrap();
        assert_eq!(p.state, State::StoryCut);
    }

    #[test]
    fn render_with_cards_is_unsupported() {
        let mut p = styled();
        p.add_card(Card {
            kind: CardKind::Title,
            range: TimeRangeMs {
                start_ms: 0,
                end_ms: 1000,
            },
            text: "Hello".into(),
        })
        .unwrap();
        assert_eq!(p.render().unwrap_err().mcp_kind(), "unsupported");
    }

    #[test]
    fn render_without_cards_verify_deliver() {
        let mut p = styled();
        p.render().unwrap();
        let m = RenderMeasurements {
            duration_ms: Some(3000),
            expected_duration_ms: Some(3000),
            loudness_lufs: Some(-14.01),
            true_peak_dbtp: Some(-1.2),
            frames_decoded: Some(90),
            frames_expected: Some(90),
            joins_checked: true,
            face_boxes: vec![(100, 100, 200, 200)],
            text_covers_face: false,
        };
        let checks = p.verify(&m).unwrap();
        assert!(checks.iter().all(|c| c.passed), "{:?}", checks);
        p.deliver().unwrap();
        assert_eq!(p.state, State::Delivered);
    }

    #[test]
    fn verify_without_measurements_blocks_deliver() {
        let mut p = styled();
        p.render().unwrap();
        let m = RenderMeasurements::default();
        let checks = p.verify(&m).unwrap();
        assert!(checks.iter().any(|c| !c.passed));
        assert!(p.deliver().unwrap_err().message().contains("verify failed"));
    }

    #[test]
    fn paid_services_are_refused() {
        // Shared PaidService: ElevenLabs maps by name, Pexels is Other.
        use crate::rust_form::PaidService;
        assert_eq!(PaidService::ElevenLabs.refuse().mcp_kind(), "unsupported");
        assert_eq!(
            PaidService::from_name("pexels").refuse().mcp_kind(),
            "unsupported"
        );
    }

    #[test]
    fn taste_rule_records_enforceability_honestly() {
        let mut p = styled();
        p.approve_taste_rule("captions never cover the face", true)
            .unwrap();
        p.approve_taste_rule("keep the pace snappy", false).unwrap();
        assert_eq!(p.taste_rules.len(), 2);
        assert!(p.taste_rules[0].enforceable);
        assert!(!p.taste_rules[1].enforceable);
    }
}

impl Default for VideoKind {
    fn default() -> Self {
        VideoKind::TalkingHead
    }
}

impl Default for Shape {
    fn default() -> Self {
        Shape::Vertical
    }
}

/// Request for a one-shot yap-studio run (CLI / VideoEngine
/// wrapper). All input is caller-supplied: takes, a word-level
/// transcript, an SRT path, a look name, cards, review notes and
/// taste rules. Transcribe is refused `Unsupported` — words are
/// never invented. Cards need the HyperFrames motion lane, so a
/// project WITH cards refuses at render time.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct YapRequest {
    pub name: String,
    #[serde(default)]
    pub kind: VideoKind,
    #[serde(default)]
    pub shape: Shape,
    pub takes: Vec<String>,
    pub words: Vec<Word>,
    pub srt_path: String,
    pub look: String,
    #[serde(default)]
    pub cards: Vec<Card>,
    #[serde(default)]
    pub notes: Vec<ReviewNote>,
    #[serde(default)]
    pub taste_rules: Vec<TasteRule>,
    /// Measurements for verify(). Without them every check reports
    /// unmeasured and deliver is refused — never a fake pass.
    #[serde(default)]
    pub measurements: Option<RenderMeasurements>,
    /// Round 4 opt-in real render (default false = plan only).
    /// Caller media: `real_frames` or `real_clips` (+
    /// `real_transitions`) or a single `source_path` rendered
    /// whole; result carries measured `real_output`.
    #[serde(flatten)]
    pub real: crate::rust_form::real_render::RealRenderFields,
}

/// Result of a yap-studio run.
#[derive(Debug, Clone, serde::Serialize)]
pub struct YapResult {
    pub state: State,
    pub kept_ms: u64,
    pub render_ms: u64,
    pub card_count: usize,
    pub taste_rule_count: usize,
    pub review_rounds: u32,
    pub checks: Vec<VerifyCheck>,
    /// Round 4: measured real render, present only when
    /// `execute_real` rendered caller media.
    #[serde(default)]
    pub real_output: Option<crate::rust_form::real_render::RealOutput>,
}

/// Run the whole yap pipeline in order: footage -> transcript ->
/// story cut -> captions -> look -> cards -> review (if notes) ->
/// next version -> render plan -> render -> verify -> deliver.
/// A review round sends the project back to the story cut, so
/// captions/look/cards are re-applied for the next version.
pub fn run_yap(req: YapRequest) -> Result<YapResult> {
    // Round 4 execute_real: caller media rendered for real;
    // default plan unchanged.
    let real_output = req.real.execute("yap-studio")?;
    let mut p = YapProject::new(req.name, req.kind, req.shape)?;
    p.load_footage(req.takes)?;
    p.attach_transcript(req.words)?;
    p.story_cut()?;
    p.add_captions(req.srt_path.clone())?;
    p.apply_look(req.look.clone())?;
    for card in &req.cards {
        p.add_card(card.clone())?;
    }
    if !req.notes.is_empty() {
        p.review(req.notes)?;
        p.next_version()?;
        p.add_captions(req.srt_path)?;
        p.apply_look(req.look)?;
        for card in &req.cards {
            p.add_card(card.clone())?;
        }
    }
    for rule in &req.taste_rules {
        p.approve_taste_rule(rule.text.clone(), rule.enforceable)?;
    }
    let render_ms = p.render_plan()?;
    p.render()?;
    let measurements = req.measurements.unwrap_or_default();
    let checks = p.verify(&measurements)?;
    p.deliver()?;
    Ok(YapResult {
            real_output,
        state: p.state,
        kept_ms: p.kept_ms(),
        render_ms,
        card_count: p.cards.len(),
        taste_rule_count: p.taste_rules.len(),
        review_rounds: p.review_rounds,
        checks,
    })
}
