//! The compositing project: Natron's project workflow as a state machine.
//!
//!   Empty -> MediaImported -> Composited -> Reviewed -> Rendered -> Delivered
//!
//! A Natron project is a node graph plus keyframed parameters plus a
//! frame range. Review uses the same bar as the rest of Ali Studio
//! (8/10, max 3 rounds). `render()` never renders pixels here — it
//! produces a `RenderPlan` (see render.rs) and the caller runs it; a
//! finished composite enters Ali Studio as ONE Timeline v0.2 clip.

use crate::driver_common::DriverError;
use crate::rust_form::{AxisScore, Result, ReviewGate};

use super::graph::{Graph, Node, NodeKind};
use super::keyframes::KeyframeCurve;
use super::render::{RenderPlan, WriteTarget};
use super::{Fps, Frame};

/// Project lifecycle stages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectStage {
    Empty,
    MediaImported,
    Composited,
    Reviewed,
    Rendered,
    Delivered,
}

/// A review round: a score out of 10 and the notes that came with it.
#[derive(Debug, Clone)]
pub struct Review {
    pub score: u8,
    pub notes: Vec<String>,
}

/// A Natron-style compositing project.
#[derive(Debug, Clone)]
pub struct NatronProject {
    pub name: String,
    pub fps: Fps,
    pub width: u32,
    pub height: u32,
    pub first_frame: Frame,
    pub last_frame: Frame,
    pub graph: Graph,
    pub curves: Vec<KeyframeCurve>,
    pub stage: ProjectStage,
    pub gate: ReviewGate,
    /// Review rounds so far (score + notes), kept for the caller.
    pub reviews: Vec<Review>,
}

impl NatronProject {
    /// Create a project. Resolution must be positive; the frame range
    /// must be non-empty; fps validated by `Fps::new`.
    pub fn new(
        name: &str,
        fps: f64,
        width: u32,
        height: u32,
        first_frame: Frame,
        last_frame: Frame,
    ) -> Result<Self> {
        if name.trim().is_empty() {
            return Err(DriverError::Input("project name must not be empty".into()));
        }
        if width == 0 || height == 0 {
            return Err(DriverError::Input("resolution must be positive".into()));
        }
        if last_frame < first_frame {
            return Err(DriverError::Input(format!(
                "frame range {first_frame}..{last_frame} is empty"
            )));
        }
        Ok(NatronProject {
            name: name.to_string(),
            fps: Fps::new(fps)?,
            width,
            height,
            first_frame,
            last_frame,
            graph: Graph::new(),
            curves: Vec::new(),
            stage: ProjectStage::Empty,
            gate: ReviewGate::new(8, 3).expect("bar 8, max 3 are valid"),
            reviews: Vec::new(),
        })
    }

    pub fn frame_count(&self) -> u64 {
        (self.last_frame - self.first_frame + 1) as u64
    }

    pub fn duration_ms(&self) -> u64 {
        (self.frame_count() as f64 * 1000.0 / self.fps.0).round() as u64
    }

    /// Import media: add a Read node. Moves Empty -> MediaImported.
    pub fn import_media(&mut self, node_id: &str, path: &str) -> Result<()> {
        if self.stage != ProjectStage::Empty && self.stage != ProjectStage::MediaImported {
            return Err(DriverError::Input(format!(
                "cannot import media in stage {:?}",
                self.stage
            )));
        }
        if path.trim().is_empty() {
            return Err(DriverError::Input("media path must not be empty".into()));
        }
        self.graph
            .add_node(Node::new(node_id, NodeKind::Read).with_path(path))?;
        self.stage = ProjectStage::MediaImported;
        Ok(())
    }

    /// Add any node to the graph (Read/Write excluded here — use
    /// `import_media` / the Write node is added by `finish_graph`).
    pub fn add_node(&mut self, node: Node) -> Result<()> {
        if self.stage == ProjectStage::Empty {
            return Err(DriverError::Input(
                "import media before adding effect nodes".into(),
            ));
        }
        if matches!(node.kind, NodeKind::Read | NodeKind::Write) {
            return Err(DriverError::Input(
                "use import_media for Read and finish_graph for Write".into(),
            ));
        }
        self.graph.add_node(node)
    }

    pub fn connect(&mut self, from: &str, to: &str, input: usize) -> Result<()> {
        self.graph.connect(from, to, input)
    }

    pub fn add_curve(&mut self, curve: KeyframeCurve) {
        self.curves.push(curve);
    }

    /// Finish the graph with a Write node and validate it. Moves
    /// MediaImported -> Composited. Engine-only nodes (Keyer/Roto/
    /// Tracker) make the whole comp unrenderable here: they are listed
    /// in the error, never silently dropped.
    pub fn finish_graph(&mut self, write_path_pattern: &str) -> Result<Vec<String>> {
        if self.stage != ProjectStage::MediaImported {
            return Err(DriverError::Input(format!(
                "cannot finish graph in stage {:?}",
                self.stage
            )));
        }
        self.graph
            .add_node(Node::new("write", NodeKind::Write).with_path(write_path_pattern))?;
        // Connect the graph's single terminal node (the node with no
        // outgoing edge) into the Write node. If there is no single
        // terminal, the comp is ambiguous and the caller must say which
        // branch renders.
        let terminals: Vec<String> = self
            .graph
            .nodes
            .iter()
            .filter(|n| n.id != "write")
            .filter(|n| !self.graph.edges.iter().any(|e| e.from == n.id))
            .map(|n| n.id.clone())
            .collect();
        match terminals.len() {
            1 => self.graph.connect(&terminals[0], "write", 0)?,
            0 => {
                return Err(DriverError::Input(
                    "graph has no terminal node to connect to Write".into(),
                ))
            }
            n => {
                return Err(DriverError::Input(format!(
                    "graph has {n} terminal nodes ({}); connect exactly one to Write",
                    terminals.join(", ")
                )))
            }
        }
        let order = self.graph.validate()?;
        let (_, refused) = self.graph.route_nodes();
        if !refused.is_empty() {
            let names: Vec<String> = refused
                .iter()
                .map(|(id, why)| format!("{id}: {why}"))
                .collect();
            return Err(DriverError::Unsupported(format!(
                "graph needs the Natron engine: {}",
                names.join("; ")
            )));
        }
        self.stage = ProjectStage::Composited;
        Ok(order)
    }

    /// Review the comp (bar 8/10, max 3 rounds). Moves Composited ->
    /// Reviewed on a pass.
    pub fn review(&mut self, score: u8, notes: Vec<String>) -> Result<bool> {
        if self.stage != ProjectStage::Composited {
            return Err(DriverError::Input(format!(
                "cannot review in stage {:?}",
                self.stage
            )));
        }
        if score > 10 {
            return Err(DriverError::Input(format!("review score {score} > 10")));
        }
        self.reviews.push(Review { score, notes });
        let axis = AxisScore::new("review", score.max(1))?;
        let passed = self.gate.record_round(vec![axis])?;
        if !passed && self.gate.rounds_used >= self.gate.max_rounds {
            return Err(DriverError::Cancelled);
        }
        if passed {
            self.stage = ProjectStage::Reviewed;
        }
        Ok(passed)
    }

    /// Produce the render plan for the frame range. Moves Reviewed ->
    /// Rendered. Real rendering (32-bit float pipeline, OFX, GPU) is
    /// refused — the plan is data for the caller to execute with the
    /// tools Ali Studio already has.
    pub fn render_plan(&mut self, target: WriteTarget) -> Result<RenderPlan> {
        if self.stage != ProjectStage::Reviewed {
            return Err(DriverError::Input(format!(
                "cannot render in stage {:?}; review first",
                self.stage
            )));
        }
        let plan = RenderPlan::new(self, target)?;
        self.stage = ProjectStage::Rendered;
        Ok(plan)
    }

    /// Deliver: verify from caller-supplied measured frames only.
    /// Missing measurements are `NotMeasured`, never guessed.
    pub fn deliver(&mut self, rendered_frames: Option<u64>) -> Result<bool> {
        if self.stage != ProjectStage::Rendered {
            return Err(DriverError::Input(format!(
                "cannot deliver in stage {:?}",
                self.stage
            )));
        }
        let Some(n) = rendered_frames else {
            return Err(DriverError::NotMeasured(
                "no rendered-frame count supplied; delivery cannot be verified".into(),
            ));
        };
        if n != self.frame_count() {
            return Err(DriverError::Input(format!(
                "rendered {n} frames but project needs {}",
                self.frame_count()
            )));
        }
        self.stage = ProjectStage::Delivered;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rust_form::natron::graph::NodeKind;
    use crate::rust_form::natron::keyframes::{Interp, Keyframe};

    fn project() -> NatronProject {
        NatronProject::new("shot01", 24.0, 1920, 1080, 0, 47).unwrap()
    }

    #[test]
    fn frame_count_and_duration() {
        let p = project();
        assert_eq!(p.frame_count(), 48);
        assert_eq!(p.duration_ms(), 2000);
    }

    #[test]
    fn full_happy_path() {
        let mut p = project();
        p.import_media("read", "plate.mp4").unwrap();
        p.add_node(Node::new("grade", NodeKind::Grade)).unwrap();
        p.connect("read", "grade", 0).unwrap();
        p.connect("grade", "write", 0).unwrap_err(); // no Write node yet
        let order = p.finish_graph("out_%04d.png").unwrap();
        assert_eq!(order, vec!["read", "grade", "write"]);
        assert!(!p.review(7, vec!["too dark".into()]).unwrap());
        assert!(p.review(9, vec!["good".into()]).unwrap());
        let plan = p
            .render_plan(WriteTarget::ImageSequence {
                pattern: "out_%04d.png".into(),
            })
            .unwrap();
        assert_eq!(plan.frame_count, 48);
        assert!(p.deliver(Some(48)).unwrap());
        assert_eq!(p.stage, ProjectStage::Delivered);
    }

    #[test]
    fn keyer_node_blocks_finish() {
        let mut p = project();
        p.import_media("read", "green.mp4").unwrap();
        p.add_node(Node::new("key", NodeKind::Keyer)).unwrap();
        p.connect("read", "key", 0).unwrap();
        assert!(matches!(
            p.finish_graph("out_%04d.png"),
            Err(DriverError::Unsupported(_))
        ));
    }

    #[test]
    fn third_failed_review_cancels() {
        let mut p = project();
        p.import_media("read", "plate.mp4").unwrap();
        p.add_node(Node::new("grade", NodeKind::Grade)).unwrap();
        p.connect("read", "grade", 0).unwrap();
        p.finish_graph("out_%04d.png").unwrap();
        assert!(!p.review(5, vec![]).unwrap());
        assert!(!p.review(6, vec![]).unwrap());
        assert!(matches!(
            p.review(4, vec![]),
            Err(DriverError::Cancelled)
        ));
    }

    #[test]
    fn render_before_review_refused() {
        let mut p = project();
        p.import_media("read", "plate.mp4").unwrap();
        p.add_node(Node::new("grade", NodeKind::Grade)).unwrap();
        p.connect("read", "grade", 0).unwrap();
        p.finish_graph("out_%04d.png").unwrap();
        assert!(matches!(
            p.render_plan(WriteTarget::ImageSequence {
                pattern: "out_%04d.png".into()
            }),
            Err(DriverError::Input(_))
        ));
    }

    #[test]
    fn deliver_without_measurement_is_not_measured() {
        let mut p = project();
        p.import_media("read", "plate.mp4").unwrap();
        p.add_node(Node::new("grade", NodeKind::Grade)).unwrap();
        p.connect("read", "grade", 0).unwrap();
        p.finish_graph("out_%04d.png").unwrap();
        p.review(8, vec![]).unwrap();
        p.render_plan(WriteTarget::ImageSequence {
            pattern: "out_%04d.png".into(),
        })
        .unwrap();
        assert!(matches!(
            p.deliver(None),
            Err(DriverError::NotMeasured(_))
        ));
    }

    #[test]
    fn bad_project_inputs_refused() {
        assert!(matches!(
            NatronProject::new("x", 0.0, 1920, 1080, 0, 10),
            Err(DriverError::Input(_))
        ));
        assert!(matches!(
            NatronProject::new("x", 24.0, 0, 1080, 0, 10),
            Err(DriverError::Input(_))
        ));
        assert!(matches!(
            NatronProject::new("x", 24.0, 1920, 1080, 10, 5),
            Err(DriverError::Input(_))
        ));
    }

    #[test]
    fn curve_value_lookup() {
        let mut p = project();
        p.add_curve(
            KeyframeCurve::new(
                "grade.gain",
                Interp::Linear,
                vec![
                    Keyframe { frame: 0, value: 1.0 },
                    Keyframe { frame: 47, value: 1.5 },
                ],
            )
            .unwrap(),
        );
        assert_eq!(p.curves[0].value_at(0), 1.0);
    }
}
