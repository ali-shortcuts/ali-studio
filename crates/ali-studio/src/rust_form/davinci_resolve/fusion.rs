//! DEDUP at merge: local error dropped for `DriverError`.
//! Fusion page shape: a named node graph as a plan only.
//! No node renders; `frame_state(frame)` is a pure function of frame
//! (the Lane A seek contract).

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use std::collections::VecDeque;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FusionNodeKind {
    Merge,
    Transform,
    Text,
    Blur,
    Glow,
    Keyer,
    Tracker,
    Text3d,
    Particles,
    Krokodove,
    Other(String),
}

impl FusionNodeKind {
    pub fn as_str(&self) -> &str {
        match self {
            FusionNodeKind::Merge => "merge",
            FusionNodeKind::Transform => "transform",
            FusionNodeKind::Text => "text",
            FusionNodeKind::Blur => "blur",
            FusionNodeKind::Glow => "glow",
            FusionNodeKind::Keyer => "keyer",
            FusionNodeKind::Tracker => "tracker",
            FusionNodeKind::Text3d => "text_3d",
            FusionNodeKind::Particles => "particles",
            FusionNodeKind::Krokodove => "krokodove",
            FusionNodeKind::Other(name) => name.as_str(),
        }
    }

    fn refused_reason(&self) -> Option<&'static str> {
        match self {
            FusionNodeKind::Keyer => Some("keying"),
            FusionNodeKind::Tracker => Some("tracking"),
            FusionNodeKind::Text3d => Some("3D text/shapes"),
            FusionNodeKind::Particles => Some("particles"),
            FusionNodeKind::Krokodove => Some("the Krokodove toolset"),
            _ => None,
        }
    }
}

/// One animatable parameter: keyframes `(frame, value)`, linearly
/// interpolated, held before the first and after the last key.
#[derive(Debug, Clone, PartialEq)]
pub struct ParamTrack {
    pub name: String,
    pub keys: Vec<(u64, f64)>,
}

impl ParamTrack {
    pub fn constant(name: impl Into<String>, value: f64) -> Self {
        Self { name: name.into(), keys: vec![(0, value)] }
    }

    pub fn value_at(&self, frame: u64) -> f64 {
        if self.keys.is_empty() {
            return 0.0;
        }
        if frame <= self.keys[0].0 {
            return self.keys[0].1;
        }
        for pair in self.keys.windows(2) {
            let (f0, v0) = pair[0];
            let (f1, v1) = pair[1];
            if frame <= f1 {
                if f1 == f0 {
                    return v1;
                }
                let t = (frame - f0) as f64 / (f1 - f0) as f64;
                return v0 + (v1 - v0) * t;
            }
        }
        self.keys[self.keys.len() - 1].1
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct FusionNode {
    pub label: String,
    pub kind: FusionNodeKind,
    pub params: Vec<ParamTrack>,
}

impl FusionNode {
    pub fn new(label: impl Into<String>, kind: FusionNodeKind) -> Self {
        Self { label: label.into(), kind, params: Vec::new() }
    }
    pub fn with_param(mut self, param: ParamTrack) -> Self {
        self.params.push(param);
        self
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct FusionGraph {
    pub nodes: Vec<FusionNode>,
    pub links: Vec<(usize, usize)>,
    /// Determinism declarations; any of these true refuses validation
    /// under the Lane A contract.
    pub uses_wall_clock: bool,
    pub uses_unseeded_random: bool,
    pub uses_network: bool,
}

impl FusionGraph {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add_node(&mut self, node: FusionNode) -> usize {
        self.nodes.push(node);
        self.nodes.len() - 1
    }

    pub fn link(&mut self, from: usize, to: usize) -> Result<()> {
        if from >= self.nodes.len() || to >= self.nodes.len() {
            return Err(DriverError::Input(format!(
                "link ({from}, {to}) is out of range for {} nodes",
                self.nodes.len()
            )));
        }
        self.links.push((from, to));
        Ok(())
    }

    pub fn validate(&self) -> Result<()> {
        if self.uses_wall_clock {
            return Err(DriverError::Unsupported("fusion plan uses wall-clock time; frame state must be a pure function of frame".to_string()));
        }
        if self.uses_unseeded_random {
            return Err(DriverError::Unsupported("fusion plan uses unseeded random; frame state must be deterministic".to_string()));
        }
        if self.uses_network {
            return Err(DriverError::Unsupported("fusion plan fetches from the network; assets must be vendored".to_string()));
        }
        for (index, node) in self.nodes.iter().enumerate() {
            if node.label.trim().is_empty() {
                return Err(DriverError::Input(format!("fusion node {index} has an empty label")));
            }
            if let Some(reason) = node.kind.refused_reason() {
                return Err(DriverError::Unsupported(format!(
                    "fusion node '{}' ({}) is refused: {reason} is unsupported",
                    node.label,
                    node.kind.as_str()
                )));
            }
            for param in &node.params {
                if param.name.trim().is_empty() {
                    return Err(DriverError::Input(format!("fusion node '{}' has an unnamed parameter", node.label)));
                }
                let mut prev: Option<u64> = None;
                for (frame, value) in &param.keys {
                    if !value.is_finite() {
                        return Err(DriverError::Input(format!(
                            "fusion node '{}' parameter '{}' is not finite at frame {frame}",
                            node.label, param.name
                        )));
                    }
                    if let Some(p) = prev {
                        if *frame <= p {
                            return Err(DriverError::Input(format!(
                                "fusion node '{}' parameter '{}' keyframes must be strictly increasing",
                                node.label, param.name
                            )));
                        }
                    }
                    prev = Some(*frame);
                }
            }
        }
        // DAG check (Kahn).
        let mut indegree = vec![0usize; self.nodes.len()];
        let mut outgoing: Vec<Vec<usize>> = vec![Vec::new(); self.nodes.len()];
        for (from, to) in &self.links {
            if *from >= self.nodes.len() || *to >= self.nodes.len() {
                return Err(DriverError::Input(format!("link ({from}, {to}) is out of range")));
            }
            outgoing[*from].push(*to);
            indegree[*to] += 1;
        }
        let mut queue: VecDeque<usize> =
            (0..self.nodes.len()).filter(|i| indegree[*i] == 0).collect();
        let mut visited = 0usize;
        while let Some(n) = queue.pop_front() {
            visited += 1;
            for next in &outgoing[n] {
                indegree[*next] -= 1;
                if indegree[*next] == 0 {
                    queue.push_back(*next);
                }
            }
        }
        if visited != self.nodes.len() {
            let cyclic: Vec<&str> = self
                .nodes
                .iter()
                .enumerate()
                .filter(|(i, _)| indegree[*i] > 0)
                .map(|(_, n)| n.label.as_str())
                .collect();
            return Err(DriverError::Input(format!(
                "fusion graph has a cycle involving node(s): {}",
                cyclic.join(", ")
            )));
        }
        Ok(())
    }

    /// Parameter set at `frame`: `(node label, parameter, value)` rows.
    /// Pure function of frame; renders nothing.
    pub fn frame_state(&self, frame: u64) -> Result<Vec<(String, String, f64)>> {
        self.validate()?;
        let mut rows = Vec::new();
        for node in &self.nodes {
            for param in &node.params {
                rows.push((node.label.clone(), param.name.clone(), param.value_at(frame)));
            }
        }
        Ok(rows)
    }

    pub fn render(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "rendering a Fusion composition is unsupported: this is a plan shape, no compositor exists in Ali Studio".to_string(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> FusionGraph {
        let mut g = FusionGraph::new();
        let text = g.add_node(
            FusionNode::new("Title", FusionNodeKind::Text).with_param(ParamTrack {
                name: "opacity".to_string(),
                keys: vec![(0, 0.0), (30, 1.0)],
            }),
        );
        let merge = g.add_node(FusionNode::new("Merge1", FusionNodeKind::Merge));
        g.link(text, merge).unwrap();
        g
    }

    #[test]
    fn frame_state_is_pure_function_of_frame() {
        let g = sample();
        assert_eq!(g.frame_state(0).unwrap()[0].2, 0.0);
        assert_eq!(g.frame_state(15).unwrap()[0].2, 0.5);
        assert_eq!(g.frame_state(30).unwrap()[0].2, 1.0);
        assert_eq!(g.frame_state(90).unwrap()[0].2, 1.0);
        // Same frame, same answer, every time.
        assert_eq!(g.frame_state(15).unwrap(), g.frame_state(15).unwrap());
    }

    #[test]
    fn cycle_is_input_error() {
        let mut g = sample();
        g.link(1, 0).unwrap();
        assert_eq!(g.validate().unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn refused_node_kinds_are_unsupported_by_name() {
        for kind in [
            FusionNodeKind::Keyer,
            FusionNodeKind::Tracker,
            FusionNodeKind::Text3d,
            FusionNodeKind::Particles,
            FusionNodeKind::Krokodove,
        ] {
            let mut g = FusionGraph::new();
            g.add_node(FusionNode::new("N", kind));
            assert_eq!(g.validate().unwrap_err().mcp_kind(), "unsupported");
        }
    }

    #[test]
    fn nondeterminism_is_refused() {
        let mut g = sample();
        g.uses_wall_clock = true;
        assert_eq!(g.validate().unwrap_err().mcp_kind(), "unsupported");
        let mut g = sample();
        g.uses_unseeded_random = true;
        assert_eq!(g.validate().unwrap_err().mcp_kind(), "unsupported");
        let mut g = sample();
        g.uses_network = true;
        assert_eq!(g.validate().unwrap_err().mcp_kind(), "unsupported");
    }

    #[test]
    fn render_is_unsupported() {
        assert_eq!(sample().render().unwrap_err().mcp_kind(), "unsupported");
    }
}
