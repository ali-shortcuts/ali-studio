//! The transcription pipeline as a state machine, in WhisperX's shape:
//!
//!   audio -> VAD segments -> batched ASR (segments, rough timing)
//!         -> forced alignment (word timings) -> diarization (speakers)
//!         -> word-timed transcript
//!
//! What this form does NOT do: run ASR. `transcribe()` is `Unsupported`
//! — there is no Whisper/faster-whisper engine and no weights in this VM,
//! and this form never downloads either. The pipeline advances only on
//! caller-supplied measurements: VAD speech intervals (which map onto
//! Ali Studio's Silero ONNX VAD / silence-trim) and segment text.
//!
//! WhisperX specifics modelled here (from the README, read only):
//! - VAD preprocessing first (Silero VAD is an alternative VAD option;
//!   pyannote VAD is the default) — reduces hallucination, enables
//!   batching with no WER degradation.
//! - Batched inference is done `--without_timestamps`, one forward pass
//!   per sample; `--condition_on_prev_text` is False by default.
//! - `interleaved_context` (2026) conditions on previous context for
//!   better punctuation / proper nouns on long audio.
//! - Words with characters outside the alignment dictionary get no timing.

use super::align::{align_segment, no_align, LocalAlignModel};
use super::{Segment, Word};
use crate::driver_common::DriverError;
use crate::rust_form::Result;

/// One VAD speech interval, in milliseconds. Supplied by the caller from
/// a real VAD pass (e.g. Ali Studio's Silero ONNX VAD); never invented.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct VadInterval {
    pub start_ms: u64,
    pub end_ms: u64,
}

impl VadInterval {
    pub fn new(start_ms: u64, end_ms: u64) -> Result<Self> {
        if end_ms <= start_ms {
            return Err(DriverError::Input(format!(
                "VAD interval {start_ms}..{end_ms} ms is empty or reversed"
            )));
        }
        Ok(VadInterval { start_ms, end_ms })
    }
}

/// Pipeline stage. The job moves forward only; a failed stage keeps the
/// previous stage and reports the error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Idle,
    AudioLoaded,
    VadSegmented,
    Transcribed,
    Aligned,
    Diarized,
    Delivered,
}

/// A WhisperX-shaped transcription job over caller-supplied measurements.
#[derive(Debug, Clone)]
pub struct WhisperXJob {
    pub audio_path: String,
    pub audio_duration_ms: u64,
    pub language: String,
    /// ASR model name, e.g. "large-v2". Recorded as data; never loaded.
    pub asr_model: String,
    pub batch_size: u32,
    /// `--interleaved_context`: condition on previous context.
    pub interleaved_context: bool,
    /// `--no_align`: skip forced alignment, segment-level timing only.
    pub no_align: bool,
    pub stage: Stage,
    pub vad_intervals: Vec<VadInterval>,
    pub segments: Vec<Segment>,
}

impl WhisperXJob {
    pub fn new(audio_path: &str, audio_duration_ms: u64, language: &str) -> Result<Self> {
        if audio_duration_ms == 0 {
            return Err(DriverError::Input("audio_duration_ms must be > 0".to_string()));
        }
        Ok(WhisperXJob {
            audio_path: audio_path.to_string(),
            audio_duration_ms,
            language: language.to_string(),
            asr_model: "large-v2".to_string(),
            batch_size: 16,
            interleaved_context: false,
            no_align: false,
            stage: Stage::Idle,
            vad_intervals: Vec::new(),
            segments: Vec::new(),
        })
    }

    pub fn load_audio(&mut self) -> Result<()> {
        if self.stage != Stage::Idle {
            return Err(DriverError::Input("load_audio() only from Idle".to_string()));
        }
        self.stage = Stage::AudioLoaded;
        Ok(())
    }

    /// VAD pass: caller supplies measured speech intervals. They must be
    /// sorted, non-overlapping, and inside the audio duration.
    pub fn vad_segment(&mut self, intervals: Vec<VadInterval>) -> Result<()> {
        if self.stage != Stage::AudioLoaded {
            return Err(DriverError::Input("vad_segment() only after load_audio()".to_string()));
        }
        let mut prev_end = 0u64;
        for iv in &intervals {
            if iv.end_ms > self.audio_duration_ms || iv.start_ms < prev_end {
                return Err(DriverError::Input(
                    "VAD intervals must be sorted, non-overlapping and inside the audio duration".to_string(),
                ));
            }
            prev_end = iv.end_ms;
        }
        if intervals.is_empty() {
            return Err(DriverError::NotMeasured("no VAD speech intervals supplied".to_string()));
        }
        self.vad_intervals = intervals;
        self.stage = Stage::VadSegmented;
        Ok(())
    }

    /// ASR itself. Always refused here: no engine, no weights.
    /// The honest path is for the caller to supply segments measured by a
    /// real engine elsewhere and call `supply_segments` instead.
    pub fn transcribe(&mut self) -> Result<()> {
        Err(DriverError::Unsupported(
            "transcribe needs a Whisper/WhisperX engine and model weights (none installed, nothing downloaded)".to_string(),
        ))
    }

    /// Accept segments measured by a real ASR engine elsewhere. Each
    /// segment must lie inside one VAD interval (WhisperX transcribes
    /// VAD-batched audio) and carry the job's language.
    pub fn supply_segments(&mut self, segments: Vec<Segment>) -> Result<()> {
        if self.stage != Stage::VadSegmented {
            return Err(DriverError::Input("supply_segments() only after vad_segment()".to_string()));
        }
        if segments.is_empty() {
            return Err(DriverError::NotMeasured("no segments supplied".to_string()));
        }
        for seg in &segments {
            if seg.language != self.language {
                return Err(DriverError::Input(format!(
                    "segment language {:?} does not match job language {:?}",
                    seg.language, self.language
                )));
            }
            let inside = self.vad_intervals.iter().any(|iv| seg.start_ms >= iv.start_ms && seg.end_ms <= iv.end_ms);
            if !inside {
                return Err(DriverError::Input(
                    "segment lies outside every VAD interval (WhisperX transcribes VAD-batched audio)".to_string(),
                ));
            }
        }
        self.segments = segments;
        self.stage = Stage::Transcribed;
        Ok(())
    }

    /// Forced alignment over the transcribed segments. With `no_align`,
    /// every segment keeps segment-level timing only. Otherwise each
    /// segment needs a word list from a real alignment pass; an
    /// unverified model (including the Persian HF candidate) refuses
    /// with `NotMeasured` and the job stays Transcribed.
    pub fn align(&mut self, model: &LocalAlignModel, words_per_segment: &[Vec<Word>]) -> Result<()> {
        if self.stage != Stage::Transcribed {
            return Err(DriverError::Input("align() only after supply_segments()".to_string()));
        }
        if self.no_align {
            self.segments = self.segments.iter().map(no_align).collect();
            self.stage = Stage::Aligned;
            return Ok(());
        }
        if words_per_segment.len() != self.segments.len() {
            return Err(DriverError::Input(
                "words_per_segment must have one entry per segment".to_string(),
            ));
        }
        let mut aligned = Vec::with_capacity(self.segments.len());
        for (seg, words) in self.segments.iter().zip(words_per_segment.iter()) {
            aligned.push(align_segment(seg, words, model)?);
        }
        self.segments = aligned;
        self.stage = Stage::Aligned;
        Ok(())
    }

    /// Deliver: only from Aligned (or Diarized, via `diarize` in
    /// `crate::diarize`). Returns the segments with their timing flags.
    pub fn deliver(&mut self) -> Result<Vec<Segment>> {
        match self.stage {
            Stage::Aligned | Stage::Diarized => {
                self.stage = Stage::Delivered;
                Ok(self.segments.clone())
            }
            _ => Err(DriverError::Input("deliver() only from Aligned or Diarized".to_string())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job() -> WhisperXJob {
        let mut j = WhisperXJob::new("talk.mp3", 10_000, "en").unwrap();
        j.load_audio().unwrap();
        j.vad_segment(vec![VadInterval::new(0, 5000).unwrap(), VadInterval::new(6000, 10_000).unwrap()]).unwrap();
        j
    }

    #[test]
    fn transcribe_is_unsupported_without_engine() {
        let mut j = job();
        assert_eq!(j.transcribe().unwrap_err().mcp_kind(), "unsupported");
    }

    #[test]
    fn vad_rejects_empty_intervals() {
        let mut j = WhisperXJob::new("a.mp3", 5000, "en").unwrap();
        j.load_audio().unwrap();
        assert_eq!(j.vad_segment(vec![]).unwrap_err().mcp_kind(), "not_measured");
    }

    #[test]
    fn vad_rejects_overlapping_intervals() {
        let mut j = WhisperXJob::new("a.mp3", 5000, "en").unwrap();
        j.load_audio().unwrap();
        let ivs = vec![VadInterval::new(0, 3000).unwrap(), VadInterval::new(2000, 4000).unwrap()];
        assert_eq!(j.vad_segment(ivs).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn segments_must_lie_inside_vad_intervals() {
        let mut j = job();
        let bad = Segment::new(4000, 7000, "crossing the gap", "en").unwrap();
        assert_eq!(j.supply_segments(vec![bad]).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn no_align_path_delivers_rough_timing() {
        let mut j = job();
        j.no_align = true;
        j.supply_segments(vec![Segment::new(0, 2000, "hello world", "en").unwrap()]).unwrap();
        j.align(&LocalAlignModel::new("en", ""), &[]).unwrap();
        let out = j.deliver().unwrap();
        assert_eq!(out[0].timing(), "rough");
        assert_eq!(j.stage, Stage::Delivered);
    }

    #[test]
    fn persian_alignment_refuses_as_not_measured() {
        let mut j = WhisperXJob::new("talk-fa.mp3", 10_000, "fa").unwrap();
        j.load_audio().unwrap();
        j.vad_segment(vec![VadInterval::new(0, 5000).unwrap()]).unwrap();
        j.supply_segments(vec![Segment::new(0, 2000, "\u{633}\u{644}\u{627}\u{645} \u{62f}\u{646}\u{6cc}\u{627}", "fa").unwrap()]).unwrap();
        let model = LocalAlignModel::new("fa", "/models/jonatasgrosman-wav2vec2-large-xlsr-53-persian");
        let words = vec![vec![Word::timed("\u{633}\u{644}\u{627}\u{645}", 100, 900), Word::timed("\u{62f}\u{646}\u{6cc}\u{627}", 1000, 1800)]];
        assert_eq!(j.align(&model, &words).unwrap_err().mcp_kind(), "not_measured");
        assert_eq!(j.stage, Stage::Transcribed, "failed alignment keeps the previous stage");
    }

    #[test]
    fn deliver_before_align_is_refused() {
        let mut j = job();
        j.supply_segments(vec![Segment::new(0, 2000, "hello world", "en").unwrap()]).unwrap();
        assert_eq!(j.deliver().unwrap_err().mcp_kind(), "input");
    }
}
