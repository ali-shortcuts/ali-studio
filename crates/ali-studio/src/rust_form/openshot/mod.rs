//! OpenShot wrapper (Agent AC, round 10).
//!
//! Rust-form workflow shape only — NOT a port of OpenShot's code
//! (GPL-3.0-or-later). Built from the OpenShot workflow shape
//! (frame-accurate razor cuts, curve-based keyframes, effect
//! catalog, titles + subtitles, review, export plan) re-expressed
//! in original Rust; no repo content was cloned, installed, built,
//! run, or copied. OpenShot is GPL-3.0, so its code, docs, and
//! presets are never vendored into Ali Studio — this module is a
//! from-scratch re-expression of the command shape.
//!
//! The shape: import -> arrange clips on unlimited tracks ->
//! frame-accurate razor cuts (split moves `source_in_ms`
//! forward) -> curve-based keyframes (opacity / position /
//! scale / volume as `f(t)`, Newton + bisection cubic-bezier
//! solver) -> effects (validated parameters, keyframeable) ->
//! titles (2D text, SVG, scrolling credits) + subtitles from
//! caller-supplied text -> review (bar 8/10, max 3 rounds) ->
//! export plan (ffmpeg command as data, clips in timeline order)
//! -> deliver, verified only against a caller-supplied measured
//! duration (±150 ms).
//!
//! DEDUP at merge: the work dir's own `OpenShotError` /
//! `ErrorKind` (+ the `Result` alias) were dropped for the
//! crate's single `driver_common::DriverError` and
//! `rust_form::Result` (`Cancelled` messages are lost —
//! `DriverError::Cancelled` is a unit variant, motion-design
//! precedent). The work dir's `ReviewGate` was dropped for the
//! crate's shared `rust_form::ReviewGate` (bar 8, max 3 rounds);
//! the 4th review round is `Cancelled`, as the work dir's gate
//! did (the shared gate refuses a 4th round as `Unsupported`,
//! mapped back to `Cancelled` here). The work dir's `Preset`
//! enum was dropped for the crate's single
//! `tools::export::Preset` (`lookup_preset`; reels 90 s / shorts
//! 180 s / TikTok 600 s). Kept module-local (genuinely different
//! shapes, not duplicates): the millisecond command-model
//! `Timeline` / `Track` / `Clip` / `Transition` /
//! `TransitionKind` (Timeline v0.2 in `lib.rs` uses
//! RationalTime/PathBuf — shotcut/kdenlive/opentake precedent),
//! `KeyframeTrack` (command-model keyframes vs Kdenlive effect
//! keyframes), `Effect` / `EffectKind` (parameter-table effects
//! vs the crate's tools), `Title` / `SubtitleLine` / `EdlEvent` /
//! `ExportPlan`.
//!
//! Honest refusals, never faked: `transcribe()` (no speech model
//! installed, none downloaded), speed / time-mapping (speed !=
//! 1.0, reverse — Ali Studio renders speed 1.0 only), chroma key
//! (needs a measured key colour + a driver; neither exists here,
//! and no colour is invented), 3D animated titles (need Blender,
//! not installed, not part of Ali Studio), hardware encoding
//! (VA-API/NVDEC/... — no GPU here), wave distortion (no driver),
//! wipe / iris / mask transitions and non-90° rotations in the
//! export plan (plan-only / refused, with the kind named), EDL/XML
//! file writing (the interchange plan returns the events as data;
//! no writer exists in Ali Studio yet), unmeasured durations
//! (`NotMeasured`, never a guessed pass), trim only shrinks
//! (growing a clip is refused, because the source's total length
//! was never measured).

pub mod effects;
pub mod keyframe;
pub mod project;
pub mod timeline;

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use crate::tools::export::lookup_preset;
use effects::{Effect, EffectKind};
use keyframe::{Interpolation, Keyframe, KeyframeTrack};
use project::{OpenShotProject, Stage, TitleKind};
use timeline::TransitionKind;

pub use project::{EdlEvent, ExportPlan, SubtitleLine, Title};

/// One OpenShot run: import -> edit -> keyframes -> effects ->
/// titles -> subtitles -> review -> export plan -> deliver.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct OpenShotRequest {
    pub name: String,
    /// Timeline frame rate (1..=120).
    pub fps: u32,
    /// Media to import ({source, duration_ms}).
    #[serde(default)]
    pub media: Vec<MediaInput>,
    /// Clips to add ({track, source, start_ms, end_ms,
    /// source_in_ms, speed, rotation_deg, scale}).
    #[serde(default)]
    pub clips: Vec<ClipInput>,
    /// Razor cuts ({clip_id, at_ms}).
    #[serde(default)]
    pub splits: Vec<SplitInput>,
    /// Keyframe tracks ({name, points [[ms, value, interp]]}).
    #[serde(default)]
    pub keyframes: Vec<KeyframeTrackInput>,
    /// Optional keyframe query ({track, at_ms}).
    #[serde(default)]
    pub keyframe_query: Option<KeyframeQuery>,
    /// Transitions ({kind, from_clip, to_clip, duration_ms}).
    #[serde(default)]
    pub transitions: Vec<TransitionInput>,
    /// Effects ({kind, params [[name, value]]}).
    #[serde(default)]
    pub effects: Vec<EffectInput>,
    /// Titles ({kind, text, start_ms, end_ms}).
    #[serde(default)]
    pub titles: Vec<TitleInput>,
    /// Subtitles ({start_ms, end_ms, text}).
    #[serde(default)]
    pub subtitles: Vec<SubtitleInput>,
    /// Review scores as (axis, score 0..=10) pairs.
    #[serde(default)]
    pub review_scores: Vec<(String, u8)>,
    /// Export preset: reels | shorts | tiktok.
    pub export_preset: String,
    /// Output path for the export plan.
    pub export_output: String,
    /// Optional music for the audio mix plan ({path, volume}).
    #[serde(default)]
    pub music: Option<MusicInput>,
    /// Caller-measured export duration in ms for delivery.
    #[serde(default)]
    pub measured_ms: Option<u64>,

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
pub struct MediaInput {
    pub source: String,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ClipInput {
    pub track: u32,
    pub source: String,
    pub start_ms: u64,
    pub end_ms: u64,
    pub source_in_ms: u64,
    pub speed: f64,
    pub rotation_deg: f64,
    pub scale: f64,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SplitInput {
    pub clip_id: u32,
    pub at_ms: u64,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct KeyframeTrackInput {
    pub name: String,
    /// Points as (ms, value, interp "linear"|"smooth"|"bezier").
    pub points: Vec<(u64, f64, String)>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct KeyframeQuery {
    pub track: String,
    pub at_ms: u64,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct TransitionInput {
    /// cross_dissolve | wipe | fade | iris | mask.
    pub kind: String,
    pub from_clip: u32,
    pub to_clip: u32,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct EffectInput {
    /// brightness | contrast | gamma | hue | saturation | greyscale |
    /// chroma_key | blur | sharpen | pixelate | wave.
    pub kind: String,
    #[serde(default)]
    pub params: Vec<(String, f64)>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct TitleInput {
    /// text | svg | scrolling_credits | animated_3d.
    pub kind: String,
    pub text: String,
    pub start_ms: u64,
    pub end_ms: u64,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SubtitleInput {
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct MusicInput {
    pub path: String,
    pub volume: f64,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct OpenShotResult {
    pub stage: String,
    pub clips: usize,
    pub duration_ms: u64,
    #[serde(default)]
    pub split_new_clip: Option<u32>,
    #[serde(default)]
    pub keyframe_value: Option<f64>,
    pub srt: String,
    pub export_command: String,
    pub audio_mix: String,
    pub edl_events: usize,
    pub delivered: bool,

    #[serde(default)]
    pub real_output: Option<crate::rust_form::real_render::RealOutput>,
}

fn parse_transition_kind(kind: &str) -> Result<TransitionKind> {
    match kind {
        "cross_dissolve" => Ok(TransitionKind::CrossDissolve),
        "wipe" => Ok(TransitionKind::Wipe),
        "fade" => Ok(TransitionKind::Fade),
        "iris" => Ok(TransitionKind::Iris),
        "mask" => Ok(TransitionKind::Mask),
        other => Err(DriverError::Input(format!(
            "unknown openshot transition kind {other:?} (want cross_dissolve|wipe|fade|iris|mask)"
        ))),
    }
}

fn parse_effect_kind(kind: &str) -> Result<EffectKind> {
    match kind {
        "brightness" => Ok(EffectKind::Brightness),
        "contrast" => Ok(EffectKind::Contrast),
        "gamma" => Ok(EffectKind::Gamma),
        "hue" => Ok(EffectKind::Hue),
        "saturation" => Ok(EffectKind::Saturation),
        "greyscale" => Ok(EffectKind::Greyscale),
        "chroma_key" => Ok(EffectKind::ChromaKey),
        "blur" => Ok(EffectKind::Blur),
        "sharpen" => Ok(EffectKind::Sharpen),
        "pixelate" => Ok(EffectKind::Pixelate),
        "wave" => Ok(EffectKind::Wave),
        other => Err(DriverError::Input(format!(
            "unknown openshot effect kind {other:?} (want brightness|contrast|gamma|hue|saturation|greyscale|chroma_key|blur|sharpen|pixelate|wave)"
        ))),
    }
}

fn parse_title_kind(kind: &str) -> Result<TitleKind> {
    match kind {
        "text" => Ok(TitleKind::Text),
        "svg" => Ok(TitleKind::Svg),
        "scrolling_credits" => Ok(TitleKind::ScrollingCredits),
        "animated_3d" => Ok(TitleKind::Animated3d),
        other => Err(DriverError::Input(format!(
            "unknown openshot title kind {other:?} (want text|svg|scrolling_credits|animated_3d)"
        ))),
    }
}

fn parse_interp(interp: &str) -> Result<Interpolation> {
    match interp {
        "linear" => Ok(Interpolation::Linear),
        "smooth" => Ok(Interpolation::Smooth),
        "bezier" => Ok(Interpolation::Bezier {
            x1: 0.25,
            y1: 0.1,
            x2: 0.25,
            y2: 1.0,
        }),
        other => Err(DriverError::Input(format!(
            "unknown openshot interpolation {other:?} (want linear|smooth|bezier)"
        ))),
    }
}

pub fn run_openshot(mut req: OpenShotRequest) -> Result<OpenShotResult> {
    // Round 3 execute_real: caller frames/clips/source rendered
    // for real via the shared renderer; default plan unchanged.
    let real_output = crate::rust_form::real_render::execute_generic(
        "openshot", req.execute_real, &req.source_path, &req.output_path,
        &req.work_dir, &req.real_frames, &req.real_clips,
        &req.real_transitions, &req.audio_path, req.real_width,
        req.real_height, req.real_vertical, &req.real_effects)?;
    if let Some(r) = &real_output { req.measured_ms = Some(r.duration_ms); }
    if req.review_scores.is_empty() {
        return Err(DriverError::Input(
            "openshot needs at least one review score (bar 8/10)".to_string(),
        ));
    }
    let mut project = OpenShotProject::new(&req.name, req.fps)?;
    for m in req.media {
        project.import_media(m.source, m.duration_ms)?;
    }
    for c in req.clips {
        project.timeline.add_clip(
            c.track,
            c.source,
            c.start_ms,
            c.end_ms,
            c.source_in_ms,
            c.speed,
            c.rotation_deg,
            c.scale,
        )?;
    }
    let mut split_new_clip = None;
    for s in req.splits {
        split_new_clip = Some(project.timeline.split_clip(s.clip_id, s.at_ms)?);
    }
    let mut tracks: Vec<KeyframeTrack> = Vec::new();
    for t in req.keyframes {
        let mut track = KeyframeTrack::new(&t.name);
        for (ms, value, interp) in t.points {
            track.add(Keyframe::new(ms, value, parse_interp(&interp)?)?)?;
        }
        tracks.push(track);
    }
    let mut keyframe_value = None;
    if let Some(q) = &req.keyframe_query {
        let track = tracks.iter().find(|t| t.property == q.track).ok_or_else(|| {
            DriverError::Input(format!("no openshot keyframe track {:?}", q.track))
        })?;
        keyframe_value = Some(track.value_at(q.at_ms)?);
    }
    for t in req.transitions {
        project.timeline.add_transition(
            parse_transition_kind(&t.kind)?,
            t.from_clip,
            t.to_clip,
            t.duration_ms,
        )?;
    }
    for e in req.effects {
        let mut effect = Effect::new(parse_effect_kind(&e.kind)?);
        for (name, value) in e.params {
            effect.set_param(&name, value)?;
        }
        project.add_effect(effect)?;
    }
    for t in req.titles {
        project.add_title(parse_title_kind(&t.kind)?, t.text, t.start_ms, t.end_ms)?;
    }
    for s in req.subtitles {
        project.add_subtitle(s.start_ms, s.end_ms, &s.text)?;
    }
    project.mark_edited()?;
    project.review(req.review_scores)?;
    let plan = project
        .export_plan(lookup_preset(&req.export_preset)?, &req.export_output)?
        .clone();
    let audio_mix = project.audio_mix_plan(
        req.music.as_ref().map(|m| m.path.as_str()),
        req.music.as_ref().map(|m| m.volume).unwrap_or(0.5),
    )?;
    let srt = project.render_srt();
    let edl_events = project.interchange_plan().len();
    project.deliver(req.measured_ms)?;
    Ok(OpenShotResult {
        stage: format!("{:?}", project.stage),
        clips: project.timeline.clips.len(),
        duration_ms: project.timeline.duration_ms(),
        split_new_clip,
        keyframe_value,
        srt,
        export_command: plan.ffmpeg_cmd,
        audio_mix,
        edl_events,
        delivered: project.stage == Stage::Delivered,
            real_output,
    })
}

#[cfg(test)]
mod wrapper_tests {
    use super::*;

    fn sample_request() -> OpenShotRequest {
        OpenShotRequest {
            name: "openshot-demo".to_string(),
            fps: 30,
            media: vec![MediaInput {
                source: "intro.mp4".to_string(),
                duration_ms: 4000,
            }],
            clips: vec![ClipInput {
                track: 1,
                source: "main.mp4".to_string(),
                start_ms: 4000,
                end_ms: 8000,
                source_in_ms: 0,
                speed: 1.0,
                rotation_deg: 0.0,
                scale: 1.0,
            }],
            splits: vec![SplitInput {
                clip_id: 1,
                at_ms: 2000,
            }],
            keyframes: vec![KeyframeTrackInput {
                name: "opacity".to_string(),
                points: vec![
                    (0, 0.0, "smooth".to_string()),
                    (1000, 1.0, "smooth".to_string()),
                ],
            }],
            keyframe_query: Some(KeyframeQuery {
                track: "opacity".to_string(),
                at_ms: 500,
            }),
            transitions: vec![TransitionInput {
                kind: "cross_dissolve".to_string(),
                from_clip: 3,
                to_clip: 2,
                duration_ms: 500,
            }],
            effects: vec![EffectInput {
                kind: "brightness".to_string(),
                params: vec![("brightness".to_string(), 0.1)],
            }],
            titles: vec![TitleInput {
                kind: "text".to_string(),
                text: "Ali Studio".to_string(),
                start_ms: 0,
                end_ms: 2000,
            }],
            subtitles: vec![
                SubtitleInput {
                    start_ms: 0,
                    end_ms: 1500,
                    text: "Hello".to_string(),
                },
                SubtitleInput {
                    start_ms: 2000,
                    end_ms: 3500,
                    text: "World".to_string(),
                },
            ],
            review_scores: vec![
                ("story".to_string(), 9),
                ("pacing".to_string(), 8),
            ],
            export_preset: "reels".to_string(),
            export_output: "out.mp4".to_string(),
            music: Some(MusicInput {
                path: "music.mp3".to_string(),
                volume: 0.5,
            }),
            measured_ms: Some(8000),
                    execute_real: false, source_path: None, output_path: None,
            work_dir: None, real_frames: Vec::new(), real_clips: Vec::new(),
            real_transitions: Vec::new(), audio_path: None,
            real_width: None, real_height: None, real_vertical: false, real_effects: Vec::new(),
}
    }

    #[test]
    fn openshot_full_flow_delivers() {
        let r = run_openshot(sample_request()).unwrap();
        assert_eq!(r.stage, "Delivered");
        assert_eq!(r.split_new_clip, Some(3));
        assert_eq!(r.duration_ms, 8000);
        assert!((r.keyframe_value.unwrap() - 0.5).abs() < 0.001);
        assert!(r.srt.contains("Hello"));
        assert!(r.delivered);
    }

    #[test]
    fn openshot_speed_is_refused() {
        let mut req = sample_request();
        req.clips[0].speed = 0.5;
        assert!(run_openshot(req).is_err());
    }

    #[test]
    fn openshot_chroma_key_is_refused() {
        let mut req = sample_request();
        req.effects = vec![EffectInput {
            kind: "chroma_key".to_string(),
            params: vec![],
        }];
        assert!(run_openshot(req).is_err());
    }
}
