//! The AutoSubs job state machine — the workflow shape, end to end.
//!
//! AutoSubs workflow (README + CLI.md):
//! 1. select media (standalone file, or a Resolve timeline / Adobe
//!    project via the bridge)
//! 2. pick a model + language/translation options
//! 3. Transcribe (local model; VAD on by default, DTW word refinement
//!    on by default for Whisper)
//! 4. optionally diarize speakers, translate to English
//! 5. edit speakers and subtitles (free-form edits re-time cues)
//! 6. export SRT / VTT / JSON / text, or send styled subtitles back
//!    to Resolve / Premiere / After Effects
//!
//! Steps 3–4 and 6's editor bridge need a model or an editor that does
//! not exist in this VM, so they are refused [`DriverError::Unsupported`]
//! before any work. Steps 1–2, 5 and the file exports run purely on
//! caller-supplied data.

use super::format::{retime_after_edit, to_json, to_srt, to_text, to_vtt, FormatOptions, Segment};
use super::models::{lookup_model, ModelInfo};
use crate::driver_common::DriverError;
use crate::rust_form::Result;

/// Output format, exactly AutoSubs' `-f` values (CLI.md).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ExportFormat {
    Text,
    Srt,
    Vtt,
    Json,
}

impl ExportFormat {
    /// Format inferred from the `-o` file extension; no extension and
    /// no `--format` defaults to `text`, exactly like the CLI.
    pub fn from_output_path(path: &str) -> Self {
        match path.rsplit('.').next().unwrap_or("") {
            "srt" => ExportFormat::Srt,
            "vtt" => ExportFormat::Vtt,
            "json" => ExportFormat::Json,
            "txt" => ExportFormat::Text,
            _ => ExportFormat::Text,
        }
    }

    pub fn parse(s: &str) -> Result<Self> {
        match s {
            "text" => Ok(ExportFormat::Text),
            "srt" => Ok(ExportFormat::Srt),
            "vtt" => Ok(ExportFormat::Vtt),
            "json" => Ok(ExportFormat::Json),
            _ => Err(DriverError::Input(format!(
                "format must be text|srt|vtt|json, got {s:?}"
            ))),
        }
    }
}

/// Job state. The machine only moves forward; a refused step leaves the
/// state unchanged and reports the refusal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobState {
    Idle,
    MediaLoaded,
    ModelSelected,
    Transcribed,
    Diarized,
    Edited,
    Exported,
    Delivered,
}

/// One AutoSubs job. The transcript is caller-supplied data — this job
/// never invents dialogue, and `transcribe()` is refused until a real
/// local model exists.
#[derive(Debug)]
pub struct AutoSubsJob {
    pub state: JobState,
    pub media: Option<String>,
    pub model: Option<ModelInfo>,
    pub language: Option<String>,
    pub translate_to_english: bool,
    pub diarize: bool,
    pub max_speakers: Option<u8>,
    pub segments: Vec<Segment>,
    pub format_opts: FormatOptions,
}

impl Default for AutoSubsJob {
    fn default() -> Self {
        AutoSubsJob {
            state: JobState::Idle,
            media: None,
            model: None,
            language: None,
            translate_to_english: false,
            diarize: false,
            max_speakers: None,
            segments: Vec::new(),
            format_opts: FormatOptions::default(),
        }
    }
}

impl AutoSubsJob {
    pub fn new() -> Self {
        Self::default()
    }

    /// Step 1 — select media (standalone file path, or a Resolve /
    /// Adobe timeline reference). Only the path string is recorded;
    /// nothing is read yet.
    pub fn load_media(&mut self, media: &str) -> Result<()> {
        if media.trim().is_empty() {
            return Err(DriverError::Input("media path is empty".into()));
        }
        self.media = Some(media.to_string());
        self.state = JobState::MediaLoaded;
        Ok(())
    }

    /// Step 2 — pick a model by its CLI `--model` name and a language
    /// code. Unknown model names are refused, never guessed.
    pub fn select_model(&mut self, cli_name: &str, lang: &str) -> Result<()> {
        if self.state == JobState::Idle {
            return Err(DriverError::Input(
                "load media before selecting a model".into(),
            ));
        }
        let model = lookup_model(cli_name).ok_or_else(|| {
            DriverError::Input(format!(
                "unknown AutoSubs model {cli_name:?}; run --list-models"
            ))
        })?;
        if lang.trim().is_empty() {
            return Err(DriverError::Input("language code is empty".into()));
        }
        self.model = Some(model);
        self.language = Some(lang.to_string());
        self.state = JobState::ModelSelected;
        Ok(())
    }

    /// Step 3 — transcribe. REFUSED: no Whisper/Parakeet/Moonshine
    /// weights are present in this VM and none are downloaded. The
    /// caller must supply a transcript via [`AutoSubsJob::set_transcript`].
    pub fn transcribe(&mut self) -> Result<()> {
        Err(DriverError::Unsupported(
            "transcribe needs a local speech model (Whisper/Parakeet/Moonshine, 60 MB–3.7 GB); no model weights are present in this VM and none are downloaded — supply a transcript with set_transcript instead".into(),
        ))
    }

    /// Step 3 (caller-supplied alternative) — accept a transcript the
    /// caller measured elsewhere. Validated like Ali Studio `caption.rs`.
    pub fn set_transcript(&mut self, segments: Vec<Segment>) -> Result<()> {
        if self.state != JobState::ModelSelected {
            return Err(DriverError::Input(
                "select a model before supplying a transcript".into(),
            ));
        }
        super::format::validate_segments(&segments)?;
        self.segments = segments;
        self.state = JobState::Transcribed;
        Ok(())
    }

    /// Step 4 — speaker diarization. REFUSED as a model step (needs the
    /// ~40 MB diarization model); labelling from caller-supplied turns
    /// is already on the segments themselves.
    pub fn diarize_speakers(&mut self) -> Result<()> {
        Err(DriverError::Unsupported(
            "speaker diarization needs the diarization model (~40 MB, sortformer/pyannote); no model is present in this VM — supply speaker labels on the transcript segments instead".into(),
        ))
    }

    /// Step 4b — translate the transcript to English. REFUSED: AutoSubs
    /// translates inside the model (Canary) or a separate step; no
    /// translation model is present here.
    pub fn translate(&mut self) -> Result<()> {
        Err(DriverError::Unsupported(
            "translation needs a translation-capable model (e.g. Canary); no model is present in this VM".into(),
        ))
    }

    /// Step 5 — free-form edit of the subtitle texts, with automatic
    /// re-timing from the original measured word timings.
    pub fn edit_subtitles(&mut self, edited_texts: &[String]) -> Result<()> {
        if self.state != JobState::Transcribed && self.state != JobState::Edited {
            return Err(DriverError::Input(
                "supply a transcript before editing subtitles".into(),
            ));
        }
        self.segments = retime_after_edit(&self.segments, edited_texts)?;
        self.state = JobState::Edited;
        Ok(())
    }

    /// Step 6 — export to a subtitle file. Pure rendering of the
    /// caller-supplied transcript; the format is inferred from the
    /// output path when `--format` is not given.
    pub fn export(&mut self, output_path: &str, format: Option<ExportFormat>) -> Result<String> {
        if self.segments.is_empty() {
            return Err(DriverError::NotMeasured(
                "no transcript to export: transcribe (or supply a transcript) first".into(),
            ));
        }
        let fmt = format.unwrap_or_else(|| ExportFormat::from_output_path(output_path));
        let rendered = match fmt {
            ExportFormat::Text => to_text(&self.segments, &self.format_opts)?,
            ExportFormat::Srt => to_srt(&self.segments, &self.format_opts)?,
            ExportFormat::Vtt => to_vtt(&self.segments, &self.format_opts)?,
            ExportFormat::Json => to_json(&self.segments, &self.format_opts)?,
        };
        self.state = JobState::Exported;
        Ok(rendered)
    }

    /// Step 6 (editor bridge) — send styled subtitles back to DaVinci
    /// Resolve / Premiere Pro / After Effects. REFUSED: no editor is
    /// installed in this VM and the bridge needs one running.
    pub fn send_to_editor(&mut self, editor: &str) -> Result<()> {
        Err(DriverError::Unsupported(format!(
            "send to {editor} needs the editor running with the AutoSubs bridge (Resolve Lua script / Adobe CEP extension); no editor is installed in this VM"
        )))
    }

    /// Step 7 — mark delivered. Only after a successful export.
    pub fn deliver(&mut self) -> Result<()> {
        if self.state != JobState::Exported {
            return Err(DriverError::Input(
                "export subtitles before delivering".into(),
            ));
        }
        self.state = JobState::Delivered;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rust_form::autosubs::format::{Segment, Word, WordTiming};

    fn segments() -> Vec<Segment> {
        vec![
            Segment {
                start_s: 0.0,
                end_s: 2.0,
                text: "Hello world".into(),
                speaker: Some("Speaker 1".into()),
                words: vec![
                    Word {
                        text: "Hello".into(),
                        start_s: 0.0,
                        end_s: 1.0,
                        timing: WordTiming::Rough,
                    },
                    Word {
                        text: "world".into(),
                        start_s: 1.0,
                        end_s: 2.0,
                        timing: WordTiming::Rough,
                    },
                ],
            },
            Segment {
                start_s: 2.5,
                end_s: 4.0,
                text: "Second cue".into(),
                speaker: Some("Speaker 2".into()),
                words: vec![
                    Word {
                        text: "Second".into(),
                        start_s: 2.5,
                        end_s: 3.2,
                        timing: WordTiming::Rough,
                    },
                    Word {
                        text: "cue".into(),
                        start_s: 3.2,
                        end_s: 4.0,
                        timing: WordTiming::Rough,
                    },
                ],
            },
        ]
    }

    fn ready_job() -> AutoSubsJob {
        let mut job = AutoSubsJob::new();
        job.load_media("interview.mp4").unwrap();
        job.select_model("small", "fa").unwrap();
        job.set_transcript(segments()).unwrap();
        job
    }

    #[test]
    fn full_flow_delivers_srt() {
        let mut job = ready_job();
        let srt = job.export("subs.srt", None).unwrap();
        assert!(srt.contains("Speaker 1: Hello world"));
        assert_eq!(job.state, JobState::Exported);
        job.deliver().unwrap();
        assert_eq!(job.state, JobState::Delivered);
    }

    #[test]
    fn format_inferred_from_extension() {
        assert_eq!(
            ExportFormat::from_output_path("subs.srt"),
            ExportFormat::Srt
        );
        assert_eq!(
            ExportFormat::from_output_path("subs.vtt"),
            ExportFormat::Vtt
        );
        assert_eq!(ExportFormat::from_output_path("t.json"), ExportFormat::Json);
        assert_eq!(ExportFormat::from_output_path("t.txt"), ExportFormat::Text);
        assert_eq!(ExportFormat::from_output_path("noext"), ExportFormat::Text);
    }

    #[test]
    fn transcribe_is_refused_unsupported() {
        let mut job = ready_job();
        let err = job.transcribe().unwrap_err();
        assert_eq!(err.mcp_kind(), "unsupported");
        // State unchanged by the refusal.
        assert_eq!(job.state, JobState::Transcribed);
    }

    #[test]
    fn diarize_and_translate_are_refused() {
        let mut job = ready_job();
        assert_eq!(
            job.diarize_speakers().unwrap_err().mcp_kind(),
            "unsupported"
        );
        assert_eq!(job.translate().unwrap_err().mcp_kind(), "unsupported");
    }

    #[test]
    fn send_to_editor_is_refused() {
        let mut job = ready_job();
        let err = job.send_to_editor("DaVinci Resolve").unwrap_err();
        assert_eq!(err.mcp_kind(), "unsupported");
    }

    #[test]
    fn unknown_model_is_input_error() {
        let mut job = AutoSubsJob::new();
        job.load_media("x.mp4").unwrap();
        let err = job.select_model("whisper-xl", "en").unwrap_err();
        assert_eq!(err.mcp_kind(), "input");
    }

    #[test]
    fn model_before_media_is_input_error() {
        let mut job = AutoSubsJob::new();
        assert!(job.select_model("small", "en").is_err());
    }

    #[test]
    fn edit_retimes_from_word_counts() {
        let mut job = ready_job();
        job.edit_subtitles(&["Hello".to_string(), "Second cue".to_string()])
            .unwrap();
        // "Hello" is 1 of 2 words in a 2.0 s cue -> ends at 1.0 s.
        assert!((job.segments[0].end_s - 1.0).abs() < 1e-9);
        assert_eq!(job.state, JobState::Edited);
    }

    #[test]
    fn deliver_before_export_is_refused() {
        let mut job = ready_job();
        assert!(job.deliver().is_err());
    }

    #[test]
    fn export_without_transcript_is_not_measured() {
        let mut job = AutoSubsJob::new();
        job.load_media("x.mp4").unwrap();
        job.select_model("small", "en").unwrap();
        let err = job.export("subs.srt", None).unwrap_err();
        assert_eq!(err.mcp_kind(), "not_measured");
    }

    #[test]
    fn bad_format_name_is_input_error() {
        assert!(ExportFormat::parse("ass").is_err());
        assert_eq!(ExportFormat::parse("srt").unwrap(), ExportFormat::Srt);
    }
}
