//! DaVinci Resolve wrapper (merge round 13 prep).
//!
//! Rust-form workflow shape, NOT a port of DaVinci Resolve's code.
//! Resolve is proprietary (Blackmagic Design); no Resolve code,
//! binary, preset, LUT, template or project file was copied,
//! vendored, installed or executed. The shape modelled here is
//! Resolve's page model (eight pages over one shared timeline) and
//! its node-based colour graph, as data and state machines.
//!
//! This module sits beside the existing `resolve_adapter` (the
//! davinci-resolve-mcp tool router) and must not be conflated with
//! it: `resolve_adapter` routes MCP tool names, `davinci_resolve`
//! is the application's page/node workflow shape. CLI command name:
//! `davinci-resolve`.
//!
//! Shape: media import -> append to the shared single-track
//! timeline (cut / cross-dissolve) -> colour node graph (starter
//! tree or empty grade) -> optional Fusion plan -> Fairlight mix
//! plan (one track, -14 LUFS) -> review gate (bar 8/10, max 3
//! rounds) -> deliver queue receipt, verified only from a
//! caller-supplied measured duration (+/-150 ms).
//!
//! Honest refusals (`Unsupported`, never called): render,
//! transcribe, Neural Engine features, noise reduction, HDR,
//! scripting, `.drp` import, Photo page, collaboration, multicam,
//! multi-track video/audio, clip speed != 1.0, transitions other
//! than cut/cross-dissolve, Studio-only FX / Magic Mask, Fusion
//! keying/tracking/3D/particles/Krokodove, Dolby Atmos / Voice
//! Isolation / ADR / Foley / audio plugins, deliver above the
//! Free-edition UHD/60 fps caps, HDR/IMF/DCP/H.266 delivery,
//! render/upload from the deliver queue. A missing caller LUT is
//! `NotMeasured`; an unmeasured deliver job is `NotMeasured`.
//!
//! DEDUP at merge: the work dir's local `Error`/`ErrorKind`/`Result`
//! and local `ReviewGate` are dropped — errors are the crate's
//! single `driver_common::DriverError` (`Cancelled` is a unit
//! variant, so cancelled messages are not preserved) and review is
//! the shared `rust_form::ReviewGate`. Reels/shorts/tiktok preset
//! dimensions/caps come from `tools::export::lookup_preset` (an
//! unknown preset is therefore `Unsupported`); `Master` (UHD/60)
//! and `Custom` stay local because the shared table has no such
//! shape. `Timeline` stays module-local (millisecond single-track
//! append/smart-insert model, opentake precedent).

pub mod color;
pub mod deliver;
pub mod fairlight;
pub mod fusion;
pub mod project;

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use crate::tools::export::lookup_preset;
use color::ColorNodeGraph;
use deliver::{DeliverJob, DeliverPreset};
use fairlight::{AudioRole, AudioTrackPlan, FairlightMix};
use fusion::{FusionGraph, FusionNode, FusionNodeKind, ParamTrack};
use project::{ClipKind, MediaClip, Page, ResolveProject, TransitionKind};

pub use color::{
    BlendMode as DrBlendMode, ColorNode as DrColorNode, ColorNodeGraph as DrColorNodeGraph,
    ColorOp as DrColorOp, CurveSet as DrCurveSet, Key as DrKey, NodeKind as DrNodeKind,
    Wheel as DrWheel,
};
pub use deliver::{
    DeliverJob as DrDeliverJob, DeliverPreset as DrDeliverPreset, DeliverQueue as DrDeliverQueue,
};
pub use fairlight::{
    AudioRole as DrAudioRole, AudioTrackPlan as DrAudioTrackPlan, FairlightMix as DrFairlightMix,
};
pub use fusion::{
    FusionGraph as DrFusionGraph, FusionNode as DrFusionNode,
    FusionNodeKind as DrFusionNodeKind, ParamTrack as DrParamTrack,
};
pub use project::{
    ClipKind as DrClipKind, MediaBin as DrMediaBin, MediaClip as DrMediaClip,
    MediaPool as DrMediaPool, Page as DrPage, ProjectState as DrProjectState,
    ResolveProject as DrProject, SmartBin as DrSmartBin, Timeline as DrTimeline,
    TimelineClip as DrTimelineClip, TransitionKind as DrTransitionKind,
};

/// Review bar: delivery needs a review score of at least 8/10,
/// with at most 3 review rounds (shared `ReviewGate` defaults).
pub const REVIEW_BAR: u8 = 8;
pub const MAX_REVIEW_ROUNDS: u8 = 3;

fn default_video() -> String {
    "video".to_string()
}
fn default_speed() -> f64 {
    1.0
}
fn default_cut() -> String {
    "cut".to_string()
}
fn default_starter() -> String {
    "starter".to_string()
}
fn default_loudness() -> f32 {
    -14.0
}
fn default_one() -> usize {
    1
}
fn default_frame() -> u64 {
    15
}
fn default_reels() -> String {
    "reels".to_string()
}

/// One media-pool clip, as written in the CLI spec. `kind` is
/// `video` | `audio` | `image` (default `video`).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct DavinciResolveClipSpec {
    pub name: String,
    pub duration_ms: u64,
    #[serde(default = "default_video")]
    pub kind: String,
    #[serde(default)]
    pub tags: Vec<String>,
}

/// One timeline append, as written in the CLI spec. `transition`
/// is `cut` | `cross_dissolve` | `wipe` | `push`; only cut and
/// cross-dissolve render — wipe/push are refused `unsupported`.
/// `speed` must be 1.0.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct DavinciResolveAppendSpec {
    pub clip: String,
    #[serde(default = "default_speed")]
    pub speed: f64,
    #[serde(default = "default_cut")]
    pub transition: String,
    #[serde(default)]
    pub overlap_ms: u64,
}

/// One Fusion parameter track: keyframes as `[frame, value]` pairs.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct DavinciResolveParamSpec {
    pub name: String,
    #[serde(default)]
    pub keys: Vec<(u64, f64)>,
}

/// One Fusion node plan entry. `kind` is `merge` | `transform` |
/// `text` | `blur` | `glow` | `keyer` | `tracker` | `text_3d` |
/// `particles` | `krokodove` (the last five are refused
/// `unsupported` by name); any other name is kept as data.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct DavinciResolveFusionSpec {
    pub label: String,
    pub kind: String,
    #[serde(default)]
    pub params: Vec<DavinciResolveParamSpec>,
}

/// One DaVinci Resolve project run: import -> edit -> colour ->
/// (Fusion plan) -> mix -> review -> deliver.
///
/// `color` is `starter` (the 5-node starter tree) or `empty`
/// (a legal empty grade). `preset` is `reels` | `shorts` |
/// `tiktok` | `master` | `custom` (custom needs
/// `width`/`height`/`fps`; `hdr`/`format` default SDR/`mp4`).
/// `operation`, when set, names a refused operation instead of
/// running the pipeline: `render` | `transcribe` |
/// `neural_engine` | `noise_reduction` | `hdr` | `scripting` |
/// `import_drp` | `photo` | `collaboration` | `multicam`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct DavinciResolveRequest {
    pub name: String,
    #[serde(default)]
    pub clips: Vec<DavinciResolveClipSpec>,
    /// Appends in order; empty means append every clip with a cut.
    #[serde(default)]
    pub appends: Vec<DavinciResolveAppendSpec>,
    #[serde(default = "default_starter")]
    pub color: String,
    #[serde(default)]
    pub fusion: Vec<DavinciResolveFusionSpec>,
    /// Frame at which the Fusion plan's parameter state is read.
    #[serde(default = "default_frame")]
    pub fusion_frame: u64,
    #[serde(default = "default_loudness")]
    pub loudness_target_lufs: f32,
    /// Audio tracks in the mix plan; more than 1 is refused.
    #[serde(default = "default_one")]
    pub audio_tracks: usize,
    /// Review scores 0..=10 in order (pass needs >= 8, max 3 rounds).
    #[serde(default)]
    pub review_scores: Vec<u32>,
    #[serde(default = "default_reels")]
    pub preset: String,
    #[serde(default)]
    pub output: Option<String>,
    /// Caller-measured deliver duration in ms (absent: not_measured).
    #[serde(default)]
    pub measured_ms: Option<u64>,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
    #[serde(default)]
    pub fps: Option<u32>,
    #[serde(default)]
    pub hdr: bool,
    #[serde(default)]
    pub format: Option<String>,
    #[serde(default)]
    pub operation: Option<String>,

    #[serde(default)]
    pub execute_real: bool,
    #[serde(default)]
    pub source_path: Option<String>,
    #[serde(default)]
    pub output_path: Option<String>,
    #[serde(default)]
    pub work_dir: Option<String>,
    /// Extra validated render effects, applied after the colour
    /// approximation (see real_render::RealEffect).
    #[serde(default)]
    pub real_effects: Vec<crate::rust_form::real_render::RealEffect>,
    /// Apply the labelled ffmpeg approximation of the colour
    /// graph in execute_real renders (default true when a colour
    /// graph is selected; false renders caller media ungraded).
    #[serde(default = "default_true")]
    pub color_approx: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct DavinciResolveResult {
    pub name: String,
    pub state: String,
    pub page: String,
    /// The eight pages, in page order (Photo included, refused).
    pub pages: Vec<String>,
    pub duration_ms: u64,
    pub timeline_clips: usize,
    pub color_nodes: usize,
    pub color_enabled: usize,
    pub color_warnings: Vec<String>,
    pub fusion_nodes: usize,
    /// Fusion parameter state at `fusion_frame`, `"label.param=value"`.
    pub fusion_state: Vec<String>,
    pub audio_tracks: usize,
    pub loudness_target_lufs: f32,
    pub mix_warnings: Vec<String>,
    pub review_rounds: u8,
    pub review_passed: bool,
    pub preset: String,
    /// Deliver receipts, verified from the measured duration.
    pub receipts: Vec<String>,
    #[serde(default)]
    pub real_output: Option<crate::rust_form::real_render::RealOutput>,
    /// Labelled colour approximation applied in the real render
    /// (per-node mapping notes); None in plan mode / ungraded.
    #[serde(default)]
    pub color_approx: Option<String>,
}

fn parse_clip_kind(kind: &str) -> Result<ClipKind> {
    match kind {
        "video" | "Video" => Ok(ClipKind::Video),
        "audio" | "Audio" => Ok(ClipKind::Audio),
        "image" | "Image" => Ok(ClipKind::Image),
        other => Err(DriverError::Input(format!(
            "unknown clip kind {other:?} (video | audio | image)"
        ))),
    }
}

fn parse_transition(spec: &DavinciResolveAppendSpec) -> Result<TransitionKind> {
    match spec.transition.as_str() {
        "cut" | "Cut" => Ok(TransitionKind::Cut),
        "cross_dissolve" | "crossdissolve" | "CrossDissolve" => {
            Ok(TransitionKind::CrossDissolve { overlap_ms: spec.overlap_ms })
        }
        "wipe" | "Wipe" => Ok(TransitionKind::Wipe),
        "push" | "Push" => Ok(TransitionKind::Push),
        other => Err(DriverError::Input(format!(
            "unknown transition {other:?} (cut | cross_dissolve | wipe | push)"
        ))),
    }
}

fn parse_fusion_kind(kind: &str) -> FusionNodeKind {
    match kind {
        "merge" => FusionNodeKind::Merge,
        "transform" => FusionNodeKind::Transform,
        "text" => FusionNodeKind::Text,
        "blur" => FusionNodeKind::Blur,
        "glow" => FusionNodeKind::Glow,
        "keyer" => FusionNodeKind::Keyer,
        "tracker" => FusionNodeKind::Tracker,
        "text_3d" | "text3d" => FusionNodeKind::Text3d,
        "particles" => FusionNodeKind::Particles,
        "krokodove" => FusionNodeKind::Krokodove,
        other => FusionNodeKind::Other(other.to_string()),
    }
}

fn parse_preset(req: &DavinciResolveRequest) -> Result<DeliverPreset> {
    match req.preset.as_str() {
        // Shared preset table is the authority for these three
        // (dimensions + duration caps); unknown names fall through
        // to `lookup_preset`, which refuses them `Unsupported`.
        "reels" => {
            lookup_preset("reels")?;
            Ok(DeliverPreset::Reels)
        }
        "shorts" => {
            lookup_preset("shorts")?;
            Ok(DeliverPreset::Shorts)
        }
        "tiktok" => {
            lookup_preset("tiktok")?;
            Ok(DeliverPreset::Tiktok)
        }
        "master" => Ok(DeliverPreset::Master),
        "custom" => {
            let (Some(width), Some(height), Some(fps)) = (req.width, req.height, req.fps)
            else {
                return Err(DriverError::Input(
                    "custom preset needs width, height and fps".to_string(),
                ));
            };
            Ok(DeliverPreset::Custom {
                width,
                height,
                fps,
                hdr: req.hdr,
                format: req.format.clone().unwrap_or_else(|| "mp4".to_string()),
            })
        }
        other => {
            lookup_preset(other)?;
            Err(DriverError::Input(format!("unknown deliver preset {other:?}")))
        }
    }
}

/// A named refused operation, dispatched to the project's refusal
/// table. Every arm is `Unsupported`; an unknown name is `Input`.
fn run_refused_operation(project: &ResolveProject, operation: &str) -> Result<()> {
    match operation {
        "render" => project.render(),
        "transcribe" => project.transcribe(),
        "neural_engine" => project.neural_engine("Magic Mask"),
        "noise_reduction" => project.noise_reduction(),
        "hdr" => project.hdr(),
        "scripting" => project.scripting(),
        "import_drp" => project.import_project_file("project.drp"),
        "photo" => project.photo_operation("grade still"),
        "collaboration" => project.collaboration(),
        "multicam" => project.timeline.multicam(),
        other => Err(DriverError::Input(format!(
            "unknown operation {other:?} (render | transcribe | neural_engine | \
             noise_reduction | hdr | scripting | import_drp | photo | \
             collaboration | multicam)"
        ))),
    }
}

pub fn run_davinci_resolve(mut req: DavinciResolveRequest) -> Result<DavinciResolveResult> {
    // execute_real: render deliver preset from caller media; clip
    // durations lay out sequential ranges on source_path (or each
    // clip name as a file when source_path absent). Measured
    // duration comes from the rendered file.
    let real_output = if req.execute_real && req.operation.is_none() {
        use crate::rust_form::real_render::*;
        let mut offset = 0u64;
        let clips: Vec<RealClip> = req.clips.iter().map(|c| {
            let source = req.source_path.clone().unwrap_or_else(|| c.name.clone());
            let clip = RealClip { source, start_ms: offset,
                end_ms: offset + c.duration_ms };
            offset += c.duration_ms; clip }).collect();
        let vertical = matches!(req.preset.as_str(), "reels" | "shorts" | "tiktok");
        // Append cross-dissolves render via xfade (round 3);
        // wipe/push stay refused by the plan validation below.
        let mut transitions = vec![RealTransition {
            kind: "cut".to_string(), duration_ms: 0 };
            clips.len().saturating_sub(1)];
        for (i, a) in req.appends.iter().enumerate() {
            if i > 0 && i - 1 < transitions.len()
                && matches!(a.transition.as_str(),
                    "cross_dissolve" | "crossdissolve" | "CrossDissolve") {
                transitions[i - 1] = RealTransition {
                    kind: "cross_dissolve".to_string(),
                    duration_ms: a.overlap_ms };
            }
        }
        // Colour: labelled ffmpeg approximation of the selected
        // graph (starter tree by default), then caller effects.
        let (mut effects, color_approx) = if req.color_approx {
            let graph = match req.color.as_str() {
                "starter" => ColorNodeGraph::starter_tree(),
                "empty" | "none" => ColorNodeGraph::new(),
                other => return Err(DriverError::Input(format!(
                    "unknown color graph {other:?} (starter | empty)"))),
            };
            let (fx, notes) = graph.approx_effects()?;
            let label = if notes.is_empty() { None } else {
                Some(format!(
                    "ffmpeg approximation of the colour graph (NOT a Resolve grade): {}",
                    notes.join("; ")))
            };
            (fx, label)
        } else {
            (Vec::new(), None)
        };
        effects.extend(req.real_effects.iter().cloned());
        let out = output_file(&req.output_path.clone().or_else(|| req.output.clone()),
            &req.work_dir, "davinci-resolve.mp4")?;
        let rendered = render_clips(&clips, &[], &RenderOpts { vertical,
            width: req.width, height: req.height, transitions, effects,
            ..Default::default() }, &out, "davinci-resolve")?;
        req.measured_ms = Some(rendered.duration_ms);
        (Some(rendered), color_approx)
    } else { (None, None) };
    let (real_output, color_approx) = real_output;
    let mut project = ResolveProject::new(&req.name);
    if let Some(operation) = &req.operation {
        run_refused_operation(&project, operation)?;
        return Err(DriverError::Input(format!(
            "operation {operation:?} unexpectedly succeeded; it must stay refused"
        )));
    }

    for spec in &req.clips {
        let mut clip = MediaClip::new(&spec.name, spec.duration_ms, parse_clip_kind(&spec.kind)?);
        for tag in &spec.tags {
            clip = clip.with_tag(tag);
        }
        project.import_media(clip)?;
    }
    if req.appends.is_empty() {
        for spec in &req.clips {
            project.append_clip(&spec.name, 1.0, TransitionKind::Cut)?;
        }
    } else {
        for spec in &req.appends {
            project.append_clip(&spec.clip, spec.speed, parse_transition(spec)?)?;
        }
    }
    let duration_ms = project.timeline.duration_ms();
    let timeline_clips = project.timeline.clips.len();

    let graph = match req.color.as_str() {
        "starter" => ColorNodeGraph::starter_tree(),
        "empty" | "none" => ColorNodeGraph::new(),
        other => {
            return Err(DriverError::Input(format!(
                "unknown color graph {other:?} (starter | empty)"
            )))
        }
    };
    let color_warnings = project.set_color_graph(graph)?;
    let color_nodes = project.color.nodes.len();
    let color_enabled = project.color.enabled_count();

    // Fusion plan as data; frame state is a pure function of frame.
    let mut fusion = FusionGraph::new();
    let mut previous: Option<usize> = None;
    for spec in &req.fusion {
        let mut node = FusionNode::new(&spec.label, parse_fusion_kind(&spec.kind));
        for param in &spec.params {
            node = node.with_param(ParamTrack {
                name: param.name.clone(),
                keys: param.keys.clone(),
            });
        }
        let index = fusion.add_node(node);
        if let Some(prev) = previous {
            fusion.link(prev, index)?;
        }
        previous = Some(index);
    }
    let fusion_state: Vec<String> = fusion
        .frame_state(req.fusion_frame)?
        .iter()
        .map(|(label, param, value)| format!("{label}.{param}={value}"))
        .collect();
    let fusion_nodes = fusion.nodes.len();
    project.fusion = fusion;

    let mut mix = FairlightMix::default();
    mix.loudness_target_lufs = req.loudness_target_lufs;
    mix.tracks.truncate(req.audio_tracks.min(1));
    while mix.tracks.len() < req.audio_tracks {
        let label = format!("A{}", mix.tracks.len() + 1);
        mix.tracks.push(AudioTrackPlan::new(label, AudioRole::Music));
    }
    let mix_warnings = project.set_fairlight_mix(mix)?;

    for score in &req.review_scores {
        if project.review(*score)? {
            break;
        }
    }

    let preset = parse_preset(&req)?;
    let output = req
        .output
        .clone()
        .unwrap_or_else(|| format!("{}.mp4", preset.as_str()));
    project.deliver.add_job(DeliverJob {
        preset,
        output,
        expected_duration_ms: duration_ms,
        measured_duration_ms: req.measured_ms,
    })?;
    let receipts = project.deliver()?;

    Ok(DavinciResolveResult {
        name: project.name.clone(),
        state: project.state.as_str().to_string(),
        page: project.page.as_str().to_string(),
        pages: Page::ALL.iter().map(|p| p.as_str().to_string()).collect(),
        duration_ms,
        timeline_clips,
        color_nodes,
        color_enabled,
        color_warnings,
        fusion_nodes,
        fusion_state,
        audio_tracks: project.audio.tracks.len(),
        loudness_target_lufs: project.audio.loudness_target_lufs,
        mix_warnings,
        review_rounds: project.review.rounds_used,
        review_passed: project.review_passed(),
        preset: req.preset.clone(),
        receipts,
        real_output,
        color_approx,
    })
}

#[cfg(test)]
mod wrapper_tests {
    use super::*;

    /// The work dir's demo, as a CLI spec: two clips, a 500 ms
    /// cross-dissolve, the starter grade, a Fusion title plan, the
    /// default -14 LUFS mix, review 6/10 then 9/10, reels delivery
    /// measured at 3543 ms against the 3500 ms timeline.
    fn demo_request() -> DavinciResolveRequest {
        DavinciResolveRequest {
            name: "demo".to_string(),
            clips: vec![
                DavinciResolveClipSpec {
                    name: "a.mp4".to_string(),
                    duration_ms: 2000,
                    kind: "video".to_string(),
                    tags: vec!["hero".to_string()],
                },
                DavinciResolveClipSpec {
                    name: "b.mp4".to_string(),
                    duration_ms: 2000,
                    kind: "video".to_string(),
                    tags: Vec::new(),
                },
            ],
            appends: vec![
                DavinciResolveAppendSpec {
                    clip: "a.mp4".to_string(),
                    speed: 1.0,
                    transition: "cut".to_string(),
                    overlap_ms: 0,
                },
                DavinciResolveAppendSpec {
                    clip: "b.mp4".to_string(),
                    speed: 1.0,
                    transition: "cross_dissolve".to_string(),
                    overlap_ms: 500,
                },
            ],
            color: "starter".to_string(),
            fusion: vec![DavinciResolveFusionSpec {
                label: "Title".to_string(),
                kind: "text".to_string(),
                params: vec![DavinciResolveParamSpec {
                    name: "opacity".to_string(),
                    keys: vec![(0, 0.0), (30, 1.0)],
                }],
            }],
            fusion_frame: 15,
            loudness_target_lufs: -14.0,
            audio_tracks: 1,
            review_scores: vec![6, 9],
            preset: "reels".to_string(),
            output: Some("reels.mp4".to_string()),
            measured_ms: Some(3543),
            width: None,
            height: None,
            fps: None,
            hdr: false,
            format: None,
            operation: None,
            execute_real: false, source_path: None, output_path: None, work_dir: None,
            real_effects: Vec::new(), color_approx: true,
        }
    }

    #[test]
    fn davinci_resolve_demo_delivers() {
        let r = run_davinci_resolve(demo_request()).unwrap();
        assert_eq!(r.state, "delivered");
        assert_eq!(r.page, "deliver");
        assert_eq!(r.pages.len(), 8);
        // 2000 + 2000 - 500 cross-dissolve overlap.
        assert_eq!(r.duration_ms, 3500);
        assert_eq!(r.timeline_clips, 2);
        assert_eq!((r.color_nodes, r.color_enabled), (5, 5));
        assert!(r.color_warnings.is_empty());
        assert_eq!(r.fusion_state, vec!["Title.opacity=0.5".to_string()]);
        assert_eq!((r.audio_tracks, r.loudness_target_lufs), (1, -14.0));
        assert_eq!((r.review_rounds, r.review_passed), (2, true));
        assert_eq!(r.receipts.len(), 1);
        assert!(r.receipts[0].contains("reels 1080x1920@30 measured 3543 ms"));
    }

    #[test]
    fn davinci_resolve_render_operation_is_unsupported() {
        let mut req = demo_request();
        req.operation = Some("render".to_string());
        assert_eq!(run_davinci_resolve(req).unwrap_err().mcp_kind(), "unsupported");
    }

    #[test]
    fn davinci_resolve_photo_operation_is_unsupported() {
        let mut req = demo_request();
        req.operation = Some("photo".to_string());
        assert_eq!(run_davinci_resolve(req).unwrap_err().mcp_kind(), "unsupported");
    }

    #[test]
    fn davinci_resolve_wipe_transition_is_unsupported() {
        let mut req = demo_request();
        req.appends[1].transition = "wipe".to_string();
        assert_eq!(run_davinci_resolve(req).unwrap_err().mcp_kind(), "unsupported");
    }

    #[test]
    fn davinci_resolve_unmeasured_delivery_is_not_measured() {
        let mut req = demo_request();
        req.measured_ms = None;
        assert_eq!(run_davinci_resolve(req).unwrap_err().mcp_kind(), "not_measured");
    }

    #[test]
    fn davinci_resolve_unknown_preset_is_unsupported() {
        let mut req = demo_request();
        req.preset = "8k".to_string();
        assert_eq!(run_davinci_resolve(req).unwrap_err().mcp_kind(), "unsupported");
    }

    #[test]
    fn davinci_resolve_custom_above_free_cap_is_unsupported() {
        let mut req = demo_request();
        req.preset = "custom".to_string();
        req.width = Some(7680);
        req.height = Some(4320);
        req.fps = Some(30);
        assert_eq!(run_davinci_resolve(req).unwrap_err().mcp_kind(), "unsupported");
    }

    #[test]
    fn davinci_resolve_fusion_keyer_is_unsupported() {
        let mut req = demo_request();
        req.fusion[0].kind = "keyer".to_string();
        assert_eq!(run_davinci_resolve(req).unwrap_err().mcp_kind(), "unsupported");
    }

    #[test]
    fn davinci_resolve_third_failed_review_cancels() {
        let mut req = demo_request();
        req.review_scores = vec![5, 6, 7];
        assert_eq!(run_davinci_resolve(req).unwrap_err().mcp_kind(), "cancelled");
    }
}
