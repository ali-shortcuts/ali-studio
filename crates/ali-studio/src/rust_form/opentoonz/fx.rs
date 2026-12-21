//! The FX Schematic: effects as a node DAG, plan only.
//!
//! Column nodes feed the Xsheet output node; effect nodes sit between
//! them. Effects exist in the plan as named nodes with keyframed
//! parameters — executing any of them is refused `Unsupported` until a
//! real compositor exists (see `OpenToonzScene::apply_effect`).
//!
//! Same DAG family as the merged Natron node-graph shape: Kahn topo
//! order, cycle refusal.

use crate::driver_common::DriverError;
use crate::rust_form::Result;

/// A keyframed scalar parameter track, pure function of frame.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ParamTrack {
    pub keys: Vec<(u32, f64)>,
}

impl ParamTrack {
    pub fn new(keys: Vec<(u32, f64)>) -> Result<Self> {
        for pair in keys.windows(2) {
            if pair[1].0 <= pair[0].0 {
                return Err(DriverError::Input(
                    "parameter keyframe frames must be strictly increasing".to_string(),
                ));
            }
        }
        Ok(Self { keys })
    }

    pub fn value_at(&self, frame: u32) -> f64 {
        match self.keys.first() {
            None => 0.0,
            Some(&(f, v)) if frame <= f => v,
            Some(_) => {
                let &(lf, lv) = self.keys.last().expect("non-empty");
                if frame >= lf {
                    return lv;
                }
                for pair in self.keys.windows(2) {
                    let (fa, va) = pair[0];
                    let (fb, vb) = pair[1];
                    if frame >= fa && frame <= fb {
                        let t = (frame - fa) as f64 / (fb - fa) as f64;
                        return va + (vb - va) * t;
                    }
                }
                lv
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FxKind {
    /// Feeds one Xsheet column (by name) into the graph.
    ColumnSource(String),
    /// A named effect. The name is data; the effect never runs here.
    Effect(String),
    /// The single compositing output.
    XsheetOutput,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FxNode {
    pub id: String,
    pub kind: FxKind,
    /// The per-node Render toggle.
    pub render_enabled: bool,
    pub params: Vec<(String, ParamTrack)>,
}

impl FxNode {
    pub fn column_source(id: impl Into<String>, column: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            kind: FxKind::ColumnSource(column.into()),
            render_enabled: true,
            params: Vec::new(),
        }
    }

    pub fn effect(id: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            kind: FxKind::Effect(name.into()),
            render_enabled: true,
            params: Vec::new(),
        }
    }

    pub fn output(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            kind: FxKind::XsheetOutput,
            render_enabled: true,
            params: Vec::new(),
        }
    }

    pub fn with_param(mut self, name: impl Into<String>, track: ParamTrack) -> Self {
        self.params.push((name.into(), track));
        self
    }
}

/// A link: (from node, from port, to node, to port). Ports are named
/// data; every node has one output port ("out") and effect/output nodes
/// take inputs ("in", "in2", ...).
pub type FxLink = (String, String, String, String);

#[derive(Debug, Clone, PartialEq, Default)]
pub struct FxGraph {
    pub nodes: Vec<FxNode>,
    pub links: Vec<FxLink>,
}

impl FxGraph {
    /// The trivial graph: every column straight into the Xsheet output.
    pub fn passthrough(column_names: &[String]) -> Self {
        let mut nodes: Vec<FxNode> = column_names
            .iter()
            .map(|name| FxNode::column_source(format!("col:{name}"), name.clone()))
            .collect();
        let mut links: Vec<FxLink> = column_names
            .iter()
            .map(|name| {
                (
                    format!("col:{name}"),
                    "out".into(),
                    "xsheet".into(),
                    "in".into(),
                )
            })
            .collect();
        nodes.push(FxNode::output("xsheet"));
        links.shrink_to_fit();
        Self { nodes, links }
    }

    pub fn validate(&self) -> Result<()> {
        for (i, node) in self.nodes.iter().enumerate() {
            if self.nodes[..i].iter().any(|n| n.id == node.id) {
                return Err(DriverError::Input(format!(
                    "duplicate FX node id '{}'",
                    node.id
                )));
            }
            if let FxKind::Effect(name) = &node.kind {
                if name.trim().is_empty() {
                    return Err(DriverError::Input(format!(
                        "FX node '{}' is an unnamed effect",
                        node.id
                    )));
                }
            }
        }
        let outputs = self
            .nodes
            .iter()
            .filter(|n| n.kind == FxKind::XsheetOutput)
            .count();
        if outputs != 1 {
            return Err(DriverError::Input(format!(
                "FX graph needs exactly one XsheetOutput node, found {outputs}"
            )));
        }
        for (from, from_port, to, to_port) in &self.links {
            let from_node =
                self.nodes.iter().find(|n| &n.id == from).ok_or_else(|| {
                    DriverError::Input(format!("FX link from unknown node '{from}'"))
                })?;
            let to_node = self
                .nodes
                .iter()
                .find(|n| &n.id == to)
                .ok_or_else(|| DriverError::Input(format!("FX link to unknown node '{to}'")))?;
            if from_port != "out" {
                return Err(DriverError::Input(format!(
                    "FX node '{from}' has no port '{from_port}' (only 'out')"
                )));
            }
            if matches!(to_node.kind, FxKind::ColumnSource(_)) {
                return Err(DriverError::Input(format!(
                    "FX column source '{to}' takes no inputs"
                )));
            }
            if !to_port.starts_with("in") {
                return Err(DriverError::Input(format!(
                    "FX node '{to}' has no input port '{to_port}'"
                )));
            }
            let _ = from_node;
        }
        self.topo_order()?;
        Ok(())
    }

    /// Kahn topological order (sources first). A cycle is `Input`.
    pub fn topo_order(&self) -> Result<Vec<String>> {
        let mut indegree: Vec<(String, usize)> =
            self.nodes.iter().map(|n| (n.id.clone(), 0)).collect();
        for (_, _, to, _) in &self.links {
            if let Some(entry) = indegree.iter_mut().find(|(id, _)| id == to) {
                entry.1 += 1;
            }
        }
        let mut order: Vec<String> = Vec::new();
        let mut ready: Vec<String> = indegree
            .iter()
            .filter(|(_, d)| *d == 0)
            .map(|(id, _)| id.clone())
            .collect();
        while let Some(id) = ready.pop() {
            order.push(id.clone());
            for (from, _, to, _) in &self.links {
                if from == &id {
                    if let Some(entry) = indegree.iter_mut().find(|(n, _)| n == to) {
                        entry.1 -= 1;
                        if entry.1 == 0 {
                            ready.push(to.clone());
                        }
                    }
                }
            }
        }
        if order.len() != self.nodes.len() {
            return Err(DriverError::Input("FX graph has a cycle".to_string()));
        }
        Ok(order)
    }
}

/// Back-compat aliases (pre-merge `Ot*` names). Tahoma2D and other
/// reusers should use the clear names above.
pub type OtParamTrack = ParamTrack;
pub type OtFxNode = FxNode;
pub type OtFxLink = FxLink;
pub type OtFxGraph = FxGraph;

#[cfg(test)]
mod tests {
    use super::*;

    fn graph() -> FxGraph {
        FxGraph {
            nodes: vec![
                FxNode::column_source("col:A", "A"),
                FxNode::effect("blur1", "blur").with_param(
                    "radius",
                    ParamTrack::new(vec![(0, 0.0), (10, 5.0)]).unwrap(),
                ),
                FxNode::output("xsheet"),
            ],
            links: vec![
                ("col:A".into(), "out".into(), "blur1".into(), "in".into()),
                ("blur1".into(), "out".into(), "xsheet".into(), "in".into()),
            ],
        }
    }

    #[test]
    fn valid_graph_topo_order_sources_first() {
        let g = graph();
        g.validate().unwrap();
        let order = g.topo_order().unwrap();
        assert_eq!(order.first().map(String::as_str), Some("col:A"));
        assert_eq!(order.last().map(String::as_str), Some("xsheet"));
    }

    #[test]
    fn param_track_is_pure_function_of_frame() {
        let t = ParamTrack::new(vec![(0, 0.0), (10, 5.0)]).unwrap();
        assert_eq!(t.value_at(0), 0.0);
        assert_eq!(t.value_at(5), 2.5);
        assert_eq!(t.value_at(99), 5.0);
    }

    #[test]
    fn cycle_refused() {
        let mut g = graph();
        g.links
            .push(("xsheet".into(), "out".into(), "blur1".into(), "in2".into()));
        let err = g.validate().unwrap_err();
        assert!(format!("{err:?}").contains("cycle"));
    }

    #[test]
    fn exactly_one_output_required() {
        let mut g = graph();
        g.nodes.push(FxNode::output("xsheet2"));
        assert!(g.validate().is_err());
    }

    #[test]
    fn unknown_link_node_and_unnamed_effect_refused() {
        let mut g = graph();
        g.links
            .push(("ghost".into(), "out".into(), "xsheet".into(), "in2".into()));
        assert!(g.validate().is_err());

        let mut g = graph();
        g.nodes[1] = FxNode::effect("blur1", "  ");
        assert!(g.validate().is_err());
    }

    #[test]
    fn passthrough_graph_validates() {
        let g = FxGraph::passthrough(&["A".into(), "B".into()]);
        g.validate().unwrap();
        assert_eq!(g.nodes.len(), 3);
    }
}
