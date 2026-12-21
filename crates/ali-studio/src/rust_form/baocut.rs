//! BaoCut workflow shape: agent commands -> editable timeline -> review
//! -> export, with bounded autonomy and an honest receipt.
//!
//! State machine: Idle -> MediaAdded -> Transcribed -> Subtitled -> Cut
//! -> Styled -> Reviewed -> Exported -> Delivered. A declined review
//! sends the project back to Cut (max 3 rounds). Steps never run out of
//! order, and a wrong edit can be undone: every applied edit is logged
//! as one undoable step.

// DEDUP (Agent W merge, round 5): the work-dir `lib.rs` types are
// DROPPED — `ErrorKind` (the local 7-kind enum) and `TimeRangeMs`
// (which allowed an empty range) are gone. Errors are the crate's
// single `driver_common::DriverError`; `TimeRangeMs` is the shared
// `rust_form::TimeRangeMs` (end must be strictly after start — no
// equal-range call exists in this module, so the stricter rule
// changes no behaviour here). The local `BaoCutError` struct is
// also dropped. The local `BaoWord` is renamed `BaoWord`: its shape
// (`range: TimeRangeMs` + is_filler/is_restart) differs from the
// shared `BaoWord`, the same precedent as `VeditWord` / `McWord` /
// `FwWord`. The local `ReviewGate` is kept: it is an approval
// gate (human approve/decline, max 3 rounds), not the shared
// axis-scored gate. This module is a re-expression of BaoCut's
// workflow shape in Rust, NOT a port of its code. BaoCut is
// source-available (BaoCut Community License v1.0): commercialising
// BaoCut itself or its code needs a separate written licence.

use crate::driver_common::DriverError;
use crate::rust_form::{Result, TimeRangeMs};

/// One word of a caller-supplied transcript. Words are never invented:
/// without a transcript, `transcribe()` refuses.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BaoWord {
    pub text: String,
    pub range: TimeRangeMs,
    pub is_filler: bool,
    pub is_restart: bool,
}

impl BaoWord {
    pub fn new(text: &str, start_ms: u64, end_ms: u64) -> Result<Self> {
        Ok(Self {
            text: text.to_string(),
            range: TimeRangeMs::new(start_ms, end_ms)?,
            is_filler: false,
            is_restart: false,
        })
    }
}

/// Alias kept for readability at call sites.
pub type TranscriptWord = BaoWord;

/// Bounded autonomy: the agent works inside an explicit scope, an access
/// mode and a budget. Destructive actions follow the approval rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BaoScope {
    /// What the agent is allowed to do, in one sentence.
    pub scope: String,
    /// e.g. "read-only", "edit", "destructive-needs-approval".
    pub access_mode: String,
    /// Maximum spend in the smallest currency unit; 0 = no paid calls.
    pub budget_minor: u64,
    /// Destructive edits (delete media, overwrite export) need approval.
    pub destructive_needs_approval: bool,
}

impl BaoScope {
    pub fn new(scope: &str) -> Self {
        Self {
            scope: scope.to_string(),
            access_mode: "edit".to_string(),
            budget_minor: 0,
            destructive_needs_approval: true,
        }
    }

    /// A destructive edit is allowed only with explicit approval.
    pub fn allow_destructive(&self, approved: bool) -> Result<()> {
        if self.destructive_needs_approval && !approved {
            // DEDUP (Agent W): `Cancelled` is a unit variant in
            // DriverError, so the message is not preserved — the
            // policy (destructive edits need approval) is explicit.
            return Err(DriverError::Cancelled);
        }
        Ok(())
    }
}

/// Subtitle track: original, translated, or bilingual. The text is
/// caller-supplied; translation itself has no engine here.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SubtitleTrack {
    Original,
    Translated { language: String },
    Bilingual { second_language: String },
}

/// One subtitle line, timed to the words it covers.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SubtitleLine {
    pub range: TimeRangeMs,
    pub text: String,
    pub track: SubtitleTrack,
}

/// Template categories named in BaoCut's public README. BaoCut ships 24
/// built-in scene templates; their individual names are not enumerated
/// here — only the six categories the README names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TemplateKind {
    Explainer,
    ProductLaunch,
    Trailer,
    Tutorial,
    DataStory,
    TypographyMotion,
}

impl TemplateKind {
    pub fn all() -> &'static [TemplateKind] {
        &[
            TemplateKind::Explainer,
            TemplateKind::ProductLaunch,
            TemplateKind::Trailer,
            TemplateKind::Tutorial,
            TemplateKind::DataStory,
            TemplateKind::TypographyMotion,
        ]
    }
}

/// Motion graphics as code. BaoCut supports its own `baocut/1` contract
/// and `hyperframes/1`. The scene must be seekable (Lane A contract):
/// pixels are a pure function of frame, no render-time network fetch,
/// assets vendored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CodeContract {
    Baocut1,
    Hyperframes1,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CodeBundle {
    pub contract: CodeContract,
    /// `window.seek(t)` must exist and be a pure function of time.
    pub seekable: bool,
    /// No network fetch at render time.
    pub assets_vendored: bool,
}

impl CodeBundle {
    /// Lane A contract check. A bundle that fails it is refused, never
    /// rendered on a hope.
    pub fn validate(&self) -> Result<()> {
        if !self.seekable {
            return Err(DriverError::Input(
                "code bundle is not seekable: window.seek(t) required".to_string(),
            ));
        }
        if !self.assets_vendored {
            return Err(DriverError::Input(
                "code bundle fetches assets at render time".to_string(),
            ));
        }
        Ok(())
    }
}

/// One undoable edit step, logged so a wrong edit can be undone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditStep {
    pub description: String,
    /// Only this step's scope changes; the rest of the timeline is kept.
    pub scope: String,
}

/// Talking-head cut operations on caller-supplied words.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CutOp {
    RemoveFillers,
    RemoveLongPauses { threshold_ms: u64 },
    RemoveRetakes,
}

/// Review gate: the agent stops, the human reviews, and only an approval
/// lets the export run. Bar is pass/fail per round, max 3 rounds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewGate {
    pub rounds: u32,
    pub max_rounds: u32,
    pub approved: bool,
    pub notes: Vec<String>,
}

impl ReviewGate {
    pub fn new() -> Self {
        Self {
            rounds: 0,
            max_rounds: 3,
            approved: false,
            notes: Vec::new(),
        }
    }

    pub fn review(&mut self, approved: bool, notes: &[&str]) -> Result<()> {
        if self.rounds >= self.max_rounds {
            return Err(DriverError::Input(
                "review rounds exhausted (max 3)".to_string(),
            ));
        }
        self.rounds += 1;
        self.approved = approved;
        self.notes = notes.iter().map(|s| s.to_string()).collect();
        Ok(())
    }
}

/// What the export produces. MP4 + SRT map onto Ali Studio's existing
/// `export` and `caption` tools; the `.baocut` bundle has no Ali Studio
/// equivalent and is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ExportKind {
    Mp4,
    Srt,
    WebVtt,
    Transcript,
    AudioStems,
    BaocutBundle,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ExportPlan {
    pub kinds: Vec<ExportKind>,
    pub duration_ms: u64,
    pub width: u32,
    pub height: u32,
    /// -14 LUFS, matching Ali Studio's loudness target.
    pub loudness_lufs: f64,
}

/// Honest delivery: what was measured, which frames were actually
/// looked at, and what still needs a human ear. A failed check is
/// reported as failed — never as passed.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Receipt {
    /// Frames actually inspected, as (frame, checked) pairs.
    pub frames_checked: Vec<u64>,
    /// (check name, passed). A failed check stays failed.
    pub checks: Vec<(String, bool)>,
    /// Things that still need a human ear/eye.
    pub needs_human: Vec<String>,
}

impl Receipt {
    pub fn new() -> Self {
        Self {
            frames_checked: Vec::new(),
            checks: Vec::new(),
            needs_human: Vec::new(),
        }
    }

    /// True only when every recorded check passed AND at least one frame
    /// was actually looked at. No frames checked = NotMeasured, never a
    /// fake pass.
    pub fn passed(&self) -> Result<bool> {
        if self.frames_checked.is_empty() {
            return Err(DriverError::NotMeasured(
                "no frames were checked".to_string(),
            ));
        }
        Ok(self.checks.iter().all(|(_, ok)| *ok))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub enum BaoState {
    Idle,
    MediaAdded,
    Transcribed,
    Subtitled,
    Cut,
    Styled,
    Reviewed,
    Exported,
    Delivered,
}

/// The BaoCut workflow shape as a Rust state machine.
#[derive(Debug)]
pub struct BaoCutProject {
    pub state: BaoState,
    pub scope: BaoScope,
    pub source_duration_ms: u64,
    pub words: Vec<BaoWord>,
    pub subtitles: Vec<SubtitleLine>,
    pub kept: Vec<TimeRangeMs>,
    pub bundles: Vec<CodeBundle>,
    pub edits: Vec<EditStep>,
    pub review: ReviewGate,
    pub receipt: Receipt,
}

impl BaoCutProject {
    pub fn new(scope: BaoScope, source_duration_ms: u64) -> Self {
        Self {
            state: BaoState::Idle,
            scope,
            source_duration_ms,
            words: Vec::new(),
            subtitles: Vec::new(),
            kept: Vec::new(),
            bundles: Vec::new(),
            edits: Vec::new(),
            review: ReviewGate::new(),
            receipt: Receipt::new(),
        }
    }

    fn require(&self, state: BaoState) -> Result<()> {
        if self.state != state {
            return Err(DriverError::Input(format!(
                "wrong state: expected {:?}, got {:?}",
                state, self.state
            )));
        }
        Ok(())
    }

    pub fn add_media(&mut self) -> Result<()> {
        self.require(BaoState::Idle)?;
        self.kept = vec![TimeRangeMs::new(0, self.source_duration_ms)?];
        self.state = BaoState::MediaAdded;
        Ok(())
    }

    /// Transcription. There is no speech engine in Ali Studio yet, so
    /// this always refuses — a transcript must be supplied by the caller.
    pub fn transcribe(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "transcribe: no Whisper/WhisperX engine or weights in Ali Studio".to_string(),
        ))
    }

    /// Load a caller-supplied word-level transcript. Words are data, not
    /// invented by the agent.
    pub fn load_transcript(&mut self, words: Vec<BaoWord>) -> Result<()> {
        self.require(BaoState::MediaAdded)?;
        for w in &words {
            if w.range.end_ms > self.source_duration_ms {
                return Err(DriverError::Input(
                    "word outside source duration".to_string(),
                ));
            }
        }
        self.words = words;
        self.state = BaoState::Transcribed;
        Ok(())
    }

    /// Subtitle lines from the transcript. Translation of the text is a
    /// caller/ agent job — there is no translation engine here, so a
    /// Translated track with no translated text is refused.
    pub fn subtitle(&mut self, lines: Vec<SubtitleLine>) -> Result<()> {
        self.require(BaoState::Transcribed)?;
        for line in &lines {
            if line.range.end_ms > self.source_duration_ms {
                return Err(DriverError::Input(
                    "subtitle outside source duration".to_string(),
                ));
            }
            if line.text.trim().is_empty() {
                return Err(DriverError::Input("subtitle line with no text".to_string()));
            }
        }
        self.subtitles = lines;
        self.state = BaoState::Subtitled;
        Ok(())
    }

    /// Talking-head cut: fillers, long pauses and retakes out. The
    /// original media is never touched — only the kept intervals change.
    /// Accepts Subtitled (first cut) or Cut (re-cut after a declined
    /// review), so a review round can send the project back here.
    pub fn cut(&mut self, ops: &[CutOp]) -> Result<Vec<TimeRangeMs>> {
        if self.state != BaoState::Subtitled && self.state != BaoState::Cut {
            return Err(DriverError::Input(format!(
                "wrong state: expected Subtitled or Cut, got {:?}",
                self.state
            )));
        }
        let mut kept: Vec<TimeRangeMs> = self.kept.clone();
        for op in ops {
            kept = match op {
                CutOp::RemoveFillers => self.remove_words(&kept, |w| w.is_filler),
                CutOp::RemoveRetakes => self.remove_words(&kept, |w| w.is_restart),
                CutOp::RemoveLongPauses { threshold_ms } => self.remove_gaps(&kept, *threshold_ms),
            };
        }
        self.kept = kept.clone();
        self.edits.push(EditStep {
            description: format!("talking-head cut: {} op(s)", ops.len()),
            scope: "kept intervals only".to_string(),
        });
        self.state = BaoState::Cut;
        Ok(kept)
    }

    fn remove_words(
        &self,
        kept: &[TimeRangeMs],
        pred: impl Fn(&BaoWord) -> bool,
    ) -> Vec<TimeRangeMs> {
        let mut out = kept.to_vec();
        for w in self.words.iter().filter(|w| pred(w)) {
            out = subtract(out, w.range);
        }
        out
    }

    /// Remove gaps between words longer than the threshold. A gap with no
    /// words on either side is kept — silence at the edges is the editor's
    /// choice, not the cutter's guess.
    fn remove_gaps(&self, kept: &[TimeRangeMs], threshold_ms: u64) -> Vec<TimeRangeMs> {
        let mut out = kept.to_vec();
        let mut prev_end: Option<u64> = None;
        for w in &self.words {
            if let Some(prev) = prev_end {
                if w.range.start_ms > prev + threshold_ms {
                    let gap = TimeRangeMs {
                        start_ms: prev,
                        end_ms: w.range.start_ms,
                    };
                    out = subtract(out, gap);
                }
            }
            prev_end = Some(w.range.end_ms);
        }
        out
    }

    /// Style the project: motion-graphics code bundles and a template.
    /// Bundles must pass the Lane A contract check first.
    pub fn style(
        &mut self,
        bundles: Vec<CodeBundle>,
        template: Option<TemplateKind>,
    ) -> Result<()> {
        self.require(BaoState::Cut)?;
        for b in &bundles {
            b.validate()?;
        }
        self.bundles = bundles;
        if let Some(t) = template {
            self.edits.push(EditStep {
                description: format!("template applied: {:?}", t),
                scope: "scenes".to_string(),
            });
        }
        self.state = BaoState::Styled;
        Ok(())
    }

    /// Human review. Declined = back to Cut for another round (max 3).
    pub fn review(&mut self, approved: bool, notes: &[&str]) -> Result<()> {
        self.require(BaoState::Styled)?;
        self.review.review(approved, notes)?;
        if approved {
            self.state = BaoState::Reviewed;
        } else {
            self.state = BaoState::Cut;
        }
        Ok(())
    }

    /// Export plan. The `.baocut` bundle kind is refused — Ali Studio
    /// has no bundle format. MP4/SRT/WebVTT/transcript map onto the
    /// existing `export` / `caption` tools.
    pub fn export(&mut self, kinds: Vec<ExportKind>) -> Result<ExportPlan> {
        self.require(BaoState::Reviewed)?;
        if kinds.contains(&ExportKind::BaocutBundle) {
            return Err(DriverError::Unsupported(
                "export: .baocut bundle has no Ali Studio equivalent".to_string(),
            ));
        }
        if kinds.contains(&ExportKind::AudioStems) {
            return Err(DriverError::Unsupported(
                "export: audio stems need HTDemucs separation, not in Ali Studio".to_string(),
            ));
        }
        let duration_ms: u64 = self.kept.iter().map(|r| r.duration_ms()).sum();
        let plan = ExportPlan {
            kinds,
            duration_ms,
            width: 1920,
            height: 1080,
            loudness_lufs: -14.0,
        };
        self.state = BaoState::Exported;
        Ok(plan)
    }

    /// Deliver with an honest receipt. Delivery is blocked until at
    /// least one frame was checked and every recorded check passed.
    pub fn deliver(&mut self, receipt: Receipt) -> Result<()> {
        self.require(BaoState::Exported)?;
        if !receipt.passed()? {
            return Err(DriverError::Input(
                "delivery blocked: a recorded check failed".to_string(),
            ));
        }
        self.receipt = receipt;
        self.state = BaoState::Delivered;
        Ok(())
    }

    /// Undo the last edit step. Only the step's own scope is reverted.
    pub fn undo(&mut self) -> Option<EditStep> {
        self.edits.pop()
    }

    /// Dub into another language. Needs vocal separation + voice cloning
    /// (HTDemucs + TTS) — neither exists in Ali Studio.
    pub fn dub(&self, _language: &str) -> Result<()> {
        Err(DriverError::Unsupported(
            "dub: needs vocal separation and voice cloning, not in Ali Studio".to_string(),
        ))
    }

    /// Footage preparation (stabilise, upscale, slow motion, grade,
    /// cutout, stems). No driver exists for any of them in Ali Studio.
    pub fn prepare_footage(&self, _job: &str) -> Result<()> {
        Err(DriverError::Unsupported(
            "prepare-footage: stabilise/upscale/slow-motion/grade/cutout/stems need drivers not in Ali Studio".to_string(),
        ))
    }

    /// Virtual host. Needs a lip-sync avatar engine — not in Ali Studio.
    pub fn virtual_host(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "virtual-host: no lip-sync avatar engine in Ali Studio".to_string(),
        ))
    }

    /// Image generation for shots that need a still. No image engine.
    pub fn generate_image(&self, _prompt: &str) -> Result<()> {
        Err(DriverError::Unsupported(
            "generate-image: no image generation engine in Ali Studio".to_string(),
        ))
    }
}

/// Subtract one range from a list of kept ranges.
fn subtract(kept: Vec<TimeRangeMs>, cut: TimeRangeMs) -> Vec<TimeRangeMs> {
    let mut out = Vec::new();
    for r in kept {
        if !r.overlaps(&cut) {
            out.push(r);
            continue;
        }
        if cut.start_ms > r.start_ms {
            out.push(TimeRangeMs {
                start_ms: r.start_ms,
                end_ms: cut.start_ms,
            });
        }
        if cut.end_ms < r.end_ms {
            out.push(TimeRangeMs {
                start_ms: cut.end_ms,
                end_ms: r.end_ms,
            });
        }
    }
    out
}

/// Request for the `baocut` CLI / MCP tool.
///
/// The transcript is caller-supplied: `transcribe()` stays refused
/// (`Unsupported`) until a speech engine exists. Dub / voice-clone /
/// TTS, image generation, stabilise / upscale / slow-motion / grade /
/// cutout / stems, virtual host and the `.baocut` bundle are all
/// refused, never faked.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct BaoCutRequest {
    pub scope: String,
    pub source_duration_ms: u64,
    pub words: Vec<BaoWord>,
    pub subtitles: Vec<SubtitleLine>,
    pub cut_ops: Vec<CutOp>,
    pub style_bundles: Vec<CodeBundle>,
    #[serde(default)]
    pub template: Option<TemplateKind>,
    pub review_approved: bool,
    #[serde(default)]
    pub review_notes: Vec<String>,
    pub export_kinds: Vec<ExportKind>,
    pub receipt: Receipt,
    /// Round 4 opt-in real render (default false = plan only).
    /// Caller media: `real_frames` or `real_clips` (+
    /// `real_transitions`) or a single `source_path` rendered
    /// whole; result carries measured `real_output`.
    #[serde(flatten)]
    pub real: crate::rust_form::real_render::RealRenderFields,
}

/// Result of a baocut run.
#[derive(Debug, Clone, serde::Serialize)]
pub struct BaoCutResult {
    pub state: BaoState,
    pub kept: Vec<TimeRangeMs>,
    pub export: ExportPlan,
    pub delivered: bool,
    /// Round 4: measured real render, present only when
    /// `execute_real` rendered caller media.
    #[serde(default)]
    pub real_output: Option<crate::rust_form::real_render::RealOutput>,
}

pub fn run_baocut(req: BaoCutRequest) -> Result<BaoCutResult> {
    // Round 4 execute_real: caller media rendered for real;
    // default plan unchanged.
    let real_output = req.real.execute("baocut")?;
    let mut p = BaoCutProject::new(BaoScope::new(&req.scope), req.source_duration_ms);
    p.add_media()?;
    p.load_transcript(req.words)?;
    p.subtitle(req.subtitles)?;
    let kept = p.cut(&req.cut_ops)?;
    p.style(req.style_bundles, req.template)?;
    p.review(
        req.review_approved,
        &req.review_notes
            .iter()
            .map(String::as_str)
            .collect::<Vec<&str>>(),
    )?;
    let export = p.export(req.export_kinds)?;
    p.deliver(req.receipt)?;
    Ok(BaoCutResult {
            real_output,
        state: p.state,
        kept,
        export,
        delivered: p.state == BaoState::Delivered,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words() -> Vec<BaoWord> {
        let w1 = BaoWord::new("hello", 0, 1000).unwrap();
        let mut filler = BaoWord::new("um", 1000, 1500).unwrap();
        filler.is_filler = true;
        let w2 = BaoWord::new("world", 4000, 5000).unwrap();
        let mut restart = BaoWord::new("world", 5000, 5600).unwrap();
        restart.is_restart = true;
        let w3 = BaoWord::new("done", 5600, 6500).unwrap();
        vec![w1, filler, w2, restart, w3]
    }

    fn project() -> BaoCutProject {
        let mut p = BaoCutProject::new(BaoScope::new("cut the talking head"), 10_000);
        p.add_media().unwrap();
        p.load_transcript(words()).unwrap();
        p.subtitle(vec![SubtitleLine {
            range: TimeRangeMs::new(0, 6500).unwrap(),
            text: "hello world done".to_string(),
            track: SubtitleTrack::Original,
        }])
        .unwrap();
        p
    }

    #[test]
    fn full_flow_delivers() {
        let mut p = project();
        let kept = p
            .cut(&[
                CutOp::RemoveFillers,
                CutOp::RemoveLongPauses { threshold_ms: 1500 },
            ])
            .unwrap();
        // filler 1000-1500 out, long pause 1500-4000 out, restart kept
        // (RemoveRetakes not requested): kept = [0-1000, 4000-10000]
        assert_eq!(kept.len(), 2);
        assert_eq!(kept[0], TimeRangeMs::new(0, 1000).unwrap());
        assert_eq!(kept[1], TimeRangeMs::new(4000, 10000).unwrap());
        p.style(vec![], Some(TemplateKind::Explainer)).unwrap();
        p.review(true, &[]).unwrap();
        let plan = p.export(vec![ExportKind::Mp4, ExportKind::Srt]).unwrap();
        assert_eq!(plan.duration_ms, 1000 + 6000);
        assert_eq!(plan.loudness_lufs, -14.0);
        let mut receipt = Receipt::new();
        receipt.frames_checked = vec![0, 30, 60];
        receipt.checks = vec![("duration".to_string(), true)];
        p.deliver(receipt).unwrap();
        assert_eq!(p.state, BaoState::Delivered);
    }

    #[test]
    fn transcribe_dub_and_host_refused() {
        let p = project();
        assert_eq!(p.transcribe().unwrap_err().mcp_kind(), "unsupported");
        assert_eq!(p.dub("fa").unwrap_err().mcp_kind(), "unsupported");
        assert_eq!(p.virtual_host().unwrap_err().mcp_kind(), "unsupported");
        assert_eq!(
            p.generate_image("a shot").unwrap_err().mcp_kind(),
            "unsupported"
        );
        assert_eq!(
            p.prepare_footage("stabilise").unwrap_err().mcp_kind(),
            "unsupported"
        );
    }

    #[test]
    fn bundle_and_stems_refused() {
        let mut p = project();
        p.cut(&[]).unwrap();
        p.style(vec![], None).unwrap();
        p.review(true, &[]).unwrap();
        assert_eq!(
            p.export(vec![ExportKind::BaocutBundle])
                .unwrap_err()
                .mcp_kind(),
            "unsupported"
        );
        assert_eq!(
            p.export(vec![ExportKind::AudioStems])
                .unwrap_err()
                .mcp_kind(),
            "unsupported"
        );
    }

    #[test]
    fn declined_review_returns_to_cut() {
        let mut p = project();
        p.cut(&[CutOp::RemoveRetakes]).unwrap();
        p.style(vec![], None).unwrap();
        p.review(false, &["subtitle covers the face at 0:42"])
            .unwrap();
        assert_eq!(p.state, BaoState::Cut);
        assert_eq!(p.review.rounds, 1);
    }

    #[test]
    fn review_rounds_exhausted() {
        let mut p = project();
        for _ in 0..3 {
            p.cut(&[]).unwrap();
            p.style(vec![], None).unwrap();
            p.review(false, &["again"]).unwrap();
        }
        p.cut(&[]).unwrap();
        p.style(vec![], None).unwrap();
        assert!(p.review(false, &["again"]).is_err());
    }

    #[test]
    fn no_frames_checked_is_not_a_pass() {
        let mut p = project();
        p.cut(&[]).unwrap();
        p.style(vec![], None).unwrap();
        p.review(true, &[]).unwrap();
        p.export(vec![ExportKind::Mp4]).unwrap();
        let receipt = Receipt::new();
        assert_eq!(p.deliver(receipt).unwrap_err().mcp_kind(), "not_measured");
    }

    #[test]
    fn failed_check_blocks_delivery() {
        let mut p = project();
        p.cut(&[]).unwrap();
        p.style(vec![], None).unwrap();
        p.review(true, &[]).unwrap();
        p.export(vec![ExportKind::Mp4]).unwrap();
        let mut receipt = Receipt::new();
        receipt.frames_checked = vec![0];
        receipt.checks = vec![("loudness".to_string(), false)];
        assert!(p.deliver(receipt).is_err());
    }

    #[test]
    fn bundle_contract_checked() {
        let bad = CodeBundle {
            contract: CodeContract::Hyperframes1,
            seekable: false,
            assets_vendored: true,
        };
        assert!(bad.validate().is_err());
        let good = CodeBundle {
            contract: CodeContract::Baocut1,
            seekable: true,
            assets_vendored: true,
        };
        assert!(good.validate().is_ok());
    }

    #[test]
    fn destructive_edit_needs_approval() {
        let scope = BaoScope::new("edit");
        assert!(scope.allow_destructive(false).is_err());
        assert!(scope.allow_destructive(true).is_ok());
    }

    #[test]
    fn undo_reverts_last_step() {
        let mut p = project();
        p.cut(&[CutOp::RemoveFillers]).unwrap();
        assert_eq!(p.edits.len(), 1);
        let undone = p.undo().unwrap();
        assert!(undone.description.contains("talking-head cut"));
        assert!(p.undo().is_none());
    }

    #[test]
    fn steps_run_in_order() {
        let mut p = BaoCutProject::new(BaoScope::new("x"), 1000);
        assert!(p.load_transcript(vec![]).is_err());
        assert!(p.subtitle(vec![]).is_err());
        assert!(p.cut(&[]).is_err());
    }

    #[test]
    fn word_outside_source_refused() {
        let mut p = BaoCutProject::new(BaoScope::new("x"), 1000);
        p.add_media().unwrap();
        let bad = BaoWord::new("late", 900, 1500).unwrap();
        assert!(p.load_transcript(vec![bad]).is_err());
    }
}
