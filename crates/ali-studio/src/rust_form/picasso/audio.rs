//! Fairlight page as data.
//!
//! Picasso Suite's Fairlight page: per-track EQ and compressor, meters,
//! loudness (BS.1770), recording from the microphone, voice-over, Bounce
//! Mix to Track and Bounce Selected Tracks, and audio scrubbing.
//!
//! A mix here is a validated plan. Real EQ/compression/mixing is refused:
//! Ali Studio's audio path is loudness normalisation + one-track mixing
//! (Agent Y), not a per-track Fairlight mixer. Loudness is only ever
//! reported from caller-supplied measurements.

use crate::driver_common::DriverError;
use crate::rust_form::Result;

/// One EQ band on a track.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EqBand {
    pub freq_hz: f32,
    pub gain_db: f32,
    pub q: f32,
}

impl EqBand {
    pub fn new(freq_hz: f32, gain_db: f32, q: f32) -> Result<Self> {
        if !freq_hz.is_finite() || freq_hz < 20.0 || freq_hz > 20_000.0 {
            return Err(DriverError::Input(format!(
                "EQ frequency {freq_hz} Hz outside 20..20000"
            )));
        }
        if !gain_db.is_finite() || gain_db < -24.0 || gain_db > 24.0 {
            return Err(DriverError::Input(format!(
                "EQ gain {gain_db} dB outside [-24, 24]"
            )));
        }
        if !q.is_finite() || q <= 0.0 || q > 20.0 {
            return Err(DriverError::Input(format!("EQ Q {q} outside (0, 20]")));
        }
        Ok(EqBand {
            freq_hz,
            gain_db,
            q,
        })
    }
}

/// Dynamics compressor settings for one track.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Compressor {
    pub threshold_db: f32,
    pub ratio: f32,
    pub attack_ms: f32,
    pub release_ms: f32,
}

impl Compressor {
    pub fn new(threshold_db: f32, ratio: f32, attack_ms: f32, release_ms: f32) -> Result<Self> {
        if !threshold_db.is_finite() || threshold_db < -60.0 || threshold_db > 0.0 {
            return Err(DriverError::Input(
                "compressor threshold outside [-60, 0] dB".to_string(),
            ));
        }
        if !ratio.is_finite() || ratio < 1.0 || ratio > 20.0 {
            return Err(DriverError::Input(
                "compressor ratio outside [1, 20]".to_string(),
            ));
        }
        if attack_ms < 0.0 || release_ms < 0.0 {
            return Err(DriverError::Input(
                "compressor attack/release must be >= 0 ms".to_string(),
            ));
        }
        Ok(Compressor {
            threshold_db,
            ratio,
            attack_ms,
            release_ms,
        })
    }
}

/// One Fairlight track: volume, EQ bands, optional compressor.
#[derive(Debug, Clone, PartialEq)]
pub struct AudioTrack {
    pub name: String,
    pub volume_db: f32,
    pub eq: Vec<EqBand>,
    pub compressor: Option<Compressor>,
}

impl AudioTrack {
    pub fn new(name: &str) -> Self {
        AudioTrack {
            name: name.to_string(),
            volume_db: 0.0,
            eq: Vec::new(),
            compressor: None,
        }
    }

    pub fn set_volume(&mut self, db: f32) -> Result<()> {
        if !db.is_finite() || db < -60.0 || db > 12.0 {
            return Err(DriverError::Input(format!(
                "track volume {db} dB outside [-60, 12]"
            )));
        }
        self.volume_db = db;
        Ok(())
    }
}

/// A whole Fairlight mix. Ali Studio's loudness default is -14 LUFS;
/// Picasso Suite measures BS.1770 loudness — the target is recorded here
/// as data and must be measured by the caller, never invented.
#[derive(Debug, Clone, PartialEq)]
pub struct Mix {
    pub tracks: Vec<AudioTrack>,
    pub loudness_target_lufs: f32,
}

impl Mix {
    pub fn new() -> Self {
        Mix {
            tracks: Vec::new(),
            loudness_target_lufs: -14.0,
        }
    }

    pub fn add_track(&mut self, track: AudioTrack) -> Result<()> {
        if self.tracks.iter().any(|t| t.name == track.name) {
            return Err(DriverError::Input(format!(
                "audio track {} already exists",
                track.name
            )));
        }
        self.tracks.push(track);
        Ok(())
    }

    /// Bounce Mix to Track: a plan describing the bounce. The bounce itself
    /// is refused — Ali Studio mixes at most one extra audio track and has
    /// no per-track EQ/compressor engine.
    pub fn bounce_plan(&self) -> Result<String> {
        if self.tracks.is_empty() {
            return Err(DriverError::Input(
                "bounce needs at least one audio track".to_string(),
            ));
        }
        let mut out = format!(
            "bounce mix: {} track(s), target {:.1} LUFS\n",
            self.tracks.len(),
            self.loudness_target_lufs
        );
        for t in &self.tracks {
            out.push_str(&format!(
                "- {} volume {:.1} dB, {} EQ band(s), compressor {}\n",
                t.name,
                t.volume_db,
                t.eq.len(),
                if t.compressor.is_some() { "on" } else { "off" }
            ));
        }
        Ok(out)
    }

    /// Real per-track mixing with EQ/compression. Refused.
    pub fn render_mix(&self) -> Result<()> {
        Err(DriverError::Unsupported("Fairlight mix render: no per-track EQ/compressor engine in Ali Studio (only one-track mix + loudnorm)".to_string(),
        ))
    }

    /// BS.1770 loudness, only from a caller-supplied measurement.
    pub fn loudness(&self, measured_lufs: Option<f32>) -> Result<f32> {
        match measured_lufs {
            Some(v) => Ok(v),
            None => Err(DriverError::NotMeasured(
                "loudness needs a measured value (ebur128); nothing measured".to_string(),
            )),
        }
    }

    /// Microphone recording / voice-over. Refused: no audio input here.
    pub fn record_voiceover(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "voice-over recording: no audio input device in this environment".to_string(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::driver_common::DriverError;

    #[test]
    fn eq_band_validates_ranges() {
        assert!(EqBand::new(1000.0, 3.0, 1.0).is_ok());
        assert!(EqBand::new(10.0, 0.0, 1.0).is_err());
        assert!(EqBand::new(1000.0, 30.0, 1.0).is_err());
        assert!(EqBand::new(1000.0, 0.0, 0.0).is_err());
    }

    #[test]
    fn compressor_validates_ranges() {
        assert!(Compressor::new(-18.0, 4.0, 10.0, 100.0).is_ok());
        assert!(Compressor::new(5.0, 4.0, 10.0, 100.0).is_err());
        assert!(Compressor::new(-18.0, 0.5, 10.0, 100.0).is_err());
        assert!(Compressor::new(-18.0, 4.0, -1.0, 100.0).is_err());
    }

    #[test]
    fn track_volume_range() {
        let mut t = AudioTrack::new("A1");
        assert!(t.set_volume(-60.0).is_ok());
        assert!(t.set_volume(13.0).is_err());
    }

    #[test]
    fn bounce_plan_and_refusals() {
        let mut mix = Mix::new();
        assert!(mix.bounce_plan().is_err());
        let mut t = AudioTrack::new("A1");
        t.eq.push(EqBand::new(200.0, -2.0, 0.7).unwrap());
        t.compressor = Some(Compressor::new(-18.0, 3.0, 5.0, 120.0).unwrap());
        mix.add_track(t).unwrap();
        assert!(mix.add_track(AudioTrack::new("A1")).is_err());
        let plan = mix.bounce_plan().unwrap();
        assert!(plan.contains("1 track(s)"));
        assert!(plan.contains("compressor on"));
        assert!(matches!(mix.render_mix(), Err(DriverError::Unsupported(_))));
        assert!(matches!(
            mix.record_voiceover(),
            Err(DriverError::Unsupported(_))
        ));
    }

    #[test]
    fn loudness_only_from_measurement() {
        let mix = Mix::new();
        assert!(matches!(
            mix.loudness(None),
            Err(DriverError::NotMeasured(_))
        ));
        assert_eq!(mix.loudness(Some(-14.2)).unwrap(), -14.2);
    }
}
