//! Rust-form conversions of three blocked Skills, merged into Ali Studio
//! (Agent R, 2026-12-02; originally Agent P, work/rust-form-shorts/).
//!
//! ORIGINAL work, rebuilt as Rust state machines from ONLY the
//! high-level workflow summaries in
//! `work/per-tool/{claude-shorts,video-use,ghost-editor}/INSTALL-REPORT.md`
//! plus the conversion shape in the parent task. No repo content was
//! executed, imported, sourced, or copied verbatim; no SKILL.md text is
//! reproduced here. Where a repo's workflow was never summarised
//! (claude-shorts: blocked before any summary), `shorts.rs` implements
//! ONLY the generic shape named in the task — segments -> score ->
//! vertical crop -> caption -> export — and says so in its docs. It
//! must NOT be described as a port of claude-shorts' workflow.
//!
//! DEDUP (Agent R merge): this module does NOT define its own error
//! type or export presets. Errors are the crate's single
//! `driver_common::DriverError` (7 MCP kinds); export presets are the
//! crate's single `tools::export::Preset` (`lookup_preset`); the shared
//! `TranscriptSegment` / `VerticalCrop` / `vertical_crop_plan` live in
//! `rust_form/mod.rs`. P's `ErrorKind`, `RustFormError` and
//! `ExportPreset` were dropped at merge time — one copy only.

use crate::driver_common::DriverError;
use crate::rust_form::{vertical_crop_plan, Result, VerticalCrop};
use crate::tools::export::lookup_preset;

// `Word` lives in `rust_form/mod.rs` (shared by talking_head,
// herk_edit and uncut) — re-exported here so the CLI (`read_words`)
// and existing callers are unchanged.
pub use crate::rust_form::Word;

/// A take candidate for one sentence: a contiguous span of words.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TakeCandidate {
    pub sentence_idx: usize,
    pub start_ms: u64,
    pub end_ms: u64,
    /// Words covered — the ranking signal. Best take = most words,
    /// earliest on a tie. No content judgement is claimed.
    pub word_count: usize,
}

/// The seven one-word presets named in the report. Recipes (19 named
/// styles) are NOT ported here — one preset at a time, starting here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StylePreset {
    Clean,
    Editorial,
    Meme,
    Cinematic,
    Launch,
    Kinetic,
    Pop,
}

impl StylePreset {
    pub fn from_name(name: &str) -> Result<Self> {
        match name {
            "clean" => Ok(StylePreset::Clean),
            "editorial" => Ok(StylePreset::Editorial),
            "meme" => Ok(StylePreset::Meme),
            "cinematic" => Ok(StylePreset::Cinematic),
            "launch" => Ok(StylePreset::Launch),
            "kinetic" => Ok(StylePreset::Kinetic),
            "pop" => Ok(StylePreset::Pop),
            other => Err(DriverError::Unsupported(format!("style preset '{other}' is not ported — the 7 presets are clean/editorial/meme/cinematic/launch/kinetic/pop"),
            )),
        }
    }
}

/// Face position, for keeping captions off the face. Supplied by the
/// caller once a face-track driver exists; until then it is None and
/// face-aware placement refuses honestly.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FaceBox {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TalkingHeadState {
    Idle,
    Prepped,
    Transcribed,
    TakesSelected,
    Styled,
    Approved,
    Rendered,
    Delivered,
}

/// Talking-head -> vertical reel, as a Rust state machine.
#[derive(Debug)]
pub struct TalkingHeadPipeline {
    state: TalkingHeadState,
    src_w: u32,
    src_h: u32,
    words: Vec<Word>,
    takes: Vec<TakeCandidate>,
    style: Option<StylePreset>,
    approved: bool,
    /// Voice level target for the prep step (report: -16 LUFS).
    pub voice_lufs: f64,
}

impl TalkingHeadPipeline {
    pub fn new() -> Self {
        Self {
            state: TalkingHeadState::Idle,
            src_w: 0,
            src_h: 0,
            words: Vec::new(),
            takes: Vec::new(),
            style: None,
            approved: false,
            voice_lufs: -16.0,
        }
    }

    pub fn state(&self) -> TalkingHeadState {
        self.state
    }

    fn require(&self, want: TalkingHeadState, step: &str) -> Result<()> {
        if self.state != want {
            return Err(DriverError::Input(format!(
                "talking-head: cannot {step} in state {:?} (need {:?})",
                self.state, want
            )));
        }
        Ok(())
    }

    /// Step 1 — prep: record the source frame and normalise the voice
    /// target. No media is processed here; the plan is what is built.
    pub fn prep(&mut self, src_w: u32, src_h: u32) -> Result<VerticalCrop> {
        self.require(TalkingHeadState::Idle, "prep")?;
        let crop = vertical_crop_plan(src_w, src_h)?;
        self.src_w = src_w;
        self.src_h = src_h;
        self.state = TalkingHeadState::Prepped;
        Ok(crop)
    }

    /// Step 2 — load the caller-supplied word transcript.
    pub fn load_words(&mut self, words: Vec<Word>) -> Result<()> {
        self.require(TalkingHeadState::Prepped, "load words")?;
        if words.is_empty() {
            return Err(DriverError::Input(
                "talking-head: empty word transcript".to_string(),
            ));
        }
        for w in words.windows(2) {
            if w[1].start_ms < w[0].end_ms {
                return Err(DriverError::Input(
                    "talking-head: words overlap or are out of order".to_string(),
                ));
            }
        }
        self.words = words;
        self.state = TalkingHeadState::Transcribed;
        Ok(())
    }

    /// Step 3 — take selection: best take per sentence.
    /// Cut padding from the report: first word -100 ms, last word +200 ms.
    /// Candidates are caller-supplied spans; ranking is word count only.
    pub fn select_takes(&mut self, candidates: Vec<TakeCandidate>) -> Result<&[TakeCandidate]> {
        self.require(TalkingHeadState::Transcribed, "select takes")?;
        if candidates.is_empty() {
            return Err(DriverError::Input(
                "talking-head: no take candidates".to_string(),
            ));
        }
        let mut best: Vec<TakeCandidate> = Vec::new();
        // Group by sentence, keep the max-word-count candidate per group.
        let mut idxs: Vec<usize> = (0..candidates.len()).collect();
        idxs.sort_by_key(|&i| {
            (
                candidates[i].sentence_idx,
                std::cmp::Reverse(candidates[i].word_count),
                candidates[i].start_ms,
            )
        });
        let mut seen: Vec<usize> = Vec::new();
        for &i in &idxs {
            if !seen.contains(&candidates[i].sentence_idx) {
                seen.push(candidates[i].sentence_idx);
                let mut c = candidates[i].clone();
                // Apply the documented cut padding, clamped at zero.
                c.start_ms = c.start_ms.saturating_sub(100);
                c.end_ms += 200;
                best.push(c);
            }
        }
        best.sort_by_key(|c| c.start_ms);
        self.takes = best;
        self.state = TalkingHeadState::TakesSelected;
        Ok(&self.takes)
    }

    /// Step 4 — pick a style preset.
    pub fn pick_style(&mut self, style: StylePreset) -> Result<()> {
        self.require(TalkingHeadState::TakesSelected, "pick style")?;
        self.style = Some(style);
        self.state = TalkingHeadState::Styled;
        Ok(())
    }

    /// Step 5 — approval gate. Render refuses until this is called
    /// with `approved = true`. `false` cancels the pipeline.
    pub fn approve(&mut self, approved: bool) -> Result<()> {
        self.require(TalkingHeadState::Styled, "approve")?;
        if !approved {
            return Err(
                DriverError::Cancelled, /* talking-head: approval declined by the user — pipeline cancelled, nothing rendered */
            );
        }
        self.approved = true;
        self.state = TalkingHeadState::Approved;
        Ok(())
    }

    /// Step 6 — render plan. The HyperFrames path is Unsupported
    /// (motion install blocked, Agent F). The FFmpeg vertical-export
    /// path is the honest fallback: 1080x1920, H.264, -14 LUFS.
    pub fn render(&mut self) -> Result<ReelRender> {
        self.require(TalkingHeadState::Approved, "render")?;
        let total_ms: u64 = self.takes.iter().map(|t| t.end_ms - t.start_ms).sum();
        let plan = ReelRender {
            width: 1080,
            height: 1920,
            fps: 30,
            total_ms,
            take_count: self.takes.len(),
            preset: lookup_preset("reels")?,
            loudness_lufs: -14.0,
            outputs: Vec::new(),
            via_hyperframes: false,
        };
        self.state = TalkingHeadState::Rendered;
        Ok(plan)
    }

    /// Step 7 — deliver: only after render, and only the -14 LUFS plan.
    pub fn deliver(&mut self) -> Result<()> {
        self.require(TalkingHeadState::Rendered, "deliver")?;
        self.state = TalkingHeadState::Delivered;
        Ok(())
    }

    /// Caption placement that avoids the face. Without face data this
    /// refuses (`Unsupported`) instead of guessing where the face is.
    /// With face data, captions go in the bottom third, below the face
    /// box when the face is in the upper half.
    pub fn caption_y(&self, face: Option<FaceBox>) -> Result<u32> {
        let face = face.ok_or_else(|| {
            DriverError::Unsupported("talking-head: face-aware caption placement is Unsupported — no face-track driver exists; supply a FaceBox or use the default bottom placement".to_string())
        })?;
        let bottom_third = self.src_h * 2 / 3;
        if face.y + face.height <= bottom_third {
            Ok(bottom_third)
        } else {
            Ok(self.src_h.saturating_sub(120))
        }
    }

    /// HyperFrames render (the original skill's render path).
    pub fn render_via_hyperframes(&self) -> Result<()> {
        Err(DriverError::Unsupported("talking-head: HyperFrames render is Unsupported — motion install is blocked (Agent F safety check); use the FFmpeg vertical-export render() instead".to_string()))
    }

    /// No transcript engine exists in Ali Studio yet.
    pub fn transcribe(_audio_path: &str) -> Result<Vec<Word>> {
        Err(DriverError::Unsupported("talking-head: transcribe is Unsupported — no Whisper/WhisperX engine or weights installed; supply word times instead".to_string()))
    }
}

/// The render plan produced by [`TalkingHeadPipeline::render`].
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct ReelRender {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub total_ms: u64,
    pub take_count: usize,
    pub preset: crate::tools::export::Preset,
    pub loudness_lufs: f64,
    #[serde(default)]
    pub outputs: Vec<crate::rust_form::real_render::RealOutput>,
    /// Always false in Rust form: HyperFrames is blocked.
    pub via_hyperframes: bool,
}

impl Default for TalkingHeadPipeline {
    fn default() -> Self {
        Self::new()
    }
}

/// Request for a one-shot talking-head run (CLI / VideoEngine wrapper).
#[derive(Debug, Clone, serde::Deserialize)]
pub struct TalkingHeadRequest {
    pub src_w: u32,
    pub src_h: u32,
    pub words: Vec<Word>,
    pub takes: Vec<TakeCandidate>,
    pub style: String,
    /// Approval gate: render refuses unless this is true.
    pub approved: bool,
    #[serde(default)]
    pub execute_real: bool,
    #[serde(default)]
    pub source_path: Option<String>,
    #[serde(default)]
    pub output_path: Option<String>,
    #[serde(default)]
    pub work_dir: Option<String>,
}

/// Run the whole talking-head pipeline in order (approval gate included).
pub fn run_talking_head(req: TalkingHeadRequest) -> Result<ReelRender> {
    let mut p = TalkingHeadPipeline::new();
    p.prep(req.src_w, req.src_h)?;
    p.load_words(req.words.clone())?;
    let takes = p.select_takes(req.takes)?.to_vec();
    p.pick_style(StylePreset::from_name(&req.style)?)?;
    p.approve(req.approved)?;
    let mut render = p.render()?;
    if req.execute_real {
        use crate::rust_form::real_render::*;
        let source = require_source(&req.source_path, "talking-head")?;
        let out = output_file(&req.output_path, &req.work_dir, "talking-head.mp4")?;
        let ranges: Vec<(u64, u64)> = takes.iter().map(|t| (t.start_ms, t.end_ms)).collect();
        let mut cues = Vec::new();
        let mut offset = 0u64;
        for t in &takes {
            let text: Vec<&str> = req.words.iter()
                .filter(|w| w.start_ms >= t.start_ms && w.end_ms <= t.end_ms + 200)
                .map(|w| w.text.as_str()).collect();
            if !text.is_empty() {
                cues.push(CaptionCue { start_ms: offset, end_ms: offset + (t.end_ms - t.start_ms), text: text.join(" ") });
            }
            offset += t.end_ms - t.start_ms;
        }
        render.outputs.push(render_ranges(&source, &ranges, &cues, true, &out, "talking-head")?);
    }
    p.deliver()?;
    Ok(render)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words() -> Vec<Word> {
        vec![
            Word::new(1000, 1500, "hello").unwrap(),
            Word::new(1600, 2200, "world").unwrap(),
            Word::new(5000, 5600, "again").unwrap(),
        ]
    }

    #[test]
    fn full_pipeline_happy_path() {
        let mut p = TalkingHeadPipeline::new();
        assert_eq!(p.prep(1920, 1080).unwrap().width, 607);
        p.load_words(words()).unwrap();
        let takes = p
            .select_takes(vec![
                TakeCandidate {
                    sentence_idx: 0,
                    start_ms: 1000,
                    end_ms: 2200,
                    word_count: 2,
                },
                TakeCandidate {
                    sentence_idx: 0,
                    start_ms: 900,
                    end_ms: 2000,
                    word_count: 1,
                },
                TakeCandidate {
                    sentence_idx: 1,
                    start_ms: 5000,
                    end_ms: 5600,
                    word_count: 1,
                },
            ])
            .unwrap();
        assert_eq!(takes.len(), 2);
        // Best take for sentence 0 is the 2-word one, padded -100/+200.
        assert_eq!(takes[0].start_ms, 900);
        assert_eq!(takes[0].end_ms, 2400);
        p.pick_style(StylePreset::Clean).unwrap();
        p.approve(true).unwrap();
        let render = p.render().unwrap();
        assert_eq!((render.width, render.height), (1080, 1920));
        assert!(!render.via_hyperframes);
        p.deliver().unwrap();
        assert_eq!(p.state(), TalkingHeadState::Delivered);
    }

    #[test]
    fn approval_gate_blocks_render_and_decline_cancels() {
        let mut p = TalkingHeadPipeline::new();
        p.prep(1920, 1080).unwrap();
        p.load_words(words()).unwrap();
        p.select_takes(vec![TakeCandidate {
            sentence_idx: 0,
            start_ms: 1000,
            end_ms: 2200,
            word_count: 2,
        }])
        .unwrap();
        p.pick_style(StylePreset::Pop).unwrap();
        assert_eq!(p.render().unwrap_err().mcp_kind(), "input");
        let mut p2 = TalkingHeadPipeline::new();
        p2.prep(1920, 1080).unwrap();
        p2.load_words(words()).unwrap();
        p2.select_takes(vec![TakeCandidate {
            sentence_idx: 0,
            start_ms: 1000,
            end_ms: 2200,
            word_count: 2,
        }])
        .unwrap();
        p2.pick_style(StylePreset::Pop).unwrap();
        assert_eq!(p2.approve(false).unwrap_err().mcp_kind(), "cancelled");
    }

    #[test]
    fn face_caption_needs_face_data() {
        let mut p = TalkingHeadPipeline::new();
        p.prep(1920, 1080).unwrap();
        assert_eq!(p.caption_y(None).unwrap_err().mcp_kind(), "unsupported");
        let y = p
            .caption_y(Some(FaceBox {
                x: 800,
                y: 200,
                width: 300,
                height: 300,
            }))
            .unwrap();
        assert_eq!(y, 720);
    }

    #[test]
    fn hyperframes_and_transcribe_refuse() {
        let p = TalkingHeadPipeline::new();
        assert_eq!(
            p.render_via_hyperframes().unwrap_err().mcp_kind(),
            "unsupported"
        );
        assert_eq!(
            TalkingHeadPipeline::transcribe("a.wav")
                .unwrap_err()
                .mcp_kind(),
            "unsupported"
        );
        assert_eq!(
            StylePreset::from_name("nope").unwrap_err().mcp_kind(),
            "unsupported"
        );
    }
}
