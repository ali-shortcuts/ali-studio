//! DEDUP at merge: local error dropped for `DriverError`.
//! Fairlight page shape: an audio mix plan as data.
//! One audio track mixes for real in Ali Studio today (to -14 LUFS);
//! everything beyond that is refused, never faked.

use crate::driver_common::DriverError;
use crate::rust_form::Result;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AudioRole {
    Dialogue,
    Music,
    Effects,
    Other(String),
}

impl AudioRole {
    pub fn as_str(&self) -> &str {
        match self {
            AudioRole::Dialogue => "dialogue",
            AudioRole::Music => "music",
            AudioRole::Effects => "effects",
            AudioRole::Other(name) => name.as_str(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct AudioTrackPlan {
    pub label: String,
    pub role: AudioRole,
    pub fade_in_ms: u64,
    pub fade_out_ms: u64,
    /// EQ bands as `(frequency_hz, gain_db)` data; no EQ engine claimed.
    pub eq_bands: Vec<(f32, f32)>,
    /// Dynamics processor name as data, e.g. "compressor".
    pub dynamics: Option<String>,
}

impl AudioTrackPlan {
    pub fn new(label: impl Into<String>, role: AudioRole) -> Self {
        Self {
            label: label.into(),
            role,
            fade_in_ms: 0,
            fade_out_ms: 0,
            eq_bands: Vec::new(),
            dynamics: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct FairlightMix {
    pub roles: Vec<AudioRole>,
    pub tracks: Vec<AudioTrackPlan>,
    pub loudness_target_lufs: f32,
}

impl Default for FairlightMix {
    /// The default single-track -14 LUFS plan matching Ali Studio today.
    fn default() -> Self {
        Self {
            roles: vec![AudioRole::Dialogue],
            tracks: vec![AudioTrackPlan::new("A1", AudioRole::Dialogue)],
            loudness_target_lufs: -14.0,
        }
    }
}

impl FairlightMix {
    pub fn validate(&self) -> Result<Vec<String>> {
        let mut warnings = Vec::new();
        if !self.loudness_target_lufs.is_finite() {
            return Err(DriverError::Input("loudness target is not finite".to_string()));
        }
        if (self.loudness_target_lufs - (-14.0)).abs() > f32::EPSILON {
            warnings.push(format!(
                "loudness target {} LUFS differs from Ali Studio's -14 LUFS target (warning only)",
                self.loudness_target_lufs
            ));
        }
        if self.tracks.len() > 1 {
            return Err(DriverError::Unsupported(format!(
                "multi-track mix ({} tracks) is unsupported: Ali Studio mixes one audio track today",
                self.tracks.len()
            )));
        }
        for track in &self.tracks {
            if track.label.trim().is_empty() {
                return Err(DriverError::Input("audio track label is empty".to_string()));
            }
            for (freq, gain) in &track.eq_bands {
                if !freq.is_finite() || *freq <= 0.0 || !gain.is_finite() {
                    return Err(DriverError::Input(format!(
                        "track '{}': EQ band ({freq} Hz, {gain} dB) is invalid",
                        track.label
                    )));
                }
            }
        }
        Ok(warnings)
    }

    pub fn dolby_atmos(&self) -> Result<()> {
        Err(DriverError::Unsupported("Dolby Atmos mixing is Studio-only and unsupported".to_string()))
    }
    pub fn voice_isolation(&self) -> Result<()> {
        Err(DriverError::Unsupported("Voice Isolation is a Studio Neural Engine feature and unsupported".to_string()))
    }
    pub fn adr(&self) -> Result<()> {
        Err(DriverError::Unsupported("ADR recording is unsupported: no audio capture exists in Ali Studio".to_string()))
    }
    pub fn foley(&self) -> Result<()> {
        Err(DriverError::Unsupported("Foley recording is unsupported: no audio capture exists in Ali Studio".to_string()))
    }
    pub fn plugin(&self, name: &str) -> Result<()> {
        Err(DriverError::Unsupported(format!(
            "audio plugin '{name}' (VST3/AAX) is unsupported: plugins are never loaded"
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_mix_is_single_track_minus_14() {
        let mix = FairlightMix::default();
        assert_eq!(mix.tracks.len(), 1);
        assert_eq!(mix.loudness_target_lufs, -14.0);
        assert!(mix.validate().unwrap().is_empty());
    }

    #[test]
    fn multi_track_mix_is_unsupported() {
        let mut mix = FairlightMix::default();
        mix.tracks.push(AudioTrackPlan::new("A2", AudioRole::Music));
        assert_eq!(mix.validate().unwrap_err().mcp_kind(), "unsupported");
    }

    #[test]
    fn off_target_loudness_warns() {
        let mut mix = FairlightMix::default();
        mix.loudness_target_lufs = -16.0;
        assert_eq!(mix.validate().unwrap().len(), 1);
    }

    #[test]
    fn studio_audio_features_are_unsupported() {
        let mix = FairlightMix::default();
        for result in [
            mix.dolby_atmos(),
            mix.voice_isolation(),
            mix.adr(),
            mix.foley(),
            mix.plugin("SomeVST"),
        ] {
            assert_eq!(result.unwrap_err().mcp_kind(), "unsupported");
        }
    }
}
