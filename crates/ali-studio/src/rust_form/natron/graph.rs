//! The node graph: the heart of Natron's workflow.
//!
//! A comp is a directed acyclic graph of nodes. Data flows from `Read`
//! nodes (media in) through effect nodes into one `Write` node (frames
//! out). `Merge` combines two inputs (A over B, the Porter-Duff "over"
//! operator). Every other node has exactly one main input; optional
//! mask inputs are recorded but the mask *rendering* is refused —
//! rotoscoping and tracking are engine features, not plan features.



use crate::driver_common::DriverError;
use crate::rust_form::Result;

/// The node kinds this shape knows. Each kind names one job, exactly as
/// Natron's node list does; the list is data, not behaviour.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum NodeKind {
    /// Read media from disk (clip or image sequence).
    Read,
    /// Write rendered frames to disk.
    Write,
    /// Merge A over B (Porter-Duff "over").
    Merge,
    /// Position / rotation / scale / skew.
    Transform,
    /// Colour correction (lift / gamma / gain / offset wheels).
    Grade,
    /// Chroma / difference / hue keyer — plan only; real keying refused.
    Keyer,
    /// Blur / defocus.
    Blur,
    /// Rotoscoping with Bezier curves — plan only; real roto refused.
    Roto,
    /// Motion tracking — plan only; real tracking refused.
    Tracker,
    /// Text / title.
    Text,
    /// Retiming (freeze, reverse, speed) — speed != 1.0 refused at render.
    TimeOffset,
    /// A group of nodes collapsed into one (Natron node groups / PyPlugs).
    Group,
    /// An OpenFX plugin node — always refused (no OFX host here).
    OpenFx(String),
}

impl NodeKind {
    /// How many main inputs this kind takes (mask inputs excluded).
    pub fn input_count(&self) -> usize {
        match self {
            NodeKind::Merge => 2,
            NodeKind::Write => 1,
            NodeKind::Read => 0,
            _ => 1,
        }
    }

    /// Whether this node can be rendered by Ali Studio's own lanes at all.
    /// Keyer / Roto / Tracker / OpenFx need the Natron engine.
    pub fn renderable_in_ali_studio(&self) -> bool {
        !matches!(
            self,
            NodeKind::Keyer | NodeKind::Roto | NodeKind::Tracker | NodeKind::OpenFx(_)
        )
    }
}

/// One node in the graph.
#[derive(Debug, Clone, PartialEq)]
pub struct Node {
    pub id: String,
    pub kind: NodeKind,
    /// Human label shown in the graph (Natron lets nodes be labelled).
    pub label: String,
    /// Optional media path for Read nodes, output pattern for Write nodes.
    pub path: Option<String>,
}

impl Node {
    pub fn new(id: &str, kind: NodeKind) -> Self {
        Node {
            id: id.to_string(),
            kind,
            label: id.to_string(),
            path: None,
        }
    }

    pub fn with_label(mut self, label: &str) -> Self {
        self.label = label.to_string();
        self
    }

    pub fn with_path(mut self, path: &str) -> Self {
        self.path = Some(path.to_string());
        self
    }
}

/// One directed connection: `from` node's output feeds `to` node's input
/// slot `input` (0 = main / A, 1 = B for Merge).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edge {
    pub from: String,
    pub to: String,
    pub input: usize,
}

/// A Natron-style node graph: nodes plus edges, validated acyclic.
#[derive(Debug, Clone, Default)]
pub struct Graph {
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
}

impl Graph {
    pub fn new() -> Self {
        Graph::default()
    }

    pub fn add_node(&mut self, node: Node) -> Result<()> {
        if node.id.trim().is_empty() {
            return Err(DriverError::Input("node id must not be empty".into()));
        }
        if self.nodes.iter().any(|n| n.id == node.id) {
            return Err(DriverError::Input(format!("duplicate node id '{}'", node.id)));
        }
        if let NodeKind::OpenFx(name) = &node.kind {
            return Err(DriverError::Unsupported(format!(
                "OpenFX plugin node '{name}' needs an OFX host; Natron's OFX plugins are not available here"
            )));
        }
        self.nodes.push(node);
        Ok(())
    }

    pub fn node(&self, id: &str) -> Option<&Node> {
        self.nodes.iter().find(|n| n.id == id)
    }

    pub fn connect(&mut self, from: &str, to: &str, input: usize) -> Result<()> {
        let from_node = self
            .node(from)
            .ok_or_else(|| DriverError::Input(format!("unknown source node '{from}'")))?;
        let _ = from_node;
        let to_node = self
            .node(to)
            .ok_or_else(|| DriverError::Input(format!("unknown target node '{to}'")))?;
        if input >= to_node.kind.input_count() {
            return Err(DriverError::Input(format!(
                "node '{}' ({:?}) has no input slot {input}",
                to, to_node.kind
            )));
        }
        if self
            .edges
            .iter()
            .any(|e| e.to == to && e.input == input)
        {
            return Err(DriverError::Input(format!(
                "input slot {input} of node '{to}' is already connected"
            )));
        }
        self.edges.push(Edge {
            from: from.to_string(),
            to: to.to_string(),
            input,
        });
        Ok(())
    }

    /// Nodes with no inputs connected (sources). A valid comp has at
    /// least one Read source.
    pub fn sources(&self) -> Vec<&Node> {
        self.nodes
            .iter()
            .filter(|n| !self.edges.iter().any(|e| e.to == n.id))
            .collect()
    }

    /// The single Write node, if exactly one exists.
    pub fn write_node(&self) -> Result<&Node> {
        let writes: Vec<&Node> = self
            .nodes
            .iter()
            .filter(|n| n.kind == NodeKind::Write)
            .collect();
        match writes.len() {
            0 => Err(DriverError::Input(
                "graph has no Write node; nothing would be rendered".into(),
            )),
            1 => Ok(writes[0]),
            _ => Err(DriverError::Input(format!(
                "graph has {} Write nodes; a comp renders to exactly one Write node",
                writes.len()
            ))),
        }
    }

    /// Validate the graph: every non-Read node has all its inputs
    /// connected, and the graph is acyclic. Returns the nodes in
    /// topological (render) order on success.
    pub fn validate(&self) -> Result<Vec<String>> {
        for node in &self.nodes {
            for slot in 0..node.kind.input_count() {
                if !self
                    .edges
                    .iter()
                    .any(|e| e.to == node.id && e.input == slot)
                {
                    return Err(DriverError::Input(format!(
                        "node '{}' ({:?}) is missing input slot {slot}",
                        node.id, node.kind
                    )));
                }
            }
        }
        self.topological_order()
    }

    /// Kahn's algorithm. A cycle is an input error, never silently cut.
    pub fn topological_order(&self) -> Result<Vec<String>> {
        let mut indegree: Vec<(String, usize)> = self
            .nodes
            .iter()
            .map(|n| {
                (
                    n.id.clone(),
                    self.edges.iter().filter(|e| e.to == n.id).count(),
                )
            })
            .collect();
        let mut order: Vec<String> = Vec::new();
        loop {
            let next = indegree
                .iter()
                .position(|(_, d)| *d == 0)
                .map(|i| indegree[i].0.clone());
            let Some(id) = next else { break };
            order.push(id.clone());
            indegree.retain(|(n, _)| n != &id);
            for edge in self.edges.iter().filter(|e| e.from == id) {
                if let Some(entry) = indegree.iter_mut().find(|(n, _)| n == &edge.to) {
                    entry.1 -= 1;
                }
            }
        }
        if order.len() != self.nodes.len() {
            return Err(DriverError::Input(
                "node graph contains a cycle; Natron graphs are acyclic".into(),
            ));
        }
        Ok(order)
    }

    /// Route every node against what Ali Studio can actually do.
    /// Returns `(renderable, refused)` node ids. Refused nodes are the
    /// ones that need the real Natron engine (keying, roto, tracking).
    pub fn route_nodes(&self) -> (Vec<String>, Vec<(String, String)>) {
        let mut ok = Vec::new();
        let mut refused = Vec::new();
        for node in &self.nodes {
            if node.kind.renderable_in_ali_studio() {
                ok.push(node.id.clone());
            } else {
                refused.push((
                    node.id.clone(),
                    format!("{:?} needs the Natron engine", node.kind),
                ));
            }
        }
        (ok, refused)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn simple_graph() -> Graph {
        let mut g = Graph::new();
        g.add_node(Node::new("read", NodeKind::Read).with_path("clip.mp4"))
            .unwrap();
        g.add_node(Node::new("grade", NodeKind::Grade)).unwrap();
        g.add_node(Node::new("write", NodeKind::Write).with_path("out_%04d.png"))
            .unwrap();
        g.connect("read", "grade", 0).unwrap();
        g.connect("grade", "write", 0).unwrap();
        g
    }

    #[test]
    fn valid_graph_topological_order() {
        let g = simple_graph();
        assert_eq!(g.validate().unwrap(), vec!["read", "grade", "write"]);
        assert_eq!(g.write_node().unwrap().id, "write");
    }

    #[test]
    fn missing_input_is_input_error() {
        let mut g = Graph::new();
        g.add_node(Node::new("grade", NodeKind::Grade)).unwrap();
        g.add_node(Node::new("write", NodeKind::Write)).unwrap();
        g.connect("grade", "write", 0).unwrap();
        assert!(matches!(g.validate(), Err(DriverError::Input(_))));
    }

    #[test]
    fn cycle_is_input_error() {
        let mut g = Graph::new();
        g.add_node(Node::new("a", NodeKind::Transform)).unwrap();
        g.add_node(Node::new("b", NodeKind::Transform)).unwrap();
        g.connect("a", "b", 0).unwrap();
        g.connect("b", "a", 0).unwrap();
        assert!(matches!(g.validate(), Err(DriverError::Input(_))));
    }

    #[test]
    fn duplicate_node_id_refused() {
        let mut g = Graph::new();
        g.add_node(Node::new("x", NodeKind::Read)).unwrap();
        assert!(matches!(
            g.add_node(Node::new("x", NodeKind::Read)),
            Err(DriverError::Input(_))
        ));
    }

    #[test]
    fn openfx_node_refused_at_add() {
        let mut g = Graph::new();
        assert!(matches!(
            g.add_node(Node::new("fx", NodeKind::OpenFx("Sapphire".into()))),
            Err(DriverError::Unsupported(_))
        ));
    }

    #[test]
    fn merge_needs_two_inputs() {
        let mut g = Graph::new();
        g.add_node(Node::new("r1", NodeKind::Read)).unwrap();
        g.add_node(Node::new("r2", NodeKind::Read)).unwrap();
        g.add_node(Node::new("m", NodeKind::Merge)).unwrap();
        g.connect("r1", "m", 0).unwrap();
        g.connect("r2", "m", 1).unwrap();
        assert!(g.validate().is_ok());
        assert_eq!(g.topological_order().unwrap().len(), 3);
    }

    #[test]
    fn route_nodes_splits_engine_nodes() {
        let mut g = Graph::new();
        g.add_node(Node::new("read", NodeKind::Read)).unwrap();
        g.add_node(Node::new("key", NodeKind::Keyer)).unwrap();
        g.add_node(Node::new("track", NodeKind::Tracker)).unwrap();
        let (ok, refused) = g.route_nodes();
        assert_eq!(ok, vec!["read"]);
        assert_eq!(refused.len(), 2);
    }

    #[test]
    fn double_connection_to_one_slot_refused() {
        let mut g = Graph::new();
        g.add_node(Node::new("r1", NodeKind::Read)).unwrap();
        g.add_node(Node::new("r2", NodeKind::Read)).unwrap();
        g.add_node(Node::new("t", NodeKind::Transform)).unwrap();
        g.connect("r1", "t", 0).unwrap();
        assert!(matches!(
            g.connect("r2", "t", 0),
            Err(DriverError::Input(_))
        ));
    }
}
