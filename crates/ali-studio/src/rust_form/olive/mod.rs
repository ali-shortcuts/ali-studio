//! Olive wrapper (Agent AC, round 10).
//!
//! Rust-form workflow shape only — NOT a port of olive-editor/olive's
//! code (GPL-3.0). Built from the Olive workflow shape (razor / ripple
//! / slide / slip editing, node-graph compositing, audio mixing, export
//! plan) re-expressed in original Rust; no repo text was copied and no
//! repo code was run, installed, or built here. Olive is GPL-3.0, so
//! its code, docs, and presets are never vendored into Ali Studio —
//! this module is a from-scratch re-expression of the command shape.
//!
//! The shape: a multitrack timeline (razor, ripple-delete, slide,
//! slip), a node graph (video input / generator / transform / colour /
//! blend / text / watermark / output, validated to the flat subset Ali
//! Studio's render path can honour), one audio mix per track (VST
//! refused), a review gate (bar 8/10, max 3 rounds), an export plan
//! (exact ffmpeg command as data), and delivery verified only from
//! caller-measured durations — all as plans, never a render.
//!
//! DEDUP at merge: the work dir's own `OliveError` (Input /
//! Unsupported / NotMeasured / Cancelled) and its `Result` alias were
//! dropped for the crate's single `driver_common::DriverError` and
//! `rust_form::Result` (`Cancelled` messages are lost —
//! `DriverError::Cancelled` is a unit variant, motion-design
//! precedent). The work dir's `TimeRangeMs` was dropped for the
//! crate's shared `rust_form::TimeRangeMs` (same start/end,
//! validation, and overlap rules; Olive's point-`contains` is the
//! shared `contains_ms`). The work dir's `ReviewGate` was dropped
//! for the crate's shared `rust_form::ReviewGate` (bar 8, max 3
//! rounds); the 3rd failed round is `Cancelled`, as the work dir's
//! gate did. `Clip` / `Timeline` / `Track` / `TrackKind` /
//! `NodeGraph` / `NodeKind` / `AudioTrackMix` / `ExportPlan` stay
//! module-local: they are Olive's own command-model shapes, not
//! duplicates of the shared types.
//!
//! Honest refusals, never faked: node-graph rendering (GPU/OpenGL
//! compositor), hardware encode, VST processing, OpenColorIO colour
//! transforms, disk-cache rendering, transcription (no Whisper
//! weights), speed != 1.0, Blend / Generator / Text / Watermark nodes
//! beyond the flat subset, multiple Transform or Colour nodes.

pub mod nodes;
pub mod project;
pub mod timeline;

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use nodes::{NodeGraph, NodeKind};
use project::{AudioTrackMix, ExportPlan, OliveProject, ProjectStage};
use timeline::{Clip, TimeRangeMs, TrackKind};

pub use nodes::NodeEdge;
pub use project::OliveProject as Project;

/// One Olive run: import -> timeline ops -> node graph -> review ->
/// export plan -> verify -> deliver.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct OliveRequest {
    /// Media file paths (imported in order).
    #[serde(default)]
    pub media: Vec<String>,
    /// Tracks to add ("video" | "audio").
    #[serde(default)]
    pub tracks: Vec<String>,
    /// Clips to add ({id, track, source, source_start_ms,
    /// source_end_ms, timeline_start_ms, timeline_end_ms}).
    #[serde(default)]
    pub clips: Vec<ClipInput>,
    /// Audio mixes ({track_id, volume 0..=1, pan -1..=1, vst [names]}).
    #[serde(default)]
    pub audio_mixes: Vec<AudioMixInput>,
    /// Optional razor cut ({clip_id, at_ms}).
    #[serde(default)]
    pub razor: Option<RazorInput>,
    /// Optional node graph to attach ({clip_id, nodes, edges}).
    #[serde(default)]
    pub graph: Option<GraphInput>,
    /// Review scores 0..=10; a pass needs >= 8 and ends the loop.
    #[serde(default)]
    pub review_scores: Vec<u8>,
    /// Export preset: reels | shorts | tiktok.
    pub export_preset: String,
    /// Caller-measured (duration_ms, frames) pairs for verify.
    #[serde(default)]
    pub measured: Vec<(u64, u64)>,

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
pub struct ClipInput {
    pub id: u32,
    pub track: u32,
    pub source: String,
    pub source_start_ms: u64,
    pub source_end_ms: u64,
    pub timeline_start_ms: u64,
    pub timeline_end_ms: u64,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct AudioMixInput {
    pub track_id: u32,
    pub volume: f32,
    pub pan: f32,
    #[serde(default)]
    pub vst: Vec<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct RazorInput {
    pub clip_id: u32,
    pub at_ms: u64,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct GraphInput {
    pub clip_id: u32,
    pub nodes: Vec<NodeInput>,
    /// Edges as (from_node, to_node, input_index).
    #[serde(default)]
    pub edges: Vec<(u32, u32, u32)>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct NodeInput {
    pub name: String,
    /// video_input | generator | transform | colour | blend | text |
    /// watermark | output.
    pub kind: String,
    #[serde(default)]
    pub clip_id: Option<u32>,
    #[serde(default)]
    pub generator: Option<String>,
    #[serde(default)]
    pub x_px: f32,
    #[serde(default)]
    pub y_px: f32,
    #[serde(default)]
    pub scale: f32,
    #[serde(default)]
    pub rotation_deg: f32,
    #[serde(default)]
    pub opacity: f32,
    #[serde(default)]
    pub lift: f32,
    #[serde(default)]
    pub gamma: f32,
    #[serde(default)]
    pub gain: f32,
    #[serde(default)]
    pub input_colorspace: Option<String>,
    #[serde(default)]
    pub mode: Option<String>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub font_size_px: f32,
    #[serde(default)]
    pub asset: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct OliveResult {
    pub stage: String,
    pub clips: usize,
    pub duration_ms: u64,
    #[serde(default)]
    pub razor_new_clip: Option<u32>,
    pub export_command: String,
    pub verified: bool,
    pub delivered: bool,

    #[serde(default)]
    pub real_output: Option<crate::rust_form::real_render::RealOutput>,
}

fn parse_node_kind(n: &NodeInput) -> Result<NodeKind> {
    match n.kind.as_str() {
        "video_input" => Ok(NodeKind::VideoInput {
            clip_id: n.clip_id.ok_or_else(|| {
                DriverError::Input("video_input node needs clip_id".to_string())
            })?,
        }),
        "generator" => Ok(NodeKind::Generator {
            generator: n.generator.clone().ok_or_else(|| {
                DriverError::Input("generator node needs generator".to_string())
            })?,
        }),
        "transform" => Ok(NodeKind::Transform {
            x_px: n.x_px,
            y_px: n.y_px,
            scale: if n.scale == 0.0 { 1.0 } else { n.scale },
            rotation_deg: n.rotation_deg,
            opacity: if n.opacity == 0.0 { 1.0 } else { n.opacity },
        }),
        "colour" => Ok(NodeKind::Colour {
            lift: n.lift,
            gamma: n.gamma,
            gain: n.gain,
            input_colorspace: n.input_colorspace.clone().unwrap_or_else(|| "sRGB".to_string()),
        }),
        "blend" => Ok(NodeKind::Blend {
            mode: n.mode.clone().unwrap_or_else(|| "normal".to_string()),
        }),
        "text" => Ok(NodeKind::Text {
            text: n.text.clone().unwrap_or_default(),
            font_size_px: n.font_size_px,
        }),
        "watermark" => Ok(NodeKind::Watermark {
            asset: n.asset.clone().unwrap_or_default(),
            opacity: if n.opacity == 0.0 { 1.0 } else { n.opacity },
        }),
        "output" => Ok(NodeKind::Output),
        other => Err(DriverError::Input(format!(
            "unknown olive node kind {other:?} (want video_input|generator|transform|colour|blend|text|watermark|output)"
        ))),
    }
}

pub fn run_olive(req: OliveRequest) -> Result<OliveResult> {
    // Round 3 execute_real: caller frames/clips/source rendered
    // for real via the shared renderer; default plan unchanged.
    let real_output = crate::rust_form::real_render::execute_generic(
        "olive", req.execute_real, &req.source_path, &req.output_path,
        &req.work_dir, &req.real_frames, &req.real_clips,
        &req.real_transitions, &req.audio_path, req.real_width,
        req.real_height, req.real_vertical, &req.real_effects)?;
    if req.review_scores.is_empty() {
        return Err(DriverError::Input(
            "olive needs at least one review score (bar 8/10)".to_string(),
        ));
    }
    let mut project = OliveProject::new();
    project.import_media(
        &req.media.iter().map(String::as_str).collect::<Vec<_>>(),
    )?;
    for kind in &req.tracks {
        let kind = match kind.as_str() {
            "video" => TrackKind::Video,
            "audio" => TrackKind::Audio,
            other => {
                return Err(DriverError::Input(format!(
                    "unknown olive track kind {other:?} (want video|audio)"
                )))
            }
        };
        project.timeline.add_track(kind);
    }
    for c in req.clips {
        project.timeline.add_clip(Clip::new(
            c.id,
            c.track,
            c.source,
            TimeRangeMs::new(c.source_start_ms, c.source_end_ms)?,
            TimeRangeMs::new(c.timeline_start_ms, c.timeline_end_ms)?,
        )?)?;
    }
    for m in req.audio_mixes {
        let mut mix = AudioTrackMix::new(m.track_id, m.volume, m.pan)?;
        for plugin in m.vst {
            mix = mix.with_vst(plugin);
        }
        project.audio_mixes.push(mix);
    }
    project.finish_edit()?;
    let mut razor_new_clip = None;
    if let Some(r) = req.razor {
        razor_new_clip = Some(project.timeline.razor(r.clip_id, r.at_ms)?);
    }
    match req.graph {
        Some(g) => {
            let mut graph = NodeGraph::new();
            for n in &g.nodes {
                graph.add_node(&n.name, parse_node_kind(n)?);
            }
            for (from, to, slot) in g.edges {
                graph.connect(from, to, slot)?;
            }
            project.attach_graph(g.clip_id, graph)?;
        }
        None => project.skip_composite()?,
    }
    for score in req.review_scores {
        if project.review(score)? {
            break;
        }
    }
    let plan: ExportPlan = project.plan_export(&req.export_preset)?;
    let verified = project.verify(Some(&req.measured))?;
    project.deliver(verified)?;
    Ok(OliveResult {
        stage: format!("{:?}", project.stage.unwrap_or(ProjectStage::Empty)),
        clips: project.timeline.clips.len(),
        duration_ms: project.timeline.duration_ms(),
        razor_new_clip,
        export_command: plan.ffmpeg_command,
        verified,
        delivered: project.stage == Some(ProjectStage::Delivered),
            real_output,
    })
}

#[cfg(test)]
mod wrapper_tests {
    use super::*;

    fn sample_request() -> OliveRequest {
        OliveRequest {
            media: vec!["a.mp4".to_string(), "b.mp4".to_string()],
            tracks: vec!["video".to_string(), "audio".to_string()],
            clips: vec![
                ClipInput {
                    id: 0,
                    track: 0,
                    source: "a.mp4".to_string(),
                    source_start_ms: 0,
                    source_end_ms: 4000,
                    timeline_start_ms: 0,
                    timeline_end_ms: 4000,
                },
                ClipInput {
                    id: 1,
                    track: 0,
                    source: "b.mp4".to_string(),
                    source_start_ms: 0,
                    source_end_ms: 4000,
                    timeline_start_ms: 4000,
                    timeline_end_ms: 8000,
                },
            ],
            audio_mixes: vec![AudioMixInput {
                track_id: 1,
                volume: 0.5,
                pan: 0.0,
                vst: vec![],
            }],
            razor: Some(RazorInput {
                clip_id: 0,
                at_ms: 1500,
            }),
            graph: Some(GraphInput {
                clip_id: 0,
                nodes: vec![
                    NodeInput {
                        name: "clip".to_string(),
                        kind: "video_input".to_string(),
                        clip_id: Some(0),
                        generator: None,
                        x_px: 0.0,
                        y_px: 0.0,
                        scale: 0.0,
                        rotation_deg: 0.0,
                        opacity: 0.0,
                        lift: 0.0,
                        gamma: 0.0,
                        gain: 0.0,
                        input_colorspace: None,
                        mode: None,
                        text: None,
                        font_size_px: 0.0,
                        asset: None,
                    },
                    NodeInput {
                        name: "transform".to_string(),
                        kind: "transform".to_string(),
                        clip_id: None,
                        generator: None,
                        x_px: 20.0,
                        y_px: 0.0,
                        scale: 0.9,
                        rotation_deg: 0.0,
                        opacity: 1.0,
                        lift: 0.0,
                        gamma: 0.0,
                        gain: 0.0,
                        input_colorspace: None,
                        mode: None,
                        text: None,
                        font_size_px: 0.0,
                        asset: None,
                    },
                    NodeInput {
                        name: "out".to_string(),
                        kind: "output".to_string(),
                        clip_id: None,
                        generator: None,
                        x_px: 0.0,
                        y_px: 0.0,
                        scale: 0.0,
                        rotation_deg: 0.0,
                        opacity: 0.0,
                        lift: 0.0,
                        gamma: 0.0,
                        gain: 0.0,
                        input_colorspace: None,
                        mode: None,
                        text: None,
                        font_size_px: 0.0,
                        asset: None,
                    },
                ],
                edges: vec![(0, 1, 0), (1, 2, 0)],
            }),
            review_scores: vec![9],
            export_preset: "reels".to_string(),
            measured: vec![(8000, 240)],
                    execute_real: false, source_path: None, output_path: None,
            work_dir: None, real_frames: Vec::new(), real_clips: Vec::new(),
            real_transitions: Vec::new(), audio_path: None,
            real_width: None, real_height: None, real_vertical: false, real_effects: Vec::new(),
}
    }

    #[test]
    fn olive_full_flow_delivers() {
        let r = run_olive(sample_request()).unwrap();
        assert_eq!(r.stage, "Delivered");
        assert_eq!(r.clips, 3);
        assert_eq!(r.duration_ms, 8000);
        assert_eq!(r.razor_new_clip, Some(2));
        assert!(r.verified);
        assert!(r.delivered);
    }

    #[test]
    fn olive_skip_composite_delivers() {
        let mut req = sample_request();
        req.graph = None;
        req.razor = None;
        let r = run_olive(req).unwrap();
        assert_eq!(r.stage, "Delivered");
        assert_eq!(r.clips, 2);
    }

    #[test]
    fn olive_unknown_node_kind_is_input() {
        let mut req = sample_request();
        req.graph.as_mut().unwrap().nodes[0].kind = "teleport".to_string();
        assert!(run_olive(req).is_err());
    }

    #[test]
    fn olive_vst_is_refused_at_export() {
        let mut req = sample_request();
        req.audio_mixes[0].vst = vec!["reverb.dll".to_string()];
        assert!(run_olive(req).is_err());
    }
}
