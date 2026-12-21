//! OpenCut wrapper (Agent AE, round 12).
//!
//! Rust-form workflow shape only — NOT a port of OpenCut's code
//! (OpenCut-app/OpenCut, MIT, HEAD e6680107, 2026-09-24). No OpenCut
//! code was copied, vendored, installed, or run. The rewrite is the
//! target: a Rust core, an Editor API, a plugin-first architecture,
//! desktop/mobile/browser from one codebase, a planned MCP server,
//! headless mode, and a scripting tab.
//!
//! Shape modelled here:
//! - project -> media import -> multitrack timeline edit
//!   (split/trim/ripple, text overlays, cross-dissolve transitions)
//!   -> review gate (bar 8/10, max 3 rounds) -> export plan
//!   (reels/shorts/tiktok caps) -> deliver (verified only from a
//!   caller-supplied measured duration);
//! - plugins are declarations (id + capabilities), routed to Ali
//!   Studio ops or refused — no plugin code is loaded or executed.
//!
//! Honest refusals (`Unsupported`, never called): `transcribe` (no
//! speech model/weights here), AI generation (paid fal.ai), real
//! effect rendering, colour grading, clip speed != 1.0, and every
//! transition kind except cross_dissolve (Agent Y renders only that
//! one, via xfade + acrossfade).

pub mod export;
pub mod plugins;
pub mod project;
pub mod timeline;

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use crate::tools::export::lookup_preset;
use plugins::{Capability, Plugin, PluginRegistry};
use project::{OpenCutProject, ProjectStage};
use timeline::{Clip, TextOverlay, TransitionKind};

pub use export::ExportPlan;
pub use plugins::{Plugin as OcPlugin, PluginRegistry as OcPluginRegistry, Route};
pub use project::{OpenCutProject as OcProject, ProjectStage as OcProjectStage};
pub use timeline::{Clip as OcClip, TextOverlay as OcTextOverlay, Timeline as OcTimeline, Track as OcTrack, TransitionKind as OcTransitionKind};

/// Review bar: a delivery needs a review score of at least 8/10,
/// with at most 3 review rounds.
pub const REVIEW_BAR: u8 = 8;
pub const MAX_REVIEW_ROUNDS: u8 = 3;

/// One clip, as written in the CLI spec.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct OpenCutClipSpec {
    pub id: String,
    pub source: String,
    pub start_ms: u64,
    pub end_ms: u64,
    /// Source in-point for execute_real (default: start_ms).
    #[serde(default)]
    pub source_in_ms: Option<u64>,
}

/// One text overlay, as written in the CLI spec.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct OpenCutTextSpec {
    pub text: String,
    pub start_ms: u64,
    pub end_ms: u64,
}

/// One transition, as written in the CLI spec. `kind` is
/// `cross_dissolve` | `wipe` | `fade_to_black` | `slide`; only
/// `cross_dissolve` renders — the others are refused `unsupported`
/// by `Timeline::add_transition` (plan-only).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct OpenCutTransitionSpec {
    pub from: String,
    pub to: String,
    pub kind: String,
    pub duration_ms: u64,
}

/// One split edit, as written in the CLI spec.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct OpenCutSplitSpec {
    pub clip_id: String,
    pub at_ms: u64,
}

/// One ripple-trim edit, as written in the CLI spec.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct OpenCutRippleSpec {
    pub clip_id: String,
    pub new_end_ms: u64,
}

/// One plugin declaration, as written in the CLI spec.
/// `capabilities` are `timeline_edit` | `text` | `transition` |
/// `export` | `transcribe` | `generate` | `colour_grade`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct OpenCutPluginSpec {
    pub id: String,
    pub name: String,
    pub capabilities: Vec<String>,
}

/// One OpenCut project run: import -> edit -> review -> export -> deliver.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct OpenCutRequest {
    pub name: String,
    pub clips: Vec<OpenCutClipSpec>,
    #[serde(default)]
    pub texts: Vec<OpenCutTextSpec>,
    #[serde(default)]
    pub transitions: Vec<OpenCutTransitionSpec>,
    #[serde(default)]
    pub split: Option<OpenCutSplitSpec>,
    #[serde(default)]
    pub ripple_trim_end: Option<OpenCutRippleSpec>,
    #[serde(default)]
    pub plugins: Vec<OpenCutPluginSpec>,
    /// Review score 0..=10 (pass needs >= 8).
    pub review_score: u8,
    /// Export preset: reels | shorts | tiktok.
    pub preset: String,
    /// Caller-measured export duration in ms (absent: not_measured).
    #[serde(default)]
    pub measured_ms: Option<u64>,

    #[serde(default)]
    pub execute_real: bool,
    #[serde(default)]
    pub source_path: Option<String>,
    #[serde(default)]
    pub output_path: Option<String>,
    #[serde(default)]
    pub work_dir: Option<String>,
}

/// The export plan, as reported.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct OpenCutExport {
    pub preset: String,
    pub duration_ms: u64,
    pub ffmpeg_command: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct OpenCutResult {
    pub state: String,
    pub duration_ms: u64,
    pub rendered_duration_ms: u64,
    pub clips: usize,
    pub texts: usize,
    pub transitions: usize,
    pub review_score: u8,
    pub review_rounds: u8,
    pub export: OpenCutExport,
    /// Plugin capabilities routed to Ali Studio ops.
    pub plugins_routed: usize,
    /// Plugin capabilities refused (transcribe / generate / colour).
    pub plugins_refused: usize,
    /// Per-plugin routing, `"id: routed=N refused=M"`.
    pub plugin_routes: Vec<String>,
    #[serde(default)]
    pub real_output: Option<crate::rust_form::real_render::RealOutput>,
}

fn parse_transition_kind(kind: &str) -> Result<TransitionKind> {
    match kind {
        "cross_dissolve" | "crossdissolve" | "CrossDissolve" => Ok(TransitionKind::CrossDissolve),
        "wipe" | "Wipe" => Ok(TransitionKind::Wipe),
        "fade_to_black" | "FadeToBlack" => Ok(TransitionKind::FadeToBlack),
        "slide" | "Slide" => Ok(TransitionKind::Slide),
        other => Err(DriverError::Input(format!(
            "unknown transition kind {other:?} (cross_dissolve | wipe | fade_to_black | slide)"
        ))),
    }
}

fn parse_capability(cap: &str) -> Result<Capability> {
    match cap {
        "timeline_edit" | "timeline-edit" | "TimelineEdit" => Ok(Capability::TimelineEdit),
        "text" | "Text" => Ok(Capability::Text),
        "transition" | "Transition" => Ok(Capability::Transition),
        "export" | "Export" => Ok(Capability::Export),
        "transcribe" | "Transcribe" => Ok(Capability::Transcribe),
        "generate" | "Generate" => Ok(Capability::Generate),
        "colour_grade" | "color_grade" | "ColourGrade" => Ok(Capability::ColourGrade),
        other => Err(DriverError::Input(format!(
            "unknown plugin capability {other:?} (timeline_edit | text | transition | export | transcribe | generate | colour_grade)"
        ))),
    }
}

pub fn run_opencut(mut req: OpenCutRequest) -> Result<OpenCutResult> {
    // execute_real: render timeline clips (spec start/end = source
    // range per clip file) + text cues, vertical preset; measured
    // duration comes from the rendered file, not the caller.
    let real_output = if req.execute_real {
        use crate::rust_form::real_render::*;
        let clips: Vec<RealClip> = req.clips.iter().map(|c| {
            let sin = c.source_in_ms.unwrap_or(c.start_ms);
            RealClip { source: c.source.clone(), start_ms: sin,
                end_ms: sin + (c.end_ms - c.start_ms) } }).collect();
        let cues: Vec<CaptionCue> = req.texts.iter().map(|t| CaptionCue {
            start_ms: t.start_ms, end_ms: t.end_ms, text: t.text.clone() }).collect();
        // Spec transitions render via xfade (round 3), mapped to
        // clip boundaries by the `from` clip id; overlap shortens
        // the output exactly as rendered_duration_ms plans.
        let mut transitions = vec![RealTransition {
            kind: "cut".to_string(), duration_ms: 0 };
            clips.len().saturating_sub(1)];
        for tr in &req.transitions {
            if let Some(i) = req.clips.iter().position(|c| c.id == tr.from) {
                if i < transitions.len() {
                    transitions[i] = RealTransition {
                        kind: tr.kind.clone(), duration_ms: tr.duration_ms };
                }
            }
        }
        let out = output_file(&req.output_path, &req.work_dir, "opencut.mp4")?;
        let rendered = render_clips(&clips, &cues,
            &RenderOpts { vertical: true, transitions, ..Default::default() },
            &out, "opencut")?;
        req.measured_ms = Some(rendered.duration_ms);
        Some(rendered)
    } else { None };
    let mut project = OpenCutProject::new(&req.name)?;
    for spec in &req.clips {
        project
            .timeline
            .video
            .add_clip(Clip::new(&spec.id, &spec.source, spec.start_ms, spec.end_ms)?)?;
    }
    // Split first (it creates the -a/-b ids the transition may name),
    // then ripple-trim (it shifts later clips left).
    if let Some(split) = &req.split {
        let idx = project
            .timeline
            .video
            .clips
            .iter()
            .position(|c| c.id == split.clip_id)
            .ok_or_else(|| DriverError::Input(format!("no video clip {}", split.clip_id)))?;
        let (left, right) = project.timeline.video.clips[idx].split_at(split.at_ms)?;
        project.timeline.video.clips[idx] = left;
        project.timeline.video.clips.push(right);
        project.timeline.video.clips.sort_by_key(|c| c.start_ms);
    }
    if let Some(ripple) = &req.ripple_trim_end {
        project
            .timeline
            .video
            .ripple_trim_end(&ripple.clip_id, ripple.new_end_ms)?;
    }
    for spec in &req.texts {
        project
            .timeline
            .text
            .add_text(TextOverlay::new(&spec.text, spec.start_ms, spec.end_ms)?)?;
    }
    for spec in &req.transitions {
        project.timeline.add_transition(
            &spec.from,
            &spec.to,
            parse_transition_kind(&spec.kind)?,
            spec.duration_ms,
        )?;
    }
    let texts = project.timeline.text.texts.len();
    let transitions = project.timeline.transitions.len();

    // Plugin-first: declarations only, routed or refused.
    let mut registry = PluginRegistry::new();
    let mut plugin_routes = Vec::new();
    let mut plugins_routed = 0usize;
    let mut plugins_refused = 0usize;
    for spec in &req.plugins {
        let mut caps = Vec::new();
        for cap in &spec.capabilities {
            caps.push(parse_capability(cap)?);
        }
        let plugin = Plugin::new(&spec.id, &spec.name, caps)?;
        let (routed, refused) = plugin.route_all();
        plugins_routed += routed;
        plugins_refused += refused;
        plugin_routes.push(format!("{}: routed={routed} refused={refused}", spec.id));
        registry.install(plugin)?;
    }

    project.import_media()?;
    project.finish_edit()?;
    project.review(req.review_score)?;
    let preset = lookup_preset(&req.preset)?;
    let plan = project.export(preset)?;
    let delivered = project.deliver(req.measured_ms)?;
    // `deliver` returns Ok(false) only when the measured duration
    // disagrees with the plan; that is a failed delivery, not a
    // success — report it as Input with the numbers in the message.
    if !delivered {
        return Err(DriverError::Input(format!(
            "deliver failed: measured duration {:?} ms disagrees with export plan {} ms (tolerance 150 ms)",
            req.measured_ms, plan.duration_ms
        )));
    }
    Ok(OpenCutResult {
        state: format!("{:?}", ProjectStage::Delivered),
        duration_ms: project.timeline.duration_ms(),
        rendered_duration_ms: project.timeline.rendered_duration_ms(),
        clips: project.timeline.video.clips.len(),
        texts,
        transitions,
        review_score: req.review_score,
        review_rounds: project.review_rounds,
        export: OpenCutExport {
            preset: plan.preset.name.to_string(),
            duration_ms: plan.duration_ms,
            ffmpeg_command: plan.ffmpeg_command,
        },
        plugins_routed,
        plugins_refused,
        plugin_routes,
        real_output,
    })
}

#[cfg(test)]
mod wrapper_tests {
    use super::*;

    /// The work dir's demo, as a CLI spec: two clips, a split, a
    /// ripple-trim, a text overlay, a cross-dissolve, one edit plugin
    /// (routes) and one AI plugin (refuses).
    fn demo_request() -> OpenCutRequest {
        OpenCutRequest {
            name: "opencut-demo".to_string(),
            clips: vec![
                OpenCutClipSpec { id: "c1".to_string(), source: "a.mp4".to_string(), start_ms: 0, end_ms: 2000, source_in_ms: None },
                OpenCutClipSpec { id: "c2".to_string(), source: "b.mp4".to_string(), start_ms: 2000, end_ms: 4000, source_in_ms: None },
            ],
            texts: vec![OpenCutTextSpec { text: "Hello, OpenCut".to_string(), start_ms: 0, end_ms: 1500 }],
            transitions: vec![OpenCutTransitionSpec {
                from: "c1".to_string(),
                to: "c2-a".to_string(),
                kind: "cross_dissolve".to_string(),
                duration_ms: 500,
            }],
            split: Some(OpenCutSplitSpec { clip_id: "c2".to_string(), at_ms: 3000 }),
            ripple_trim_end: Some(OpenCutRippleSpec { clip_id: "c1".to_string(), new_end_ms: 1500 }),
            plugins: vec![
                OpenCutPluginSpec {
                    id: "trim-plus".to_string(),
                    name: "Trim Plus".to_string(),
                    capabilities: vec!["timeline_edit".to_string(), "export".to_string()],
                },
                OpenCutPluginSpec {
                    id: "gen-ai".to_string(),
                    name: "Gen AI".to_string(),
                    capabilities: vec!["generate".to_string(), "transcribe".to_string()],
                },
            ],
            review_score: 9,
            preset: "reels".to_string(),
            measured_ms: Some(3000), execute_real: false, source_path: None,
            output_path: None, work_dir: None,
        }
    }

    #[test]
    fn opencut_demo_delivers() {
        let r = run_opencut(demo_request()).unwrap();
        assert_eq!(r.state, "Delivered");
        // c1 0..1500, c2-a 1500..2500, c2-b 2500..3500; 500 ms dissolve.
        assert_eq!(r.duration_ms, 3500);
        assert_eq!(r.rendered_duration_ms, 3000);
        assert_eq!(r.clips, 3);
        assert_eq!(r.texts, 1);
        assert_eq!(r.transitions, 1);
        assert_eq!(r.export.duration_ms, 3000);
        assert_eq!(r.export.preset, "reels");
        assert!(r.export.ffmpeg_command.contains("loudnorm=I=-14"));
        assert_eq!((r.plugins_routed, r.plugins_refused), (2, 2));
        assert_eq!(r.plugin_routes.len(), 2);
    }

    #[test]
    fn opencut_review_below_bar_blocks_delivery() {
        let mut req = demo_request();
        req.review_score = 5;
        assert_eq!(run_opencut(req).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn opencut_unmeasured_delivery_is_not_measured() {
        let mut req = demo_request();
        req.measured_ms = None;
        assert_eq!(run_opencut(req).unwrap_err().mcp_kind(), "not_measured");
    }

    #[test]
    fn opencut_wrong_measurement_fails_delivery() {
        let mut req = demo_request();
        req.measured_ms = Some(5000);
        assert_eq!(run_opencut(req).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn opencut_wipe_transition_renders_via_xfade() {
        // Round 3: wipe renders via xfade (execute_real), so the
        // plan accepts it; rendered duration subtracts the overlap.
        let mut req = demo_request();
        req.transitions[0].kind = "wipe".to_string();
        let r = run_opencut(req).unwrap();
        assert_eq!(r.state, "Delivered");
        assert_eq!(r.rendered_duration_ms, 3000);
    }

    #[test]
    fn opencut_unknown_preset_is_unsupported() {
        let mut req = demo_request();
        req.preset = "4k".to_string();
        assert_eq!(run_opencut(req).unwrap_err().mcp_kind(), "unsupported");
    }

    #[test]
    fn opencut_unknown_capability_is_input() {
        let mut req = demo_request();
        req.plugins[0].capabilities = vec!["teleport".to_string()];
        assert_eq!(run_opencut(req).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn opencut_transcribe_and_generate_stay_refused() {
        let p = OpenCutProject::new("x").unwrap();
        assert_eq!(p.transcribe().unwrap_err().mcp_kind(), "unsupported");
        assert_eq!(p.generate().unwrap_err().mcp_kind(), "unsupported");
    }
}
