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
use crate::rust_form::{Result, TranscriptSegment};

/// One entry of an Edit Decision List: cut this transcript range from
/// the source, in this order. Positions are derived, never stored twice.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct EdlEntry {
    /// Position in the output timeline (ms), derived from prior entries.
    pub timeline_ms: u64,
    /// Range inside the source media.
    pub source_start_ms: u64,
    pub source_end_ms: u64,
    /// Transcript text covered (for the caption step, never invented).
    pub text: String,
}

/// A cut-boundary self-evaluation: for each cut, was there a scene cut
/// nearby, and did the rendered length match the plan?
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct CutBoundaryCheck {
    pub passed: bool,
    /// Cut index -> human-readable issue. Empty when passed.
    pub issues: Vec<String>,
}

/// Transcript-based edit session, with project memory.
#[derive(Debug)]
pub struct TranscriptEdit {
    state: EditState,
    project: String,
    duration_ms: u64,
    segments: Vec<TranscriptSegment>,
    edl: Vec<EdlEntry>,
    caption_cues: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditState {
    Idle,
    Loaded,
    EdlBuilt,
    CutPlanned,
    Captioned,
    Rendered,
}

impl TranscriptEdit {
    pub fn new(project: impl Into<String>, duration_ms: u64) -> Result<Self> {
        if duration_ms == 0 {
            return Err(DriverError::Input(
                "edit: source duration is zero".to_string(),
            ));
        }
        Ok(Self {
            state: EditState::Idle,
            project: project.into(),
            duration_ms,
            segments: Vec::new(),
            edl: Vec::new(),
            caption_cues: 0,
        })
    }

    pub fn state(&self) -> EditState {
        self.state
    }

    pub fn project(&self) -> &str {
        &self.project
    }

    fn require(&self, want: EditState, step: &str) -> Result<()> {
        if self.state != want {
            return Err(DriverError::Input(format!(
                "transcript-edit: cannot {step} in state {:?} (need {:?})",
                self.state, want
            )));
        }
        Ok(())
    }

    /// Step 1 — load the caller-supplied transcript for this project.
    /// This is the session memory: the project keeps its transcript,
    /// EDL and caption count together until the session is dropped.
    pub fn load_transcript(&mut self, segments: Vec<TranscriptSegment>) -> Result<()> {
        self.require(EditState::Idle, "load transcript")?;
        if segments.is_empty() {
            return Err(DriverError::Input("edit: empty transcript".to_string()));
        }
        for s in &segments {
            if s.end_ms > self.duration_ms {
                return Err(DriverError::Input(format!(
                    "edit: transcript segment {}-{} exceeds source duration {}",
                    s.start_ms, s.end_ms, self.duration_ms
                )));
            }
        }
        self.segments = segments;
        self.state = EditState::Loaded;
        Ok(())
    }

    /// Step 2 — transcript-to-EDL: turn chosen transcript ranges
    /// (indices into the loaded transcript) into an edit decision list.
    /// Ranges must be in order and inside the source duration.
    pub fn build_edl(&mut self, keep: &[usize]) -> Result<&[EdlEntry]> {
        self.require(EditState::Loaded, "build EDL")?;
        if keep.is_empty() {
            return Err(DriverError::Input(
                "edit: EDL keep-list is empty".to_string(),
            ));
        }
        let mut edl = Vec::new();
        let mut timeline_ms = 0u64;
        let mut prev_end = 0u64;
        for &i in keep {
            let seg = self.segments.get(i).ok_or_else(|| {
                DriverError::Input(format!("edit: transcript index {i} out of range"))
            })?;
            if seg.start_ms < prev_end {
                return Err(DriverError::Input(
                    "edit: EDL ranges must be in transcript order without overlap".to_string(),
                ));
            }
            prev_end = seg.end_ms;
            let entry = EdlEntry {
                timeline_ms,
                source_start_ms: seg.start_ms,
                source_end_ms: seg.end_ms,
                text: seg.text.clone(),
            };
            timeline_ms += seg.duration_ms();
            edl.push(entry);
        }
        self.edl = edl;
        self.state = EditState::EdlBuilt;
        Ok(&self.edl)
    }

    /// Step 3 — cut plan: the EDL as cut requests for Ali Studio's
    /// existing `cut` tool. Returns (source_start, source_end) pairs.
    pub fn cut_plan(&mut self) -> Result<Vec<(u64, u64)>> {
        self.require(EditState::EdlBuilt, "plan cuts")?;
        let plan: Vec<(u64, u64)> = self
            .edl
            .iter()
            .map(|e| (e.source_start_ms, e.source_end_ms))
            .collect();
        self.state = EditState::CutPlanned;
        Ok(plan)
    }

    /// Step 4 — attach SRT captions (count only; text comes from the
    /// transcript, never invented).
    pub fn attach_captions(&mut self, cue_count: usize) -> Result<()> {
        self.require(EditState::CutPlanned, "attach captions")?;
        if cue_count == 0 {
            return Err(DriverError::Input(
                "edit: need at least one SRT cue".to_string(),
            ));
        }
        self.caption_cues = cue_count;
        self.state = EditState::Captioned;
        Ok(())
    }

    /// Step 5 — render: the EDL total must match the rendered length
    /// the caller reports. Mismatch is `NotMeasured` when the caller
    /// reports nothing, `Input` when it disagrees.
    pub fn render(&mut self, rendered_ms: Option<u64>) -> Result<u64> {
        self.require(EditState::Captioned, "render")?;
        let planned: u64 = self
            .edl
            .iter()
            .map(|e| e.source_end_ms - e.source_start_ms)
            .sum();
        match rendered_ms {
            None => Err(DriverError::NotMeasured(
                "edit: render length was not measured — cannot confirm the render".to_string(),
            )),
            Some(got) if got.abs_diff(planned) > 150 => Err(DriverError::Input(format!(
                "edit: rendered {got}ms but EDL planned {planned}ms (tolerance 150ms)"
            ))),
            Some(got) => {
                self.state = EditState::Rendered;
                Ok(got)
            }
        }
    }

    /// Self-evaluation at cut boundaries (the missing step named in the
    /// report). Needs a scene-cut list from Ali Studio's scene-detect;
    /// without one it returns `NotMeasured`, not a fake pass.
    pub fn self_evaluate(&self, scene_cuts_ms: &[u64]) -> Result<CutBoundaryCheck> {
        if self.state != EditState::Rendered && self.state != EditState::Captioned {
            return Err(DriverError::Input(
                "edit: self-evaluate only after captioning/rendering".to_string(),
            ));
        }
        if scene_cuts_ms.is_empty() {
            return Err(DriverError::NotMeasured(
                "edit: no scene-cut list supplied — cut boundaries cannot be evaluated".to_string(),
            ));
        }
        let mut issues = Vec::new();
        // A cut is "clean" when a scene cut falls within 500 ms of it.
        for e in &self.edl {
            let near = scene_cuts_ms
                .iter()
                .any(|&c| c.abs_diff(e.source_start_ms) <= 500);
            if !near {
                issues.push(format!(
                    "cut at {}ms has no scene cut within 500ms",
                    e.source_start_ms
                ));
            }
        }
        Ok(CutBoundaryCheck {
            passed: issues.is_empty(),
            issues,
        })
    }

    /// Colour work and animation overlays beyond Ali Studio's text
    /// overlay are not in this module: colour grading has no Rust
    /// driver yet, and motion overlays need the (blocked) HyperFrames
    /// lane. Refused, not faked.
    pub fn colour_grade(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "edit: colour grading is Unsupported — no colour driver exists in Ali Studio yet"
                .to_string(),
        ))
    }

    /// No transcript engine exists in Ali Studio yet.
    pub fn transcribe(_audio_path: &str) -> Result<Vec<TranscriptSegment>> {
        Err(DriverError::Unsupported("edit: transcribe is Unsupported — no Whisper/WhisperX engine or weights installed; supply a transcript instead".to_string()))
    }
}

/// Request for a one-shot transcript-edit run (CLI / VideoEngine wrapper).
#[derive(Debug, Clone, serde::Deserialize)]
pub struct TranscriptEditRequest {
    pub project: String,
    pub duration_ms: u64,
    pub segments: Vec<TranscriptSegment>,
    pub keep: Vec<usize>,
    pub cue_count: usize,
    pub rendered_ms: Option<u64>,
    /// Scene-cut list (ms) for self-evaluation; empty = skip evaluation.
    #[serde(default)]
    pub scene_cuts_ms: Vec<u64>,
    #[serde(default)]
    pub execute_real: bool,
    #[serde(default)]
    pub source_path: Option<String>,
    #[serde(default)]
    pub output_path: Option<String>,
    #[serde(default)]
    pub work_dir: Option<String>,
    #[serde(default)]
    pub vertical: bool,
}

/// Result of a transcript-edit run.
#[derive(Debug, Clone, serde::Serialize)]
pub struct TranscriptEditResult {
    pub project: String,
    pub edl: Vec<EdlEntry>,
    pub cut_plan: Vec<(u64, u64)>,
    pub rendered_ms: u64,
    /// None when no scene-cut list was supplied (evaluation skipped,
    /// not faked as a pass).
    pub self_evaluate: Option<CutBoundaryCheck>,
    #[serde(default)]
    pub outputs: Vec<crate::rust_form::real_render::RealOutput>,
}

/// Run the whole transcript-edit pipeline in order.
pub fn run_transcript_edit(req: TranscriptEditRequest) -> Result<TranscriptEditResult> {
    let mut e = TranscriptEdit::new(req.project.clone(), req.duration_ms)?;
    e.load_transcript(req.segments)?;
    let edl = e.build_edl(&req.keep)?.to_vec();
    let cut_plan = e.cut_plan()?;
    e.attach_captions(req.cue_count)?;
    let mut outputs = Vec::new();
    let measured = if req.execute_real {
        use crate::rust_form::real_render::*;
        let source = require_source(&req.source_path, "transcript-edit")?;
        let out = output_file(&req.output_path, &req.work_dir, "transcript-edit.mp4")?;
        let cues: Vec<CaptionCue> = edl.iter().map(|en| CaptionCue {
            start_ms: en.timeline_ms,
            end_ms: en.timeline_ms + (en.source_end_ms - en.source_start_ms),
            text: en.text.clone(),
        }).collect();
        let o = render_ranges(&source, &cut_plan, &cues, req.vertical, &out, "transcript-edit")?;
        let m = o.duration_ms;
        outputs.push(o);
        Some(m)
    } else {
        req.rendered_ms
    };
    let rendered_ms = e.render(measured)?;
    let self_evaluate = if req.scene_cuts_ms.is_empty() {
        None
    } else {
        Some(e.self_evaluate(&req.scene_cuts_ms)?)
    };
    Ok(TranscriptEditResult {
        project: req.project,
        edl,
        cut_plan,
        rendered_ms,
        self_evaluate,
        outputs,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session() -> TranscriptEdit {
        let mut e = TranscriptEdit::new("test-project", 120_000).unwrap();
        e.load_transcript(vec![
            TranscriptSegment::new(0, 10_000, "hello").unwrap(),
            TranscriptSegment::new(15_000, 25_000, "world").unwrap(),
            TranscriptSegment::new(40_000, 50_000, "done").unwrap(),
        ])
        .unwrap();
        e
    }

    #[test]
    fn full_pipeline_happy_path() {
        let mut e = session();
        let edl = e.build_edl(&[0, 2]).unwrap();
        assert_eq!(edl.len(), 2);
        assert_eq!(edl[0].timeline_ms, 0);
        assert_eq!(edl[1].timeline_ms, 10_000);
        assert_eq!(e.cut_plan().unwrap(), vec![(0, 10_000), (40_000, 50_000)]);
        e.attach_captions(2).unwrap();
        assert_eq!(e.render(Some(20_000)).unwrap(), 20_000);
        assert_eq!(e.state(), EditState::Rendered);
    }

    #[test]
    fn edl_rejects_out_of_order_and_bad_index() {
        let mut e = session();
        assert_eq!(e.build_edl(&[2, 0]).unwrap_err().mcp_kind(), "input");
        let mut e2 = session();
        assert_eq!(e2.build_edl(&[9]).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn render_without_measurement_refuses() {
        let mut e = session();
        e.build_edl(&[0]).unwrap();
        e.cut_plan().unwrap();
        e.attach_captions(1).unwrap();
        assert_eq!(e.render(None).unwrap_err().mcp_kind(), "not_measured");
        assert_eq!(e.render(Some(99_000)).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn self_evaluate_needs_scene_list() {
        let mut e = session();
        e.build_edl(&[0]).unwrap();
        e.cut_plan().unwrap();
        e.attach_captions(1).unwrap();
        assert_eq!(e.self_evaluate(&[]).unwrap_err().mcp_kind(), "not_measured");
        // Scene cut at 0ms matches the cut at 0ms.
        let check = e.self_evaluate(&[0]).unwrap();
        assert!(check.passed);
        let check = e.self_evaluate(&[50_000]).unwrap();
        assert!(!check.passed);
        assert_eq!(check.issues.len(), 1);
    }

    #[test]
    fn colour_and_transcribe_refuse() {
        let e = session();
        assert_eq!(e.colour_grade().unwrap_err().mcp_kind(), "unsupported");
        assert_eq!(
            TranscriptEdit::transcribe("a.wav").unwrap_err().mcp_kind(),
            "unsupported"
        );
    }
}
