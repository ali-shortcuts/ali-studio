//! Pitivi wrapper (Agent AC, round 10).
//!
//! Rust-form workflow shape only — NOT a port of Pitivi's code
//! (LGPL-2.1-or-later). Built from the Pitivi workflow shape
//! (a GES-shaped timeline: layers of linked audio/video clips,
//! magnetic snapping, Ken Burns, titler, audio curves, review,
//! render preset + plan) re-expressed in original Rust; no repo
//! text was copied and no repo code was run, installed, or built
//! here. Pitivi is LGPL-2.1, so its code and docs are never
//! vendored into Ali Studio — this module is a from-scratch
//! re-expression of the command shape. (Licence note from the
//! per-tool agent: the LGPL-2.1 status was verified from
//! Wikipedia, pitivi.org, and source headers, not from a LICENSE
//! file in a cloned repo — re-verify from the repo's LICENSE file
//! before any closer reuse.)
//!
//! The shape: import -> add layers (video/audio) -> add clips
//! (linked A/V pairs via `linked_to`) -> magnetic `snap_to_edge`
//! -> `split_clip` (frame-exact: `at_ms * fps / 1000` must be
//! whole; the old truncated `1000/fps` check wrongly rejected a
//! valid 2000 ms split at 30 fps) -> `ripple_trim_end` /
//! `roll_trim` / `cut_clips` -> transitions (CrossDissolve only
//! renders) -> titles (plain / lower-third) -> Ken Burns as a
//! keyframed zoom/pan plan -> audio curves (`fade_in` /
//! `fade_out`, linear segments) -> review (bar 8/10, max 3
//! rounds) -> render preset (reels / shorts / hd-1080p) ->
//! render plan (steps as data, never executed) -> mark rendered
//! -> verify from a caller-measured duration (±150 ms) ->
//! deliver.
//!
//! DEDUP at merge: the work dir's own `PitiviError` /
//! `PitiviErrorKind` (the 7 MCP kinds 1:1, with free `input` /
//! `unsupported` / `not_measured` constructors) and its
//! `Result` alias were dropped for the crate's single
//! `driver_common::DriverError` and `rust_form::Result`
//! (`Cancelled` messages are lost — `DriverError::Cancelled`
//! is a unit variant, motion-design precedent). The work dir's
//! `ReviewGate` was dropped for the crate's shared
//! `rust_form::ReviewGate` (bar 8, max 3 rounds); the 3rd
//! failed round is `Cancelled`, as the work dir's gate did
//! (the shared gate refuses a 4th round as `Unsupported`,
//! mapped back to `Cancelled` here — the per-module
//! `PitiviProject::review` keeps that mapping). Kept
//! module-local (genuinely different shapes, not duplicates):
//! `PitiviTimeline` / `Layer` / `Clip` / `Transition` /
//! `TitleClip` / `AudioCurve` / `KeyframeCurve` (a GES-shaped
//! timeline, not Timeline v0.2's RationalTime model), `Effect`
//! (Ken Burns + effect keyframes as data), `RenderPreset` /
//! `RenderPlan` / `RenderStep` (Pitivi's render dialog, not the
//! crate's `tools::export::Preset`).
//!
//! Honest refusals, never faked: `track_object` (needs
//! OpenCV_contrib), `detect_beats` (needs librosa), `auto_align`
//! (needs audio correlation), `import_nested_timeline` (needs
//! GES XGES), `render_with_ges` (needs GStreamer Editing
//! Services — not available in this VM), non-CrossDissolve
//! transitions in the render plan (SMPTE wipe / Other are
//! refused, with the kind named), unmeasured durations
//! (`NotMeasured`, never a guessed pass).

pub mod effects;
pub mod pitivi;
pub mod project;
pub mod titler;

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use effects::Effect;
use pitivi::{
    AudioCurve, Clip, ClipKind, Layer, LayerKind, TitleClip, Transition, TransitionKind,
};
use project::{PitiviProject, ProjectStage, RenderPlan, RenderPreset};

/// One Pitivi run: import -> layers -> clips -> edits -> titles
/// -> Ken Burns -> audio curves -> review -> preset -> render
/// plan -> verify -> deliver.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PitiviRequest {
    pub name: String,
    /// Timeline frame rate (e.g. 30.0).
    pub fps: f64,
    /// Media paths for the library.
    #[serde(default)]
    pub media: Vec<String>,
    /// Layers ({id, kind "video"|"audio"}).
    #[serde(default)]
    pub layers: Vec<LayerInput>,
    /// Clips ({layer, id, kind "video"|"audio"|"solid_colour"|
    /// "image", source, start_ms, duration_ms, link_to?}).
    #[serde(default)]
    pub clips: Vec<ClipInput>,
    /// Splits ({layer, clip_id, at_ms}).
    #[serde(default)]
    pub splits: Vec<SplitInput>,
    /// Ripple trims ({layer, clip_id, new_duration_ms}).
    #[serde(default)]
    pub ripple_trims: Vec<RippleTrimInput>,
    /// Roll trims ({layer, first_clip_id, delta_ms}).
    #[serde(default)]
    pub roll_trims: Vec<RollTrimInput>,
    /// Transitions ({layer, kind "cross_dissolve"|"smpte_wipe"|
    /// "other", duration_ms, from_clip, to_clip}).
    #[serde(default)]
    pub transitions: Vec<TransitionInput>,
    /// Titles ({id, text, start_ms, duration_ms}).
    #[serde(default)]
    pub titles: Vec<TitleInput>,
    /// Ken Burns ({clip_id, start_scale, end_scale, duration_ms}).
    #[serde(default)]
    pub ken_burns: Vec<KenBurnsInput>,
    /// Audio curves ({kind "fade_in"|"fade_out", clip_id, ms,
    /// end_ms?}).
    #[serde(default)]
    pub audio_curves: Vec<AudioCurveInput>,
    /// Review scores 0..=10; a pass needs >= 8 and ends the loop.
    #[serde(default)]
    pub review_scores: Vec<u8>,
    /// Render preset: reels | shorts | hd_1080p.
    pub preset: String,
    /// Caller-measured render duration in ms for delivery.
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
pub struct LayerInput {
    pub id: String,
    pub kind: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ClipInput {
    pub layer: String,
    pub id: String,
    pub kind: String,
    pub source: String,
    pub start_ms: u64,
    pub duration_ms: u64,
    #[serde(default)]
    pub link_to: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SplitInput {
    pub layer: String,
    pub clip_id: String,
    pub at_ms: u64,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct RippleTrimInput {
    pub layer: String,
    pub clip_id: String,
    pub new_duration_ms: u64,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct RollTrimInput {
    pub layer: String,
    pub first_clip_id: String,
    pub delta_ms: i64,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct TransitionInput {
    pub layer: String,
    pub kind: String,
    pub duration_ms: u64,
    pub from_clip: String,
    pub to_clip: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct TitleInput {
    pub id: String,
    pub text: String,
    pub start_ms: u64,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct KenBurnsInput {
    pub clip_id: String,
    pub start_scale: f32,
    pub end_scale: f32,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct AudioCurveInput {
    /// fade_in | fade_out.
    pub kind: String,
    pub clip_id: String,
    /// Fade length in ms (fade_in) or fade-out end time in ms
    /// (fade_out).
    pub ms: u64,
    /// Fade-out length in ms (fade_out only).
    #[serde(default)]
    pub end_ms: Option<u64>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PitiviResult {
    pub stage: String,
    pub steps: usize,
    pub total_ms: u64,
    pub titles: usize,
    #[serde(default)]
    pub split_ids: Vec<String>,
    pub verified: bool,
    /// The five refused operations, with their MCP kinds.
    pub refusals: Vec<String>,
    pub delivered: bool,

    #[serde(default)]
    pub real_output: Option<crate::rust_form::real_render::RealOutput>,
}

fn parse_layer_kind(kind: &str) -> Result<LayerKind> {
    match kind {
        "video" => Ok(LayerKind::Video),
        "audio" => Ok(LayerKind::Audio),
        other => Err(DriverError::Input(format!(
            "unknown pitivi layer kind {other:?} (want video|audio)"
        ))),
    }
}

fn parse_clip_kind(kind: &str) -> Result<ClipKind> {
    match kind {
        "video" => Ok(ClipKind::Video),
        "audio" => Ok(ClipKind::Audio),
        "solid_colour" => Ok(ClipKind::SolidColour),
        "image" => Ok(ClipKind::Image),
        other => Err(DriverError::Input(format!(
            "unknown pitivi clip kind {other:?} (want video|audio|solid_colour|image)"
        ))),
    }
}

fn parse_transition_kind(kind: &str) -> Result<TransitionKind> {
    match kind {
        "cross_dissolve" => Ok(TransitionKind::CrossDissolve),
        "smpte_wipe" => Ok(TransitionKind::SmpteWipe),
        "other" => Ok(TransitionKind::Other),
        other => Err(DriverError::Input(format!(
            "unknown pitivi transition kind {other:?} (want cross_dissolve|smpte_wipe|other)"
        ))),
    }
}

fn parse_preset(preset: &str) -> Result<RenderPreset> {
    match preset {
        "reels" => Ok(RenderPreset::reels()),
        "shorts" => Ok(RenderPreset::shorts()),
        "hd_1080p" => Ok(RenderPreset::hd_1080p()),
        other => Err(DriverError::Input(format!(
            "unknown pitivi preset {other:?} (want reels|shorts|hd_1080p)"
        ))),
    }
}

pub fn run_pitivi(mut req: PitiviRequest) -> Result<PitiviResult> {
    // Round 3 execute_real: caller frames/clips/source rendered
    // for real via the shared renderer; default plan unchanged.
    let real_output = crate::rust_form::real_render::execute_generic(
        "pitivi", req.execute_real, &req.source_path, &req.output_path,
        &req.work_dir, &req.real_frames, &req.real_clips,
        &req.real_transitions, &req.audio_path, req.real_width,
        req.real_height, req.real_vertical, &req.real_effects)?;
    if let Some(r) = &real_output { req.measured_ms = Some(r.duration_ms); }
    if req.review_scores.is_empty() {
        return Err(DriverError::Input(
            "pitivi needs at least one review score (bar 8/10)".to_string(),
        ));
    }
    let mut project = PitiviProject::new(&req.name, req.fps)?;
    let media: Vec<&str> = req.media.iter().map(String::as_str).collect();
    project.import_media(&media)?;
    for l in req.layers {
        project
            .timeline
            .add_layer(Layer::new(&l.id, parse_layer_kind(&l.kind)?));
    }
    for c in req.clips {
        let mut clip = Clip::new(
            &c.id,
            parse_clip_kind(&c.kind)?,
            &c.source,
            c.start_ms,
            c.duration_ms,
        );
        clip.linked_to = c.link_to;
        project.add_clip(&c.layer, clip)?;
    }
    let mut split_ids: Vec<String> = Vec::new();
    for s in req.splits {
        let (left, right) = project.timeline.split_clip(&s.layer, &s.clip_id, s.at_ms)?;
        split_ids.push(left.id);
        split_ids.push(right.id);
    }
    for t in req.ripple_trims {
        project
            .timeline
            .ripple_trim_end(&t.layer, &t.clip_id, t.new_duration_ms)?;
    }
    for t in req.roll_trims {
        project
            .timeline
            .roll_trim(&t.layer, &t.first_clip_id, t.delta_ms)?;
    }
    for t in req.transitions {
        project.add_transition(
            &t.layer,
            Transition {
                kind: parse_transition_kind(&t.kind)?,
                duration_ms: t.duration_ms,
                from_clip: t.from_clip,
                to_clip: t.to_clip,
            },
        )?;
    }
    for t in req.titles {
        project.add_title(TitleClip::new(&t.id, &t.text, t.start_ms, t.duration_ms))?;
    }
    for k in req.ken_burns {
        project.add_effect(
            &k.clip_id,
            Effect::ken_burns(k.start_scale, k.end_scale, k.duration_ms)?,
        )?;
    }
    for c in req.audio_curves {
        let curve = match c.kind.as_str() {
            "fade_in" => AudioCurve::fade_in(&c.clip_id, c.ms)?,
            "fade_out" => AudioCurve::fade_out(
                &c.clip_id,
                c.ms,
                c.end_ms.ok_or_else(|| {
                    DriverError::Input(
                        "pitivi fade_out needs end_ms (fade length)".to_string(),
                    )
                })?,
            )?,
            other => {
                return Err(DriverError::Input(format!(
                    "unknown pitivi audio curve kind {other:?} (want fade_in|fade_out)"
                )))
            }
        };
        project.add_audio_curve(curve)?;
    }
    for score in req.review_scores {
        if project.review(score)? {
            break;
        }
    }
    project.set_preset(parse_preset(&req.preset)?)?;
    let plan: RenderPlan = project.render_plan()?;
    let total_ms = plan.total_ms;
    let steps = plan.steps.len();
    let titles = plan.titles.len();
    let measured = req.measured_ms.ok_or_else(|| {
        DriverError::NotMeasured(
            "pitivi needs a caller-measured render duration to verify delivery".to_string(),
        )
    })?;
    project.mark_rendered(measured)?;
    let verified = project.verify()?;
    // The five refused operations, recorded as kinds (never faked).
    let refusals: Vec<String> = [
        project.track_object(),
        project.detect_beats(),
        project.auto_align(),
        project.import_nested_timeline(),
        project.render_with_ges(),
    ]
    .iter()
    .map(|r| match r {
        Ok(()) => "ok".to_string(),
        Err(e) => e.mcp_kind().to_string(),
    })
    .collect();
    project.deliver()?;
    Ok(PitiviResult {
        stage: format!("{:?}", project.stage),
        steps,
        total_ms,
        titles,
        split_ids,
        verified,
        refusals,
        delivered: project.stage == ProjectStage::Delivered,
            real_output,
    })
}

#[cfg(test)]
mod wrapper_tests {
    use super::*;

    fn sample_request() -> PitiviRequest {
        PitiviRequest {
            name: "pitivi-demo".to_string(),
            fps: 30.0,
            media: vec!["a.mp4".to_string()],
            layers: vec![
                LayerInput {
                    id: "v1".to_string(),
                    kind: "video".to_string(),
                },
                LayerInput {
                    id: "a1".to_string(),
                    kind: "audio".to_string(),
                },
            ],
            clips: vec![
                ClipInput {
                    layer: "v1".to_string(),
                    id: "c1".to_string(),
                    kind: "video".to_string(),
                    source: "a.mp4".to_string(),
                    start_ms: 0,
                    duration_ms: 4000,
                    link_to: Some("a1c".to_string()),
                },
                ClipInput {
                    layer: "a1".to_string(),
                    id: "a1c".to_string(),
                    kind: "audio".to_string(),
                    source: "a.mp4".to_string(),
                    start_ms: 0,
                    duration_ms: 4000,
                    link_to: Some("c1".to_string()),
                },
                ClipInput {
                    layer: "v1".to_string(),
                    id: "c2".to_string(),
                    kind: "video".to_string(),
                    source: "a.mp4".to_string(),
                    start_ms: 4000,
                    duration_ms: 2000,
                    link_to: None,
                },
            ],
            splits: vec![SplitInput {
                layer: "v1".to_string(),
                clip_id: "c1".to_string(),
                at_ms: 2000,
            }],
            ripple_trims: vec![],
            roll_trims: vec![],
            transitions: vec![TransitionInput {
                layer: "v1".to_string(),
                kind: "cross_dissolve".to_string(),
                duration_ms: 500,
                from_clip: "c1-b".to_string(),
                to_clip: "c2".to_string(),
            }],
            titles: vec![TitleInput {
                id: "t1".to_string(),
                text: "Hello".to_string(),
                start_ms: 1000,
                duration_ms: 2000,
            }],
            ken_burns: vec![KenBurnsInput {
                clip_id: "c2".to_string(),
                start_scale: 1.0,
                end_scale: 1.5,
                duration_ms: 2000,
            }],
            audio_curves: vec![AudioCurveInput {
                kind: "fade_in".to_string(),
                clip_id: "a1c".to_string(),
                ms: 500,
                end_ms: None,
            }],
            review_scores: vec![9],
            preset: "hd_1080p".to_string(),
            measured_ms: Some(6000),
                    execute_real: false, source_path: None, output_path: None,
            work_dir: None, real_frames: Vec::new(), real_clips: Vec::new(),
            real_transitions: Vec::new(), audio_path: None,
            real_width: None, real_height: None, real_vertical: false, real_effects: Vec::new(),
}
    }

    #[test]
    fn pitivi_full_flow_delivers() {
        let r = run_pitivi(sample_request()).unwrap();
        assert_eq!(r.stage, "Delivered");
        assert_eq!(r.split_ids, vec!["c1-a".to_string(), "c1-b".to_string()]);
        assert_eq!(r.total_ms, 6000);
        assert_eq!(r.steps, 3); // c1-a, c1-b, c2 on the video layer
        assert_eq!(r.titles, 1);
        assert!(r.verified);
        assert_eq!(r.refusals, vec!["unsupported"; 5]);
        assert!(r.delivered);
    }

    #[test]
    fn pitivi_split_off_frame_is_refused() {
        let mut req = sample_request();
        req.splits[0].at_ms = 2010;
        assert!(run_pitivi(req).is_err());
    }

    #[test]
    fn pitivi_smpte_wipe_is_refused_in_render_plan() {
        let mut req = sample_request();
        req.transitions[0].kind = "smpte_wipe".to_string();
        assert!(run_pitivi(req).is_err());
    }
}
