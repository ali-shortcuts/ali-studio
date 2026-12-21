//! Preprocess plan: everything that happens before the model runs.
//!
//! MuseTalk's own pipeline (from the README):
//! 1. video at 25 fps (frame interpolation / ffmpeg conversion if lower),
//!    audio resampled to 16 kHz mono for the whisper-tiny encoder;
//! 2. face detection + alignment, face region cropped to 256x256;
//! 3. `bbox_shift` — the mask's upper-bound shift, which controls mouth
//!    openness (positive = more open, negative = less open); the usable
//!    range is discovered per video by a first default run (e.g. [-9, 9]);
//! 4. audio features from the frozen whisper-tiny encoder.
//!
//! Nothing here runs a model or touches a face: detection, alignment and
//! audio encoding are all refused as `Unsupported` without weights/GPU.
//! This module only validates the inputs and records the plan (ffmpeg
//! commands as data, never executed).

use super::{AUDIO_SAMPLE_RATE_HZ, FACE_REGION_PX, TRAINING_FPS};
use crate::driver_common::DriverError;
use crate::rust_form::Result;

/// Which MuseTalk checkpoint the plan targets. v1.5 is recommended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelVersion {
    /// v1.0 — `models/musetalk/pytorch_model.bin`.
    V1,
    /// v1.5 — `models/musetalkV15/unet.pth` (recommended).
    V15,
}

impl ModelVersion {
    /// Weight file name the version expects (as data only — nothing is
    /// downloaded or checked for existence here).
    pub fn weight_file(&self) -> &'static str {
        match self {
            ModelVersion::V1 => "musetalk/pytorch_model.bin",
            ModelVersion::V15 => "musetalkV15/unet.pth",
        }
    }

    pub fn is_recommended(&self) -> bool {
        matches!(self, ModelVersion::V15)
    }
}

/// The mask shift that controls mouth openness.
///
/// The usable range is discovered per video (README example: [-9, 9] for
/// one subject). A shift outside the hard sanity bound is refused; a shift
/// outside the *discovered* range is refused too, because the README's own
/// advice is to re-run inside the discovered range.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BboxShift {
    pub value: i32,
    /// Discovered usable range for this video, if a default run found one.
    pub discovered_range: Option<(i32, i32)>,
}

impl BboxShift {
    /// Hard sanity bound: the model only ever shifts a 256 px face region
    /// by a few pixels; anything beyond ±20 px is a caller error.
    pub const HARD_MIN: i32 = -20;
    pub const HARD_MAX: i32 = 20;

    pub fn new(value: i32, discovered_range: Option<(i32, i32)>) -> Result<Self> {
        if value < Self::HARD_MIN || value > Self::HARD_MAX {
            return Err(DriverError::Input(format!(
                "bbox_shift {value} outside hard bound [{}..{}]",
                Self::HARD_MIN,
                Self::HARD_MAX
            )));
        }
        if let Some((lo, hi)) = discovered_range {
            if lo > hi {
                return Err(DriverError::Input(format!(
                    "discovered bbox_shift range [{lo}..{hi}] is inverted"
                )));
            }
            if value < lo || value > hi {
                return Err(DriverError::Input(format!(
                    "bbox_shift {value} outside discovered range [{lo}..{hi}]; \
                     re-run inside the discovered range"
                )));
            }
        }
        Ok(Self { value, discovered_range })
    }

    /// Positive = mouth more open, negative = mouth less open.
    pub fn opens_mouth_more(&self) -> bool {
        self.value > 0
    }
}

/// The preprocess plan for one lip-sync task (video + audio).
#[derive(Debug, Clone, PartialEq)]
pub struct PreprocessPlan {
    pub video_path: String,
    pub audio_path: String,
    /// Source video fps, as measured by the caller (ffprobe).
    pub source_fps: u32,
    /// Source audio sample rate in Hz, as measured by the caller.
    pub source_sample_rate_hz: u32,
    pub version: ModelVersion,
    pub bbox_shift: BboxShift,
    /// Face region the model inpaints, always 256x256.
    pub face_region_px: u32,
}

impl PreprocessPlan {
    pub fn new(
        video_path: &str,
        audio_path: &str,
        source_fps: u32,
        source_sample_rate_hz: u32,
        version: ModelVersion,
        bbox_shift: BboxShift,
    ) -> Result<Self> {
        if video_path.trim().is_empty() || audio_path.trim().is_empty() {
            return Err(DriverError::Input(
                "video_path and audio_path must both be non-empty".to_string(),
            ));
        }
        if source_fps == 0 || source_sample_rate_hz == 0 {
            return Err(DriverError::Input(
                "source fps and sample rate must be measured values, not zero".to_string(),
            ));
        }
        Ok(Self {
            video_path: video_path.to_string(),
            audio_path: audio_path.to_string(),
            source_fps,
            source_sample_rate_hz,
            version,
            bbox_shift,
            face_region_px: FACE_REGION_PX,
        })
    }

    /// True when the source video already runs at the training fps.
    pub fn needs_fps_conversion(&self) -> bool {
        self.source_fps != TRAINING_FPS
    }

    /// True when the source audio already is 16 kHz mono-ready.
    pub fn needs_audio_resample(&self) -> bool {
        self.source_sample_rate_hz != AUDIO_SAMPLE_RATE_HZ
    }

    /// ffmpeg commands for the conversion steps, as data only — never
    /// executed by this module. These map onto Ali Studio's existing
    /// FFmpeg engine (probe/inspect, cut, render).
    pub fn ffmpeg_plan(&self) -> Vec<String> {
        let mut cmds = Vec::new();
        if self.needs_fps_conversion() {
            cmds.push(format!(
                "ffmpeg -i {} -vf fps={} -c:a copy video_25fps.mp4",
                self.video_path, TRAINING_FPS
            ));
        }
        if self.needs_audio_resample() {
            cmds.push(format!(
                "ffmpeg -i {} -ar {} -ac 1 audio_16k.wav",
                self.audio_path, AUDIO_SAMPLE_RATE_HZ
            ));
        }
        cmds
    }

    /// Face detection / alignment / audio-feature encoding. Refused: no
    /// weights (musetalk, sd-vae, whisper-tiny, dwpose, face-parse) and
    /// no GPU in this VM. Nothing is downloaded.
    pub fn detect_and_encode(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "face detection, alignment and whisper audio encoding need the \
             MuseTalk weights (musetalkV15/unet.pth, sd-vae, whisper-tiny, \
             dwpose, face-parse) and a GPU; no weights are downloaded here"
                .to_string(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shift(v: i32) -> BboxShift {
        BboxShift::new(v, None).unwrap()
    }

    #[test]
    fn v15_is_recommended_and_names_its_weight() {
        assert!(ModelVersion::V15.is_recommended());
        assert_eq!(ModelVersion::V15.weight_file(), "musetalkV15/unet.pth");
        assert_eq!(ModelVersion::V1.weight_file(), "musetalk/pytorch_model.bin");
    }

    #[test]
    fn bbox_shift_outside_hard_bound_refused() {
        assert!(matches!(
            BboxShift::new(21, None),
            Err(DriverError::Input(_))
        ));
        assert!(matches!(
            BboxShift::new(-21, None),
            Err(DriverError::Input(_))
        ));
    }

    #[test]
    fn bbox_shift_outside_discovered_range_refused() {
        // README example range for one subject: [-9, 9].
        assert!(matches!(
            BboxShift::new(-7, Some((-9, 9))),
            Ok(_)
        ));
        assert!(matches!(
            BboxShift::new(10, Some((-9, 9))),
            Err(DriverError::Input(_))
        ));
    }

    #[test]
    fn inverted_discovered_range_refused() {
        assert!(matches!(
            BboxShift::new(0, Some((9, -9))),
            Err(DriverError::Input(_))
        ));
    }

    #[test]
    fn positive_shift_opens_mouth_more() {
        assert!(shift(5).opens_mouth_more());
        assert!(!shift(-7).opens_mouth_more());
    }

    #[test]
    fn plan_detects_needed_conversions() {
        let p = PreprocessPlan::new("v.mp4", "a.wav", 30, 48_000, ModelVersion::V15, shift(0))
            .unwrap();
        assert!(p.needs_fps_conversion());
        assert!(p.needs_audio_resample());
        assert_eq!(p.ffmpeg_plan().len(), 2);
        assert_eq!(p.face_region_px, 256);
    }

    #[test]
    fn plan_at_training_rate_needs_no_conversion() {
        let p = PreprocessPlan::new("v.mp4", "a.wav", 25, 16_000, ModelVersion::V15, shift(0))
            .unwrap();
        assert!(!p.needs_fps_conversion());
        assert!(!p.needs_audio_resample());
        assert!(p.ffmpeg_plan().is_empty());
    }

    #[test]
    fn empty_paths_and_zero_rates_refused() {
        assert!(matches!(
            PreprocessPlan::new("", "a.wav", 25, 16_000, ModelVersion::V15, shift(0)),
            Err(DriverError::Input(_))
        ));
        assert!(matches!(
            PreprocessPlan::new("v.mp4", "a.wav", 0, 16_000, ModelVersion::V15, shift(0)),
            Err(DriverError::Input(_))
        ));
    }

    #[test]
    fn detect_and_encode_is_unsupported_without_weights() {
        let p = PreprocessPlan::new("v.mp4", "a.wav", 25, 16_000, ModelVersion::V15, shift(0))
            .unwrap();
        assert!(matches!(
            p.detect_and_encode(),
            Err(DriverError::Unsupported(_))
        ));
    }
}
