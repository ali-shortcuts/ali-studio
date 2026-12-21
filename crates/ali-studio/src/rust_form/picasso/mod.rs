//! Picasso Suite wrapper (Agent Z, round 7).
//!
//! Rust-form workflow shape only — NOT a port of Picasso Suite's code
//! (GPL-3.0-or-later, Rust + egui desktop NLE). No Picasso Suite code
//! was copied, vendored, installed, or run; the README was read as page
//! text only. DEDUP at merge: the work dir's `PicassoError` (and its
//! `input` / `unsupported` / `not_measured` helpers) was dropped for
//! the crate's single `driver_common::DriverError`.
//!
//! The work dir's millisecond `Timeline` / `Clip` / `Track` /
//! `TrackKind` stay module-local: they are the Edit-page command
//! model, a genuinely different shape from the crate's Timeline v0.2
//! types in `lib.rs` (RationalTime / PathBuf), the same precedent as
//! opentake's own multitrack Timeline (round 6) and concat's local
//! types (this round).
//!
//! Runs the eight-page flow end to end: build the timeline from the
//! request -> walk the pages in order -> optional blade edit -> optional
//! grade plan (Color page, data only) -> optional bounce plan
//! (Fairlight page, data only) -> optional render-queue enqueue ->
//! optional deliver (verified only as the caller measured it) ->
//! optional interchange export plan. Real colour grading, real
//! per-track mixing, `.drp` import and FCP XML / AAF / EDL export stay
//! `Unsupported` (OTIO is a plan — Ali Studio has `export-otio` since
//! Agent Y); speed != 1.0 and multicam stay `Unsupported`.

pub mod audio;
pub mod color;
pub mod deliver;
pub mod project;
pub mod timeline;

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use audio::{AudioTrack, Mix};
use color::{ColorNode, Grade, NodeKind};
use deliver::{export_interchange, Interchange, Preset};
use project::{DeliveryReceipt, Page, PicassoProject};
use timeline::{Clip, Timeline, TrackKind};

/// One clip in a request track (millisecond command model).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PicassoClipSpec {
    pub id: String,
    pub source: String,
    pub start_ms: u64,
    pub duration_ms: u64,
    #[serde(default)]
    pub source_in_ms: u64,
}

/// One track in a request timeline.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PicassoTrackSpec {
    /// "video" or "audio".
    pub kind: String,
    pub name: String,
    #[serde(default)]
    pub clips: Vec<PicassoClipSpec>,
}

/// One blade edit, applied after the pages are walked.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct BladeSpec {
    pub track: usize,
    pub clip_id: String,
    pub at_ms: u64,
}

/// One grade node, as data (wheels stay neutral; LUT / qualifier by name).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct GradeNodeSpec {
    /// "serial" | "parallel" | "layer".
    pub kind: String,
    pub name: String,
    #[serde(default)]
    pub lut: Option<String>,
    #[serde(default)]
    pub qualifier: Option<String>,
}

/// A grade plan request (Color page, data only).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct GradeSpec {
    pub clip_id: String,
    pub nodes: Vec<GradeNodeSpec>,
}

/// One Fairlight track, as data (EQ / compressor are not in the spec).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct MixTrackSpec {
    pub name: String,
    #[serde(default)]
    pub volume_db: f32,
}

/// A bounce-mix plan request (Fairlight page, data only).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct MixSpec {
    pub tracks: Vec<MixTrackSpec>,
}

/// One Picasso Suite run.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PicassoSuiteRequest {
    pub name: String,
    pub fps: u32,
    pub width: u32,
    pub height: u32,
    #[serde(default)]
    pub tracks: Vec<PicassoTrackSpec>,
    /// Pages to walk, in order (e.g. ["Photo", "Cut", "Edit", "Fusion",
    /// "Color", "Fairlight"]). Forward jumps skip unvisited pages only
    /// in order; an unknown name is an input error.
    #[serde(default)]
    pub pages: Vec<String>,
    #[serde(default)]
    pub blade: Option<BladeSpec>,
    /// Grade plan (Color page). Absent: no grade plan.
    #[serde(default)]
    pub grade: Option<GradeSpec>,
    /// Bounce-mix plan (Fairlight page). Absent: no bounce plan.
    #[serde(default)]
    pub mix: Option<MixSpec>,
    /// Deliver preset: "reels" | "shorts" | "tiktok" | "prores".
    /// Needs `preset` + `output` together; absent: nothing enqueued.
    #[serde(default)]
    pub preset: Option<String>,
    #[serde(default)]
    pub output: Option<String>,
    /// Caller-measured verification for `deliver`. Absent: no deliver.
    #[serde(default)]
    pub verified: Option<bool>,
    /// Interchange export plan: "otio" | "edl" | "fcpxml" | "aaf" |
    /// "drp". Absent: no interchange plan.
    #[serde(default)]
    pub interchange: Option<String>,
    /// Round 4 opt-in real render (default false = plan only).
    /// Caller media: `real_frames` or `real_clips` (+
    /// `real_transitions`) or a single `source_path` rendered
    /// whole; result carries measured `real_output`.
    #[serde(flatten)]
    pub real: crate::rust_form::real_render::RealRenderFields,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PicassoSuiteResult {
    pub duration_ms: u64,
    pub current_page: String,
    pub visited: Vec<String>,
    #[serde(default)]
    pub delivery: Option<DeliveryReceipt>,
    #[serde(default)]
    pub grade_plan: Option<String>,
    #[serde(default)]
    pub bounce_plan: Option<String>,
    #[serde(default)]
    pub interchange: Option<String>,
    /// Round 4: measured real render, present only when
    /// `execute_real` rendered caller media.
    #[serde(default)]
    pub real_output: Option<crate::rust_form::real_render::RealOutput>,
}

fn parse_page(name: &str) -> Result<Page> {
    match name {
        "Media" => Ok(Page::Media),
        "Photo" => Ok(Page::Photo),
        "Cut" => Ok(Page::Cut),
        "Edit" => Ok(Page::Edit),
        "Fusion" => Ok(Page::Fusion),
        "Color" => Ok(Page::Color),
        "Fairlight" => Ok(Page::Fairlight),
        "Deliver" => Ok(Page::Deliver),
        other => Err(DriverError::Input(format!(
            "unknown Picasso page {other:?} (Media/Photo/Cut/Edit/Fusion/Color/Fairlight/Deliver)"
        ))),
    }
}

fn parse_node_kind(kind: &str) -> Result<NodeKind> {
    match kind {
        "serial" => Ok(NodeKind::Serial),
        "parallel" => Ok(NodeKind::Parallel),
        "layer" => Ok(NodeKind::Layer),
        other => Err(DriverError::Input(format!(
            "unknown grade node kind {other:?} (serial/parallel/layer)"
        ))),
    }
}

fn parse_preset(name: &str) -> Result<Preset> {
    match name {
        "reels" => Ok(Preset::reels()),
        "shorts" => Ok(Preset::shorts()),
        "tiktok" => Ok(Preset::tiktok()),
        "prores" => Ok(Preset::prores()),
        other => Err(DriverError::Input(format!(
            "unknown deliver preset {other:?} (reels/shorts/tiktok/prores)"
        ))),
    }
}

fn parse_interchange(name: &str) -> Result<Interchange> {
    match name {
        "otio" => Ok(Interchange::Otio),
        "edl" => Ok(Interchange::Edl),
        "fcpxml" => Ok(Interchange::FcpXml),
        "aaf" => Ok(Interchange::Aaf),
        "drp" => Ok(Interchange::Drp),
        other => Err(DriverError::Input(format!(
            "unknown interchange format {other:?} (otio/edl/fcpxml/aaf/drp)"
        ))),
    }
}

pub fn run_picasso_suite(req: PicassoSuiteRequest) -> Result<PicassoSuiteResult> {
    // Round 4 execute_real: caller media rendered for real;
    // default plan unchanged.
    let real_output = req.real.execute("picasso-suite")?;
    let mut tl = Timeline::new(req.fps, req.width, req.height)?;
    for track in &req.tracks {
        let kind = match track.kind.as_str() {
            "video" => TrackKind::Video,
            "audio" => TrackKind::Audio,
            other => {
                return Err(DriverError::Input(format!(
                    "unknown track kind {other:?} (video/audio)"
                )))
            }
        };
        let idx = tl.add_track(kind, &track.name);
        for clip in &track.clips {
            let mut c = Clip::new(&clip.id, &clip.source, clip.start_ms, clip.duration_ms)?;
            c.source_in_ms = clip.source_in_ms;
            tl.add_clip(idx, c)?;
        }
    }
    let mut project = PicassoProject::new(&req.name, tl)?;
    for page in &req.pages {
        project.go_to(parse_page(page)?)?;
    }
    if let Some(blade) = &req.blade {
        project
            .timeline
            .blade(blade.track, &blade.clip_id, blade.at_ms)?;
    }
    let grade_plan = match &req.grade {
        Some(spec) => {
            let mut grade = Grade::new(&spec.clip_id);
            for node in &spec.nodes {
                let mut n = ColorNode::new(parse_node_kind(&node.kind)?, &node.name);
                n.lut = node.lut.clone();
                n.qualifier = node.qualifier.clone();
                grade.add_node(n)?;
            }
            Some(grade.plan()?)
        }
        None => None,
    };
    let bounce_plan = match &req.mix {
        Some(spec) => {
            let mut mix = Mix::new();
            for track in &spec.tracks {
                let mut t = AudioTrack::new(&track.name);
                t.set_volume(track.volume_db)?;
                mix.add_track(t)?;
            }
            Some(mix.bounce_plan()?)
        }
        None => None,
    };
    match (&req.preset, &req.output) {
        (Some(preset), Some(output)) => {
            project.enqueue_render(parse_preset(preset)?, output)?;
        }
        (None, None) => {}
        _ => {
            return Err(DriverError::Input(
                "render queue needs both preset and output".to_string(),
            ))
        }
    }
    let delivery = match req.verified {
        Some(verified) => Some(project.deliver(verified)?),
        None => None,
    };
    let interchange = match &req.interchange {
        Some(name) => Some(export_interchange(
            parse_interchange(name)?,
            project.timeline.duration_ms(),
        )?),
        None => None,
    };
    Ok(PicassoSuiteResult {
            real_output,
        duration_ms: project.timeline.duration_ms(),
        current_page: project.current.name().to_string(),
        visited: project
            .visited
            .iter()
            .map(|p| p.name().to_string())
            .collect(),
        delivery,
        grade_plan,
        bounce_plan,
        interchange,
    })
}

#[cfg(test)]
mod wrapper_tests {
    use super::*;

    fn sample_request() -> PicassoSuiteRequest {
        PicassoSuiteRequest {
            real: Default::default(),
            name: "demo".to_string(),
            fps: 30,
            width: 1920,
            height: 1080,
            tracks: vec![PicassoTrackSpec {
                kind: "video".to_string(),
                name: "V1".to_string(),
                clips: vec![
                    PicassoClipSpec {
                        id: "a".to_string(),
                        source: "a.mp4".to_string(),
                        start_ms: 0,
                        duration_ms: 4000,
                        source_in_ms: 0,
                    },
                    PicassoClipSpec {
                        id: "b".to_string(),
                        source: "b.mp4".to_string(),
                        start_ms: 4000,
                        duration_ms: 4000,
                        source_in_ms: 0,
                    },
                ],
            }],
            pages: vec![
                "Photo".to_string(),
                "Cut".to_string(),
                "Edit".to_string(),
                "Fusion".to_string(),
                "Color".to_string(),
                "Fairlight".to_string(),
            ],
            blade: Some(BladeSpec {
                track: 0,
                clip_id: "a".to_string(),
                at_ms: 1500,
            }),
            grade: Some(GradeSpec {
                clip_id: "a".to_string(),
                nodes: vec![GradeNodeSpec {
                    kind: "serial".to_string(),
                    name: "look".to_string(),
                    lut: Some("teal-orange.cube".to_string()),
                    qualifier: None,
                }],
            }),
            mix: Some(MixSpec {
                tracks: vec![MixTrackSpec {
                    name: "A1".to_string(),
                    volume_db: -3.0,
                }],
            }),
            preset: Some("reels".to_string()),
            output: Some("out.mp4".to_string()),
            verified: Some(true),
            interchange: Some("otio".to_string()),
        }
    }

    #[test]
    fn picasso_suite_wrapper_delivers() {
        let r = run_picasso_suite(sample_request()).unwrap();
        assert_eq!(r.duration_ms, 8000);
        assert_eq!(r.current_page, "Fairlight");
        assert_eq!(
            r.visited,
            vec![
                "Media",
                "Photo",
                "Cut",
                "Edit",
                "Fusion",
                "Color",
                "Fairlight"
            ]
        );
        let receipt = r.delivery.unwrap();
        assert_eq!(receipt.preset_name, "reels");
        assert_eq!(receipt.duration_ms, 8000);
        assert_eq!(receipt.frames, 240);
        assert!(receipt.verified);
        assert!(r
            .grade_plan
            .as_deref()
            .unwrap()
            .contains("teal-orange.cube"));
        assert!(r.bounce_plan.as_deref().unwrap().contains("1 track(s)"));
        assert!(r
            .interchange
            .as_deref()
            .unwrap()
            .contains("otio export plan"));
    }

    #[test]
    fn picasso_suite_pages_must_walk_in_order() {
        let mut req = sample_request();
        req.pages = vec!["Edit".to_string()]; // Photo, Cut first
        let err = run_picasso_suite(req).unwrap_err();
        assert_eq!(err.mcp_kind(), "input");
    }

    #[test]
    fn picasso_suite_edl_and_drp_are_refused() {
        let mut req = sample_request();
        req.interchange = Some("edl".to_string());
        assert_eq!(
            run_picasso_suite(req).unwrap_err().mcp_kind(),
            "unsupported"
        );
        let mut req = sample_request();
        req.interchange = Some("drp".to_string());
        assert_eq!(run_picasso_suite(req).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn picasso_suite_deliver_needs_pages_and_queue() {
        let mut req = sample_request();
        req.pages = vec!["Photo".to_string(), "Cut".to_string(), "Edit".to_string()];
        req.preset = None;
        req.output = None;
        let err = run_picasso_suite(req).unwrap_err();
        assert_eq!(err.mcp_kind(), "input");
    }
}
