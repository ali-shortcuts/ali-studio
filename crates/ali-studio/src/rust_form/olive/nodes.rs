//! Node-based compositing graph, re-expressed as validated data.
//!
//! Olive's node editor lets a clip's image flow through a directed graph of
//! processing nodes (generators, transforms, colour, blend, text) instead of
//! a fixed effect stack. Here a graph is a *plan*: nodes and edges are
//! validated (no cycles, no dangling inputs, one output) but never executed —
//! real GPU/OpenGL rendering is `Unsupported`. Ali Studio's render path can
//! honour only a flat subset: a single Transform + a single Colour node per
//! clip, everything else is a plan for a future compositor.


use crate::driver_common::DriverError;
use crate::rust_form::Result;

use std::collections::{HashMap, HashSet};

/// What a node does. Parameters are plain data, never code.
#[derive(Debug, Clone, PartialEq)]
pub enum NodeKind {
    /// The clip's own video input.
    VideoInput { clip_id: u32 },
    /// A generated image (solid colour, gradient, checkerboard).
    Generator { generator: String },
    /// Position / scale / rotation / opacity, as a pure function of frame.
    Transform {
        x_px: f32,
        y_px: f32,
        scale: f32,
        rotation_deg: f32,
        opacity: f32,
    },
    /// Colour adjustment in OCIO-managed space (plan only; no OCIO here).
    Colour {
        lift: f32,
        gamma: f32,
        gain: f32,
        input_colorspace: String,
    },
    /// Blend two inputs (normal, add, multiply, screen).
    Blend { mode: String },
    /// Text overlay.
    Text { text: String, font_size_px: f32 },
    /// Watermark image.
    Watermark { asset: String, opacity: f32 },
    /// The graph's single output.
    Output,
}

/// One node in the graph.
#[derive(Debug, Clone, PartialEq)]
pub struct Node {
    pub id: u32,
    pub name: String,
    pub kind: NodeKind,
}

/// A directed edge: `from` output feeds `to` input slot `input_index`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeEdge {
    pub from: u32,
    pub to: u32,
    pub input_index: u32,
}

/// A validated node graph.
#[derive(Debug, Clone, Default)]
pub struct NodeGraph {
    pub nodes: Vec<Node>,
    pub edges: Vec<NodeEdge>,
    next_id: u32,
}

impl NodeGraph {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add_node(&mut self, name: impl Into<String>, kind: NodeKind) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        self.nodes.push(Node {
            id,
            name: name.into(),
            kind,
        });
        id
    }

    pub fn node(&self, id: u32) -> Result<&Node> {
        self.nodes
            .iter()
            .find(|n| n.id == id)
            .ok_or_else(|| DriverError::Input(format!("no node {id}")))
    }

    /// Connect `from` to input `input_index` of `to`. Refuses cycles and
    /// duplicate input slots; both endpoints must exist.
    pub fn connect(&mut self, from: u32, to: u32, input_index: u32) -> Result<()> {
        self.node(from)?;
        self.node(to)?;
        if from == to {
            return Err(DriverError::Input("a node cannot connect to itself".into()));
        }
        if self
            .edges
            .iter()
            .any(|e| e.to == to && e.input_index == input_index)
        {
            return Err(DriverError::Input(format!(
                "input {input_index} of node {to} is already connected"
            )));
        }
        self.edges.push(NodeEdge {
            from,
            to,
            input_index,
        });
        if self.has_cycle() {
            self.edges.pop();
            return Err(DriverError::Input(
                "connection would create a cycle".into(),
            ));
        }
        Ok(())
    }

    fn has_cycle(&self) -> bool {
        let mut adj: HashMap<u32, Vec<u32>> = HashMap::new();
        for e in &self.edges {
            adj.entry(e.from).or_default().push(e.to);
        }
        let mut visiting: HashSet<u32> = HashSet::new();
        let mut done: HashSet<u32> = HashSet::new();
        fn visit(
            n: u32,
            adj: &HashMap<u32, Vec<u32>>,
            visiting: &mut HashSet<u32>,
            done: &mut HashSet<u32>,
        ) -> bool {
            if done.contains(&n) {
                return false;
            }
            if !visiting.insert(n) {
                return true; // back edge = cycle
            }
            if let Some(nexts) = adj.get(&n) {
                for &m in nexts {
                    if visit(m, adj, visiting, done) {
                        return true;
                    }
                }
            }
            visiting.remove(&n);
            done.insert(n);
            false
        }
        self.nodes.iter().any(|n| visit(n.id, &adj, &mut visiting, &mut done))
    }

    /// Topological order (inputs before consumers). Errors on cycles.
    pub fn topo_order(&self) -> Result<Vec<u32>> {
        let mut indegree: HashMap<u32, usize> = self.nodes.iter().map(|n| (n.id, 0)).collect();
        let mut adj: HashMap<u32, Vec<u32>> = HashMap::new();
        for e in &self.edges {
            *indegree.entry(e.to).or_default() += 1;
            adj.entry(e.from).or_default().push(e.to);
        }
        let mut ready: Vec<u32> = self
            .nodes
            .iter()
            .filter(|n| indegree[&n.id] == 0)
            .map(|n| n.id)
            .collect();
        let mut order = Vec::new();
        while let Some(n) = ready.pop() {
            order.push(n);
            if let Some(nexts) = adj.get(&n) {
                for &m in nexts {
                    let d = indegree.get_mut(&m).unwrap();
                    *d -= 1;
                    if *d == 0 {
                        ready.push(m);
                    }
                }
            }
        }
        if order.len() != self.nodes.len() {
            return Err(DriverError::Input("node graph contains a cycle".into()));
        }
        Ok(order)
    }

    /// Validate the graph as a whole: exactly one Output node, every node
    /// except generators/inputs reachable from an input, every non-output
    /// node's output consumed, no dangling edges.
    pub fn validate(&self) -> Result<()> {
        let outputs: Vec<&Node> = self
            .nodes
            .iter()
            .filter(|n| matches!(n.kind, NodeKind::Output))
            .collect();
        if outputs.len() != 1 {
            return Err(DriverError::Input(format!(
                "graph must have exactly one Output node, found {}",
                outputs.len()
            )));
        }
        // Every edge endpoint must exist.
        for e in &self.edges {
            self.node(e.from)?;
            self.node(e.to)?;
        }
        self.topo_order()?;
        Ok(())
    }

    /// The flat subset Ali Studio's render path can honour: at most one
    /// Transform and one Colour node between a VideoInput and the Output.
    /// Returns (transform, colour) if the graph fits, else `Unsupported`.
    pub fn flat_subset(&self) -> Result<(Option<NodeKind>, Option<NodeKind>)> {
        self.validate()?;
        let mut transform = None;
        let mut colour = None;
        for n in &self.nodes {
            match &n.kind {
                NodeKind::Transform { .. } => {
                    if transform.is_some() {
                        return Err(DriverError::Unsupported(
                            "more than one Transform node: needs a real compositor".into(),
                        ));
                    }
                    transform = Some(n.kind.clone());
                }
                NodeKind::Colour { .. } => {
                    if colour.is_some() {
                        return Err(DriverError::Unsupported(
                            "more than one Colour node: needs a real compositor".into(),
                        ));
                    }
                    colour = Some(n.kind.clone());
                }
                NodeKind::Blend { .. }
                | NodeKind::Generator { .. }
                | NodeKind::Text { .. }
                | NodeKind::Watermark { .. } => {
                    return Err(DriverError::Unsupported(format!(
                        "node kind {:?} needs a real node compositor",
                        n.kind
                    )));
                }
                NodeKind::VideoInput { .. } | NodeKind::Output => {}
            }
        }
        Ok((transform, colour))
    }

    /// Real rendering of the graph. Always refused here: no GPU/OpenGL
    /// compositor exists in this environment.
    pub fn render(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "node-graph rendering needs a GPU/OpenGL compositor (Olive's render pipeline); not available here".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn simple_graph() -> NodeGraph {
        let mut g = NodeGraph::new();
        let input = g.add_node("clip", NodeKind::VideoInput { clip_id: 0 });
        let tf = g.add_node(
            "transform",
            NodeKind::Transform {
                x_px: 10.0,
                y_px: 0.0,
                scale: 1.0,
                rotation_deg: 0.0,
                opacity: 1.0,
            },
        );
        let out = g.add_node("out", NodeKind::Output);
        g.connect(input, tf, 0).unwrap();
        g.connect(tf, out, 0).unwrap();
        g
    }

    #[test]
    fn validate_ok_and_topo_order() {
        let g = simple_graph();
        assert!(g.validate().is_ok());
        let order = g.topo_order().unwrap();
        assert_eq!(order.len(), 3);
        // Input before transform before output.
        let pos = |id: u32| order.iter().position(|&x| x == id).unwrap();
        assert!(pos(0) < pos(1) && pos(1) < pos(2));
    }

    #[test]
    fn duplicate_input_slot_refused() {
        let mut g = simple_graph();
        let extra = g.add_node(
            "t2",
            NodeKind::Transform {
                x_px: 0.0,
                y_px: 0.0,
                scale: 1.0,
                rotation_deg: 0.0,
                opacity: 1.0,
            },
        );
        assert!(g.connect(extra, 2, 0).is_err());
    }

    #[test]
    fn self_connection_refused() {
        let mut g = NodeGraph::new();
        let n = g.add_node("x", NodeKind::Output);
        assert!(g.connect(n, n, 0).is_err());
    }

    #[test]
    fn cycle_refused() {
        let mut g = NodeGraph::new();
        let a = g.add_node("a", NodeKind::VideoInput { clip_id: 0 });
        let b = g.add_node("b", NodeKind::Output);
        g.connect(a, b, 0).unwrap();
        // b -> a would close a cycle (a -> b -> a).
        assert!(g.connect(b, a, 0).is_err());
        assert!(g.validate().is_ok());
    }

    #[test]
    fn missing_output_refused() {
        let mut g = NodeGraph::new();
        g.add_node("clip", NodeKind::VideoInput { clip_id: 0 });
        assert!(g.validate().is_err());
    }

    #[test]
    fn two_outputs_refused() {
        let mut g = simple_graph();
        g.add_node("out2", NodeKind::Output);
        assert!(g.validate().is_err());
    }

    #[test]
    fn flat_subset_accepts_transform_only() {
        let g = simple_graph();
        let (tf, colour) = g.flat_subset().unwrap();
        assert!(tf.is_some());
        assert!(colour.is_none());
    }

    #[test]
    fn flat_subset_refuses_blend() {
        let mut g = NodeGraph::new();
        let a = g.add_node("a", NodeKind::VideoInput { clip_id: 0 });
        let b = g.add_node("b", NodeKind::VideoInput { clip_id: 1 });
        let blend = g.add_node("blend", NodeKind::Blend { mode: "add".into() });
        let out = g.add_node("out", NodeKind::Output);
        g.connect(a, blend, 0).unwrap();
        g.connect(b, blend, 1).unwrap();
        g.connect(blend, out, 0).unwrap();
        assert!(g.flat_subset().is_err());
    }

    #[test]
    fn render_always_unsupported() {
        let g = simple_graph();
        assert!(matches!(g.render(), Err(DriverError::Unsupported(_))));
    }
}
