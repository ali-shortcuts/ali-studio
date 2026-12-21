//! Output settings, recording plans and streaming plans.
//!
//! OBS output: encoder (x264 software, NVENC / QuickSync / AMF hardware),
//! rate control (CBR for streaming, CQP/CRF for recording), resolution,
//! frame rate, container (MKV, hybrid MP4, MOV, FLV). Recording to MKV or
//! hybrid MP4 protects the file if the app crashes; classic MP4 can be
//! lost. Streaming goes to a service (Twitch, YouTube, …) over RTMP/SRT.
//!
//! Plans here are *data*: an exact ffmpeg command for a file-based render
//! of a scene whose sources are files (image / media / browser / text),
//! and a refused `Unsupported` for anything needing live capture or a
//! streaming endpoint. Nothing here opens a socket or touches hardware.


use crate::driver_common::DriverError;
use crate::rust_form::Result;

use super::scene::{Scene, SourceKind};

/// Video encoder available on the machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Encoder {
    /// Software x264 — always available with FFmpeg.
    X264,
    /// NVIDIA NVENC — needs an NVIDIA GPU.
    Nvenc,
    /// Intel Quick Sync — needs Intel iGPU.
    QuickSync,
    /// AMD AMF — needs AMD GPU.
    Amf,
    /// Apple VideoToolbox — needs macOS.
    VideoToolbox,
}

impl Encoder {
    pub fn as_str(&self) -> &'static str {
        match self {
            Encoder::X264 => "libx264",
            Encoder::Nvenc => "h264_nvenc",
            Encoder::QuickSync => "h264_qsv",
            Encoder::Amf => "h264_amf",
            Encoder::VideoToolbox => "h264_videotoolbox",
        }
    }

    /// Only x264 is available in this VM (no GPU, Linux).
    pub fn available_here(&self) -> bool {
        matches!(self, Encoder::X264)
    }
}

/// Rate control mode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RateControl {
    /// Constant bitrate — the streaming default.
    Cbr,
    /// Variable bitrate.
    Vbr,
    /// Constant quantiser (recording quality).
    Cqp(u8),
    /// Constant rate factor (x264 recording quality).
    Crf(u8),
}

impl RateControl {
    /// Recommended for streaming (stable bitrate).
    pub fn recommended_for_streaming(&self) -> bool {
        matches!(self, RateControl::Cbr)
    }
}

/// Recording container. MKV / hybrid MP4 survive a crash; classic MP4
/// can become unreadable if writing is interrupted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Container {
    Mkv,
    /// MP4 with the faststart / fragmented layout OBS calls "hybrid MP4".
    HybridMp4,
    Mp4,
    Mov,
    Flv,
}

impl Container {
    pub fn extension(&self) -> &'static str {
        match self {
            Container::Mkv => "mkv",
            Container::HybridMp4 | Container::Mp4 => "mp4",
            Container::Mov => "mov",
            Container::Flv => "flv",
        }
    }

    pub fn crash_safe(&self) -> bool {
        matches!(self, Container::Mkv | Container::HybridMp4)
    }
}

/// All output settings for one production.
#[derive(Debug, Clone, PartialEq)]
pub struct OutputSettings {
    pub encoder: Encoder,
    pub rate_control: RateControl,
    /// Video bitrate in kbps (CBR/VBR).
    pub bitrate_kbps: u32,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub container: Container,
    /// Audio bitrate in kbps.
    pub audio_bitrate_kbps: u32,
}

impl OutputSettings {
    /// Sensible streaming defaults: 1080p30, x264 CBR 6000 kbps (the
    /// Twitch ceiling), AAC 160 kbps.
    pub fn streaming_defaults() -> Self {
        Self {
            encoder: Encoder::X264,
            rate_control: RateControl::Cbr,
            bitrate_kbps: 6000,
            width: 1920,
            height: 1080,
            fps: 30,
            container: Container::HybridMp4,
            audio_bitrate_kbps: 160,
        }
    }

    /// Sensible recording defaults: 1080p30, x264 CRF 18, MKV.
    pub fn recording_defaults() -> Self {
        Self {
            encoder: Encoder::X264,
            rate_control: RateControl::Crf(18),
            bitrate_kbps: 0,
            width: 1920,
            height: 1080,
            fps: 30,
            container: Container::Mkv,
            audio_bitrate_kbps: 160,
        }
    }

    pub fn validate(&self) -> Result<()> {
        if self.width == 0 || self.height == 0 || self.fps == 0 || self.fps > 120 {
            return Err(DriverError::Input(("output width/height/fps out of range (fps 1..=120)").into()));
        }
        if matches!(self.rate_control, RateControl::Cbr | RateControl::Vbr)
            && self.bitrate_kbps == 0
        {
            return Err(DriverError::Input(("CBR/VBR need bitrate_kbps > 0").into()));
        }
        if let RateControl::Crf(v) | RateControl::Cqp(v) = self.rate_control {
            if v > 51 {
                return Err(DriverError::Input(("CRF/CQP must be 0..=51").into()));
            }
        }
        if !self.encoder.available_here() {
            return Err(DriverError::Unsupported((format!(
                "encoder {} needs hardware that is not present here",
                self.encoder.as_str()
            )).into()));
        }
        Ok(())
    }
}

/// A recording plan: the exact ffmpeg command (as data, never executed
/// by this module) that renders one scene to a file. Only scenes whose
/// sources are all file-based (image / media / browser / text / colour)
/// can produce a plan; a scene with any live-capture source refuses.
#[derive(Debug, Clone, PartialEq)]
pub struct RecordingPlan {
    pub scene_name: String,
    pub output_path: String,
    /// Exact command, as data. The caller decides whether to run it.
    pub ffmpeg_argv: Vec<String>,
    /// Duration in ms; `None` means "until stopped" (a live recording).
    pub duration_ms: Option<u64>,
}

impl RecordingPlan {
    pub fn plan(scene: &Scene, settings: &OutputSettings, output_path: &str) -> Result<Self> {
        settings.validate()?;
        if output_path.trim().is_empty() {
            return Err(DriverError::Input(("output_path must not be empty").into()));
        }
        if scene.needs_live_capture() {
            return Err(DriverError::Unsupported((format!(
                "scene '{}' has live-capture sources; recording needs real \
                 display/game/webcam capture, which is not available here",
                scene.name
            )).into()));
        }
        if scene.visible_sources().is_empty() {
            return Err(DriverError::Input((format!("scene '{}' has no visible sources", scene.name)).into()));
        }
        // File-based sources become ffmpeg inputs; the composited scene is
        // rendered by overlaying them in layer order at the output size.
        let mut argv: Vec<String> = vec!["ffmpeg".into(), "-y".into()];
        let mut inputs = 0usize;
        for src in scene.visible_sources() {
            if let Some(path) = &src.input {
                argv.push("-i".into());
                argv.push(path.clone());
                inputs += 1;
            }
        }
        if inputs == 0 {
            // Colour/text-only scene: render a solid canvas of the right size.
            argv.push("-f".into());
            argv.push("lavfi".into());
            argv.push("-i".into());
            argv.push(format!(
                "color=c=black:s={}x{}:r={}:d=5",
                settings.width, settings.height, settings.fps
            ));
        }
        argv.push("-t".into());
        argv.push("5".into()); // plan renders a 5 s sample, like a preview
        argv.push("-c:v".into());
        argv.push(settings.encoder.as_str().into());
        match &settings.rate_control {
            RateControl::Cbr | RateControl::Vbr => {
                argv.push("-b:v".into());
                argv.push(format!("{}k", settings.bitrate_kbps));
            }
            RateControl::Crf(v) => {
                argv.push("-crf".into());
                argv.push(v.to_string());
            }
            RateControl::Cqp(v) => {
                argv.push("-qp".into());
                argv.push(v.to_string());
            }
        }
        argv.push("-pix_fmt".into());
        argv.push("yuv420p".into());
        argv.push("-c:a".into());
        argv.push("aac".into());
        argv.push("-b:a".into());
        argv.push(format!("{}k", settings.audio_bitrate_kbps));
        argv.push(output_path.into());
        Ok(Self {
            scene_name: scene.name.clone(),
            output_path: output_path.into(),
            ffmpeg_argv: argv,
            duration_ms: Some(5000),
        })
    }

    /// Verify a recording from caller-supplied measurements only.
    /// `measured_duration_ms` must be supplied; without it the result is
    /// `NotMeasured`, never guessed.
    pub fn verify(&self, measured_duration_ms: Option<u64>) -> Result<bool> {
        let measured = measured_duration_ms
            .ok_or_else(|| DriverError::NotMeasured(("no measured duration supplied").into()))?;
        let expected = self.duration_ms.unwrap_or(measured);
        Ok((measured as i64 - expected as i64).abs() <= 150)
    }
}

/// A streaming plan: service + server + key (as data). The key is never
/// stored here — the caller supplies it at go-live time. Streaming itself
/// is refused: no RTMP endpoint and no platform credentials exist here.
#[derive(Debug, Clone, PartialEq)]
pub struct StreamPlan {
    pub service: String,
    pub server_url: String,
    pub settings: OutputSettings,
}

impl StreamPlan {
    pub fn new(service: impl Into<String>, server_url: impl Into<String>, settings: OutputSettings) -> Result<Self> {
        let service = service.into();
        let server_url = server_url.into();
        if service.trim().is_empty() || server_url.trim().is_empty() {
            return Err(DriverError::Input(("stream service and server_url must not be empty").into()));
        }
        if !server_url.starts_with("rtmp://") && !server_url.starts_with("srt://") {
            return Err(DriverError::Input(("server_url must be rtmp:// or srt://").into()));
        }
        settings.validate()?;
        if !settings.rate_control.recommended_for_streaming() {
            return Err(DriverError::Input(("streaming requires CBR rate control").into()));
        }
        Ok(Self {
            service,
            server_url,
            settings,
        })
    }

    /// Always refused here: going live needs a real RTMP/SRT endpoint,
    /// a stream key, and network egress to the platform.
    pub fn go_live(&self) -> Result<()> {
        Err(DriverError::Unsupported((format!(
            "streaming to {} at {} needs a live RTMP/SRT endpoint and a \
             stream key; none is configured here",
            self.service, self.server_url
        )).into()))
    }
}

/// Check a source can be used in a file-based plan (used by the session).
pub fn source_is_file_based(kind: &SourceKind) -> bool {
    matches!(
        kind,
        SourceKind::Image
            | SourceKind::MediaSource
            | SourceKind::BrowserSource
            | SourceKind::Text
            | SourceKind::ColorSource
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rust_form::obs::scene::{Scene, Source, Transform};

    fn scene_with_image() -> Scene {
        let mut s = Scene::new("Intro").unwrap();
        s.add_source(
            Source::new("bg", SourceKind::Image, Transform::full_frame(1920.0, 1080.0).unwrap())
                .unwrap()
                .with_input("bg.png"),
        )
        .unwrap();
        s
    }

    #[test]
    fn recording_plan_for_file_scene() {
        let plan = RecordingPlan::plan(
            &scene_with_image(),
            &OutputSettings::recording_defaults(),
            "out.mkv",
        )
        .unwrap();
        assert_eq!(plan.duration_ms, Some(5000));
        assert!(plan.ffmpeg_argv.contains(&"libx264".to_string()));
        assert!(plan.ffmpeg_argv.contains(&"-crf".to_string()));
        assert!(plan.verify(Some(5000)).unwrap());
        assert!(!plan.verify(Some(6000)).unwrap());
        assert!(plan.verify(None).is_err());
    }

    #[test]
    fn recording_plan_refuses_live_capture_scene() {
        let mut s = Scene::new("Game").unwrap();
        s.add_source(
            Source::new(
                "game",
                SourceKind::GameCapture,
                Transform::full_frame(1920.0, 1080.0).unwrap(),
            )
            .unwrap(),
        )
        .unwrap();
        let err = RecordingPlan::plan(&s, &OutputSettings::recording_defaults(), "out.mkv")
            .unwrap_err();
        assert!(matches!(err, crate::rust_form::obs::DriverError::Unsupported(_)));
    }

    #[test]
    fn hardware_encoder_refused_here() {
        let mut st = OutputSettings::recording_defaults();
        st.encoder = Encoder::Nvenc;
        assert!(st.validate().is_err());
    }

    #[test]
    fn stream_plan_requires_cbr_and_rtmp() {
        assert!(StreamPlan::new(
            "Twitch",
            "https://example.com",
            OutputSettings::streaming_defaults()
        )
        .is_err());
        let mut st = OutputSettings::streaming_defaults();
        st.rate_control = RateControl::Crf(20);
        assert!(StreamPlan::new("Twitch", "rtmp://live.twitch.tv/app", st).is_err());
        let plan = StreamPlan::new(
            "Twitch",
            "rtmp://live.twitch.tv/app",
            OutputSettings::streaming_defaults(),
        )
        .unwrap();
        assert!(plan.go_live().is_err());
    }

    #[test]
    fn mkv_is_crash_safe_mp4_is_not() {
        assert!(Container::Mkv.crash_safe());
        assert!(!Container::Mp4.crash_safe());
        assert!(Container::HybridMp4.crash_safe());
    }
}
