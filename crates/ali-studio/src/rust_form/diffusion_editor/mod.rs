//! Diffusion Studio editor wrapper (Agent AD, round 11).
//!
//! Rust-form workflow shape only — NOT a port of diffusionstudio/editor's
//! code ("The VS Code of video editing, built for agents", MPL-2.0).
//! No Diffusion Studio code was copied, vendored, installed, or run.
//! The repo named in the task, `diffusionstudio/diffusion-studio`,
//! does not exist (GitHub API 404); the app lives at
//! `diffusionstudio/editor`.
//!
//! DEDUP at merge: the work dir's `Outcome` is kept as the module's
//! own operation outcome (a tri-state return value, not an error
//! type) — but everywhere it was used as an *error* type
//! (`Result<T, Outcome>` in `parse_time`,
//! `Transition::renderable_in_ali_studio`,
//! `Container::from_extension`, `ExportPlan::build`) it is now the
//! crate's single `driver_common::DriverError`, converted at the
//! wrapper boundary by `outcome_to_result`. The plain-return
//! operations (`open`, `edit_element`, `review`, `mark_exported`,
//! `deliver`, `Sequence::validate`, `ExportSettings::validate`)
//! still return `Outcome` and the wrapper converts them the same way.
//!
//! Shape modelled here:
//! - a project is a folder of JSX: a `<stage>` holding one `<scene>`
//!   per cut, each scene a timeline of elements (video / image /
//!   text / audio / captions / shapes) with explicit `start` / `end`
//!   in seconds;
//! - every element carries an `id`; edits on the canvas write back
//!   to the element that authored them (the source is the document);
//! - `check` is a structural analysis (black-frame gaps,
//!   never-visible nodes, zero-duration nodes, failed sources) — it
//!   never renders;
//! - `export` renders one scene with settings from the project's
//!   `package.json`, default 1080p H.264 MP4 + AAC; the output
//!   extension picks the container and a codec the container cannot
//!   hold is swapped for the container's own.
//!
//! Honest refusals (`Unsupported`, never called): the running app and
//! its MCP server, `transcribe` (no speech model/weights here),
//! `generate` and `job` (paid credits / cloud models), `listen`
//! (multimodal model), `segment` (SAM 2.1 weights), `fonts`
//! discovery (network), `open` / `context` / `logs` / `screenshot` /
//! `window` / `report` (need the app). 7 of the 18 dapi tools route
//! to Ali Studio operations; the rest are refused with the reason.

pub mod export;
pub mod project;
pub mod timeline;
pub mod tools;

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use export::{ExportPlan, ExportSettings};
use project::{DsProject, Element, ElementKind, Scene};
use timeline::CheckReport;
use tools::{route_tool, Route};

/// Outcome of an operation that can be refused honestly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Ok,
    /// Caller must supply a value we cannot measure here.
    NotMeasured,
    /// The operation cannot run in Ali Studio as configured.
    Unsupported(&'static str),
    /// Caller input was invalid.
    Input(&'static str),
}

/// Convert an `Outcome` return value into the crate's single error
/// type. `Ok` passes; every other variant becomes the matching
/// `DriverError` with the message preserved.
pub fn outcome_to_result(o: Outcome) -> Result<()> {
    match o {
        Outcome::Ok => Ok(()),
        Outcome::NotMeasured => Err(DriverError::NotMeasured(
            "no measurement was supplied".into(),
        )),
        Outcome::Unsupported(m) => Err(DriverError::Unsupported(m.into())),
        Outcome::Input(m) => Err(DriverError::Input(m.into())),
    }
}

/// One element, as written in the CLI spec.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct DsElementSpec {
    pub id: String,
    /// video | image | text | audio | caption | rect | ellipse |
    /// group | html | adjustmentlayer.
    pub kind: String,
    #[serde(default)]
    pub src: Option<String>,
    #[serde(default)]
    pub text: Option<String>,
    pub start_s: f64,
    pub end_s: f64,
    #[serde(default)]
    pub width: Option<f64>,
    #[serde(default)]
    pub height: Option<f64>,
    #[serde(default)]
    pub hidden: Option<bool>,
    #[serde(default)]
    pub source_failed: Option<bool>,
}

/// One scene, as written in the CLI spec.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct DsSceneSpec {
    pub id: String,
    pub name: String,
    pub width: u32,
    pub height: u32,
    #[serde(default)]
    pub elements: Vec<DsElementSpec>,
}

/// One canvas write-back edit, as written in the CLI spec.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct DsEditSpec {
    pub scene_id: String,
    pub element_id: String,
    pub start_s: f64,
    pub end_s: f64,
}

/// One Diffusion Studio project run: open -> edit -> check -> review
/// -> export plan -> deliver.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct DiffusionEditorRequest {
    pub scenes: Vec<DsSceneSpec>,
    #[serde(default)]
    pub edits: Vec<DsEditSpec>,
    /// Review score 0..=10 (pass needs >= 8).
    pub review_score: u8,
    /// Scene id to export.
    pub export_scene: String,
    /// Output path; the extension picks the container.
    pub export_output: String,
    /// Export resolution 720 | 1080 | 1440 | 2160; absent: 1080.
    #[serde(default)]
    pub resolution_p: Option<u32>,
    /// Export fps 1..=120; absent: 30.
    #[serde(default)]
    pub fps: Option<u32>,
    /// Caller-measured export duration in seconds (absent: not_measured).
    #[serde(default)]
    pub measured_duration_s: Option<f64>,
    /// Optional dapi tool name to route (e.g. "probe", "generate").
    #[serde(default)]
    pub route_tool: Option<String>,
    /// Round 4 opt-in real render (default false = plan only).
    /// Caller media: `real_frames` or `real_clips` (+
    /// `real_transitions`) or a single `source_path` rendered
    /// whole; result carries measured `real_output`.
    #[serde(flatten)]
    pub real: crate::rust_form::real_render::RealRenderFields,
}

/// One structural issue, as reported by `check`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct DsCheckIssue {
    pub kind: String,
    pub start_s: f64,
    pub end_s: f64,
    pub detail: String,
}

/// One scene's structural report, as reported by `check`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct DsCheckReport {
    pub scene_id: String,
    pub issues: Vec<DsCheckIssue>,
    pub node_count: usize,
    pub played_duration_s: f64,
}

/// The export plan for one scene.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct DsExport {
    pub scene_id: String,
    pub container: String,
    pub video_codec: String,
    pub audio_codec: String,
    pub ffmpeg_command: String,
    pub swaps: Vec<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct DiffusionEditorResult {
    pub state: String,
    pub scenes: usize,
    pub elements: usize,
    pub check_issues: usize,
    pub check_reports: Vec<DsCheckReport>,
    pub review_score: u8,
    pub export: DsExport,
    /// Routing of `route_tool`, if one was asked for.
    #[serde(default)]
    pub route: Option<String>,
    /// Round 4: measured real render, present only when
    /// `execute_real` rendered caller media.
    #[serde(default)]
    pub real_output: Option<crate::rust_form::real_render::RealOutput>,
}

fn parse_kind(kind: &str) -> Result<ElementKind> {
    match kind {
        "video" => Ok(ElementKind::Video),
        "image" => Ok(ElementKind::Image),
        "text" => Ok(ElementKind::Text),
        "audio" => Ok(ElementKind::Audio),
        "caption" => Ok(ElementKind::Caption),
        "rect" => Ok(ElementKind::Rect),
        "ellipse" => Ok(ElementKind::Ellipse),
        "group" => Ok(ElementKind::Group),
        "html" => Ok(ElementKind::Html),
        "adjustmentlayer" => Ok(ElementKind::AdjustmentLayer),
        other => Err(DriverError::Input(format!(
            "unknown element kind {other:?} (video | image | text | audio | caption | rect | ellipse | group | html | adjustmentlayer)"
        ))),
    }
}

fn check_view(report: &CheckReport) -> DsCheckReport {
    DsCheckReport {
        scene_id: report.scene_id.clone(),
        issues: report
            .issues
            .iter()
            .map(|i| DsCheckIssue {
                kind: i.kind.to_string(),
                start_s: i.start_s,
                end_s: i.end_s,
                detail: i.detail.clone(),
            })
            .collect(),
        node_count: report.node_count,
        played_duration_s: report.played_duration_s,
    }
}

pub fn run_diffusion_editor(req: DiffusionEditorRequest) -> Result<DiffusionEditorResult> {
    // Round 4 execute_real: caller media rendered for real;
    // default plan unchanged.
    let real_output = req.real.execute("diffusion-editor")?;
    let mut scenes: Vec<Scene> = Vec::new();
    let mut element_count = 0usize;
    for spec in &req.scenes {
        let mut scene = Scene::new(&spec.id, &spec.name, spec.width, spec.height);
        for el in &spec.elements {
            let mut element = Element::new(&el.id, parse_kind(&el.kind)?, el.start_s, el.end_s);
            element.src = el.src.clone();
            element.text = el.text.clone();
            element.width = el.width.unwrap_or(0.0);
            element.height = el.height.unwrap_or(0.0);
            element.hidden = el.hidden.unwrap_or(false);
            element.source_failed = el.source_failed.unwrap_or(false);
            scene.elements.push(element);
            element_count += 1;
        }
        scenes.push(scene);
    }
    let scene_count = scenes.len();
    let mut project = DsProject::new();
    outcome_to_result(project.open(scenes))?;
    for edit in &req.edits {
        outcome_to_result(project.edit_element(
            &edit.scene_id,
            &edit.element_id,
            edit.start_s,
            edit.end_s,
        ))?;
    }
    let reports = project.check();
    let check_issues: usize = reports.iter().map(|r| r.issues.len()).sum();
    outcome_to_result(project.review(req.review_score))?;
    outcome_to_result(project.mark_exported())?;
    let settings = ExportSettings {
        resolution_p: req.resolution_p.unwrap_or(1080),
        fps: req.fps.unwrap_or(30),
        ..Default::default()
    };
    let plan = ExportPlan::build(&req.export_scene, &req.export_output, settings)?;
    outcome_to_result(project.deliver(req.measured_duration_s))?;
    let route = req.route_tool.as_deref().map(|name| match route_tool(name) {
        Route::To(op) => format!("to:{op:?}"),
        Route::Refused(o) => format!("refused:{o:?}"),
    });
    Ok(DiffusionEditorResult {
            real_output,
        state: format!("{:?}", project.state),
        scenes: scene_count,
        elements: element_count,
        check_issues,
        check_reports: reports.iter().map(check_view).collect(),
        review_score: req.review_score,
        export: DsExport {
            scene_id: plan.scene_id,
            container: format!("{:?}", plan.container),
            video_codec: format!("{:?}", plan.video_codec),
            audio_codec: format!("{:?}", plan.audio_codec),
            ffmpeg_command: plan.ffmpeg_command,
            swaps: plan.swaps,
        },
        route,
    })
}

#[cfg(test)]
mod wrapper_tests {
    use super::*;
    use crate::rust_form::diffusion_editor::timeline::{Sequence, SequenceClip, Transition};

    fn sample_request() -> DiffusionEditorRequest {
        DiffusionEditorRequest {
            real: Default::default(),
            scenes: vec![DsSceneSpec {
                id: "intro".to_string(),
                name: "Intro".to_string(),
                width: 1920,
                height: 1080,
                elements: vec![
                    DsElementSpec {
                        id: "clip1".to_string(),
                        kind: "video".to_string(),
                        src: Some("b-roll/drone.mp4".to_string()),
                        text: None,
                        start_s: 0.0,
                        end_s: 6.0,
                        width: Some(1920.0),
                        height: Some(1080.0),
                        hidden: None,
                        source_failed: None,
                    },
                    DsElementSpec {
                        id: "title1".to_string(),
                        kind: "text".to_string(),
                        src: None,
                        text: Some("Hello".to_string()),
                        start_s: 1.0,
                        end_s: 5.0,
                        width: Some(1920.0),
                        height: Some(1080.0),
                        hidden: None,
                        source_failed: None,
                    },
                ],
            }],
            edits: vec![DsEditSpec {
                scene_id: "intro".to_string(),
                element_id: "clip1".to_string(),
                start_s: 0.0,
                end_s: 5.0,
            }],
            review_score: 9,
            export_scene: "intro".to_string(),
            export_output: "/tmp/intro.mp4".to_string(),
            resolution_p: None,
            fps: None,
            measured_duration_s: Some(5.0),
            route_tool: Some("probe".to_string()),
        }
    }

    #[test]
    fn diffusion_editor_delivers_intro_shape() {
        let r = run_diffusion_editor(sample_request()).unwrap();
        assert_eq!(r.state, "Delivered");
        assert_eq!(r.scenes, 1);
        assert_eq!(r.elements, 2);
        assert_eq!(r.check_issues, 0);
        assert_eq!(r.export.container, "Mp4");
        assert_eq!(r.export.video_codec, "Avc");
        assert!(r.export.ffmpeg_command.contains("libx264"));
        assert!(r.export.ffmpeg_command.contains("/tmp/intro.mp4"));
        assert_eq!(r.route.as_deref(), Some("to:Inspect"));
    }

    #[test]
    fn diffusion_editor_webm_swaps_codecs() {
        let mut req = sample_request();
        req.export_output = "/tmp/intro.webm".to_string();
        let r = run_diffusion_editor(req).unwrap();
        assert_eq!(r.export.video_codec, "Vp9");
        assert_eq!(r.export.audio_codec, "Opus");
        assert_eq!(r.export.swaps.len(), 2);
    }

    #[test]
    fn diffusion_editor_review_below_bar_blocks_delivery() {
        let mut req = sample_request();
        req.review_score = 5;
        assert_eq!(
            run_diffusion_editor(req).unwrap_err().mcp_kind(),
            "input"
        );
    }

    #[test]
    fn diffusion_editor_unmeasured_delivery_is_not_measured() {
        let mut req = sample_request();
        req.measured_duration_s = None;
        assert_eq!(
            run_diffusion_editor(req).unwrap_err().mcp_kind(),
            "not_measured"
        );
    }

    #[test]
    fn diffusion_editor_generate_and_transcribe_stay_refused() {
        assert_eq!(
            route_tool("generate"),
            Route::Refused(Outcome::Unsupported("paid credits / cloud generation"))
        );
        assert_eq!(
            route_tool("transcribe"),
            Route::Refused(Outcome::Unsupported("no speech model weights here"))
        );
        assert_eq!(tools::routed_count(), (7, 18));
    }

    #[test]
    fn diffusion_editor_sequence_dissolve_is_renderable() {
        let mut seq = Sequence::new();
        seq.clips.push(SequenceClip {
            src: "intro.mp4".into(),
            start_s: 0.0,
            end_s: 12.0,
            transition: Some(Transition::dissolve()),
        });
        seq.clips.push(SequenceClip {
            src: "main.mp4".into(),
            start_s: 12.0,
            end_s: 24.0,
            transition: None,
        });
        outcome_to_result(seq.validate()).unwrap();
        assert_eq!(seq.duration_s(), 24.0);
        assert_eq!(
            seq.clips[0].transition.unwrap().renderable_in_ali_studio(),
            Ok("crossfade (xfade + acrossfade)")
        );
    }
}
