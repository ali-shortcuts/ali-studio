//! herk-edit-kit, in Rust form.
//!
//! Original state machine, written from the task brief and the
//! inventory summary for `nateherkai/herk-edit-kit` (row 26 of
//! `~/workspace/ali-studio/docs/INVENTORY-33.md`): "Edit videos /
//! reels / Shorts with Codex or Claude Code: cut dead air, plan
//! story, build motion graphics", MIT, HyperFrames + GSAP, HTML
//! skill files, no code of its own.
//!
//! NOTE: the per-tool report file for this tool was not present in
//! this VM when Agent Q wrote this module (its work dir held only a
//! `.git` folder), so this module is based ONLY on that inventory
//! summary + the task brief, and it says so. A full herk per-tool
//! report (15 skills, 406 style cards) was delivered later, in
//! `work/per-tool/herk-edit-kit/INSTALL-REPORT.md` — this module does
//! NOT claim to cover those 15 skills or the card library, only the
//! 4-step shape named in the brief. No repo content was executed, no
//! SKILL.md text copied.
//!
//! Shape of the workflow (task brief):
//!   silence/mistake cut -> storytelling plan -> motion scenes -> export
//!
//! Ali Studio mapping (tools that already exist in the merged crate):
//!   silence/mistake cut -> `silence-trim` (auto-editor + ONNX VAD)
//!                          + `scene-detect` + `cut`/`concat`
//!                          Word segments come from a transcript;
//!                          `transcribe` is still `Unsupported`
//!                          (no Whisper/WhisperX weights), so a cut
//!                          that needs word times is refused until a
//!                          transcript is supplied — never invented.
//!   storytelling plan    -> data only (this module): beats in order,
//!                          each beat bound to a time range.
//!   motion scenes        -> seekable HTML scene spec (the shared
//!                          `rust_form::SceneSpec`); HyperFrames
//!                          Lane A when unblocked, GSAP only inside
//!                          the HTML scene, never in Rust.
//!   export               -> Ali Studio `export` (reels/shorts/tiktok)
//!                          + `loudness` (-14 LUFS).
//!
//! Deliberately NOT in this module: HyperFrames itself (blocked),
//! GSAP (no LICENSE file in its repo — proprietary licence, see
//! inventory), any paid service, any face-track / take-selection
//! that needs a transcript that does not exist yet.
//!
//! DEDUP (Agent S merge): Q's `paid::ToolError` is gone — errors are
//! the crate's single `driver_common::DriverError`; `TimeRangeMs`
//! and `SceneSpec` are the shared types in `rust_form/mod.rs`; Q's
//! `ExportPreset` is gone — export uses `tools::export::lookup_preset`
//! like `shorts` does. This module is a re-expression of the
//! workflow's shape in Rust, NOT a port of the original tool's code.

use crate::driver_common::DriverError;
use crate::rust_form::{Result, SceneSpec, TimeRangeMs, Word};
use crate::tools::export::{lookup_preset, Preset};

/// One word with a time range, from a transcript supplied by the
/// caller. Ali Studio does not invent these: without a transcript
/// source, `WordSegment`s are empty and word-timed cuts are refused.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct WordSegment {
    pub word: Word,
    /// True when this word is a mistake / filler the plan wants cut.
    pub is_mistake: bool,
}

/// A kept interval after silence/mistake cutting.
#[derive(Debug, Clone, serde::Serialize)]
pub struct KeptInterval {
    pub range: TimeRangeMs,
    /// Why this interval survived: speech, a word, or a story beat.
    pub reason: &'static str,
}

/// One story beat, bound to a time range in the source.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct StoryBeat {
    pub title: String,
    pub range: TimeRangeMs,
    /// What this beat must convey, in one sentence.
    pub point: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub enum HerkState {
    Start,
    /// Dead air + mistakes cut; kept intervals computed.
    Cut,
    /// Story beats planned, in order, covering the kept intervals.
    Planned,
    /// Motion scenes specified (seekable HTML specs).
    ScenesReady,
    Exported,
}

/// The edit: source duration, word segments (if any), kept
/// intervals, story beats, motion scenes, export preset.
#[derive(Debug)]
pub struct HerkEdit {
    pub source_duration_ms: u64,
    pub words: Vec<WordSegment>,
    pub kept: Vec<KeptInterval>,
    pub beats: Vec<StoryBeat>,
    pub scenes: Vec<SceneSpec>,
    pub preset: Option<Preset>,
    pub state: HerkState,
}

impl HerkEdit {
    pub fn new(source_duration_ms: u64) -> Result<Self> {
        if source_duration_ms == 0 {
            return Err(DriverError::Input("source duration must be > 0 ms".into()));
        }
        Ok(Self {
            source_duration_ms,
            words: Vec::new(),
            kept: Vec::new(),
            beats: Vec::new(),
            scenes: Vec::new(),
            preset: None,
            state: HerkState::Start,
        })
    }

    /// Step 1: silence/mistake cut.
    ///
    /// `silence` ranges come from Ali Studio's silence-trim/VAD;
    /// `words` come from a transcript supplied by the caller.
    /// Word-timed mistake cutting requires words: if `words` is
    /// empty and `cut_mistakes` is true, the step is refused —
    /// a transcript must exist before mistakes can be cut on words.
    pub fn cut_silence_and_mistakes(
        &mut self,
        silence: Vec<TimeRangeMs>,
        words: Vec<WordSegment>,
        cut_mistakes: bool,
    ) -> Result<()> {
        if self.state != HerkState::Start {
            return Err(DriverError::Input("cut is only valid from Start".into()));
        }
        if cut_mistakes && words.is_empty() {
            return Err(DriverError::NotMeasured(
                "word-timed mistake cutting needs a transcript; transcribe is Unsupported (no Whisper/WhisperX weights); supply word segments or cut silence only".into(),
            ));
        }
        // Kept = source minus silence, minus mistake words.
        let mut kept: Vec<KeptInterval> = Vec::new();
        let mut cursor = 0u64;
        let mut removed: Vec<TimeRangeMs> = silence;
        if cut_mistakes {
            removed.extend(words.iter().filter(|w| w.is_mistake).map(|w| TimeRangeMs {
                start_ms: w.word.start_ms,
                end_ms: w.word.end_ms,
            }));
        }
        removed.sort_by_key(|r| r.start_ms);
        for r in removed {
            if r.end_ms > self.source_duration_ms {
                return Err(DriverError::Input(format!(
                    "removed range {}..{} ms exceeds source duration {} ms",
                    r.start_ms, r.end_ms, self.source_duration_ms
                )));
            }
            if r.start_ms > cursor {
                kept.push(KeptInterval {
                    range: TimeRangeMs::new(cursor, r.start_ms)?,
                    reason: "speech",
                });
            }
            cursor = cursor.max(r.end_ms);
        }
        if cursor < self.source_duration_ms {
            kept.push(KeptInterval {
                range: TimeRangeMs::new(cursor, self.source_duration_ms)?,
                reason: "speech",
            });
        }
        if kept.is_empty() {
            return Err(DriverError::Input(
                "cut would remove the whole source".into(),
            ));
        }
        self.words = words;
        self.kept = kept;
        self.state = HerkState::Cut;
        Ok(())
    }

    /// Step 2: storytelling plan. Beats must be in order, non-
    /// overlapping, and inside the kept intervals (a beat may not
    /// cover a cut region).
    pub fn plan_story(&mut self, beats: Vec<StoryBeat>) -> Result<()> {
        if self.state != HerkState::Cut {
            return Err(DriverError::Input(
                "story plan is only valid after the cut".into(),
            ));
        }
        if beats.is_empty() {
            return Err(DriverError::Input(
                "story plan needs at least one beat".into(),
            ));
        }
        for w in beats.windows(2) {
            if w[1].range.start_ms < w[0].range.end_ms {
                return Err(DriverError::Input("story beats must not overlap".into()));
            }
        }
        for beat in &beats {
            let inside = self.kept.iter().any(|k| {
                beat.range.start_ms >= k.range.start_ms && beat.range.end_ms <= k.range.end_ms
            });
            if !inside {
                return Err(DriverError::Input(format!(
                    "beat '{}' covers a cut region; beats must stay inside kept intervals",
                    beat.title
                )));
            }
        }
        self.beats = beats;
        self.state = HerkState::Planned;
        Ok(())
    }

    /// Step 3: motion scenes. Each scene is a seekable HTML spec
    /// (the shared `SceneSpec`); scenes are validated there
    /// (seekable, no render-time network, no wall-clock animation).
    pub fn add_motion_scenes(&mut self, scenes: Vec<SceneSpec>) -> Result<()> {
        if self.state != HerkState::Planned {
            return Err(DriverError::Input(
                "motion scenes are only valid after the story plan".into(),
            ));
        }
        for scene in &scenes {
            scene.validate()?;
        }
        if scenes.is_empty() {
            return Err(DriverError::Input(
                "at least one motion scene is required".into(),
            ));
        }
        self.scenes = scenes;
        self.state = HerkState::ScenesReady;
        Ok(())
    }

    /// Step 4: export. The total kept duration must fit the preset
    /// cap; over-cap is an error unless `allow_long` is set — never
    /// silently trimmed.
    pub fn export(&mut self, preset_name: &str, allow_long: bool) -> Result<u64> {
        if self.state != HerkState::ScenesReady {
            return Err(DriverError::Input(
                "export is only valid after motion scenes".into(),
            ));
        }
        let preset = lookup_preset(preset_name)?;
        let total_ms: u64 = self.kept.iter().map(|k| k.range.duration_ms()).sum();
        let cap_ms = (preset.duration_cap_s as u64) * 1000;
        if total_ms > cap_ms && !allow_long {
            return Err(DriverError::Input(format!(
                "kept duration {} ms exceeds {} cap {} ms; pass allow_long or cut more",
                total_ms, preset.name, cap_ms
            )));
        }
        self.preset = Some(preset);
        self.state = HerkState::Exported;
        Ok(total_ms)
    }
}

/// Request for a one-shot herk-edit run (CLI / VideoEngine wrapper).
#[derive(Debug, Clone, serde::Deserialize)]
pub struct HerkEditRequest {
    pub source_duration_ms: u64,
    #[serde(default)]
    pub silence: Vec<TimeRangeMs>,
    #[serde(default)]
    pub words: Vec<WordSegment>,
    #[serde(default)]
    pub cut_mistakes: bool,
    pub beats: Vec<StoryBeat>,
    pub scenes: Vec<SceneSpec>,
    pub preset: String,
    #[serde(default)]
    pub allow_long: bool,
    /// Round 4 opt-in real render (default false = plan only).
    /// Caller media: `real_frames` or `real_clips` (+
    /// `real_transitions`) or a single `source_path` rendered
    /// whole; result carries measured `real_output`.
    #[serde(flatten)]
    pub real: crate::rust_form::real_render::RealRenderFields,
}

/// Result of a herk-edit run.
#[derive(Debug, Clone, serde::Serialize)]
pub struct HerkEditResult {
    pub state: HerkState,
    pub preset: Preset,
    pub kept_ms: u64,
    pub kept_count: usize,
    pub beat_count: usize,
    pub scene_count: usize,
    pub total_ms: u64,
    /// Round 4: measured real render, present only when
    /// `execute_real` rendered caller media.
    #[serde(default)]
    pub real_output: Option<crate::rust_form::real_render::RealOutput>,
}

/// Run the whole herk-edit pipeline in order.
pub fn run_herk_edit(req: HerkEditRequest) -> Result<HerkEditResult> {
    // Round 4 execute_real: caller media rendered for real;
    // default plan unchanged.
    let real_output = req.real.execute("herk-edit")?;
    let mut e = HerkEdit::new(req.source_duration_ms)?;
    e.cut_silence_and_mistakes(req.silence, req.words, req.cut_mistakes)?;
    e.plan_story(req.beats)?;
    e.add_motion_scenes(req.scenes)?;
    let total_ms = e.export(&req.preset, req.allow_long)?;
    let kept_ms: u64 = e.kept.iter().map(|k| k.range.duration_ms()).sum();
    Ok(HerkEditResult {
            real_output,
        state: e.state,
        preset: e.preset.unwrap(),
        kept_ms,
        kept_count: e.kept.len(),
        beat_count: e.beats.len(),
        scene_count: e.scenes.len(),
        total_ms,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edit_with_cut() -> HerkEdit {
        let mut e = HerkEdit::new(6000).unwrap();
        e.cut_silence_and_mistakes(vec![TimeRangeMs::new(2000, 6000).unwrap()], vec![], false)
            .unwrap();
        e
    }

    #[test]
    fn happy_path_reaches_exported() {
        let mut e = edit_with_cut();
        assert_eq!(e.kept.len(), 1);
        assert_eq!(e.kept[0].range.duration_ms(), 2000);
        e.plan_story(vec![StoryBeat {
            title: "hook".into(),
            range: TimeRangeMs::new(0, 2000).unwrap(),
            point: "one idea".into(),
        }])
        .unwrap();
        let scene = SceneSpec::new("intro", 2000, 30).unwrap();
        e.add_motion_scenes(vec![scene]).unwrap();
        let total = e.export("reels", false).unwrap();
        assert_eq!(total, 2000);
        assert_eq!(e.state, HerkState::Exported);
    }

    #[test]
    fn mistake_cut_without_transcript_is_refused() {
        let mut e = HerkEdit::new(6000).unwrap();
        let err = e
            .cut_silence_and_mistakes(vec![], vec![], true)
            .unwrap_err();
        assert_eq!(err.mcp_kind(), "not_measured");
        assert_eq!(e.state, HerkState::Start);
    }

    #[test]
    fn beat_covering_a_cut_region_is_refused() {
        let mut e = edit_with_cut();
        let err = e
            .plan_story(vec![StoryBeat {
                title: "bad".into(),
                range: TimeRangeMs::new(1500, 3000).unwrap(),
                point: "crosses the cut".into(),
            }])
            .unwrap_err();
        assert_eq!(err.mcp_kind(), "input");
    }

    #[test]
    fn export_over_cap_is_refused_unless_allowed() {
        let mut e = HerkEdit::new(200_000).unwrap();
        e.cut_silence_and_mistakes(vec![], vec![], false).unwrap();
        e.plan_story(vec![StoryBeat {
            title: "long".into(),
            range: TimeRangeMs::new(0, 200_000).unwrap(),
            point: "too long for reels".into(),
        }])
        .unwrap();
        e.add_motion_scenes(vec![SceneSpec::new("s", 200_000, 30).unwrap()])
            .unwrap();
        assert!(e.export("reels", false).is_err());
        assert!(e.export("reels", true).is_ok());
    }

    #[test]
    fn mistake_words_are_removed_from_kept() {
        let mut e = HerkEdit::new(6000).unwrap();
        e.cut_silence_and_mistakes(
            vec![],
            vec![
                WordSegment {
                    word: Word::new(1000, 1500, "um").unwrap(),
                    is_mistake: true,
                },
                WordSegment {
                    word: Word::new(2000, 2500, "hello").unwrap(),
                    is_mistake: false,
                },
            ],
            true,
        )
        .unwrap();
        // Kept: 0..1000 and 1500..6000.
        assert_eq!(e.kept.len(), 2);
        assert_eq!(e.kept[0].range.duration_ms(), 1000);
        assert_eq!(e.kept[1].range.duration_ms(), 4500);
    }
}
