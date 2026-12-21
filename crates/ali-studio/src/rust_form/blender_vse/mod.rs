//! Blender VSE wrapper (Agent AC, round 10).
//!
//! Rust-form workflow shape only — NOT a port of Blender's code
//! (GPL-3.0-or-later). Built from the Blender Video Sequence Editor
//! workflow shape (strips on channels -> soft/hard cuts -> effect
//! strips -> proxies -> render) re-expressed in original Rust; no
//! Blender code was copied, vendored, installed, or run, and the
//! full Blender repository was never cloned. Blender is GPL, so its
//! code, docs, and the `sequencer_edit.c` enum are never vendored
//! into Ali Studio — this module is a from-scratch re-expression
//! of the command shape, built only from the public Blender Manual
//! and Blender's licence page.
//!
//! The shape: strips on numbered channels (bottom to top, higher
//! channel drawn on top), K (soft cut, handles re-adjustable) and
//! Shift-K (hard cut, source truncated), trim / slide / move,
//! effect strips (all 17 kinds from the Manual, routed to Ali
//! Studio ops or refused with a reason), proxies (25/50/100%,
//! rebuild plan as ffmpeg data), and a render plan (frame range
//! must match the content, CRF 18, AAC 192k) — all as plans, never
//! a render. A finished edit enters Ali Studio as Timeline v0.2
//! clips; the Cross effect maps onto Agent Y's real crossfade
//! render.
//!
//! DEDUP at merge: the work dir's own `VseError` / `VseErrorKind`
//! (Input / Unsupported / NotMeasured / Cancelled, with `input` /
//! `unsupported` / `not_measured` / `cancelled` constructors) were
//! dropped for the crate's single `driver_common::DriverError` and
//! `rust_form::Result` (`Cancelled` messages are lost —
//! `DriverError::Cancelled` is a unit variant, motion-design
//! precedent; `VseError::kind` / `last_error_kind` now report the
//! MCP kind string). The work dir's `ReviewGate` was dropped for
//! the crate's shared `rust_form::ReviewGate` (bar 8, max 3
//! rounds); the 3rd failed round is `Cancelled`, as the work
//! dir's gate did. `Frame` / `validate_fps` / `frame_to_ms` /
//! `ms_to_frame` moved here from the work dir's lib.rs.
//! `Strip` / `StripKind` / `CutKind` / `EffectStrip` /
//! `EffectKind` / `Route` / `ProxySettings` / `ProxySize` /
//! `RenderSettings` / `RenderPlan` / `RenderClip` stay
//! module-local: they are the VSE's own command-model shapes.
//!
//! Honest refusals, never faked: `transcribe()` (not part of the
//! VSE shape; no speech model here), Scene strips (no 3D scene
//! driver), Mask strips (no mask/compositor driver), Image /
//! Color / Text / Meta strips in `build_render` (only Movie
//! strips render; Sound strips ride along as the audio track),
//! speed != 1.0, GammaCross / Wipe / Add / Subtract / Multiply /
//! AlphaOver / AlphaUnder / OverDrop / Glow / GaussianBlur /
//! Multicam / Compositor effects (no compositor / blur / wipe /
//! multicam driver), `verify()` with no caller-supplied
//! measurement (`NotMeasured`, never a guessed pass).
//! `RenderPlan` commands are data only — this module executes
//! nothing.

pub mod effects;
pub mod project;
pub mod proxy;
pub mod render;
pub mod sequencer;
pub mod strip;

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use effects::{EffectKind, EffectStrip, Route, route_effect};
use project::{VseProject, VseProjectStage};
use proxy::{ProxySettings, ProxySize};
use render::{RenderPlan, RenderSettings};
use strip::{CutKind, Strip, StripKind};

pub use effects::EffectStrip as Effect;
pub use render::RenderClip;

/// A frame number on the sequencer timeline. Frame 1 is the first
/// frame, matching Blender's 1-based frame numbering.
pub type Frame = i64;

/// Frames per second. Only the rates Blender's VSE commonly renders
/// at are accepted; anything else is `Input`.
pub fn validate_fps(fps: u32) -> Result<u32> {
    match fps {
        24 | 25 | 30 | 50 | 60 => Ok(fps),
        other => Err(DriverError::Input(format!(
            "fps {other} is not a supported VSE frame rate (24/25/30/50/60)"
        ))),
    }
}

/// Convert a frame number to milliseconds at `fps` (1-based frames:
/// frame 1 starts at 0 ms).
pub fn frame_to_ms(frame: Frame, fps: u32) -> Result<i64> {
    let fps = validate_fps(fps)?;
    if frame < 1 {
        return Err(DriverError::Input(format!(
            "frame {frame} is before frame 1"
        )));
    }
    Ok((frame - 1) * 1000 / fps as i64)
}

/// Convert milliseconds to the frame that contains them (1-based).
pub fn ms_to_frame(ms: i64, fps: u32) -> Result<Frame> {
    let fps = validate_fps(fps)?;
    if ms < 0 {
        return Err(DriverError::Input(format!("ms {ms} is negative")));
    }
    Ok(ms * fps as i64 / 1000 + 1)
}

/// One Blender VSE run: strips -> cuts -> effects -> proxy plan ->
/// finish edit -> review -> render plan -> verify -> deliver.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct BlenderVseRequest {
    pub name: String,
    /// Timeline frame rate: 24 | 25 | 30 | 50 | 60.
    pub fps: u32,
    /// Strips to add ({id, name, kind, channel, start_frame,
    /// length_frames, source_length}).
    #[serde(default)]
    pub strips: Vec<StripInput>,
    /// Cuts to apply ({strip, frame, kind "soft"|"hard"}).
    #[serde(default)]
    pub cuts: Vec<CutInput>,
    /// Effect strips ({id, kind, inputs, channel, start_frame,
    /// length_frames, speed_factor}).
    #[serde(default)]
    pub effects: Vec<EffectInput>,
    /// Optional proxy size ("25" | "50" | "100") and its source.
    #[serde(default)]
    pub proxy_size: Option<String>,
    #[serde(default)]
    pub proxy_source: Option<String>,
    /// Render settings ({width, height, frame_start, frame_end}).
    pub render: RenderInput,
    /// Review scores 0..=10; a pass needs >= 8 and ends the loop.
    #[serde(default)]
    pub review_scores: Vec<u8>,
    /// Caller-measured render duration in ms for delivery.
    #[serde(default)]
    pub measured_ms: Option<i64>,

    /// Round 3 opt-in real render (default false = plan only).
    /// Caller media: `real_frames` (animation stills) or
    /// `real_clips` (timeline ranges, with `real_transitions`)
    /// or a single `source_path` rendered whole.
    #[serde(default)]
    pub execute_real: bool,
    #[serde(default)]
    pub source_path: Option<String>,
    #[serde(default)]
    pub output_path: Option<String>,
    #[serde(default)]
    pub work_dir: Option<String>,
    #[serde(default)]
    pub real_frames: Vec<crate::rust_form::real_render::RealFrame>,
    #[serde(default)]
    pub real_clips: Vec<crate::rust_form::real_render::RealClip>,
    #[serde(default)]
    pub real_transitions: Vec<crate::rust_form::real_render::RealTransition>,
    #[serde(default)]
    pub audio_path: Option<String>,
    #[serde(default)]
    pub real_width: Option<u32>,
    #[serde(default)]
    pub real_height: Option<u32>,
    #[serde(default)]
    pub real_vertical: bool,
    #[serde(default)]
    pub real_effects: Vec<crate::rust_form::real_render::RealEffect>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct StripInput {
    pub id: String,
    pub name: String,
    /// movie | image | sound | scene | mask | color | text | meta |
    /// effect.
    pub kind: String,
    pub channel: u8,
    pub start_frame: i64,
    pub length_frames: i64,
    pub source_length: i64,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct CutInput {
    pub strip: String,
    pub frame: i64,
    /// soft | hard.
    pub kind: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct EffectInput {
    pub id: String,
    /// cross | gamma_cross | add | subtract | multiply | alpha_over |
    /// alpha_under | over_drop | wipe | glow | gaussian_blur |
    /// transform | color | text | speed | multicam | compositor.
    pub kind: String,
    #[serde(default)]
    pub inputs: Vec<String>,
    pub channel: u8,
    pub start_frame: i64,
    pub length_frames: i64,
    #[serde(default)]
    pub speed_factor: Option<f64>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct RenderInput {
    pub width: u32,
    pub height: u32,
    pub frame_start: i64,
    pub frame_end: i64,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct BlenderVseResult {
    pub stage: String,
    pub strips: usize,
    pub render_duration_ms: i64,
    pub render_command: String,
    #[serde(default)]
    pub proxy_plan: Option<String>,
    #[serde(default)]
    pub cross_route: Option<String>,
    pub verified: bool,
    pub delivered: bool,

    #[serde(default)]
    pub real_output: Option<crate::rust_form::real_render::RealOutput>,
}

fn parse_strip_kind(kind: &str) -> Result<StripKind> {
    match kind {
        "movie" => Ok(StripKind::Movie),
        "image" => Ok(StripKind::Image),
        "sound" => Ok(StripKind::Sound),
        "scene" => Ok(StripKind::Scene),
        "mask" => Ok(StripKind::Mask),
        "color" => Ok(StripKind::Color),
        "text" => Ok(StripKind::Text),
        "meta" => Ok(StripKind::Meta),
        "effect" => Ok(StripKind::Effect),
        other => Err(DriverError::Input(format!(
            "unknown vse strip kind {other:?} (want movie|image|sound|scene|mask|color|text|meta|effect)"
        ))),
    }
}

fn parse_effect_kind(kind: &str) -> Result<EffectKind> {
    match kind {
        "cross" => Ok(EffectKind::Cross),
        "gamma_cross" => Ok(EffectKind::GammaCross),
        "add" => Ok(EffectKind::Add),
        "subtract" => Ok(EffectKind::Subtract),
        "multiply" => Ok(EffectKind::Multiply),
        "alpha_over" => Ok(EffectKind::AlphaOver),
        "alpha_under" => Ok(EffectKind::AlphaUnder),
        "over_drop" => Ok(EffectKind::OverDrop),
        "wipe" => Ok(EffectKind::Wipe),
        "glow" => Ok(EffectKind::Glow),
        "gaussian_blur" => Ok(EffectKind::GaussianBlur),
        "transform" => Ok(EffectKind::Transform),
        "color" => Ok(EffectKind::Color),
        "text" => Ok(EffectKind::Text),
        "speed" => Ok(EffectKind::Speed),
        "multicam" => Ok(EffectKind::Multicam),
        "compositor" => Ok(EffectKind::Compositor),
        other => Err(DriverError::Input(format!(
            "unknown vse effect kind {other:?} (want cross|gamma_cross|add|subtract|multiply|alpha_over|alpha_under|over_drop|wipe|glow|gaussian_blur|transform|color|text|speed|multicam|compositor)"
        ))),
    }
}

pub fn run_blender_vse(mut req: BlenderVseRequest) -> Result<BlenderVseResult> {
    // Round 3 execute_real: caller frames/clips/source rendered
    // for real via the shared renderer; default plan unchanged.
    let real_output = crate::rust_form::real_render::execute_generic(
        "blender-vse", req.execute_real, &req.source_path, &req.output_path,
        &req.work_dir, &req.real_frames, &req.real_clips,
        &req.real_transitions, &req.audio_path, req.real_width,
        req.real_height, req.real_vertical, &req.real_effects)?;
    if let Some(r) = &real_output { req.measured_ms = Some(r.duration_ms as i64); }
    if req.review_scores.is_empty() {
        return Err(DriverError::Input(
            "blender-vse needs at least one review score (bar 8/10)".to_string(),
        ));
    }
    let mut project = VseProject::new(&req.name, req.fps)?;
    for s in req.strips {
        project.sequencer.add_strip(Strip::new(
            s.id,
            s.name,
            parse_strip_kind(&s.kind)?,
            s.channel,
            s.start_frame,
            s.length_frames,
            s.source_length,
        )?)?;
    }
    project.media_loaded()?;
    for c in req.cuts {
        let kind = match c.kind.as_str() {
            "soft" => CutKind::Soft,
            "hard" => CutKind::Hard,
            other => {
                return Err(DriverError::Input(format!(
                    "unknown vse cut kind {other:?} (want soft|hard)"
                )))
            }
        };
        project.sequencer.cut_strip(&c.strip, c.frame, kind)?;
    }
    let mut cross_route = None;
    for e in req.effects {
        let kind = parse_effect_kind(&e.kind)?;
        if kind == EffectKind::Cross {
            cross_route = Some(match route_effect(kind, e.speed_factor) {
                Route::AliStudioOp { op } => op.to_string(),
                Route::Refused { reason } => reason,
            });
        }
        let mut effect = EffectStrip::new(
            e.id,
            kind,
            e.inputs,
            e.channel,
            e.start_frame,
            e.length_frames,
        )?;
        effect.speed_factor = e.speed_factor;
        project.add_effect(effect)?;
    }
    let proxy_plan = match (req.proxy_size, req.proxy_source) {
        (Some(size), Some(source)) => {
            let size = match size.as_str() {
                "25" => ProxySize::P25,
                "50" => ProxySize::P50,
                "100" => ProxySize::P100,
                other => {
                    return Err(DriverError::Input(format!(
                        "unknown vse proxy size {other:?} (want 25|50|100)"
                    )))
                }
            };
            Some(ProxySettings::enabled(size).rebuild_plan(&source, req.fps)?)
        }
        _ => None,
    };
    let settings = RenderSettings::new(
        req.render.width,
        req.render.height,
        req.fps,
        req.render.frame_start,
        req.render.frame_end,
    )?;
    project.finish_edit(&settings)?;
    for score in req.review_scores {
        if project.review(score)? {
            break;
        }
    }
    let plan: RenderPlan = project.build_render(settings)?;
    let duration_ms = plan.settings.duration_ms();
    let command = plan.command.clone();
    if let Some(measured) = req.measured_ms {
        project.record_measurement(measured);
    }
    let verified = project.verify()?;
    project.deliver()?;
    Ok(BlenderVseResult {
        stage: format!("{:?}", project.stage),
        strips: project.sequencer.strips.len(),
        render_duration_ms: duration_ms,
        render_command: command,
        proxy_plan,
        cross_route,
        verified,
        delivered: project.stage == VseProjectStage::Delivered,
            real_output,
    })
}

#[cfg(test)]
mod wrapper_tests {
    use super::*;

    #[test]
    fn frame_to_ms_uses_one_based_frames() {
        assert_eq!(frame_to_ms(1, 30).unwrap(), 0);
        assert_eq!(frame_to_ms(31, 30).unwrap(), 1000);
        assert_eq!(frame_to_ms(61, 25).unwrap(), 2400);
    }

    #[test]
    fn frame_to_ms_rejects_bad_fps_and_frames() {
        assert!(frame_to_ms(1, 23).is_err());
        assert!(frame_to_ms(0, 30).is_err());
    }

    #[test]
    fn ms_to_frame_round_trips() {
        assert_eq!(ms_to_frame(0, 30).unwrap(), 1);
        assert_eq!(ms_to_frame(1000, 30).unwrap(), 31);
        assert!(ms_to_frame(-1, 30).is_err());
    }

    fn sample_request() -> BlenderVseRequest {
        BlenderVseRequest {
            name: "demo-edit".to_string(),
            fps: 30,
            strips: vec![
                StripInput {
                    id: "a".to_string(),
                    name: "a.mp4".to_string(),
                    kind: "movie".to_string(),
                    channel: 1,
                    start_frame: 1,
                    length_frames: 60,
                    source_length: 300,
                },
                StripInput {
                    id: "b".to_string(),
                    name: "b.mp4".to_string(),
                    kind: "movie".to_string(),
                    channel: 1,
                    start_frame: 61,
                    length_frames: 60,
                    source_length: 300,
                },
            ],
            cuts: vec![CutInput {
                strip: "a".to_string(),
                frame: 31,
                kind: "soft".to_string(),
            }],
            effects: vec![EffectInput {
                id: "xfade".to_string(),
                kind: "cross".to_string(),
                inputs: vec!["a".to_string(), "b".to_string()],
                channel: 2,
                start_frame: 49,
                length_frames: 12,
                speed_factor: None,
            }],
            proxy_size: Some("50".to_string()),
            proxy_source: Some("a.mp4".to_string()),
            render: RenderInput {
                width: 1920,
                height: 1080,
                frame_start: 1,
                frame_end: 108,
            },
            review_scores: vec![9],
            measured_ms: Some(3600),
                    execute_real: false, source_path: None, output_path: None,
            work_dir: None, real_frames: Vec::new(), real_clips: Vec::new(),
            real_transitions: Vec::new(), audio_path: None,
            real_width: None, real_height: None, real_vertical: false, real_effects: Vec::new(),
}
    }

    #[test]
    fn blender_vse_full_flow_delivers() {
        let r = run_blender_vse(sample_request()).unwrap();
        assert_eq!(r.stage, "Delivered");
        assert_eq!(r.render_duration_ms, 3600);
        assert!(r.verified);
        assert!(r.delivered);
        assert!(r.proxy_plan.as_ref().unwrap().contains("ffmpeg"));
        assert!(r.cross_route.as_ref().unwrap().contains("cross_dissolve"));
    }

    #[test]
    fn blender_vse_scene_strip_is_refused() {
        let mut req = sample_request();
        req.strips.push(StripInput {
            id: "s".to_string(),
            name: "Scene".to_string(),
            kind: "scene".to_string(),
            channel: 1,
            start_frame: 121,
            length_frames: 60,
            source_length: 60,
        });
        req.render.frame_end = 180;
        assert!(run_blender_vse(req).is_err());
    }
}
