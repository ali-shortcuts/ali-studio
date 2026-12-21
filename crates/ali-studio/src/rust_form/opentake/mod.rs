//! OpenTake wrapper (Agent X, round 6).
//!
//! Rust-form workflow shape only — NOT a port of OpenTake's code.
//! OpenTake is GPL-3.0: no OpenTake code, skill text, template, or asset
//! is copied here, and nothing here is a port of its code. Runs the
//! project flow end to end: import media (caller-supplied clips) ->
//! analyse (genre from caller-supplied evidence) -> edit (command-based,
//! undoable, rule-checked) -> review (gate, max 3 rounds) -> export
//! (render plan; interchange writers refused) -> deliver, plus the
//! capability-filtered tool routing (`route_tool`) for any tool names
//! the request carries. Generation, transcription, semantic search, the
//! wgpu compositor render and the desktop Tauri shell stay
//! `Unsupported`. Timeline edits need an authenticated session: with
//! `authenticated: false` they are refused `Cancelled` (fail-closed).

pub mod agent_tools;
pub mod context_signal;
pub mod export;
pub mod project;
pub mod timeline;
pub mod workflow_plugin;

use crate::driver_common::DriverError;
use crate::rust_form::{Result, TimeRangeMs};
use agent_tools::{CapabilitySet, Routed};
use context_signal::{GenreEvidence, RuleEvidence};
use export::{ExportFormat, ExportPlan};
use project::OpenTakeProject;
use timeline::{Clip, ClipKind, EditCommand, Timeline};
use workflow_plugin::PluginGenre;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ClipSpec {
    pub track: u32,
    pub id: String,
    pub kind: String,
    pub source_path: String,
    pub start_ms: u64,
    pub end_ms: u64,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct EditSpec {
    pub kind: String,
    pub track: u32,
    #[serde(default)]
    pub at_ms: Option<u64>,
    #[serde(default)]
    pub clip_id: Option<String>,
    #[serde(default)]
    pub property: Option<String>,
    #[serde(default)]
    pub value: Option<f64>,
    #[serde(default)]
    pub range: Option<TimeRangeMs>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct RouteOutcome {
    pub tool: String,
    pub outcome: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct OpenTakeRequest {
    pub name: String,
    pub fps: f64,
    pub clips: Vec<ClipSpec>,
    pub evidence: GenreEvidence,
    #[serde(default)]
    pub edits: Vec<EditSpec>,
    #[serde(default)]
    pub rule_evidence: Option<RuleEvidence>,
    pub review_scores: Vec<u8>,
    pub export_format: ExportFormat,
    pub width: u32,
    pub height: u32,
    #[serde(default)]
    pub plugin_genre: Option<PluginGenre>,
    #[serde(default)]
    pub tool_names: Vec<String>,
    pub authenticated: bool,
    /// Round 4 opt-in real render (default false = plan only).
    /// Caller media: `real_frames` or `real_clips` (+
    /// `real_transitions`) or a single `source_path` rendered
    /// whole; result carries measured `real_output`.
    #[serde(flatten)]
    pub real: crate::rust_form::real_render::RealRenderFields,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct OpenTakeResult {
    pub state: String,
    pub genre: String,
    pub duration_ms: u64,
    pub clip_count: usize,
    pub review_passed: bool,
    pub export_plan: ExportPlan,
    #[serde(default)]
    pub plugin_activation: Option<String>,
    pub routes: Vec<RouteOutcome>,
    /// Round 4: measured real render, present only when
    /// `execute_real` rendered caller media.
    #[serde(default)]
    pub real_output: Option<crate::rust_form::real_render::RealOutput>,
}

fn clip_kind(name: &str) -> Result<ClipKind> {
    Ok(match name {
        "video" => ClipKind::Video,
        "audio" => ClipKind::Audio,
        "image" => ClipKind::Image,
        "text" => ClipKind::Text,
        "lottie" => ClipKind::Lottie,
        other => {
            return Err(DriverError::Input(format!(
                "unknown clip kind {other:?} (video/audio/image/text/lottie)"
            )))
        }
    })
}

pub fn run_opentake(req: OpenTakeRequest) -> Result<OpenTakeResult> {
    // Round 4 execute_real: caller media rendered for real;
    // default plan unchanged.
    let real_output = req.real.execute("opentake")?;
    let fps = timeline::Fps::new(req.fps)?;
    let mut timeline = Timeline::new(fps);
    // Tracks must exist before clips land on them (AddClip refuses an
    // unknown track). Track numbers must be 0, 1, 2, ... in order.
    {
        let mut kinds: Vec<(u32, ClipKind)> = Vec::new();
        for c in &req.clips {
            let kind = clip_kind(&c.kind)?;
            if !kinds.iter().any(|(t, _)| *t == c.track) {
                kinds.push((c.track, kind));
            }
        }
        kinds.sort_by_key(|(t, _)| *t);
        for (i, (track, kind)) in kinds.iter().enumerate() {
            if *track as usize != i {
                return Err(DriverError::Input(format!(
                    "track numbers must be 0, 1, 2, ... in order, got track {track} at position {i}"
                )));
            }
            timeline.add_track(*kind);
        }
    }
    let mut caps = CapabilitySet::this_vm();
    caps.authenticated_session = req.authenticated;
    let mut project = OpenTakeProject::new(req.name, timeline, caps);
    let clips: Vec<(u32, Clip)> = req
        .clips
        .iter()
        .map(|c| {
            Ok((
                c.track,
                Clip::new(
                    &c.id,
                    clip_kind(&c.kind)?,
                    &c.source_path,
                    TimeRangeMs::new(c.start_ms, c.end_ms)?,
                ),
            ))
        })
        .collect::<Result<Vec<_>>>()?;
    project.import_media(clips)?;
    let genre = project.analyse(&req.evidence)?;
    for edit in &req.edits {
        let cmd = match edit.kind.as_str() {
            "split" => EditCommand::SplitClip {
                track: edit.track,
                at_ms: edit
                    .at_ms
                    .ok_or_else(|| DriverError::Input("split edit needs at_ms".to_string()))?,
            },
            "set_property" => EditCommand::SetClipProperty {
                track: edit.track,
                clip_id: edit.clip_id.clone().ok_or_else(|| {
                    DriverError::Input("set_property edit needs clip_id".to_string())
                })?,
                property: edit.property.clone().ok_or_else(|| {
                    DriverError::Input("set_property edit needs property".to_string())
                })?,
                value: edit.value.ok_or_else(|| {
                    DriverError::Input("set_property edit needs value".to_string())
                })?,
            },
            "ripple_delete" => EditCommand::RippleDelete {
                track: edit.track,
                range: edit.range.ok_or_else(|| {
                    DriverError::Input("ripple_delete edit needs range".to_string())
                })?,
            },
            other => {
                return Err(DriverError::Input(format!(
                    "unknown edit kind {other:?} (split/set_property/ripple_delete)"
                )))
            }
        };
        project.edit(cmd, req.rule_evidence.as_ref())?;
    }
    let review_passed = project.review(req.review_scores)?;
    let plan = project.export(req.export_format, req.width, req.height)?;
    let plugin_activation = req
        .plugin_genre
        .map(|g| format!("{:?}", project.activate_plugin(g)));
    let duration_ms = plan.duration_ms;
    let clip_count = project.timeline.tracks.iter().map(|t| t.clips.len()).sum();
    project.deliver()?;
    let routes = req
        .tool_names
        .iter()
        .map(|name| {
            let outcome = match project.agent_tool(name) {
                Ok(Routed::AliStudio(op)) => format!("ali-studio: {op:?}"),
                Ok(Routed::Refused { kind, reason }) => {
                    format!("refused ({kind}): {reason}")
                }
                Err(e) => format!("error: {}", e.message()),
            };
            RouteOutcome {
                tool: name.clone(),
                outcome,
            }
        })
        .collect();
    Ok(OpenTakeResult {
            real_output,
        state: format!("{:?}", project.state),
        genre: genre.as_str().to_string(),
        duration_ms,
        clip_count,
        review_passed,
        export_plan: plan,
        plugin_activation,
        routes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_request() -> OpenTakeRequest {
        OpenTakeRequest {
            real: Default::default(),
            name: "demo".to_string(),
            fps: 30.0,
            clips: vec![ClipSpec {
                track: 0,
                id: "a".to_string(),
                kind: "video".to_string(),
                source_path: "/tmp/a.mp4".to_string(),
                start_ms: 0,
                end_ms: 5_000,
            }],
            evidence: GenreEvidence {
                speech_density: 0.9,
                speaker_count: Some(1),
                cuts_per_minute: Some(1.0),
                duration_ms: 5_000,
                single_static_camera: true,
            },
            edits: vec![EditSpec {
                kind: "split".to_string(),
                track: 0,
                at_ms: Some(2_500),
                clip_id: None,
                property: None,
                value: None,
                range: None,
            }],
            rule_evidence: Some(RuleEvidence {
                pauses: Some(vec![TimeRangeMs::new(2_400, 2_600).unwrap()]),
                ..Default::default()
            }),
            review_scores: vec![9, 8],
            export_format: ExportFormat::Mp4H264,
            width: 1920,
            height: 1080,
            plugin_genre: Some(PluginGenre::TalkingHead),
            tool_names: vec![
                "get_timeline".to_string(),
                "generate_video".to_string(),
                "delete_everything".to_string(),
            ],
            authenticated: true,
        }
    }

    #[test]
    fn opentake_delivers_with_split_and_routes() {
        let r = run_opentake(sample_request()).unwrap();
        assert_eq!(r.state, "Delivered");
        assert_eq!(r.genre, "talking-head");
        assert_eq!(r.duration_ms, 5_000);
        assert_eq!(r.clip_count, 2);
        assert!(r.review_passed);
        assert!(r.export_plan.ffmpeg_command.is_some());
        assert!(r.plugin_activation.is_some());
        assert_eq!(r.routes.len(), 3);
        assert!(r.routes[0].outcome.starts_with("ali-studio:"));
        assert!(r.routes[1].outcome.starts_with("refused (unsupported)"));
        assert!(r.routes[2].outcome.starts_with("error:"));
    }

    #[test]
    fn opentake_unauthenticated_edits_are_cancelled() {
        let mut req = sample_request();
        req.authenticated = false;
        assert_eq!(run_opentake(req).unwrap_err().mcp_kind(), "cancelled");
    }

    #[test]
    fn opentake_interchange_export_is_refused() {
        let mut req = sample_request();
        req.export_format = ExportFormat::Edl;
        assert_eq!(run_opentake(req).unwrap_err().mcp_kind(), "unsupported");
    }
}
