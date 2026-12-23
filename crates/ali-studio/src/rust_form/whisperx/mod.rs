//! WhisperX wrapper (Agent AA, round 8).
//!
//! Original Rust-form re-expression of the WhisperX transcription
//! workflow shape, for Ali Studio. This is NOT a port of WhisperX code
//! (BSD-2-Clause, m-bain/whisperX v3.8.7rc1) and it does not run
//! WhisperX: no torch stack is installed here, no model weights were
//! downloaded, no Hugging Face token was requested. It models the
//! pipeline shape only:
//!
//!   audio -> VAD segments -> batched ASR (segments, rough timing)
//!         -> forced phoneme alignment (word timings, language-specific model)
//!         -> speaker diarization (pyannote, gated on token + agreement)
//!         -> word-timed transcript / SRT / VTT / JSON
//!
//! DEDUP at merge: the work dir's bare `ErrorKind` (returned without
//! messages) was dropped for the crate's single
//! `driver_common::DriverError`, with a message at every failure site.
//! The work dir's `Word` / `Segment` stay module-local: word timings
//! are `Option` (untimed words carry `timing: "rough"`) and words carry
//! an optional speaker label — a genuinely different shape from the
//! shared millisecond `rust_form::Word` (whisper-cpp `WhisperSegment`
//! precedent, round 3).
//!
//! Honest refusals are the point: `transcribe()` is `Unsupported` (no
//! ASR engine or weights in this VM), alignment without a local model
//! is `MissingTool`, and Persian (fa) word-level timestamps are
//! `NotMeasured` until the listed HF candidate model is tested on real
//! Persian speech.
//!
//! The Persian gap, recorded honestly (verified 2026-12-02 from
//! `repo/whisperx/alignment.py`, HEAD 8d8e43bf):
//! - The torchaudio-pipeline defaults — the path WhisperX picks
//!   automatically first — cover only {en, fr, de, es, it}.
//! - The Hugging Face fallback table DOES list a Persian candidate:
//!   `jonatasgrosman/wav2vec2-large-xlsr-53-persian`. That entry is a
//!   *listing*, not evidence: the model was never downloaded here, never
//!   run, and never hand-checked on real Persian speech, so fa
//!   word-level timestamps remain unproven. A listing is not a
//!   measurement.
//! - The `--no_align` fallback (segment-level timing only) is always
//!   available and is the honest default for fa today: every word in
//!   such output is flagged `timing: "rough"`, never guessed.
//!
//! The `verified` flag on `LocalAlignModel` is the CALLER's attestation
//! that this exact model was run on real speech in that language and
//! its word timings were hand-checked. Ali Studio never sets it itself;
//! a `verified: true` in a demo fixture would be a faked measurement,
//! so the wrapper demo uses `--no_align` (rough timing) and the
//! verified path is covered only by unit tests (align.rs + the wrapper
//! diarization test) as code-path tests, never as evidence of a real
//! model run.

pub mod align;
pub mod diarize;
pub mod export;
pub mod transcribe;

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use align::LocalAlignModel;
use diarize::{assign_word_speakers, speakers, DiarSegment, DiarizationGate};
use export::{to_json, to_srt, to_vtt, validate_for_captions};
use transcribe::{VadInterval, WhisperXJob};

pub use align::{has_default_align_model, resolve_align_model, AlignModel, AlignSource};
pub use diarize::DiarSegment as DiarizationSegment;

/// One transcribed word. `start_ms`/`end_ms` are `Some` only when the
/// word was produced by a verified forced-alignment pass; otherwise
/// `None` and the word carries `timing: "rough"` at the segment level.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Word {
    pub text: String,
    #[serde(default)]
    pub start_ms: Option<u64>,
    #[serde(default)]
    pub end_ms: Option<u64>,
    /// Speaker label assigned by diarization, if any.
    #[serde(default)]
    pub speaker: Option<String>,
}

impl Word {
    pub fn new(text: &str) -> Self {
        Word {
            text: text.to_string(),
            start_ms: None,
            end_ms: None,
            speaker: None,
        }
    }

    pub fn timed(text: &str, start_ms: u64, end_ms: u64) -> Self {
        Word {
            text: text.to_string(),
            start_ms: Some(start_ms),
            end_ms: Some(end_ms),
            speaker: None,
        }
    }

    /// True only when this word has a measured (aligned) timing.
    pub fn has_word_timing(&self) -> bool {
        self.start_ms.is_some() && self.end_ms.is_some()
    }
}

/// One ASR segment: utterance-level text with rough timing, as plain
/// Whisper produces before alignment. WhisperX transcribes
/// `--without_timestamps`, so even segment bounds come from VAD
/// batching, not the decoder.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Segment {
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
    #[serde(default)]
    pub words: Vec<Word>,
    /// Language code detected for the audio (e.g. "en", "fa").
    pub language: String,
}

impl Segment {
    pub fn new(start_ms: u64, end_ms: u64, text: &str, language: &str) -> Result<Self> {
        if end_ms <= start_ms {
            return Err(DriverError::Input(format!(
                "segment {start_ms}..{end_ms} ms is empty or reversed"
            )));
        }
        Ok(Segment {
            start_ms,
            end_ms,
            text: text.to_string(),
            words: Vec::new(),
            language: language.to_string(),
        })
    }

    /// Timing granularity of the words in this segment.
    pub fn timing(&self) -> &'static str {
        if !self.words.is_empty() && self.words.iter().all(|w| w.has_word_timing()) {
            "word"
        } else {
            "rough"
        }
    }
}

/// Diarization input for one run: the gate (token + agreement) and the
/// caller-supplied diarization segments.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct DiarizeInput {
    pub gate: DiarizationGate,
    pub segments: Vec<DiarSegment>,
}

/// One WhisperX run: load audio -> VAD intervals (caller-measured) ->
/// segments from a real ASR engine elsewhere -> forced alignment (or
/// `--no_align`, segment-level rough timing) -> optional diarization
/// -> deliver -> export SRT / VTT / JSON. `transcribe()` itself stays
/// `Unsupported`: no engine, no weights.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct WhisperXRequest {
    pub audio_path: String,
    pub audio_duration_ms: u64,
    pub language: String,
    /// `--no_align`: skip forced alignment, segment-level timing only.
    #[serde(default)]
    pub no_align: bool,
    /// ASR model name, recorded as data; never loaded. Absent: large-v2.
    #[serde(default)]
    pub asr_model: Option<String>,
    #[serde(default)]
    pub batch_size: Option<u32>,
    /// `--interleaved_context`: condition on previous context.
    #[serde(default)]
    pub interleaved_context: Option<bool>,
    /// Caller-measured VAD speech intervals (sorted, non-overlapping).
    pub vad: Vec<VadInterval>,
    /// Segments measured by a real ASR engine elsewhere; each must lie
    /// inside one VAD interval and carry the job's language.
    pub segments: Vec<Segment>,
    /// Caller-supplied local alignment model (path, never downloaded).
    /// Absent with `no_align: false`: alignment refuses `MissingTool`.
    /// `verified: true` is the caller's attestation of a real test on
    /// real speech in this language — Ali Studio never sets it itself.
    #[serde(default)]
    pub align_model: Option<LocalAlignModel>,
    #[serde(default)]
    pub diarize: Option<DiarizeInput>,
    /// Export format: "srt" | "vtt" | "json".
    pub export_format: String,
    /// Round 4: real render stays refused (named blocker in
    /// the run fn); default false = plan only.
    #[serde(default)]
    pub execute_real: bool,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct WhisperXResult {
    pub state: String,
    pub language: String,
    /// "word" only when every segment has word timings, else "rough".
    pub timing: String,
    pub segments: Vec<Segment>,
    pub export: String,
    #[serde(default)]
    pub speakers: Option<Vec<String>>,
}

pub fn run_whisperx(req: WhisperXRequest) -> Result<WhisperXResult> {
    // Round 4: execute_real refused with named blocker.
    crate::rust_form::real_render::refuse_blocked(
        "whisperx", req.execute_real,
        "transcription/alignment needs WhisperX weights (none downloaded; fa word timing unproven)")?;
    let mut job = WhisperXJob::new(&req.audio_path, req.audio_duration_ms, &req.language)?;
    if let Some(model) = req.asr_model {
        job.asr_model = model;
    }
    if let Some(batch) = req.batch_size {
        job.batch_size = batch;
    }
    if let Some(interleaved) = req.interleaved_context {
        job.interleaved_context = interleaved;
    }
    if req.no_align {
        job.no_align = true;
    }
    job.load_audio()?;
    job.vad_segment(req.vad)?;
    job.supply_segments(req.segments)?;
    let words_per_segment: Vec<Vec<Word>> = if req.no_align {
        vec![Vec::new(); job.segments.len()]
    } else {
        let mut wps = Vec::with_capacity(job.segments.len());
        for seg in &job.segments {
            if seg.words.is_empty() {
                return Err(DriverError::Input(format!(
                    "segment {:?} carries no word timings; supply words or set no_align",
                    seg.text
                )));
            }
            wps.push(seg.words.clone());
        }
        wps
    };
    let model = req
        .align_model
        .unwrap_or_else(|| LocalAlignModel::new(&req.language, ""));
    job.align(&model, &words_per_segment)?;
    let speakers = match req.diarize {
        Some(d) => {
            let assigned = assign_word_speakers(&job.segments, &d.segments, &d.gate)?;
            let list = speakers(&d.segments);
            job.segments = assigned;
            Some(list)
        }
        None => None,
    };
    let delivered = job.deliver()?;
    validate_for_captions(&delivered)?;
    let timing = if !delivered.is_empty() && delivered.iter().all(|s| s.timing() == "word") {
        "word".to_string()
    } else {
        "rough".to_string()
    };
    let export = match req.export_format.as_str() {
        "srt" => to_srt(&delivered, true),
        "vtt" => to_vtt(&delivered),
        "json" => to_json(&delivered),
        other => {
            return Err(DriverError::Input(format!(
                "unknown export format {other:?} (srt | vtt | json)"
            )))
        }
    };
    Ok(WhisperXResult {
        state: "Delivered".to_string(),
        language: req.language,
        timing,
        segments: delivered,
        export,
        speakers,
    })
}

#[cfg(test)]
mod wrapper_tests {
    use super::*;

    fn sample_request() -> WhisperXRequest {
        WhisperXRequest {
            execute_real: false,
            audio_path: "talk.mp3".to_string(),
            audio_duration_ms: 10_000,
            language: "en".to_string(),
            no_align: true,
            asr_model: None,
            batch_size: None,
            interleaved_context: None,
            vad: vec![
                VadInterval::new(0, 5000).unwrap(),
                VadInterval::new(6000, 10_000).unwrap(),
            ],
            segments: vec![Segment::new(0, 2000, "hello world", "en").unwrap()],
            align_model: None,
            diarize: None,
            export_format: "srt".to_string(),
        }
    }

    #[test]
    fn whisperx_no_align_delivers_rough_srt() {
        let r = run_whisperx(sample_request()).unwrap();
        assert_eq!(r.state, "Delivered");
        assert_eq!(r.timing, "rough");
        assert_eq!(r.segments[0].timing(), "rough");
        assert!(r.export.starts_with("1\n00:00:00,000 --> 00:00:02,000\n"));
        assert!(r.export.contains("hello world"));
    }

    #[test]
    fn whisperx_transcribe_stays_unsupported() {
        let mut job = WhisperXJob::new("talk.mp3", 10_000, "en").unwrap();
        job.load_audio().unwrap();
        job.vad_segment(vec![VadInterval::new(0, 5000).unwrap()])
            .unwrap();
        assert_eq!(
            job.transcribe().unwrap_err().mcp_kind(),
            "unsupported"
        );
    }

    #[test]
    fn whisperx_persian_alignment_is_not_measured() {
        let mut req = sample_request();
        req.language = "fa".to_string();
        req.audio_path = "talk-fa.mp3".to_string();
        req.no_align = false;
        req.vad = vec![VadInterval::new(0, 5000).unwrap()];
        let mut seg = Segment::new(0, 2000, "\u{633}\u{644}\u{627}\u{645} \u{62f}\u{646}\u{6cc}\u{627}", "fa").unwrap();
        seg.words = vec![
            Word::timed("\u{633}\u{644}\u{627}\u{645}", 100, 900),
            Word::timed("\u{62f}\u{646}\u{6cc}\u{627}", 1000, 1800),
        ];
        req.segments = vec![seg];
        req.align_model = Some(LocalAlignModel::new(
            "fa",
            "/models/jonatasgrosman-wav2vec2-large-xlsr-53-persian",
        ));
        assert_eq!(
            run_whisperx(req).unwrap_err().mcp_kind(),
            "not_measured"
        );
    }

    #[test]
    fn whisperx_diarization_assigns_speakers() {
        // Code-path test of the state machine only (same as the align
        // unit tests): `verified: true` here is a struct literal driving
        // the verified branch, NOT evidence of a real model run.
        let mut req = sample_request();
        req.no_align = false;
        req.align_model = Some(LocalAlignModel {
            language: "en".to_string(),
            model_path: "/models/en".to_string(),
            verified: true,
        });
        req.segments = vec![Segment {
            start_ms: 0,
            end_ms: 2000,
            text: "hello world".to_string(),
            words: vec![
                Word::timed("hello", 100, 900),
                Word::timed("world", 1000, 1800),
            ],
            language: "en".to_string(),
        }];
        req.diarize = Some(DiarizeInput {
            gate: DiarizationGate {
                token_present: true,
                agreement_accepted: true,
            },
            segments: vec![
                DiarSegment::new(0, 1200, "SPEAKER_00").unwrap(),
                DiarSegment::new(1200, 3000, "SPEAKER_01").unwrap(),
            ],
        });
        let r = run_whisperx(req).unwrap();
        assert_eq!(r.segments[0].words[0].speaker.as_deref(), Some("SPEAKER_00"));
        assert_eq!(r.segments[0].words[1].speaker.as_deref(), Some("SPEAKER_01"));
        assert_eq!(
            r.speakers.unwrap(),
            vec!["SPEAKER_00".to_string(), "SPEAKER_01".to_string()]
        );
    }

    #[test]
    fn whisperx_diarization_without_token_is_refused() {
        let mut req = sample_request();
        req.diarize = Some(DiarizeInput {
            gate: DiarizationGate {
                token_present: false,
                agreement_accepted: true,
            },
            segments: vec![],
        });
        assert_eq!(
            run_whisperx(req).unwrap_err().mcp_kind(),
            "unsupported"
        );
    }

    #[test]
    fn whisperx_unknown_language_has_no_default_model() {
        assert!(resolve_align_model("xx").is_none());
        let fa = resolve_align_model("fa").expect("fa entry exists in HF table");
        assert_eq!(fa.model, "jonatasgrosman/wav2vec2-large-xlsr-53-persian");
        assert!(!fa.verified, "a listing is not a measurement");
    }
}
