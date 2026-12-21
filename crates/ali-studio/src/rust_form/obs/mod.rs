//! OBS Studio wrapper (Agent AC, round 10).
//!
//! Rust-form workflow shape only — NOT a port of obsproject/obs-studio's
//! code (GPL-2.0). Built from the OBS workflow shape (scenes / sources /
//! filters / Studio Mode / recording / streaming) re-expressed in
//! original Rust; no repo text was copied and no repo code was run,
//! installed, or built here. OBS is GPL-2.0, so its code, docs, and
//! presets are never vendored into Ali Studio — this module is a
//! from-scratch re-expression of the command shape.
//!
//! The shape: a scene collection (canvas size, globally unique scene
//! names), layered sources (12 kinds, validated transforms, volume
//! -60..=0 dB), filter chains (video / audio filters, each reporting
//! whether it is expressible as an ffmpeg filter), output settings
//! (x264 only here; CBR/VBR/CQP/CRF; MKV crash-safe), a recording
//! plan (exact ffmpeg argv as data), a stream plan (service + RTMP/SRT
//! URL, CBR required), and a session state machine (Idle -> Configured
//! -> Previewing (Studio Mode) -> Live -> Stopped) with hotkeys,
//! replay buffer, and multiview — all as plans, never a capture.
//! File-based scenes (image / media / browser / text / colour) map
//! onto Ali Studio's FFmpeg engine; browser sources are Lane A
//! scenes; text is the overlay tool.
//!
//! DEDUP at merge: the work dir's own `ObsError` (Input /
//! Unsupported / NotMeasured / Cancelled) and its `ObsResult` alias
//! and free `input` / `unsupported` / `not_measured` / `cancelled`
//! constructors were dropped for the crate's single
//! `driver_common::DriverError` and `rust_form::Result`
//! (`Cancelled` messages are lost — `DriverError::Cancelled` is a
//! unit variant, motion-design precedent). `Scene` / `SceneCollection`
//! / `Source` / `SourceKind` / `Transform` / `FilterChain` /
//! `VideoFilter` / `AudioFilter` / `OutputSettings` / `Encoder` /
//! `RateControl` / `Container` / `RecordingPlan` / `StreamPlan` /
//! `ObsSession` / `TransitionKind` stay module-local: they are
//! OBS's own command-model shapes, not duplicates of the shared
//! types (the crate's Timeline v0.2 has no `Scene`).
//!
//! Capture round (2026-12-15): `execute_real` records ONE live
//! source scene (display/webcam/mic, or display+mic / webcam+mic)
//! through Ali Studio's own ffmpeg capture (`crate::capture`,
//! consent-gated, duration-limited, measured verify) — labelled
//! "Ali Studio ffmpeg capture (not OBS)". Plan mode is unchanged:
//! live scenes still refuse `RecordingPlan::plan` and going on
//! air as plans, and a file-only scene with `execute_real`
//! refuses `unsupported` (a file render must never be mislabelled
//! as a verified recording). Streaming
//! (`StreamPlan::go_live` always refuses: no RTMP/SRT endpoint, no
//! stream key), hardware encoders (NVENC / QSV / AMF / VideoToolbox
//! refused: no GPU / not macOS), replay buffer save / virtual
//! camera (both need a running live capture / OS device), stinger /
//! luma-wipe duration (comes from the transition file, not
//! measurable here), VST / scroll / LUT / image-mask / noise
//! suppression / noise gate (modelled as data,
//! `expressible_in_ffmpeg() == false`; no VST host here), verify
//! without a caller-supplied measured duration (`NotMeasured`,
//! never guessed, ±150 ms tolerance).

pub mod filter;
pub mod output;
pub mod scene;
pub mod session;

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use filter::{AudioFilter, FilterChain, VideoFilter};
use output::{OutputSettings, RecordingPlan, StreamPlan};
use scene::{Scene, SceneCollection, Source, SourceKind, Transform};
use session::{ObsSession, TransitionKind};

pub use output::{Container, Encoder, RateControl};
pub use session::SessionState;

/// One OBS run: collection -> filters -> session (Studio Mode) ->
/// recording plan -> verify -> stop.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ObsRequest {
    pub name: String,
    pub canvas_width: u32,
    pub canvas_height: u32,
    /// Scenes ({name, sources}).
    #[serde(default)]
    pub scenes: Vec<SceneInput>,
    /// Video filters to chain.
    #[serde(default)]
    pub video_filters: Vec<VideoFilterInput>,
    /// Audio filters to chain.
    #[serde(default)]
    pub audio_filters: Vec<AudioFilterInput>,
    /// Preview scene name (Studio Mode).
    #[serde(default)]
    pub preview_scene: Option<String>,
    /// Transition ({kind, ms}).
    #[serde(default)]
    pub transition: Option<TransitionInput>,
    /// Hotkeys ({keys, action}).
    #[serde(default)]
    pub hotkeys: Vec<(String, String)>,
    /// Replay buffer length in seconds (0 = disabled).
    #[serde(default)]
    pub replay_buffer_s: u32,
    /// Recording plan ({output, duration_s}).
    #[serde(default)]
    pub record: Option<RecordInput>,
    /// Stream plan ({service, url}).
    #[serde(default)]
    pub stream: Option<StreamInput>,
    /// Caller-measured recording duration in ms for verify.
    #[serde(default)]
    pub measured_ms: Option<u64>,
    /// Capture round: true = really record the program scene's
    /// live source(s) via crate::capture (consent + duration in
    /// `record` required); default false = plan only, unchanged.
    #[serde(default)]
    pub execute_real: bool,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SceneInput {
    pub name: String,
    #[serde(default)]
    pub sources: Vec<SourceInput>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SourceInput {
    pub name: String,
    /// display | window | game | webcam | image | media | browser |
    /// text | colour | audio_in | audio_out | scene:<name>.
    pub kind: String,
    #[serde(default)]
    pub full_frame: bool,
    #[serde(default)]
    pub x: f64,
    #[serde(default)]
    pub y: f64,
    #[serde(default)]
    pub w: f64,
    #[serde(default)]
    pub h: f64,
    #[serde(default)]
    pub input: Option<String>,
    #[serde(default)]
    pub volume_db: f64,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct VideoFilterInput {
    /// chroma_key | color_correction | image_mask | crop_pad |
    /// scroll | sharpen | lut.
    pub kind: String,
    #[serde(default)]
    pub key_color: Option<String>,
    #[serde(default)]
    pub similarity: f64,
    #[serde(default)]
    pub smoothness: f64,
    #[serde(default)]
    pub brightness: f64,
    #[serde(default)]
    pub contrast: f64,
    #[serde(default)]
    pub saturation: f64,
    #[serde(default)]
    pub gamma: f64,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub left: u32,
    #[serde(default)]
    pub top: u32,
    #[serde(default)]
    pub right: u32,
    #[serde(default)]
    pub bottom: u32,
    #[serde(default)]
    pub speed_x: f64,
    #[serde(default)]
    pub speed_y: f64,
    #[serde(default)]
    pub amount: f64,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct AudioFilterInput {
    /// noise_suppression | noise_gate | gain | compressor | limiter |
    /// vst.
    pub kind: String,
    #[serde(default)]
    pub strength: f64,
    #[serde(default)]
    pub threshold_db: f64,
    #[serde(default)]
    pub attack_ms: u32,
    #[serde(default)]
    pub release_ms: u32,
    #[serde(default)]
    pub db: f64,
    #[serde(default)]
    pub ratio: f64,
    #[serde(default)]
    pub ceiling_db: f64,
    #[serde(default)]
    pub plugin: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct TransitionInput {
    /// cut | fade | swipe | slide | stinger | luma_wipe.
    pub kind: String,
    pub ms: u32,
    #[serde(default)]
    pub path: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct RecordInput {
    pub output: String,
    /// Capture duration for execute_real (required there).
    #[serde(default)]
    pub duration_ms: Option<u64>,
    #[serde(default)]
    pub fps: Option<u32>,
    /// Explicit capture consent, re-checked in core capture.
    #[serde(default)]
    pub consent: bool,
    /// Display/video device override (":0", "/dev/video0", name).
    #[serde(default)]
    pub device: Option<String>,
    #[serde(default)]
    pub audio_device: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct StreamInput {
    pub service: String,
    pub url: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ObsResult {
    pub scenes: usize,
    #[serde(default)]
    pub program: Option<String>,
    pub state: String,
    #[serde(default)]
    pub recording_argv: Vec<String>,
    #[serde(default)]
    pub recording_verified: bool,
    #[serde(default)]
    pub unexpressible_filters: Vec<String>,
    #[serde(default)]
    pub go_live_refused: bool,
    #[serde(default)]
    pub multiview: Vec<String>,
    /// Real capture receipt when execute_real recorded (not OBS).
    #[serde(default)]
    pub real_output: Option<crate::capture::CaptureResult>,
}

fn parse_source_kind(kind: &str) -> Result<SourceKind> {
    match kind {
        "display" => Ok(SourceKind::DisplayCapture),
        "window" => Ok(SourceKind::WindowCapture),
        "game" => Ok(SourceKind::GameCapture),
        "webcam" => Ok(SourceKind::VideoCaptureDevice),
        "image" => Ok(SourceKind::Image),
        "media" => Ok(SourceKind::MediaSource),
        "browser" => Ok(SourceKind::BrowserSource),
        "text" => Ok(SourceKind::Text),
        "colour" => Ok(SourceKind::ColorSource),
        "audio_in" => Ok(SourceKind::AudioInputCapture),
        "audio_out" => Ok(SourceKind::AudioOutputCapture),
        other if other.starts_with("scene:") => Ok(SourceKind::SceneRef(
            other.trim_start_matches("scene:").to_string(),
        )),
        other => Err(DriverError::Input(format!(
            "unknown obs source kind {other:?} (want display|window|game|webcam|image|media|browser|text|colour|audio_in|audio_out|scene:<name>)"
        ))),
    }
}

fn parse_video_filter(f: &VideoFilterInput) -> Result<VideoFilter> {
    match f.kind.as_str() {
        "chroma_key" => Ok(VideoFilter::ChromaKey {
            key_color: f.key_color.clone().unwrap_or_else(|| "0x00FF00".to_string()),
            similarity: f.similarity,
            smoothness: f.smoothness,
        }),
        "color_correction" => Ok(VideoFilter::ColorCorrection {
            brightness: f.brightness,
            contrast: f.contrast,
            saturation: f.saturation,
            gamma: f.gamma,
        }),
        "image_mask" => Ok(VideoFilter::ImageMask {
            path: f.path.clone().unwrap_or_default(),
        }),
        "crop_pad" => Ok(VideoFilter::CropPad {
            left: f.left,
            top: f.top,
            right: f.right,
            bottom: f.bottom,
        }),
        "scroll" => Ok(VideoFilter::Scroll {
            speed_x: f.speed_x,
            speed_y: f.speed_y,
        }),
        "sharpen" => Ok(VideoFilter::Sharpen { amount: f.amount }),
        "lut" => Ok(VideoFilter::Lut {
            path: f.path.clone().unwrap_or_default(),
        }),
        other => Err(DriverError::Input(format!(
            "unknown obs video filter {other:?} (want chroma_key|color_correction|image_mask|crop_pad|scroll|sharpen|lut)"
        ))),
    }
}

fn parse_audio_filter(f: &AudioFilterInput) -> Result<AudioFilter> {
    match f.kind.as_str() {
        "noise_suppression" => Ok(AudioFilter::NoiseSuppression {
            strength: f.strength,
        }),
        "noise_gate" => Ok(AudioFilter::NoiseGate {
            threshold_db: f.threshold_db,
            attack_ms: f.attack_ms,
            release_ms: f.release_ms,
        }),
        "gain" => Ok(AudioFilter::Gain { db: f.db }),
        "compressor" => Ok(AudioFilter::Compressor {
            threshold_db: f.threshold_db,
            ratio: f.ratio,
            attack_ms: f.attack_ms,
            release_ms: f.release_ms,
        }),
        "limiter" => Ok(AudioFilter::Limiter {
            ceiling_db: f.ceiling_db,
        }),
        "vst" => Ok(AudioFilter::Vst {
            plugin: f.plugin.clone().unwrap_or_default(),
        }),
        other => Err(DriverError::Input(format!(
            "unknown obs audio filter {other:?} (want noise_suppression|noise_gate|gain|compressor|limiter|vst)"
        ))),
    }
}

fn parse_transition(t: &TransitionInput) -> Result<TransitionKind> {
    match t.kind.as_str() {
        "cut" => Ok(TransitionKind::Cut),
        "fade" => Ok(TransitionKind::Fade),
        "swipe" => Ok(TransitionKind::Swipe),
        "slide" => Ok(TransitionKind::Slide),
        "stinger" => Ok(TransitionKind::Stinger {
            path: t.path.clone().unwrap_or_default(),
        }),
        "luma_wipe" => Ok(TransitionKind::LumaWipe {
            path: t.path.clone().unwrap_or_default(),
        }),
        other => Err(DriverError::Input(format!(
            "unknown obs transition {other:?} (want cut|fade|swipe|slide|stinger|luma_wipe)"
        ))),
    }
}

pub fn run_obs(req: ObsRequest) -> Result<ObsResult> {
    if req.scenes.is_empty() {
        return Err(DriverError::Input(
            "obs needs at least one scene".to_string(),
        ));
    }
    let first_scene = req.scenes[0].name.clone();
    let mut collection = SceneCollection::new(&req.name, req.canvas_width, req.canvas_height)?;
    for s in req.scenes {
        let mut scene = Scene::new(&s.name)?;
        for src in s.sources {
            let transform = if src.full_frame {
                Transform::full_frame(req.canvas_width as f64, req.canvas_height as f64)?
            } else {
                Transform::new(src.x, src.y, src.w, src.h)?
            };
            let mut source = Source::new(&src.name, parse_source_kind(&src.kind)?, transform)?;
            if let Some(input) = src.input {
                source = source.with_input(input);
            }
            if !(-60.0..=0.0).contains(&src.volume_db) {
                return Err(DriverError::Input(format!(
                    "obs source '{}' volume {} dB is outside -60..=0 dB",
                    src.name, src.volume_db
                )));
            }
            source.volume_db = src.volume_db;
            scene.add_source(source)?;
        }
        collection.add_scene(scene)?;
    }
    let mut chain = FilterChain::new();
    for f in &req.video_filters {
        chain.add_video(parse_video_filter(f)?)?;
    }
    for f in &req.audio_filters {
        chain.add_audio(parse_audio_filter(f)?)?;
    }
    let unexpressible = chain.unexpressible();
    let mut session = ObsSession::new(collection)?;
    session.configure()?;
    session.enable_studio_mode()?;
    if let Some(preview) = &req.preview_scene {
        session.set_preview(preview)?;
    }
    if let Some(t) = &req.transition {
        session.set_transition(parse_transition(t)?, t.ms)?;
    }
    for (keys, action) in &req.hotkeys {
        session.add_hotkey(keys, action)?;
    }
    if req.replay_buffer_s > 0 {
        session.enable_replay_buffer(req.replay_buffer_s)?;
    }
    let multiview = session.multiview();
    let mut recording_argv = Vec::new();
    let mut recording_verified = false;
    let mut real_output = None;
    let mut program_name: Option<String> = None;
    if req.execute_real {
        // Real capture path: program = preview scene (Studio Mode)
        // or first scene. Streaming stays refused below.
        if req.stream.is_some() {
            return Err(DriverError::Unsupported(
                "obs execute_real records locally only; streaming (RTMP/SRT) stays refused — no endpoint or stream key".into(),
            ));
        }
        let rec = req.record.as_ref().ok_or_else(|| {
            DriverError::Input("obs execute_real needs record {output, duration_ms, consent}".into())
        })?;
        let duration_ms = rec.duration_ms.ok_or_else(|| {
            DriverError::Input("obs execute_real needs record.duration_ms (bounded recording)".into())
        })?;
        let target = req
            .preview_scene
            .clone()
            .unwrap_or_else(|| first_scene.clone());
        let scene = session.collection.scene(&target)?;
        let mut kinds: Vec<&str> = Vec::new();
        let mut device = rec.device.clone();
        let mut audio_device = rec.audio_device.clone();
        for src in scene.visible_sources() {
            match &src.kind {
                SourceKind::DisplayCapture => {
                    kinds.push("screen");
                    if device.is_none() { device = src.input.clone(); }
                }
                SourceKind::VideoCaptureDevice => {
                    kinds.push("webcam");
                    if device.is_none() { device = src.input.clone(); }
                }
                SourceKind::AudioInputCapture => {
                    kinds.push("mic");
                    if audio_device.is_none() { audio_device = src.input.clone(); }
                }
                other => {
                    return Err(DriverError::Unsupported(format!(
                        "obs execute_real captures a single live source scene (display/webcam/mic); source '{}' kind {other:?} is not capturable here — file/composite scenes stay plan-only, never mislabelled as a recording",
                        src.name
                    )));
                }
            }
        }
        let kind = match kinds.as_slice() {
            ["screen"] => "screen",
            ["webcam"] => "webcam",
            ["mic"] => "mic",
            ["screen", "mic"] | ["mic", "screen"] => "screen_mic",
            ["webcam", "mic"] | ["mic", "webcam"] => "webcam_mic",
            _ => {
                return Err(DriverError::Unsupported(format!(
                    "obs execute_real needs exactly display, webcam, mic, display+mic or webcam+mic sources; got {kinds:?}"
                )))
            }
        };
        let cap = crate::capture::run_capture(
            &crate::capture::CaptureRequest {
                kind: kind.to_string(),
                device,
                audio_device,
                width: Some(req.canvas_width),
                height: Some(req.canvas_height),
                fps: rec.fps.unwrap_or(30),
                duration_ms,
                output: rec.output.clone(),
                consent: rec.consent,
            },
            None,
        )?;
        recording_argv = cap.argv.clone();
        recording_verified = cap.verified;
        program_name = Some(target);
        real_output = Some(cap);
    } else {
        session.transition_to_program()?;
        if let Some(rec) = &req.record {
            let scene_name = session.program.clone().ok_or_else(|| {
                DriverError::Input("no program scene to record".to_string())
            })?;
            let scene = session.collection.scene(&scene_name)?;
            let plan = RecordingPlan::plan(scene, &OutputSettings::recording_defaults(), &rec.output)?;
            recording_argv = plan.ffmpeg_argv.clone();
            recording_verified = plan.verify(req.measured_ms)?;
        }
    }
    let mut go_live_refused = false;
    if let Some(stream) = &req.stream {
        let plan = StreamPlan::new(
            &stream.service,
            &stream.url,
            OutputSettings::streaming_defaults(),
        )?;
        if plan.go_live().is_err() {
            go_live_refused = true;
        }
    }
    let state = if real_output.is_some() {
        "Recorded".to_string()
    } else {
        format!("{:?}", session.state)
    };
    let program = program_name.or_else(|| session.program.clone());
    session.stop()?;
    Ok(ObsResult {
        scenes: session.collection.scenes.len(),
        program,
        state,
        recording_argv,
        recording_verified,
        unexpressible_filters: unexpressible,
        go_live_refused,
        multiview,
        real_output,
    })
}

#[cfg(test)]
mod wrapper_tests {
    use super::*;

    fn sample_request() -> ObsRequest {
        ObsRequest {
            execute_real: false,
            name: "Demo Stream".to_string(),
            canvas_width: 1920,
            canvas_height: 1080,
            scenes: vec![
                SceneInput {
                    name: "Intro".to_string(),
                    sources: vec![
                        SourceInput {
                            name: "bg".to_string(),
                            kind: "image".to_string(),
                            full_frame: true,
                            x: 0.0,
                            y: 0.0,
                            w: 0.0,
                            h: 0.0,
                            input: Some("bg.png".to_string()),
                            volume_db: 0.0,
                        },
                        SourceInput {
                            name: "title".to_string(),
                            kind: "text".to_string(),
                            full_frame: false,
                            x: 100.0,
                            y: 100.0,
                            w: 800.0,
                            h: 200.0,
                            input: Some("Welcome to the stream".to_string()),
                            volume_db: 0.0,
                        },
                    ],
                },
                SceneInput {
                    name: "Main".to_string(),
                    sources: vec![SourceInput {
                        name: "slides".to_string(),
                        kind: "image".to_string(),
                        full_frame: true,
                        x: 0.0,
                        y: 0.0,
                        w: 0.0,
                        h: 0.0,
                        input: Some("slides.png".to_string()),
                        volume_db: 0.0,
                    }],
                },
            ],
            video_filters: vec![VideoFilterInput {
                kind: "chroma_key".to_string(),
                key_color: Some("0x00FF00".to_string()),
                similarity: 0.4,
                smoothness: 0.1,
                brightness: 0.0,
                contrast: 0.0,
                saturation: 0.0,
                gamma: 0.0,
                path: None,
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
                speed_x: 0.0,
                speed_y: 0.0,
                amount: 0.0,
            }],
            audio_filters: vec![
                AudioFilterInput {
                    kind: "gain".to_string(),
                    strength: 0.0,
                    threshold_db: 0.0,
                    attack_ms: 0,
                    release_ms: 0,
                    db: -6.0,
                    ratio: 0.0,
                    ceiling_db: 0.0,
                    plugin: None,
                },
                AudioFilterInput {
                    kind: "vst".to_string(),
                    strength: 0.0,
                    threshold_db: 0.0,
                    attack_ms: 0,
                    release_ms: 0,
                    db: 0.0,
                    ratio: 0.0,
                    ceiling_db: 0.0,
                    plugin: Some("reverb.dll".to_string()),
                },
            ],
            preview_scene: Some("Main".to_string()),
            transition: Some(TransitionInput {
                kind: "fade".to_string(),
                ms: 300,
                path: None,
            }),
            hotkeys: vec![("Ctrl+R".to_string(), "start_recording".to_string())],
            replay_buffer_s: 30,
            record: Some(RecordInput {
                output: "out.mkv".to_string(),
                duration_ms: None,
                fps: None,
                consent: false,
                device: None,
                audio_device: None,
            }),
            stream: Some(StreamInput {
                service: "Twitch".to_string(),
                url: "rtmp://live.twitch.tv/app".to_string(),
            }),
            measured_ms: Some(5000),
        }
    }

    #[test]
    fn obs_full_flow_records() {
        let r = run_obs(sample_request()).unwrap();
        assert_eq!(r.scenes, 2);
        assert_eq!(r.program.as_deref(), Some("Main"));
        assert!(r.recording_verified);
        assert!(r.recording_argv.contains(&"ffmpeg".to_string()));
        assert!(r.go_live_refused);
        assert_eq!(r.unexpressible_filters.len(), 1);
        assert_eq!(r.multiview.len(), 2);
    }

    #[test]
    fn obs_live_capture_is_refused() {
        let mut req = sample_request();
        req.scenes[1].sources.push(SourceInput {
            name: "cam".to_string(),
            kind: "webcam".to_string(),
            full_frame: true,
            x: 0.0,
            y: 0.0,
            w: 0.0,
            h: 0.0,
            input: None,
            volume_db: 0.0,
        });
        assert!(run_obs(req).is_err());
    }

    #[test]
    fn obs_execute_real_file_scene_refused_no_mislabel() {
        let mut req = sample_request();
        req.execute_real = true;
        req.stream = None;
        req.record.as_mut().unwrap().duration_ms = Some(1000);
        req.record.as_mut().unwrap().consent = true;
        let e = run_obs(req).unwrap_err();
        assert_eq!(e.mcp_kind(), "unsupported");
    }

    #[test]
    fn obs_execute_real_live_without_consent_refused() {
        let mut req = sample_request();
        req.execute_real = true;
        req.stream = None;
        req.preview_scene = Some("Main".into());
        req.scenes[1].sources = vec![SourceInput {
            name: "screen".into(), kind: "display".into(), full_frame: true,
            x: 0.0, y: 0.0, w: 0.0, h: 0.0,
            input: Some(":99".into()), volume_db: 0.0,
        }];
        let rec = req.record.as_mut().unwrap();
        rec.duration_ms = Some(1000);
        rec.consent = false;
        let e = run_obs(req).unwrap_err();
        assert_eq!(e.mcp_kind(), "input");
        assert!(e.message().contains("consent"));
    }
}
