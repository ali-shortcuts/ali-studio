//! The audio plan: what the rendered narration looks like once a real
//! Kokoro run produces it, and how it joins an Ali Studio video.
//!
//! Facts from the repo: every chunk is saved as a 24 kHz mono WAV
//! (`sf.write(f'{i}.wav', audio, 24000)`). Ali Studio's side: narration
//! is exactly one audio track, mixed under clip audio and loudness
//! normalised to -14 LUFS (Agent Y's one-audio-track mixing). This
//! module only produces the plan as data — it never executes ffmpeg
//! and never claims audio exists.

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use crate::rust_form::kokoro::{LOUDNESS_LUFS, SAMPLE_RATE_HZ};

/// The rendered-audio plan for one TTS job.
#[derive(Debug, Clone, PartialEq)]
pub struct AudioPlan {
    /// Output sample rate, always 24,000 Hz for Kokoro.
    pub sample_rate_hz: u32,
    /// Channels: 1 (mono).
    pub channels: u8,
    /// Per-chunk WAV files, in order (`0.wav`, `1.wav`, ...).
    pub chunk_files: Vec<String>,
    /// Concatenated narration file (chunks joined, no re-encode).
    pub narration_file: String,
    /// Loudness target for the mix, -14 LUFS.
    pub loudness_lufs: f32,
    /// Narration volume in the mix, 0.0..=1.0 (default 0.5, same as
    /// Agent Y's music-track default).
    pub volume: f32,
}

impl AudioPlan {
    /// Build the plan from a chunk count. `volume` defaults to 0.5
    /// when `None` is passed.
    pub fn new(chunk_count: usize, volume: Option<f32>) -> Result<AudioPlan> {
        if chunk_count == 0 {
            return Err(DriverError::Input("no chunks to render".to_string()));
        }
        let volume = volume.unwrap_or(0.5);
        if !(0.0..=1.0).contains(&volume) || !volume.is_finite() {
            return Err(DriverError::Input(format!(
                "volume {volume} out of range 0.0..=1.0"
            )));
        }
        Ok(AudioPlan {
            sample_rate_hz: SAMPLE_RATE_HZ,
            channels: 1,
            chunk_files: (0..chunk_count).map(|i| format!("{i}.wav")).collect(),
            narration_file: "narration.wav".to_string(),
            loudness_lufs: LOUDNESS_LUFS,
            volume,
        })
    }

    /// The exact ffmpeg command (as data, never executed) that joins
    /// the chunk WAVs and mixes the narration under a video's audio at
    /// the planned volume, then normalises to -14 LUFS. This matches
    /// Agent Y's one-audio-track mixing shape.
    pub fn mix_command(&self, video_in: &str, video_out: &str) -> String {
        let inputs = self
            .chunk_files
            .iter()
            .map(|f| format!("-i {f}"))
            .collect::<Vec<_>>()
            .join(" ");
        format!(
            "ffmpeg {inputs} -i {video_in} -filter_complex \"[0:a]concat=n={n}:v=0:a=1[nar]; \
             [nar]volume={vol}[narv]; [1:a][narv]amix=inputs=2:duration=longest, \
             loudnorm=I=-14:TP=-1.0:LRA=11[aout]\" -map 1:v -map \"[aout]\" -c:v copy {video_out}",
            n = self.chunk_files.len(),
            vol = self.volume,
            video_in = video_in,
            video_out = video_out,
        )
    }

    /// Verify a render from caller-supplied measurements only. A
    /// measured duration within ±150 ms of the estimate passes; an
    /// unmeasured render is `NotMeasured`, never guessed.
    pub fn verify(measured_ms: Option<u64>, estimated_ms: u64) -> Result<bool> {
        match measured_ms {
            None => Err(DriverError::NotMeasured(
                "no measured narration duration supplied".to_string(),
            )),
            Some(measured) => {
                let diff = measured.abs_diff(estimated_ms);
                Ok(diff <= 150)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_defaults() {
        let p = AudioPlan::new(3, None).unwrap();
        assert_eq!(p.sample_rate_hz, 24_000);
        assert_eq!(p.channels, 1);
        assert_eq!(p.chunk_files, vec!["0.wav", "1.wav", "2.wav"]);
        assert_eq!(p.narration_file, "narration.wav");
        assert_eq!(p.loudness_lufs, -14.0);
        assert_eq!(p.volume, 0.5);
    }

    #[test]
    fn zero_chunks_and_bad_volume_refused() {
        assert!(AudioPlan::new(0, None).is_err());
        assert!(AudioPlan::new(1, Some(1.5)).is_err());
        assert!(AudioPlan::new(1, Some(-0.1)).is_err());
    }

    #[test]
    fn mix_command_is_data_not_execution() {
        let p = AudioPlan::new(2, Some(0.5)).unwrap();
        let cmd = p.mix_command("clip.mp4", "out.mp4");
        assert!(cmd.contains("concat=n=2"));
        assert!(cmd.contains("amix"));
        assert!(cmd.contains("loudnorm=I=-14"));
        assert!(cmd.contains("volume=0.5"));
    }

    #[test]
    fn verify_needs_measurement() {
        assert!(AudioPlan::verify(Some(2000), 2000).unwrap());
        assert!(AudioPlan::verify(Some(2100), 2000).unwrap());
        assert!(!AudioPlan::verify(Some(2500), 2000).unwrap());
        assert!(matches!(
            AudioPlan::verify(None, 2000).unwrap_err(),
            DriverError::NotMeasured(_)
        ));
    }
}
