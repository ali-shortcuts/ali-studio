//! Per-source filters — video and audio.
//!
//! OBS ships filters such as chroma key, colour correction, image mask,
//! crop/pad, noise suppression, noise gate, gain, compressor and limiter,
//! plus VST plugin support. This module models the *parameters* of the
//! filters as validated data. Applying a filter to real pixels/audio is a
//! render-time job: video filters that Ali Studio can already express
//! (crop, colour correction via ffmpeg eq, chroma key via ffmpeg
//! chromakey) map onto the FFmpeg engine; the rest are refused as
//! `Unsupported` at plan time, never silently dropped.



use crate::driver_common::DriverError;
use crate::rust_form::Result;

/// A video filter attached to a source.
#[derive(Debug, Clone, PartialEq)]
pub enum VideoFilter {
    /// Green/blue-screen removal. `similarity` 0.0..=1.0, `smoothness` 0.0..=1.0.
    ChromaKey {
        key_color: String,
        similarity: f64,
        smoothness: f64,
    },
    /// Lift/gamma/gain style correction, expressed as ffmpeg `eq` values.
    ColorCorrection {
        brightness: f64,
        contrast: f64,
        saturation: f64,
        gamma: f64,
    },
    /// Mask the source with an image's alpha channel.
    ImageMask { path: String },
    /// Crop pixels from each edge, then optionally pad.
    CropPad {
        left: u32,
        top: u32,
        right: u32,
        bottom: u32,
    },
    /// Scroll the source (looping pan). Speed in px/s.
    Scroll { speed_x: f64, speed_y: f64 },
    /// Sharpen amount 0.0..=1.0.
    Sharpen { amount: f64 },
    /// Colour lookup table file.
    Lut { path: String },
}

impl VideoFilter {
    pub fn validate(&self) -> Result<()> {
        match self {
            VideoFilter::ChromaKey {
                similarity,
                smoothness,
                ..
            } => {
                if !(0.0..=1.0).contains(similarity) || !(0.0..=1.0).contains(smoothness) {
                    return Err(DriverError::Input(("chroma key similarity/smoothness must be 0.0..=1.0").into()));
                }
            }
            VideoFilter::Sharpen { amount } => {
                if !(0.0..=1.0).contains(amount) {
                    return Err(DriverError::Input(("sharpen amount must be 0.0..=1.0").into()));
                }
            }
            VideoFilter::ColorCorrection {
                brightness,
                contrast,
                saturation,
                gamma,
            } => {
                for (name, v) in [
                    ("brightness", *brightness),
                    ("contrast", *contrast),
                    ("saturation", *saturation),
                    ("gamma", *gamma),
                ] {
                    if !v.is_finite() || v < -1.0 || v > 3.0 {
                        return Err(DriverError::Input((format!("color correction {name} out of range")).into()));
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// True when Ali Studio's FFmpeg engine can already apply this filter.
    pub fn expressible_in_ffmpeg(&self) -> bool {
        matches!(
            self,
            VideoFilter::ChromaKey { .. }
                | VideoFilter::ColorCorrection { .. }
                | VideoFilter::CropPad { .. }
                | VideoFilter::Sharpen { .. }
        )
    }

    /// The ffmpeg filter string for expressible filters, `None` otherwise.
    pub fn ffmpeg_filter(&self) -> Option<String> {
        match self {
            VideoFilter::ChromaKey {
                key_color,
                similarity,
                smoothness,
            } => Some(format!(
                "chromakey={key_color}:{similarity:.3}:{smoothness:.3}"
            )),
            VideoFilter::ColorCorrection {
                brightness,
                contrast,
                saturation,
                gamma,
            } => Some(format!(
                "eq=brightness={brightness:.3}:contrast={contrast:.3}:saturation={saturation:.3}:gamma={gamma:.3}"
            )),
            VideoFilter::CropPad {
                left,
                top,
                right,
                bottom,
            } => Some(format!("crop=in_w-{left}-{right}:in_h-{top}-{bottom}:{left}:{top}")),
            VideoFilter::Sharpen { amount } => Some(format!("unsharp=5:5:{amount:.3}")),
            _ => None,
        }
    }
}

/// An audio filter attached to a source (the OBS audio mixer).
#[derive(Debug, Clone, PartialEq)]
pub enum AudioFilter {
    /// RNNoise-style suppression, strength 0.0..=1.0.
    NoiseSuppression { strength: f64 },
    /// Gate: below `threshold_db` the signal is cut.
    NoiseGate {
        threshold_db: f64,
        attack_ms: u32,
        release_ms: u32,
    },
    /// Simple gain in dB, -60.0..=30.0.
    Gain { db: f64 },
    /// Compressor: threshold, ratio, attack, release.
    Compressor {
        threshold_db: f64,
        ratio: f64,
        attack_ms: u32,
        release_ms: u32,
    },
    /// Brick-wall limiter, ceiling in dBFS (negative).
    Limiter { ceiling_db: f64 },
    /// VST plugin — refused: no plugin host here.
    Vst { plugin: String },
}

impl AudioFilter {
    pub fn validate(&self) -> Result<()> {
        match self {
            AudioFilter::NoiseSuppression { strength } => {
                if !(0.0..=1.0).contains(strength) {
                    return Err(DriverError::Input(("noise suppression strength must be 0.0..=1.0").into()));
                }
            }
            AudioFilter::Gain { db } => {
                if !(-60.0..=30.0).contains(db) {
                    return Err(DriverError::Input(("gain must be -60.0..=30.0 dB").into()));
                }
            }
            AudioFilter::NoiseGate {
                threshold_db, ..
            } => {
                if !(-60.0..=0.0).contains(threshold_db) {
                    return Err(DriverError::Input(("threshold must be -60.0..=0.0 dB").into()));
                }
            }
            AudioFilter::Compressor {
                threshold_db,
                ratio,
                ..
            } => {
                if !(-60.0..=0.0).contains(threshold_db) {
                    return Err(DriverError::Input(("threshold must be -60.0..=0.0 dB").into()));
                }
                if !(*ratio >= 1.0 && *ratio <= 20.0) {
                    return Err(DriverError::Input(("compressor ratio must be 1.0..=20.0").into()));
                }
            }
            AudioFilter::Limiter { ceiling_db } => {
                if !(-20.0..=0.0).contains(ceiling_db) {
                    return Err(DriverError::Input(("limiter ceiling must be -20.0..=0.0 dB").into()));
                }
            }
            AudioFilter::Vst { .. } => {}
        }
        Ok(())
    }

    /// True when Ali Studio's FFmpeg/loudness tooling can express it.
    pub fn expressible_in_ffmpeg(&self) -> bool {
        matches!(
            self,
            AudioFilter::Gain { .. }
                | AudioFilter::Compressor { .. }
                | AudioFilter::Limiter { .. }
        )
    }

    pub fn ffmpeg_filter(&self) -> Option<String> {
        match self {
            AudioFilter::Gain { db } => Some(format!("volume={db:.1}dB")),
            AudioFilter::Compressor {
                threshold_db,
                ratio,
                attack_ms,
                release_ms,
            } => Some(format!(
                "acompressor=threshold={threshold_db:.1}dB:ratio={ratio:.1}:attack={attack_ms}:release={release_ms}"
            )),
            AudioFilter::Limiter { ceiling_db } => {
                Some(format!("alimiter=limit={:.3}", 10f64.powf(ceiling_db / 20.0)))
            }
            _ => None,
        }
    }
}

/// A filter chain for one source, validated in order.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FilterChain {
    pub video: Vec<VideoFilter>,
    pub audio: Vec<AudioFilter>,
}

impl FilterChain {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add_video(&mut self, f: VideoFilter) -> Result<()> {
        f.validate()?;
        self.video.push(f);
        Ok(())
    }

    pub fn add_audio(&mut self, f: AudioFilter) -> Result<()> {
        f.validate()?;
        self.audio.push(f);
        Ok(())
    }

    /// Filters that cannot be expressed by the FFmpeg engine, as names.
    /// VST is always in this list.
    pub fn unexpressible(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .video
            .iter()
            .filter(|f| !f.expressible_in_ffmpeg())
            .map(|f| format!("video:{:?}", std::mem::discriminant(f)))
            .collect();
        out.extend(
            self.audio
                .iter()
                .filter(|f| !f.expressible_in_ffmpeg())
                .map(|f| format!("audio:{:?}", std::mem::discriminant(f))),
        );
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chroma_key_maps_to_ffmpeg() {
        let f = VideoFilter::ChromaKey {
            key_color: "0x00FF00".into(),
            similarity: 0.4,
            smoothness: 0.1,
        };
        assert!(f.validate().is_ok());
        assert!(f.expressible_in_ffmpeg());
        assert!(f.ffmpeg_filter().unwrap().starts_with("chromakey="));
        assert!(VideoFilter::ChromaKey {
            key_color: "0x00FF00".into(),
            similarity: 1.5,
            smoothness: 0.1,
        }
        .validate()
        .is_err());
    }

    #[test]
    fn scroll_and_lut_are_not_expressible() {
        let f = VideoFilter::Scroll {
            speed_x: 10.0,
            speed_y: 0.0,
        };
        assert!(!f.expressible_in_ffmpeg());
        assert!(f.ffmpeg_filter().is_none());
        let l = VideoFilter::Lut {
            path: "x.cube".into(),
        };
        assert!(!l.expressible_in_ffmpeg());
    }

    #[test]
    fn audio_filters_map_and_validate() {
        let g = AudioFilter::Gain { db: -6.0 };
        assert_eq!(g.ffmpeg_filter().unwrap(), "volume=-6.0dB");
        let v = AudioFilter::Vst {
            plugin: "reverb.dll".into(),
        };
        assert!(!v.expressible_in_ffmpeg());
        assert!(AudioFilter::Gain { db: 40.0 }.validate().is_err());
        assert!(AudioFilter::Compressor {
            threshold_db: -18.0,
            ratio: 4.0,
            attack_ms: 5,
            release_ms: 100,
        }
        .validate()
        .is_ok());
    }

    #[test]
    fn chain_reports_unexpressible() {
        let mut chain = FilterChain::new();
        chain.add_video(VideoFilter::CropPad {
            left: 10,
            top: 0,
            right: 10,
            bottom: 0,
        }).unwrap();
        chain.add_audio(AudioFilter::NoiseSuppression { strength: 0.5 }).unwrap();
        chain.add_audio(AudioFilter::Vst {
            plugin: "x".into(),
        }).unwrap();
        assert_eq!(chain.unexpressible().len(), 2);
    }
}
