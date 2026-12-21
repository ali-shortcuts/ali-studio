//! AutoSubs wrapper (Agent Z, round 7).
//!
//! Rust-form workflow shape only — NOT a port of AutoSubs' code
//! (`tmoroney/auto-subs`, MIT: Tauri + React + Rust, whisper-rs / ONNX
//! engines). No AutoSubs code was copied, vendored, installed, or run;
//! no model weights of any kind were downloaded. DEDUP at merge: the
//! work dir's own `Error` enum (and its `mcp_kind` helper) was dropped
//! for the crate's single `driver_common::DriverError`.
//!
//! The work dir's seconds-based `Word` / `Segment` (f64 `start_s` /
//! `end_s`) stay module-local: they are a genuinely different shape
//! from the shared millisecond `rust_form::Word`, the same precedent
//! as pireel's word-carrying `TranscriptSegment` (round 6).
//!
//! Runs the AutoSubs job end to end on a caller-supplied transcript:
//! load media -> select model -> supply transcript -> optional
//! free-form subtitle edit (auto re-time) -> export (SRT / VTT / JSON /
//! text) -> deliver. `transcribe()`, diarization, translation and
//! `send_to_editor` stay `Unsupported` — no speech model or editor
//! exists here. Word-level alignment via the MMS forced-aligner stays
//! `Unsupported`: the MMS weights are CC BY-NC 4.0 (non-commercial
//! only, ~320 MB) and none are present — callers with measured word
//! timings supply them as `WordTiming::Aligned` words instead. Persian
//! (fa) has no specialist model in the table; Whisper multilingual is
//! the only route and its word timings stay `timing:"rough"` until
//! proven on real Persian speech.

pub mod format;
pub mod models;
pub mod pipeline;

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use format::{Density, FormatOptions, Segment, TextCase};
use models::{align_words, lookup_model, route_model, ModelFamily, ModelInfo};
use pipeline::{AutoSubsJob, ExportFormat};

/// Published model facts, as owned strings (the work-dir `ModelInfo`
/// holds `&'static str`, which cannot be deserialized from JSON).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ModelSummary {
    pub family: String,
    pub cli_name: String,
    pub size_mb: u32,
    pub ram_gb: u32,
    pub accuracy_stars: u8,
    pub languages: String,
    #[serde(default)]
    pub weights_licence_note: Option<String>,
}

fn family_name(family: ModelFamily) -> &'static str {
    match family {
        ModelFamily::Whisper => "whisper",
        ModelFamily::Moonshine => "moonshine",
        ModelFamily::Parakeet => "parakeet",
        ModelFamily::SenseVoice => "sense-voice",
        ModelFamily::Canary => "canary",
        ModelFamily::Cohere => "cohere",
        ModelFamily::GigaAm => "gigaam",
        ModelFamily::OmniAsr => "omni-asr",
    }
}

fn summarize(info: ModelInfo) -> ModelSummary {
    ModelSummary {
        family: family_name(info.family).to_string(),
        cli_name: info.cli_name.to_string(),
        size_mb: info.size_mb,
        ram_gb: info.ram_gb,
        accuracy_stars: info.accuracy_stars,
        languages: info.languages.to_string(),
        weights_licence_note: info.weights_licence_note.map(|s| s.to_string()),
    }
}

/// One AutoSubs run.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct AutoSubsRequest {
    pub media: String,
    /// CLI `--model` name (e.g. "small", "parakeet"). Unknown names are
    /// refused, never guessed.
    pub model: String,
    pub language: String,
    /// Caller-supplied transcript (validated like `caption.rs`).
    pub segments: Vec<Segment>,
    /// Free-form edited cue texts (one per segment). Absent: no edit.
    #[serde(default)]
    pub edits: Option<Vec<String>>,
    /// Output format: "text" | "srt" | "vtt" | "json". Absent: inferred
    /// from the output path (no extension -> "text").
    #[serde(default)]
    pub format: Option<String>,
    /// Output path. Absent: "subs.srt" (SRT is inferred from it).
    #[serde(default)]
    pub output: Option<String>,
    /// Subtitle density: "less" | "standard" | "more" | "single" |
    /// "custom". Absent: standard. "custom" needs explicit limits and
    /// is refused here (guessing would silently change subtitles).
    #[serde(default)]
    pub density: Option<String>,
    /// Text case: "none" | "lowercase" | "uppercase" | "titlecase".
    /// Absent: none.
    #[serde(default)]
    pub text_case: Option<String>,
    /// Strip ASCII punctuation before shaping. Absent: false.
    #[serde(default)]
    pub remove_punctuation: Option<bool>,
    /// Language code to route through the model table (see
    /// `route_model`). Absent: no routing is reported.
    #[serde(default)]
    pub route_language: Option<String>,
    /// If true, call `align_words()` — always refused `Unsupported`
    /// (MMS weights are CC BY-NC, none present). Demonstrates the
    /// refusal; the run fails with it.
    #[serde(default)]
    pub align: bool,
    /// Caller SRT to burn instead of segment cues (execute_real).
    #[serde(default)]
    pub srt_path: Option<String>,
    /// Burn karaoke word highlight from segment word timings.
    #[serde(default)]
    pub karaoke: bool,
    /// Caller face boxes for vertical crop-follow (no detector).
    #[serde(default)]
    pub face_track: Vec<crate::rust_form::real_render::FaceBox>,
    #[serde(default)]
    pub vertical: bool,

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
pub struct AutoSubsResult {
    pub state: String,
    pub model: ModelSummary,
    #[serde(default)]
    pub rendered: Option<String>,
    #[serde(default)]
    pub routed_model: Option<ModelSummary>,
    #[serde(default)]
    pub real_output: Option<crate::rust_form::real_render::RealOutput>,
}

pub fn run_autosubs(req: AutoSubsRequest) -> Result<AutoSubsResult> {
    // execute_real: burn caller SRT/segment cues (karaoke optional)
    // onto caller media; transcribe itself stays refused (no weights).
    let real_output = if req.execute_real {
        use crate::rust_form::real_render::*;
        let src = req.source_path.clone().or_else(|| Some(req.media.clone()));
        let source = require_source(&src, "autosubs")?;
        let cues = match &req.srt_path {
            Some(p) => load_srt(p)?,
            None => req.segments.iter().map(|s| CaptionCue {
                start_ms: (s.start_s * 1000.0) as u64,
                end_ms: (s.end_s * 1000.0) as u64,
                text: s.text.clone(),
            }).collect(),
        };
        let (dur, _, _) = probe(&source)?;
        let karaoke_words = if req.karaoke {
            req.segments.iter().flat_map(|s| s.words.iter().map(|w| KaraokeWord {
                start_ms: (w.start_s * 1000.0) as u64,
                end_ms: (w.end_s * 1000.0) as u64,
                text: w.text.clone(),
            })).collect()
        } else { Vec::new() };
        let out = output_file(&req.output_path, &req.work_dir, "autosubs.mp4")?;
        Some(render_clips(
            &[RealClip { source: source.to_string_lossy().to_string(), start_ms: 0, end_ms: dur }],
            &cues,
            &RenderOpts { vertical: req.vertical, karaoke_words,
                face_track: req.face_track.clone(), ..Default::default() },
            &out, "autosubs")?)
    } else { None };
    let mut job = AutoSubsJob::new();
    job.load_media(&req.media)?;
    job.select_model(&req.model, &req.language)?;
    if req.align {
        // Always refused: MMS forced-aligner weights are CC BY-NC 4.0
        // and none are present; never download them.
        align_words()?;
    }
    job.set_transcript(req.segments)?;
    if let Some(density) = &req.density {
        let parsed = Density::parse(density)?;
        job.format_opts = FormatOptions::for_density(parsed)?;
    }
    if let Some(case) = &req.text_case {
        job.format_opts.text_case = TextCase::parse(case)?;
    }
    if let Some(remove) = req.remove_punctuation {
        job.format_opts.remove_punctuation = remove;
    }
    if let Some(edits) = &req.edits {
        job.edit_subtitles(edits)?;
    }
    let output = req.output.clone().unwrap_or_else(|| "subs.srt".to_string());
    let format = match &req.format {
        Some(f) => Some(ExportFormat::parse(f)?),
        None => None,
    };
    let rendered = job.export(&output, format)?;
    job.deliver()?;
    let model = lookup_model(&req.model).ok_or_else(|| {
        DriverError::Input(format!(
            "unknown AutoSubs model {:?}; run --list-models",
            req.model
        ))
    })?;
    Ok(AutoSubsResult {
        state: "Delivered".to_string(),
        model: summarize(model),
        rendered: Some(rendered),
        routed_model: req
            .route_language
            .as_deref()
            .map(|lang| summarize(route_model(lang))),
        real_output,
    })
}

#[cfg(test)]
mod wrapper_tests {
    use super::*;
    use crate::rust_form::autosubs::format::{Word, WordTiming};

    fn sample_request() -> AutoSubsRequest {
        AutoSubsRequest {
            media: "interview.mp4".to_string(),
            model: "small".to_string(),
            language: "fa".to_string(),
            segments: vec![
                Segment {
                    start_s: 0.0,
                    end_s: 2.0,
                    text: "Hello world".to_string(),
                    speaker: Some("Speaker 1".to_string()),
                    words: vec![
                        Word {
                            text: "Hello".to_string(),
                            start_s: 0.0,
                            end_s: 1.0,
                            timing: WordTiming::Rough,
                        },
                        Word {
                            text: "world".to_string(),
                            start_s: 1.0,
                            end_s: 2.0,
                            timing: WordTiming::Rough,
                        },
                    ],
                },
                Segment {
                    start_s: 2.5,
                    end_s: 4.0,
                    text: "Second cue".to_string(),
                    speaker: Some("Speaker 2".to_string()),
                    words: vec![
                        Word {
                            text: "Second".to_string(),
                            start_s: 2.5,
                            end_s: 3.2,
                            timing: WordTiming::Rough,
                        },
                        Word {
                            text: "cue".to_string(),
                            start_s: 3.2,
                            end_s: 4.0,
                            timing: WordTiming::Rough,
                        },
                    ],
                },
            ],
            edits: None,
            format: None,
            output: Some("subs.srt".to_string()),
            density: None,
            text_case: None,
            remove_punctuation: None,
            route_language: Some("fa".to_string()),
            align: false, srt_path: None, karaoke: false, face_track: vec![],
            vertical: false, execute_real: false, source_path: None,
            output_path: None, work_dir: None,
        }
    }

    #[test]
    fn autosubs_wrapper_delivers_srt() {
        let r = run_autosubs(sample_request()).unwrap();
        assert_eq!(r.state, "Delivered");
        assert_eq!(r.model.cli_name, "small");
        assert_eq!(r.model.family, "whisper");
        let rendered = r.rendered.unwrap();
        assert!(rendered.contains("Speaker 1: Hello world"));
        assert!(rendered.contains("00:00:02,500 --> 00:00:04,000"));
        // Persian routes to Whisper multilingual ("small"), the only route.
        assert_eq!(r.routed_model.unwrap().cli_name, "small");
    }

    #[test]
    fn autosubs_wrapper_edit_retimes() {
        let mut req = sample_request();
        req.edits = Some(vec!["Hello".to_string(), "Second cue".to_string()]);
        let r = run_autosubs(req).unwrap();
        // "Hello" is 1 of 2 words in a 2.0 s cue -> ends at 1.0 s.
        assert!(r
            .rendered
            .unwrap()
            .contains("00:00:00,000 --> 00:00:01,000"));
    }

    #[test]
    fn autosubs_wrapper_align_is_refused() {
        let mut req = sample_request();
        req.align = true;
        let err = run_autosubs(req).unwrap_err();
        assert_eq!(err.mcp_kind(), "unsupported");
        assert!(err.message().contains("CC BY-NC"));
    }

    #[test]
    fn autosubs_wrapper_unknown_model_is_input_error() {
        let mut req = sample_request();
        req.model = "whisper-xl".to_string();
        let err = run_autosubs(req).unwrap_err();
        assert_eq!(err.mcp_kind(), "input");
    }
}
