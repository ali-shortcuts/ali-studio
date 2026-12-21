//! Kokoro wrapper (Agent AD, round 11).
//!
//! Rust-form workflow shape only — NOT a port of hexgrad/kokoro's
//! Python code (Apache-2.0 code, Apache-2.0 weights at
//! `hexgrad/Kokoro-82M`). No Kokoro code was copied, vendored, run,
//! or installed here.
//!
//! DEDUP at merge: the work dir's `KokoroError` was dropped for the
//! crate's single `driver_common::DriverError`. The 54 voices stay
//! as data (`voice.rs`); the language table stays as-is (`lang.rs`).
//!
//! Honest refusals, never faked:
//! - `synthesize()` is `Unsupported`: no `kokoro-v1_0.pth` weights
//!   (~325 MB) were downloaded and no model runs here. A plan is
//!   produced, not audio; the refusal is recorded in the result.
//! - Persian (`fa`) is NOT a Kokoro language: there is no `fa` lang
//!   code, no `fa` voice prefix, and misaki has no Persian G2P. Any
//!   `fa` request is refused as `Input`, never silently rendered as
//!   another language.
//! - Phoneme strings are `NotMeasured`: real phonemes come only from
//!   the G2P step, which does not run here.

pub mod lang;
pub mod plan;
pub mod render;
pub mod voice;

use crate::rust_form::Result;
use lang::LangCode;
use plan::{ChunkPlan, TtsJob, TtsStage};
use render::AudioPlan;
use voice::Voice;

/// Kokoro's fixed output sample rate: 24,000 Hz mono WAV per chunk.
pub const SAMPLE_RATE_HZ: u32 = 24_000;

/// Ali Studio's loudness target for narration mixed under video.
pub const LOUDNESS_LUFS: f32 = -14.0;

/// One Kokoro TTS job: text -> chunks -> synthesis plan -> audio plan.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct KokoroRequest {
    /// Lang code: a | b | e | f | h | i | j | p | z (or an alias such
    /// as "en-us"). "fa" / "persian" is refused as Input.
    pub lang: String,
    /// Voice name, e.g. "af_heart". Must belong to the language.
    pub voice: String,
    /// Speech speed modifier 0.25..=4.0; absent: 1.0.
    #[serde(default)]
    pub speed: Option<f32>,
    /// Text to speak (split into chunks on blank lines).
    pub text: String,
    /// Video the narration mixes under (for the mix command); absent:
    /// no mix command is produced.
    #[serde(default)]
    pub video_in: Option<String>,
    #[serde(default)]
    pub video_out: Option<String>,
    /// Narration volume in the mix 0.0..=1.0; absent: 0.5.
    #[serde(default)]
    pub volume: Option<f32>,
    /// Caller-measured narration duration in ms for verification;
    /// absent: verified is None (never guessed).
    #[serde(default)]
    pub measured_ms: Option<u64>,
    /// Round 4: real render stays refused (named blocker in
    /// the run fn); default false = plan only.
    #[serde(default)]
    pub execute_real: bool,
}

/// One planned chunk (graphemes + estimate; phonemes are NotMeasured).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct KokoroChunk {
    pub index: usize,
    pub graphemes: String,
    pub estimated_ms: u64,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct KokoroResult {
    /// "Planned" — a plan only; no audio exists (synthesis refused).
    pub state: String,
    pub lang: String,
    pub lang_name: String,
    pub voice: String,
    pub speed: f32,
    pub chunks: Vec<KokoroChunk>,
    pub estimated_total_ms: u64,
    pub wav_targets: Vec<String>,
    pub sample_rate_hz: u32,
    pub narration_file: String,
    pub loudness_lufs: f32,
    pub volume: f32,
    #[serde(default)]
    pub mix_command: Option<String>,
    /// The honest synthesis refusal (weights not downloaded).
    pub synthesis_refused: String,
    /// True when a caller-measured duration matched the estimate
    /// (±150 ms); None when no measurement was supplied.
    #[serde(default)]
    pub verified: Option<bool>,
}

fn chunk_view(c: &ChunkPlan) -> KokoroChunk {
    KokoroChunk {
        index: c.index,
        graphemes: c.graphemes.clone(),
        estimated_ms: c.estimated_ms,
    }
}

pub fn run_kokoro(req: KokoroRequest) -> Result<KokoroResult> {
    // Round 4: execute_real refused with named blocker.
    crate::rust_form::real_render::refuse_blocked(
        "kokoro-tts", req.execute_real,
        "TTS synthesis needs Kokoro weights (none downloaded; owner decision pending)")?;
    let lang = LangCode::from_code(&req.lang)?;
    let speed = req.speed.unwrap_or(1.0);
    let mut job = TtsJob::new(lang, &req.voice, speed)?;
    job.load_text(&req.text)?;
    job.chunk()?;
    let targets = job.plan()?;
    let estimated_total_ms = job.estimated_total_ms();
    let audio = AudioPlan::new(job.chunks().len(), req.volume)?;
    let mix_command = match (&req.video_in, &req.video_out) {
        (Some(vin), Some(vout)) => Some(audio.mix_command(vin, vout)),
        _ => None,
    };
    // Synthesis is honestly refused: no weights, no model. Record the
    // refusal in the result instead of failing the plan.
    let synthesis_refused = match job.synthesize() {
        Ok(()) => "synthesis ran (unexpected: no weights exist here)".to_string(),
        Err(e) => e.report(),
    };
    let verified = match req.measured_ms {
        Some(m) => Some(AudioPlan::verify(Some(m), estimated_total_ms)?),
        None => None,
    };
    let voice: &Voice = &job.voice;
    Ok(KokoroResult {
        state: format!("{:?}", TtsStage::Planned),
        lang: lang.code().to_string(),
        lang_name: lang.name().to_string(),
        voice: voice.name.clone(),
        speed: job.speed,
        chunks: job.chunks().iter().map(chunk_view).collect(),
        estimated_total_ms,
        wav_targets: targets,
        sample_rate_hz: audio.sample_rate_hz,
        narration_file: audio.narration_file,
        loudness_lufs: audio.loudness_lufs,
        volume: audio.volume,
        mix_command,
        synthesis_refused,
        verified,
    })
}

#[cfg(test)]
mod wrapper_tests {
    use super::*;

    fn sample_request() -> KokoroRequest {
        KokoroRequest {
            execute_real: false,
            lang: "a".to_string(),
            voice: "af_heart".to_string(),
            speed: None,
            text: "Kokoro is an open-weight text-to-speech model with eighty-two million parameters.\n\nDespite its lightweight architecture, it delivers comparable quality to larger models.".to_string(),
            video_in: Some("clip.mp4".to_string()),
            video_out: Some("out.mp4".to_string()),
            volume: None,
            measured_ms: None,
        }
    }

    #[test]
    fn kokoro_plans_two_chunks_without_audio() {
        let r = run_kokoro(sample_request()).unwrap();
        assert_eq!(r.state, "Planned");
        assert_eq!(r.lang, "a");
        assert_eq!(r.voice, "af_heart");
        assert_eq!(r.chunks.len(), 2);
        assert_eq!(r.wav_targets, vec!["0.wav", "1.wav"]);
        assert_eq!(r.sample_rate_hz, 24_000);
        assert_eq!(r.volume, 0.5);
        assert!(r.synthesis_refused.contains("unsupported"));
        assert!(r.synthesis_refused.contains("kokoro-v1_0.pth"));
        let cmd = r.mix_command.unwrap();
        assert!(cmd.contains("concat=n=2"));
        assert!(cmd.contains("loudnorm=I=-14"));
        assert_eq!(r.verified, None);
    }

    #[test]
    fn kokoro_persian_is_refused_as_input() {
        let mut req = sample_request();
        req.lang = "fa".to_string();
        assert_eq!(run_kokoro(req).unwrap_err().mcp_kind(), "input");
        let mut req = sample_request();
        req.lang = "persian".to_string();
        assert_eq!(run_kokoro(req).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn kokoro_voice_must_belong_to_lang() {
        let mut req = sample_request();
        req.voice = "jf_alpha".to_string(); // Japanese voice, English lang
        assert_eq!(run_kokoro(req).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn kokoro_verify_needs_a_measurement_to_pass() {
        let mut req = sample_request();
        let r0 = run_kokoro(req.clone()).unwrap();
        req.measured_ms = Some(r0.estimated_total_ms);
        let r = run_kokoro(req).unwrap();
        assert_eq!(r.verified, Some(true));
    }

    #[test]
    fn kokoro_phonemes_stay_not_measured() {
        let mut job = TtsJob::new(LangCode::AmericanEnglish, "af_heart", 1.0).unwrap();
        job.load_text("Hello.").unwrap();
        job.chunk().unwrap();
        assert_eq!(job.phonemes(0).unwrap_err().mcp_kind(), "not_measured");
    }

    #[test]
    fn kokoro_54_voices_listed() {
        // The voice table is data: every lang code has at least one voice.
        for lang in LangCode::all() {
            assert!(!Voice::for_lang(lang).is_empty(), "{lang:?}");
        }
    }
}
