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
use crate::rust_form::{vertical_crop_plan, Result, TranscriptSegment, VerticalCrop};
use crate::tools::export::{lookup_preset, Preset};

/// One segment with a deterministic, documented rank.
///
/// WARNING: this is NOT the AI scoring of the original skill. It is a
/// transparent placeholder rank — duration in the 10–45 s band plus
/// measured speech density — so the pipeline can order segments today
/// without pretending to judge content. A real scorer is still missing.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct ScoredSegment {
    pub segment: TranscriptSegment,
    /// 0.0..=1.0, higher = earlier in the shorts list.
    pub score: f64,
    pub reason: String,
}

/// Deterministic placeholder rank. Pure function of duration + VAD.
pub fn score_segment(segment: &TranscriptSegment) -> ScoredSegment {
    let dur_s = segment.duration_ms() as f64 / 1000.0;
    // 10–45 s is the useful band for a short; outside it, rank falls off.
    let duration_score = if (10.0..=45.0).contains(&dur_s) {
        0.5
    } else if dur_s < 10.0 {
        0.2 + 0.03 * dur_s
    } else {
        (0.5 - 0.005 * (dur_s - 45.0)).max(0.05)
    };
    let speech_score = segment.speech_ratio().unwrap_or(0.0) * 0.5;
    let score = (duration_score + speech_score).clamp(0.0, 1.0);
    let reason = format!(
        "placeholder rank: duration {dur_s:.1}s -> {duration_score:.2}, speech ratio {} -> {speech_score:.2}; NOT AI scoring",
        segment
            .speech_ratio()
            .map(|r| format!("{r:.2}"))
            .unwrap_or_else(|| "unmeasured".to_string())
    );
    ScoredSegment {
        segment: segment.clone(),
        score,
        reason,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShortsState {
    Idle,
    Loaded,
    Scored,
    Cropped,
    Captioned,
    Exported,
}

/// Long video -> vertical shorts, as a Rust state machine.
#[derive(Debug)]
pub struct ShortsPipeline {
    state: ShortsState,
    segments: Vec<TranscriptSegment>,
    scored: Vec<ScoredSegment>,
    crop: Option<VerticalCrop>,
    caption_cues: usize,
    export: Option<ShortsExport>,
}

/// The export plan handed to Ali Studio's existing `export` tool.
/// Generic shorts shape only — NOT a port of claude-shorts' workflow (see module docs).
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct ShortsExport {
    pub preset: Preset,
    pub width: u32,
    pub height: u32,
    pub clip_count: usize,
    pub total_ms: u64,
    /// Real rendered clips (execute_real only; empty in plan mode).
    #[serde(default)]
    pub outputs: Vec<crate::rust_form::real_render::RealOutput>,
}

impl ShortsPipeline {
    pub fn new() -> Self {
        Self {
            state: ShortsState::Idle,
            segments: Vec::new(),
            scored: Vec::new(),
            crop: None,
            caption_cues: 0,
            export: None,
        }
    }

    pub fn state(&self) -> ShortsState {
        self.state
    }

    fn require(&self, want: ShortsState, step: &str) -> Result<()> {
        if self.state != want {
            return Err(DriverError::Input(format!(
                "shorts: cannot {step} in state {:?} (need {:?})",
                self.state, want
            )));
        }
        Ok(())
    }

    /// Step 1 — load transcript segments supplied by the caller.
    /// There is no transcribe step here: see [`ShortsPipeline::transcribe`].
    pub fn load_segments(&mut self, segments: Vec<TranscriptSegment>) -> Result<()> {
        self.require(ShortsState::Idle, "load segments")?;
        if segments.is_empty() {
            return Err(DriverError::Input(
                "shorts: no transcript segments given".to_string(),
            ));
        }
        // Segments must be in time order and non-overlapping.
        for w in segments.windows(2) {
            if w[1].start_ms < w[0].end_ms {
                return Err(DriverError::Input(
                    "shorts: transcript segments overlap or are out of order".to_string(),
                ));
            }
        }
        self.segments = segments;
        self.state = ShortsState::Loaded;
        Ok(())
    }

    /// Step 2 — rank segments (placeholder rank, see [`score_segment`]).
    pub fn score(&mut self) -> Result<&[ScoredSegment]> {
        self.require(ShortsState::Loaded, "score segments")?;
        let mut scored: Vec<ScoredSegment> = self.segments.iter().map(score_segment).collect();
        scored.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        self.scored = scored;
        self.state = ShortsState::Scored;
        Ok(&self.scored)
    }

    /// Step 3 — vertical 9:16 crop plan for the source frame.
    pub fn crop_vertical(&mut self, src_w: u32, src_h: u32) -> Result<VerticalCrop> {
        self.require(ShortsState::Scored, "crop vertical")?;
        let crop = vertical_crop_plan(src_w, src_h)?;
        self.crop = Some(crop);
        self.state = ShortsState::Cropped;
        Ok(crop)
    }

    /// Step 4 — attach SRT caption cues (count only; the SRT text itself
    /// is validated by Ali Studio's caption tool, never invented here).
    pub fn attach_captions(&mut self, cue_count: usize) -> Result<()> {
        self.require(ShortsState::Cropped, "attach captions")?;
        if cue_count == 0 {
            return Err(DriverError::Input(
                "shorts: caption step needs at least one SRT cue".to_string(),
            ));
        }
        self.caption_cues = cue_count;
        self.state = ShortsState::Captioned;
        Ok(())
    }

    /// Step 5 — export plan. Refuses when the top segments exceed the
    /// preset cap instead of silently trimming.
    pub fn export(&mut self, preset_name: &str, take: usize) -> Result<&ShortsExport> {
        let preset = lookup_preset(preset_name)?;
        self.require(ShortsState::Captioned, "export")?;
        if take == 0 || take > self.scored.len() {
            return Err(DriverError::Input(format!(
                "shorts: take {take} but only {} scored segments exist",
                self.scored.len()
            )));
        }
        let total_ms: u64 = self
            .scored
            .iter()
            .take(take)
            .map(|s| s.segment.duration_ms())
            .sum();
        if total_ms > (preset.duration_cap_s as u64) * 1000 {
            return Err(DriverError::Input(format!(
                    "shorts: top {take} segments total {}s, over the {} cap of {}s — split or pick fewer, never silently trim",
                    total_ms / 1000,
                    preset.name,
                    preset.duration_cap_s as u64
                ),
            ));
        }
        self.export = Some(ShortsExport {
            preset,
            width: 1080,
            height: 1920,
            clip_count: take,
            total_ms,
            outputs: Vec::new(),
        });
        self.state = ShortsState::Exported;
        Ok(self.export.as_ref().unwrap())
    }

    /// There is no transcribe step. Whisper / WhisperX weights are not
    /// installed and no transcript may be invented from audio.
    pub fn transcribe(_audio_path: &str) -> Result<Vec<TranscriptSegment>> {
        Err(DriverError::Unsupported("shorts: transcribe is Unsupported — no Whisper/WhisperX engine or weights installed; supply transcript segments instead".to_string()))
    }

    /// Natural-pause cutting and cursor tracking (named in the owner's
    /// list description of this skill) are NOT implemented here — the
    /// source workflow was never summarised, so they cannot be rebuilt
    /// honestly in Rust form yet.
    pub fn cut_on_natural_pauses(&self) -> Result<()> {
        Err(DriverError::Unsupported("shorts: natural-pause cutting is Unsupported — source workflow was blocked before summarising; no pause model exists in Ali Studio yet".to_string()))
    }
}

impl Default for ShortsPipeline {
    fn default() -> Self {
        Self::new()
    }
}

/// Request for a one-shot shorts run (CLI / VideoEngine wrapper).
/// All transcript input is caller-supplied; there is no transcribe step.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct ShortsRequest {
    pub segments: Vec<TranscriptSegment>,
    pub src_w: u32,
    pub src_h: u32,
    pub preset: String,
    pub take: usize,
    pub cue_count: usize,
    #[serde(default)]
    pub execute_real: bool,
    #[serde(default)]
    pub source_path: Option<String>,
    #[serde(default)]
    pub output_dir: Option<String>,
    #[serde(default)]
    pub output_path: Option<String>,
    #[serde(default)]
    pub work_dir: Option<String>,
    /// Caller word timings (source ms) for karaoke highlight.
    #[serde(default)]
    pub karaoke_words: Vec<crate::rust_form::real_render::KaraokeWord>,
    /// Caller face boxes (source ms, normalised) for crop-follow.
    /// No face detector exists in Ali Studio; boxes are caller data.
    #[serde(default)]
    pub face_track: Vec<crate::rust_form::real_render::FaceBox>,
}

/// Run the whole shorts pipeline in order and return the export plan.
/// Generic shorts shape only — NOT a port of claude-shorts' workflow.
pub fn run_shorts(req: ShortsRequest) -> Result<ShortsExport> {
    let mut p = ShortsPipeline::new();
    p.load_segments(req.segments.clone())?;
    let scored = p.score()?.to_vec();
    p.crop_vertical(req.src_w, req.src_h)?;
    p.attach_captions(req.cue_count)?;
    let mut exp = p.export(&req.preset, req.take)?.clone();
    if req.execute_real {
        use crate::rust_form::real_render::*;
        let source = require_source(&req.source_path, "shorts")?;
        let dir = output_dir(&req.output_dir, &req.output_path, &req.work_dir, "shorts")?;
        for (i, s) in scored.iter().take(req.take).enumerate() {
            let dur = s.segment.duration_ms();
            let cues = vec![CaptionCue { start_ms: 0, end_ms: dur, text: s.segment.text.clone() }];
            let out = dir.join(format!("short-{}.mp4", i + 1));
            // Karaoke/face times are source ms; retime to clip start.
            let karaoke_words: Vec<KaraokeWord> = req.karaoke_words.iter()
                .filter(|w| w.end_ms > s.segment.start_ms && w.start_ms < s.segment.end_ms)
                .map(|w| KaraokeWord {
                    start_ms: w.start_ms.saturating_sub(s.segment.start_ms),
                    end_ms: w.end_ms.saturating_sub(s.segment.start_ms),
                    text: w.text.clone() }).collect();
            let face_track: Vec<FaceBox> = req.face_track.iter()
                .filter(|b| b.end_ms > s.segment.start_ms && b.start_ms < s.segment.end_ms)
                .map(|b| FaceBox {
                    start_ms: b.start_ms.saturating_sub(s.segment.start_ms),
                    end_ms: b.end_ms.saturating_sub(s.segment.start_ms),
                    ..b.clone() }).collect();
            exp.outputs.push(render_clips(
                &[RealClip { source: source.to_string_lossy().to_string(),
                    start_ms: s.segment.start_ms, end_ms: s.segment.end_ms }],
                &cues,
                &RenderOpts { vertical: true, karaoke_words, face_track,
                    ..Default::default() },
                &out, "shorts")?);
        }
    }
    Ok(exp)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn segments() -> Vec<TranscriptSegment> {
        vec![
            TranscriptSegment::new(0, 20_000, "first").unwrap(),
            TranscriptSegment::new(30_000, 90_000, "second").unwrap(),
        ]
    }

    #[test]
    fn full_pipeline_happy_path() {
        let mut p = ShortsPipeline::new();
        p.load_segments(segments()).unwrap();
        let scored = p.score().unwrap();
        assert_eq!(scored.len(), 2);
        // 20 s segment outranks the 60 s one under the placeholder rank.
        assert!(scored[0].segment.duration_ms() == 20_000);
        assert_eq!(p.crop_vertical(1920, 1080).unwrap().width, 607);
        p.attach_captions(4).unwrap();
        let exp = p.export("shorts", 2).unwrap();
        assert_eq!(exp.total_ms, 80_000);
        assert_eq!(p.state(), ShortsState::Exported);
    }

    #[test]
    fn out_of_order_step_is_input_error() {
        let mut p = ShortsPipeline::new();
        assert_eq!(p.score().unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn overlapping_segments_rejected() {
        let mut p = ShortsPipeline::new();
        let bad = vec![
            TranscriptSegment::new(0, 20_000, "a").unwrap(),
            TranscriptSegment::new(10_000, 30_000, "b").unwrap(),
        ];
        assert_eq!(p.load_segments(bad).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn export_over_cap_refuses_instead_of_trimming() {
        let mut p = ShortsPipeline::new();
        p.load_segments(vec![TranscriptSegment::new(0, 200_000, "long").unwrap()])
            .unwrap();
        p.score().unwrap();
        p.crop_vertical(1920, 1080).unwrap();
        p.attach_captions(1).unwrap();
        // 200 s > reels cap 90 s.
        assert_eq!(p.export("reels", 1).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn transcribe_and_pause_cut_refuse_honestly() {
        assert_eq!(
            ShortsPipeline::transcribe("audio.wav")
                .unwrap_err()
                .mcp_kind(),
            "unsupported"
        );
        let p = ShortsPipeline::new();
        assert_eq!(
            p.cut_on_natural_pauses().unwrap_err().mcp_kind(),
            "unsupported"
        );
    }

    #[test]
    fn score_is_not_ai() {
        let s = score_segment(&TranscriptSegment::new(0, 20_000, "x").unwrap());
        assert!(s.reason.contains("NOT AI scoring"));
    }
}
