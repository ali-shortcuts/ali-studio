//! Natron wrapper (Agent AC, round 10).
//!
//! Rust-form workflow shape only — NOT a port of NatronGitHub/Natron's
//! code (GPL-2.0). Built from the Natron workflow shape (Read -> effect
//! nodes -> Merge -> Write, keyframed parameters, headless batch
//! rendering of a frame range) re-expressed in original Rust; no repo
//! text was copied and no repo code was run, installed, or built here.
//! Natron is GPL-2.0, so its code, docs, and presets are never
//! vendored into Ali Studio — this module is a from-scratch
//! re-expression of the command shape.
//!
//! The shape: a node graph (Read / Write / Merge / Transform / Grade /
//! Keyer / Blur / Roto / Tracker / Text / TimeOffset / Group / OpenFx,
//! validated acyclic by Kahn topological order, exactly one Write
//! node), keyframe curves (a parameter is a pure function of frame —
//! the same rule as Ali Studio's Lane A), a review gate (bar 8/10,
//! max 3 rounds), a render plan (frame range, fps, resolution,
//! proxy factor, Write target, ffmpeg mux command as data), and
//! delivery verified only from caller-supplied rendered-frame
//! counts — all as plans, never a render. A finished composite
//! enters Ali Studio as ONE Timeline v0.2 clip (the Remotion Lane B
//! rule); the rendered image sequence is muxed by the existing
//! FFmpeg engine.
//!
//! DEDUP at merge: the work dir's own `NatronError` (Input /
//! Unsupported / NotMeasured / Cancelled) and its `Result` alias
//! were dropped for the crate's single `driver_common::DriverError`
//! and `rust_form::Result` (`Cancelled` messages are lost —
//! `DriverError::Cancelled` is a unit variant, motion-design
//! precedent). The work dir's `ReviewGate` was dropped for the
//! crate's shared `rust_form::ReviewGate` (bar 8, max 3 rounds);
//! the 3rd failed round is `Cancelled`, as the work dir's gate
//! did. Review notes are kept on the project as `reviews`
//! (`Review { score, notes }`), since the shared gate carries no
//! notes. `Fps` / `Frame` moved here from the work dir's lib.rs.
//! `Graph` / `Node` / `NodeKind` / `KeyframeCurve` / `Keyframe` /
//! `Interp` / `RenderPlan` / `WriteTarget` stay module-local: they
//! are Natron's own command-model shapes.
//!
//! Honest refusals, never faked: real keying (chroma / difference /
//! hue), rotoscoping, tracking, 32-bit float linear colour pipeline,
//! OpenColorIO colour management, OpenFX plugins (any `OpenFx` node
//! is refused at `add_node`), multi-channel EXR compositing, GPU
//! rendering, proxy rendering beyond the recorded factor, Python
//! scripting / parameter expressions / PyPlugs, speed != 1.0
//! retiming at render.

pub mod graph;
pub mod keyframes;
pub mod project;
pub mod render;

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use graph::{Node, NodeKind};
use keyframes::{Interp, Keyframe, KeyframeCurve};
use project::NatronProject;
use render::{RenderPlan, WriteTarget};

pub use graph::{Edge, Graph};

/// A frame number in the project's timeline (0-based).
pub type Frame = u32;

/// Frames per second. Natron projects are frame-based; 24/25/30 are
/// the common choices. Anything <= 0 or > 120 is refused as input.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fps(pub f64);

impl Fps {
    pub fn new(v: f64) -> Result<Self> {
        if v > 0.0 && v <= 120.0 {
            Ok(Fps(v))
        } else {
            Err(DriverError::Input(format!(
                "fps {v} out of range (0, 120]"
            )))
        }
    }
}

/// One Natron run: import -> nodes -> curves -> finish graph ->
/// review -> render plan -> deliver.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct NatronRequest {
    pub name: String,
    pub fps: f64,
    pub width: u32,
    pub height: u32,
    pub first_frame: u32,
    pub last_frame: u32,
    /// Media to import as Read nodes ({id, path}).
    #[serde(default)]
    pub media: Vec<MediaInput>,
    /// Extra nodes to add ({id, kind, path}).
    #[serde(default)]
    pub nodes: Vec<NodeInput>,
    /// Edges ({from_id, to_id, slot}).
    #[serde(default)]
    pub connects: Vec<ConnectInput>,
    /// Keyframe curves ({name, interp, keyframes [[frame, value]]}).
    #[serde(default)]
    pub curves: Vec<CurveInput>,
    /// Write pattern, e.g. "demo_%04d.png".
    pub write_pattern: String,
    /// Render target: "image" (sequence) | "video" (single file).
    #[serde(default = "default_target")]
    pub target: String,
    /// Review rounds ({score, notes}).
    #[serde(default)]
    pub review_scores: Vec<ReviewInput>,
    /// Optional frame to query the first curve at.
    #[serde(default)]
    pub curve_query_frame: Option<u32>,
    /// Caller-measured rendered frame count for delivery.
    #[serde(default)]
    pub measured_frames: Option<u64>,
    /// Round 4 opt-in real render (default false = plan only).
    /// Caller media: `real_frames` or `real_clips` (+
    /// `real_transitions`) or a single `source_path` rendered
    /// whole; result carries measured `real_output`.
    #[serde(flatten)]
    pub real: crate::rust_form::real_render::RealRenderFields,
}

fn default_target() -> String {
    "image".to_string()
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct MediaInput {
    pub id: String,
    pub path: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct NodeInput {
    pub id: String,
    /// read | write | merge | transform | grade | keyer | blur |
    /// roto | tracker | text | time_offset | group | openfx:<name>.
    pub kind: String,
    #[serde(default)]
    pub path: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ConnectInput {
    pub from: String,
    pub to: String,
    pub slot: usize,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct CurveInput {
    pub name: String,
    /// linear | smooth | constant.
    pub interp: String,
    pub keyframes: Vec<(u32, f64)>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ReviewInput {
    pub score: u8,
    #[serde(default)]
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct NatronResult {
    pub stage: String,
    pub frame_count: u64,
    pub duration_ms: u64,
    pub render_order: Vec<String>,
    #[serde(default)]
    pub curve_value: Option<f64>,
    pub mux_command: String,
    pub natron_command: String,
    pub delivered: bool,
    /// Round 4: measured real render, present only when
    /// `execute_real` rendered caller media.
    #[serde(default)]
    pub real_output: Option<crate::rust_form::real_render::RealOutput>,
}

fn parse_node_kind(kind: &str) -> Result<NodeKind> {
    match kind {
        "read" => Ok(NodeKind::Read),
        "write" => Ok(NodeKind::Write),
        "merge" => Ok(NodeKind::Merge),
        "transform" => Ok(NodeKind::Transform),
        "grade" => Ok(NodeKind::Grade),
        "keyer" => Ok(NodeKind::Keyer),
        "blur" => Ok(NodeKind::Blur),
        "roto" => Ok(NodeKind::Roto),
        "tracker" => Ok(NodeKind::Tracker),
        "text" => Ok(NodeKind::Text),
        "time_offset" => Ok(NodeKind::TimeOffset),
        "group" => Ok(NodeKind::Group),
        other if other.starts_with("openfx:") => Ok(NodeKind::OpenFx(
            other.trim_start_matches("openfx:").to_string(),
        )),
        other => Err(DriverError::Input(format!(
            "unknown natron node kind {other:?} (want read|write|merge|transform|grade|keyer|blur|roto|tracker|text|time_offset|group|openfx:<name>)"
        ))),
    }
}

fn parse_interp(interp: &str) -> Result<Interp> {
    match interp {
        "linear" => Ok(Interp::Linear),
        "smooth" => Ok(Interp::Smooth),
        "constant" => Ok(Interp::Constant),
        other => Err(DriverError::Input(format!(
            "unknown natron interpolation {other:?} (want linear|smooth|constant)"
        ))),
    }
}

pub fn run_natron(req: NatronRequest) -> Result<NatronResult> {
    // Round 4 execute_real: caller media rendered for real;
    // default plan unchanged.
    let real_output = req.real.execute("natron")?;
    if req.review_scores.is_empty() {
        return Err(DriverError::Input(
            "natron needs at least one review score (bar 8/10)".to_string(),
        ));
    }
    let mut project = NatronProject::new(
        &req.name,
        req.fps,
        req.width,
        req.height,
        req.first_frame,
        req.last_frame,
    )?;
    for m in req.media {
        project.import_media(&m.id, &m.path)?;
    }
    for n in req.nodes {
        let mut node = Node::new(&n.id, parse_node_kind(&n.kind)?);
        node.path = n.path;
        project.add_node(node)?;
    }
    for c in req.connects {
        project.connect(&c.from, &c.to, c.slot)?;
    }
    for curve in req.curves {
        let keys = curve
            .keyframes
            .iter()
            .map(|(frame, value)| Keyframe {
                frame: *frame,
                value: *value,
            })
            .collect();
        project.add_curve(KeyframeCurve::new(
            &curve.name,
            parse_interp(&curve.interp)?,
            keys,
        )?);
    }
    let order = project.finish_graph(&req.write_pattern)?;
    let curve_value = match (req.curve_query_frame, project.curves.first()) {
        (Some(frame), Some(curve)) => Some(curve.value_at(frame)),
        _ => None,
    };
    for r in req.review_scores {
        if project.review(r.score, r.notes)? {
            break;
        }
    }
    let target = match req.target.as_str() {
        "image" => WriteTarget::ImageSequence {
            pattern: req.write_pattern.clone(),
        },
        "video" => WriteTarget::VideoFile {
            path: req.write_pattern.clone(),
        },
        other => {
            return Err(DriverError::Input(format!(
                "unknown natron target {other:?} (want image|video)"
            )))
        }
    };
    let plan: RenderPlan = project.render_plan(target)?;
    let delivered = project.deliver(req.measured_frames)?;
    Ok(NatronResult {
            real_output,
        stage: format!("{:?}", project.stage),
        frame_count: plan.frame_count,
        duration_ms: plan.duration_ms,
        render_order: order,
        curve_value,
        mux_command: plan.mux_command()?,
        natron_command: plan.natron_command(),
        delivered,
    })
}

#[cfg(test)]
mod wrapper_tests {
    use super::*;

    fn sample_request() -> NatronRequest {
        NatronRequest {
            real: Default::default(),
            name: "demo_shot".to_string(),
            fps: 24.0,
            width: 1920,
            height: 1080,
            first_frame: 0,
            last_frame: 47,
            media: vec![
                MediaInput {
                    id: "plate".to_string(),
                    path: "plate.mp4".to_string(),
                },
                MediaInput {
                    id: "bg".to_string(),
                    path: "bg.mp4".to_string(),
                },
            ],
            nodes: vec![
                NodeInput {
                    id: "grade".to_string(),
                    kind: "grade".to_string(),
                    path: None,
                },
                NodeInput {
                    id: "merge".to_string(),
                    kind: "merge".to_string(),
                    path: None,
                },
            ],
            connects: vec![
                ConnectInput {
                    from: "plate".to_string(),
                    to: "grade".to_string(),
                    slot: 0,
                },
                ConnectInput {
                    from: "grade".to_string(),
                    to: "merge".to_string(),
                    slot: 0,
                },
                ConnectInput {
                    from: "bg".to_string(),
                    to: "merge".to_string(),
                    slot: 1,
                },
            ],
            curves: vec![CurveInput {
                name: "grade.gain".to_string(),
                interp: "smooth".to_string(),
                keyframes: vec![(0, 1.0), (47, 1.25)],
            }],
            write_pattern: "demo_%04d.png".to_string(),
            target: "image".to_string(),
            review_scores: vec![ReviewInput {
                score: 9,
                notes: vec!["clean comp".to_string()],
            }],
            curve_query_frame: Some(24),
            measured_frames: Some(48),
        }
    }

    #[test]
    fn natron_full_flow_delivers() {
        let r = run_natron(sample_request()).unwrap();
        assert_eq!(r.stage, "Delivered");
        assert_eq!(r.frame_count, 48);
        assert_eq!(r.duration_ms, 2000);
        assert!(r.delivered);
        let v = r.curve_value.unwrap();
        assert!((v - 1.125).abs() < 0.01, "gain at frame 24: {v}");
        assert!(r.mux_command.contains("ffmpeg"));
        assert!(r.natron_command.contains("Natron"));
    }

    #[test]
    fn natron_keyer_is_refused() {
        let mut req = sample_request();
        req.nodes = vec![NodeInput {
            id: "key".to_string(),
            kind: "keyer".to_string(),
            path: None,
        }];
        req.connects = vec![ConnectInput {
            from: "plate".to_string(),
            to: "key".to_string(),
            slot: 0,
        }];
        req.curves = vec![];
        assert!(run_natron(req).is_err());
    }

    #[test]
    fn natron_openfx_is_refused() {
        let mut req = sample_request();
        req.nodes.push(NodeInput {
            id: "ofx".to_string(),
            kind: "openfx:denoise".to_string(),
            path: None,
        });
        assert!(run_natron(req).is_err());
    }
}
