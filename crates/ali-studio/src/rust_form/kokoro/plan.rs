//! The Kokoro TTS job: text -> chunks -> synthesis plan -> audio plan.
//!
//! Mirrors `KPipeline.__call__(text, voice, speed, split_pattern)`:
//! text is split into chunks (default split on blank lines, `r'\n+'`),
//! each chunk yields `(graphemes, phonemes, audio)` in the real pipeline.
//! Here the audio step is a plan only: `synthesize()` refuses
//! `Unsupported` because no `kokoro-v1_0.pth` weights were downloaded
//! and no model runs in this environment.

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use crate::rust_form::kokoro::{LangCode, Voice};

/// Job stages. Forward-only; a failed step leaves the stage unchanged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TtsStage {
    Idle,
    TextLoaded,
    Chunked,
    Planned,
    Synthesized,
    Mixed,
    Delivered,
}

/// One text chunk, as the real pipeline yields one `Result` per chunk.
/// `phonemes` is `None` here: real phoneme strings come only from the
/// misaki/espeak-ng G2P step, which does not run in this environment.
/// Any code that needs phonemes must ask for them and receive
/// `NotMeasured`, never a guessed string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChunkPlan {
    /// Chunk index, 0-based.
    pub index: usize,
    /// The chunk's graphemes (original text).
    pub graphemes: String,
    /// Phonemes, if a real G2P run produced them. Always `None` here.
    pub phonemes: Option<String>,
    /// Estimated duration in ms from the README heuristic (1000 chars
    /// ≈ 1 minute of audio), divided by `speed`. An estimate, not a
    /// measurement — the real duration comes only from rendered audio.
    pub estimated_ms: u64,
}

/// A Kokoro text-to-speech job.
#[derive(Debug, Clone)]
pub struct TtsJob {
    pub lang: LangCode,
    pub voice: Voice,
    /// Speech speed modifier, as in `KPipeline.__call__(speed=...)`.
    /// A callable speed (per-chunk) is not supported in the form.
    pub speed: f32,
    pub stage: TtsStage,
    text: Option<String>,
    chunks: Vec<ChunkPlan>,
    /// Path of the rendered WAV, once `synthesize()` has actually run.
    /// Always `None` here — synthesis is refused.
    pub audio_path: Option<String>,
}

impl TtsJob {
    /// Create a job the way `KPipeline(lang_code=...)` + a voice name
    /// does. The voice must belong to the language.
    pub fn new(lang: LangCode, voice_name: &str, speed: f32) -> Result<TtsJob> {
        if !(0.25..=4.0).contains(&speed) || !speed.is_finite() {
            return Err(DriverError::Input(format!(
                "speed {speed} out of range; Kokoro speed is a positive modifier, use 0.25..=4.0"
            )));
        }
        let voice = Voice::parse(voice_name, lang)?;
        Ok(TtsJob {
            lang,
            voice,
            speed,
            stage: TtsStage::Idle,
            text: None,
            chunks: Vec::new(),
            audio_path: None,
        })
    }

    /// Load the text to speak. Empty / whitespace-only text is refused.
    pub fn load_text(&mut self, text: &str) -> Result<()> {
        if self.stage != TtsStage::Idle {
            return Err(DriverError::Input(format!(
                "load_text only from Idle, current stage is {:?}",
                self.stage
            )));
        }
        if text.trim().is_empty() {
            return Err(DriverError::Input("text to speak is empty".to_string()));
        }
        self.text = Some(text.to_string());
        self.stage = TtsStage::TextLoaded;
        Ok(())
    }

    /// Split the text into chunks on blank lines — the real default
    /// `split_pattern=r'\n+'`. Single newlines inside a paragraph do
    /// NOT split; a custom split pattern is not supported in the form.
    pub fn chunk(&mut self) -> Result<()> {
        if self.stage != TtsStage::TextLoaded {
            return Err(DriverError::Input(format!(
                "chunk only from TextLoaded, current stage is {:?}",
                self.stage
            )));
        }
        let text = self.text.clone().unwrap();
        let mut chunks = Vec::new();
        for para in split_paragraphs(&text) {
            let graphemes = para.to_string();
            let chars = graphemes.chars().count() as u64;
            // README: "1000 characters of input is about 1 minute of output".
            let estimated_ms = (chars * 60_000 / 1_000) as f64 / self.speed as f64;
            chunks.push(ChunkPlan {
                index: chunks.len(),
                graphemes,
                phonemes: None,
                estimated_ms: estimated_ms.round() as u64,
            });
        }
        if chunks.is_empty() {
            return Err(DriverError::Input("text produced no chunks".to_string()));
        }
        self.chunks = chunks;
        self.stage = TtsStage::Chunked;
        Ok(())
    }

    /// Build the synthesis plan (per-chunk WAV targets). This is the
    /// last step that can run without weights.
    pub fn plan(&mut self) -> Result<Vec<String>> {
        if self.stage != TtsStage::Chunked {
            return Err(DriverError::Input(format!(
                "plan only from Chunked, current stage is {:?}",
                self.stage
            )));
        }
        let targets: Vec<String> = (0..self.chunks.len())
            .map(|i| format!("{i}.wav"))
            .collect();
        self.stage = TtsStage::Planned;
        Ok(targets)
    }

    /// The synthesis step. ALWAYS refuses: it needs `kokoro-v1_0.pth`
    /// (82M weights, ~325 MB, Apache-2.0) plus torch + misaki + espeak-ng,
    /// none of which are installed here. No audio is produced, no
    /// weights are downloaded, and the stage does not advance.
    pub fn synthesize(&mut self) -> Result<()> {
        Err(DriverError::Unsupported(
            "Kokoro synthesis needs kokoro-v1_0.pth weights + torch + misaki + espeak-ng; \
             no weights were downloaded and no model runs here"
                .to_string(),
        ))
    }

    /// Phonemes for a chunk. Always `NotMeasured`: real phonemes come
    /// only from the G2P step, which does not run here.
    pub fn phonemes(&self, index: usize) -> Result<&str> {
        if index >= self.chunks.len() {
            return Err(DriverError::Input(format!(
                "chunk {index} out of range ({} chunks)",
                self.chunks.len()
            )));
        }
        Err(DriverError::NotMeasured(
            "phonemes come only from a real misaki/espeak-ng G2P run, which did not happen"
                .to_string(),
        ))
    }

    /// Total estimated duration across chunks (estimate, not measured).
    pub fn estimated_total_ms(&self) -> u64 {
        self.chunks.iter().map(|c| c.estimated_ms).sum()
    }

    pub fn chunks(&self) -> &[ChunkPlan] {
        &self.chunks
    }
}

/// Split on one or more blank lines, like `re.split(r'\n+', text)`
/// with empty pieces dropped.
fn split_paragraphs(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current: Vec<&str> = Vec::new();
    for line in text.lines() {
        if line.trim().is_empty() {
            if !current.is_empty() {
                out.push(current.join("\n"));
                current.clear();
            }
        } else {
            current.push(line);
        }
    }
    if !current.is_empty() {
        out.push(current.join("\n"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job() -> TtsJob {
        TtsJob::new(LangCode::AmericanEnglish, "af_heart", 1.0).unwrap()
    }

    #[test]
    fn full_plan_flow() {
        let mut j = job();
        j.load_text("Hello world.\n\nSecond paragraph here.").unwrap();
        j.chunk().unwrap();
        assert_eq!(j.chunks().len(), 2);
        assert_eq!(j.chunks()[0].graphemes, "Hello world.");
        assert_eq!(j.chunks()[0].phonemes, None);
        let targets = j.plan().unwrap();
        assert_eq!(targets, vec!["0.wav", "1.wav"]);
        assert_eq!(j.stage, TtsStage::Planned);
    }

    #[test]
    fn single_newline_does_not_split() {
        let mut j = job();
        j.load_text("line one\nline two").unwrap();
        j.chunk().unwrap();
        assert_eq!(j.chunks().len(), 1);
        assert_eq!(j.chunks()[0].graphemes, "line one\nline two");
    }

    #[test]
    fn synthesize_always_refused() {
        let mut j = job();
        j.load_text("Hello.").unwrap();
        j.chunk().unwrap();
        j.plan().unwrap();
        let err = j.synthesize().unwrap_err();
        assert!(matches!(err, DriverError::Unsupported(_)));
        assert_eq!(j.stage, TtsStage::Planned);
        assert!(j.audio_path.is_none());
    }

    #[test]
    fn phonemes_are_not_measured() {
        let mut j = job();
        j.load_text("Hello.").unwrap();
        j.chunk().unwrap();
        let err = j.phonemes(0).unwrap_err();
        assert!(matches!(err, DriverError::NotMeasured(_)));
        assert!(j.phonemes(9).is_err());
    }

    #[test]
    fn estimate_uses_readme_heuristic() {
        let mut j = job();
        let text = "x".repeat(1000);
        j.load_text(&text).unwrap();
        j.chunk().unwrap();
        // 1000 chars ≈ 60_000 ms at speed 1.
        assert_eq!(j.chunks()[0].estimated_ms, 60_000);
        assert_eq!(j.estimated_total_ms(), 60_000);
    }

    #[test]
    fn speed_scales_estimate() {
        let mut j = TtsJob::new(LangCode::AmericanEnglish, "af_heart", 2.0).unwrap();
        j.load_text(&"x".repeat(1000)).unwrap();
        j.chunk().unwrap();
        assert_eq!(j.chunks()[0].estimated_ms, 30_000);
    }

    #[test]
    fn empty_text_and_bad_speed_refused() {
        let mut j = job();
        assert!(j.load_text("   ").is_err());
        assert!(TtsJob::new(LangCode::AmericanEnglish, "af_heart", 0.0).is_err());
        assert!(TtsJob::new(LangCode::AmericanEnglish, "af_heart", 5.0).is_err());
    }

    #[test]
    fn stage_order_enforced() {
        let mut j = job();
        assert!(j.chunk().is_err());
        assert!(j.plan().is_err());
        j.load_text("Hello.").unwrap();
        assert!(j.load_text("Again.").is_err());
    }
}
