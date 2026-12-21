//! DEDUP at merge: local `error::{Error,ErrorKind,Result}` dropped;
//! crate `driver_common::DriverError` + `rust_form::Result` used.
//! Color page shape: the node graph as data.
//!
//! Original re-expression of the workflow shape only. No grade is ever
//! rendered here; validation is pure (plus one existence check for a
//! caller-supplied LUT path, which is never downloaded).

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use std::collections::VecDeque;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeKind {
    Serial,
    Parallel,
    LayerMixer,
    Outside,
    KeyMixer,
    Splitter,
    Combiner,
    Compound,
}

impl NodeKind {
    pub fn as_str(self) -> &'static str {
        match self {
            NodeKind::Serial => "serial",
            NodeKind::Parallel => "parallel",
            NodeKind::LayerMixer => "layer_mixer",
            NodeKind::Outside => "outside",
            NodeKind::KeyMixer => "key_mixer",
            NodeKind::Splitter => "splitter",
            NodeKind::Combiner => "combiner",
            NodeKind::Compound => "compound",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlendMode {
    Normal,
    Screen,
    Multiply,
    Overlay,
    SoftLight,
}

impl BlendMode {
    pub fn parse(name: &str) -> Result<Self> {
        match name.to_ascii_lowercase().replace([' ', '_', '-'], "").as_str() {
            "normal" => Ok(BlendMode::Normal),
            "screen" => Ok(BlendMode::Screen),
            "multiply" => Ok(BlendMode::Multiply),
            "overlay" => Ok(BlendMode::Overlay),
            "softlight" => Ok(BlendMode::SoftLight),
            other => Err(DriverError::Input(format!("unknown blend mode '{other}'"))),
        }
    }
}

/// One colour wheel (Lift/Gamma/Gain/Offset channel values) as data.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Wheel {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub master: f32,
}

impl Wheel {
    fn validate(&self, node: &str, wheel: &str) -> Result<()> {
        for (name, v) in [("r", self.r), ("g", self.g), ("b", self.b), ("master", self.master)] {
            if !v.is_finite() {
                return Err(DriverError::Input(format!(
                    "node '{node}': {wheel} wheel {name} is not finite"
                )));
            }
        }
        Ok(())
    }
}

/// Curve control points as data only; no curve engine is claimed.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CurveSet {
    pub points: Vec<(f32, f32)>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ColorOp {
    Primaries { lift: Wheel, gamma: Wheel, gain: Wheel, offset: Wheel },
    Contrast { contrast: f32, pivot: f32 },
    Saturation(f32),
    TempTint { temp: f32, tint: f32 },
    Curves(CurveSet),
    /// Caller-supplied LUT file path; never a Resolve asset, never fetched.
    Lut { path: String },
    /// Named effect plan entry. Studio-only effects are refused by name.
    ResolveFx { name: String, studio_only: bool },
}

impl ColorOp {
    fn validate(&self, node: &str) -> Result<()> {
        match self {
            ColorOp::Primaries { lift, gamma, gain, offset } => {
                lift.validate(node, "lift")?;
                gamma.validate(node, "gamma")?;
                gain.validate(node, "gain")?;
                offset.validate(node, "offset")
            }
            ColorOp::Contrast { contrast, pivot } => {
                if !contrast.is_finite() || !pivot.is_finite() {
                    return Err(DriverError::Input(format!("node '{node}': contrast/pivot not finite")));
                }
                Ok(())
            }
            ColorOp::Saturation(v) => {
                if !v.is_finite() || *v < 0.0 {
                    return Err(DriverError::Input(format!("node '{node}': saturation must be finite and >= 0")));
                }
                Ok(())
            }
            ColorOp::TempTint { temp, tint } => {
                if !temp.is_finite() || !tint.is_finite() {
                    return Err(DriverError::Input(format!("node '{node}': temp/tint not finite")));
                }
                Ok(())
            }
            ColorOp::Curves(set) => {
                if set.points.len() < 2 {
                    return Err(DriverError::Input(format!("node '{node}': a curve needs at least 2 points")));
                }
                let mut prev_x = f32::NEG_INFINITY;
                for (x, y) in &set.points {
                    if !x.is_finite() || !y.is_finite() || *x < prev_x {
                        return Err(DriverError::Input(format!(
                            "node '{node}': curve points must be finite and sorted by x"
                        )));
                    }
                    prev_x = *x;
                }
                Ok(())
            }
            ColorOp::Lut { path } => {
                if path.trim().is_empty() {
                    return Err(DriverError::Input(format!("node '{node}': LUT path is empty")));
                }
                if !Path::new(path).is_file() {
                    return Err(DriverError::NotMeasured(format!(
                        "node '{node}': caller-supplied LUT file '{path}' not found; it is never auto-downloaded"
                    )));
                }
                Ok(())
            }
            ColorOp::ResolveFx { name, studio_only } => {
                if name.trim().is_empty() {
                    return Err(DriverError::Input(format!("node '{node}': effect name is empty")));
                }
                if *studio_only {
                    return Err(DriverError::Unsupported(format!(
                        "node '{node}': effect '{name}' is Studio-only and is refused by name"
                    )));
                }
                Ok(())
            }
        }
    }

    fn is_look(&self) -> bool {
        matches!(self, ColorOp::Lut { .. })
    }
    fn is_correction(&self) -> bool {
        matches!(
            self,
            ColorOp::Primaries { .. } | ColorOp::Contrast { .. } | ColorOp::TempTint { .. }
        )
    }
}

/// A key/mask attached to a node, as data.
#[derive(Debug, Clone, PartialEq)]
pub enum Key {
    HslQualifier { hue_min: f32, hue_max: f32 },
    LumaQualifier { min: f32, max: f32 },
    PowerWindow { shape: String, x: f32, y: f32, width: f32, height: f32 },
    /// Studio Neural Engine feature; refused at validation.
    MagicMask,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ColorNode {
    pub label: String,
    pub kind: NodeKind,
    pub enabled: bool,
    pub ops: Vec<ColorOp>,
    pub key: Option<Key>,
    /// Required for `LayerMixer`, meaningless elsewhere.
    pub blend_mode: Option<BlendMode>,
    /// Required for `Compound`: the nested sub-graph.
    pub sub_graph: Option<Box<ColorNodeGraph>>,
}

impl ColorNode {
    pub fn new(label: impl Into<String>, kind: NodeKind) -> Self {
        Self {
            label: label.into(),
            kind,
            enabled: true,
            ops: Vec::new(),
            key: None,
            blend_mode: None,
            sub_graph: None,
        }
    }
    pub fn with_op(mut self, op: ColorOp) -> Self {
        self.ops.push(op);
        self
    }
    pub fn with_key(mut self, key: Key) -> Self {
        self.key = Some(key);
        self
    }
    pub fn with_blend_mode(mut self, mode: BlendMode) -> Self {
        self.blend_mode = Some(mode);
        self
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ColorNodeGraph {
    pub nodes: Vec<ColorNode>,
    /// DAG edges `(from, to)` by node index; validated acyclic.
    pub links: Vec<(usize, usize)>,
    /// Whole-grade bypass (the Shift+D idea) as data.
    pub bypassed: bool,
}

impl ColorNodeGraph {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add_node(&mut self, node: ColorNode) -> usize {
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

    /// Toggle one node on/off (the Ctrl+D idea) as data.
    pub fn toggle_node(&mut self, index: usize) -> Result<bool> {
        let node = self
            .nodes
            .get_mut(index)
            .ok_or_else(|| DriverError::Input(format!("no node at index {index}")))?;
        node.enabled = !node.enabled;
        Ok(node.enabled)
    }

    pub fn enabled_count(&self) -> usize {
        if self.bypassed {
            0
        } else {
            self.nodes.iter().filter(|n| n.enabled).count()
        }
    }

    /// The Parallel Mixer maths, recorded as data; no pixels are computed.
    pub fn parallel_mix_formula(branches: usize) -> String {
        if branches == 0 {
            return "0".to_string();
        }
        let names: Vec<String> = (0..branches)
            .map(|i| ((b'A' + (i as u8).min(25)) as char).to_string())
            .collect();
        format!("({}) / {}", names.join(" + "), branches)
    }

    fn predecessors(&self, index: usize) -> Vec<usize> {
        self.links.iter().filter(|(_, to)| *to == index).map(|(from, _)| *from).collect()
    }

    /// Validate the graph. Returns soft warnings (recommended-order rule);
    /// hard problems are `Input` / `Unsupported` / `NotMeasured` errors.
    /// An empty graph is legal and means "no correction".
    pub fn validate(&self) -> Result<Vec<String>> {
        let mut warnings = Vec::new();
        if self.nodes.len() > 20 {
            warnings.push(format!(
                "{} nodes is a smell; most clips need 4-7",
                self.nodes.len()
            ));
        }
        for (from, to) in &self.links {
            if *from >= self.nodes.len() || *to >= self.nodes.len() {
                return Err(DriverError::Input(format!("link ({from}, {to}) is out of range")));
            }
        }
        // DAG check (Kahn); a cycle names the nodes left in it.
        {
            let mut indegree = vec![0usize; self.nodes.len()];
            let mut outgoing: Vec<Vec<usize>> = vec![Vec::new(); self.nodes.len()];
            for (from, to) in &self.links {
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
                    "colour node graph has a cycle involving node(s): {}",
                    cyclic.join(", ")
                )));
            }
        }

        let mut has_splitter = false;
        let mut has_combiner = false;
        for (index, node) in self.nodes.iter().enumerate() {
            if node.label.trim().is_empty() {
                return Err(DriverError::Input(format!("node {index} has an empty label; every node needs a stated purpose")));
            }
            for op in &node.ops {
                op.validate(&node.label)?;
            }
            if matches!(node.key, Some(Key::MagicMask)) {
                return Err(DriverError::Unsupported(format!(
                    "node '{}': Magic Mask is a Studio Neural Engine feature and is refused",
                    node.label
                )));
            }
            let preds = self.predecessors(index);
            match node.kind {
                NodeKind::Parallel => {
                    let mut upstreams: Vec<usize> = preds.clone();
                    upstreams.sort_unstable();
                    upstreams.dedup();
                    if upstreams.len() > 1 {
                        return Err(DriverError::Input(format!(
                            "parallel node '{}' has {} distinct upstreams; parallel branches must share one upstream node",
                            node.label,
                            upstreams.len()
                        )));
                    }
                }
                NodeKind::LayerMixer => {
                    if node.blend_mode.is_none() {
                        return Err(DriverError::Input(format!(
                            "layer mixer node '{}' requires a blend mode",
                            node.label
                        )));
                    }
                }
                NodeKind::Outside => {
                    let keyed_pred = preds.iter().any(|p| self.nodes[*p].key.is_some())
                        || (preds.is_empty()
                            && index > 0
                            && self.nodes[index - 1].key.is_some());
                    if !keyed_pred {
                        return Err(DriverError::Input(format!(
                            "outside node '{}' requires a previous node with a key/mask to invert",
                            node.label
                        )));
                    }
                }
                NodeKind::KeyMixer => {
                    let keyed = preds.iter().filter(|p| self.nodes[**p].key.is_some()).count();
                    if keyed < 2 {
                        return Err(DriverError::Input(format!(
                            "key mixer node '{}' combines several keys but only {keyed} keyed predecessor(s) feed it",
                            node.label
                        )));
                    }
                }
                NodeKind::Splitter => has_splitter = true,
                NodeKind::Combiner => has_combiner = true,
                NodeKind::Compound => match &node.sub_graph {
                    None => {
                        return Err(DriverError::Input(format!(
                            "compound node '{}' nests a sub-graph but none was supplied",
                            node.label
                        )))
                    }
                    Some(sub) => warnings.extend(sub.validate()?),
                },
                NodeKind::Serial => {}
            }
            if node.kind != NodeKind::LayerMixer && node.blend_mode.is_some() {
                warnings.push(format!(
                    "node '{}' carries a blend mode but is not a layer mixer; it has no effect",
                    node.label
                ));
            }
        }
        if has_splitter && !has_combiner {
            warnings.push("graph has a splitter but no combiner to recombine channels".to_string());
        }

        // Soft recommended-order rule: correct before look.
        let first_look = self.nodes.iter().position(|n| {
            n.label.to_ascii_lowercase().contains("look") || n.ops.iter().any(|o| o.is_look())
        });
        if let Some(look_at) = first_look {
            let correction_after = self.nodes[look_at + 1..].iter().any(|n| {
                let label = n.label.to_ascii_lowercase();
                label.contains("balance")
                    || label.contains("exposure")
                    || label.contains("contrast")
                    || n.ops.iter().any(|o| o.is_correction())
            });
            if correction_after {
                warnings.push(format!(
                    "look node '{}' comes before a correction node; the guides' rule is correct first, look last (warning only)",
                    self.nodes[look_at].label
                ));
            }
        }
        Ok(warnings)
    }

    /// The guides' starter tree as data: Exposure -> Balance ->
    /// Contrast+Saturation -> Window -> Look.
    pub fn starter_tree() -> Self {
        let mut graph = ColorNodeGraph::new();
        let exposure = graph.add_node(
            ColorNode::new("Exposure", NodeKind::Serial)
                .with_op(ColorOp::Primaries {
                    lift: Wheel::default(),
                    gamma: Wheel::default(),
                    gain: Wheel { master: 0.1, ..Wheel::default() },
                    offset: Wheel::default(),
                }),
        );
        let balance = graph.add_node(
            ColorNode::new("Balance", NodeKind::Serial)
                .with_op(ColorOp::TempTint { temp: 0.0, tint: 0.0 }),
        );
        let contrast = graph.add_node(
            ColorNode::new("Contrast+Saturation", NodeKind::Serial)
                .with_op(ColorOp::Contrast { contrast: 1.05, pivot: 0.435 })
                .with_op(ColorOp::Saturation(1.0)),
        );
        let window = graph.add_node(
            ColorNode::new("Window", NodeKind::Serial).with_key(Key::PowerWindow {
                shape: "circle".to_string(),
                x: 0.5,
                y: 0.5,
                width: 0.4,
                height: 0.4,
            }),
        );
        let look = graph.add_node(
            ColorNode::new("Look", NodeKind::Serial)
                .with_op(ColorOp::TempTint { temp: 200.0, tint: 0.0 }),
        );
        for (a, b) in [(exposure, balance), (balance, contrast), (contrast, window), (window, look)] {
            graph.link(a, b).expect("starter tree indices are in range");
        }
        graph
    }

    /// Effects round: labelled ffmpeg APPROXIMATION of this graph
    /// for `execute_real` renders. This is NOT a colour engine and
    /// NOT Resolve's grade: each enabled serial node's ops map to
    /// a coarse ffmpeg filter (exposure gain -> eq brightness,
    /// balance/look temp -> hue shift, contrast/saturation -> eq,
    /// power window -> vignette). Ops with no honest coarse map
    /// (curves, LUT, Resolve FX, qualifiers, non-serial nodes)
    /// refuse `unsupported` naming the node, rather than being
    /// silently dropped. Returns (effects, per-node notes).
    pub fn approx_effects(
        &self,
    ) -> Result<(Vec<crate::rust_form::real_render::RealEffect>, Vec<String>)> {
        use crate::rust_form::real_render::RealEffect;
        let mut effects = Vec::new();
        let mut notes = Vec::new();
        if self.bypassed {
            notes.push("grade bypassed: no colour approximation applied".to_string());
            return Ok((effects, notes));
        }
        for node in self.nodes.iter().filter(|n| n.enabled) {
            if node.kind != NodeKind::Serial {
                return Err(DriverError::Unsupported(format!(
                    "node '{}': {} nodes have no ffmpeg approximation; execute_real colour approximation covers serial nodes only",
                    node.label,
                    node.kind.as_str()
                )));
            }
            match &node.key {
                None => {}
                Some(Key::PowerWindow { .. }) => {
                    let mut e = RealEffect::new("vignette");
                    e.amount = Some(0.35);
                    effects.push(e);
                    notes.push(format!(
                        "{}: power window approximated as vignette(amount=0.35); window isolation is NOT rendered",
                        node.label
                    ));
                }
                Some(Key::MagicMask) => {
                    return Err(DriverError::Unsupported(format!(
                        "node '{}': Magic Mask is refused",
                        node.label
                    )))
                }
                Some(_) => {
                    return Err(DriverError::Unsupported(format!(
                        "node '{}': qualifier keys have no ffmpeg approximation",
                        node.label
                    )))
                }
            }
            for op in &node.ops {
                match op {
                    ColorOp::Primaries { gain, .. } => {
                        let b = (gain.master as f64 * 0.5).clamp(-1.0, 1.0);
                        if b.abs() > f64::EPSILON {
                            effects.push(RealEffect::eq(Some(b), None, None));
                            notes.push(format!(
                                "{}: exposure gain master={:.2} approximated as eq(brightness={b:.2})",
                                node.label, gain.master
                            ));
                        } else {
                            notes.push(format!("{}: neutral primaries, no filter", node.label));
                        }
                    }
                    ColorOp::Contrast { contrast, .. } => {
                        let c = (*contrast as f64).clamp(0.0, 2.0);
                        effects.push(RealEffect::eq(None, Some(c), None));
                        notes.push(format!(
                            "{}: contrast={contrast:.2} approximated as eq(contrast={c:.2})",
                            node.label
                        ));
                    }
                    ColorOp::Saturation(v) => {
                        let s = (*v as f64).clamp(0.0, 3.0);
                        effects.push(RealEffect::eq(None, None, Some(s)));
                        notes.push(format!(
                            "{}: saturation={v:.2} approximated as eq(saturation={s:.2})",
                            node.label
                        ));
                    }
                    ColorOp::TempTint { temp, tint } => {
                        if *temp == 0.0 && *tint == 0.0 {
                            notes.push(format!("{}: neutral balance, no filter", node.label));
                        } else {
                            let d = ((*temp as f64) / 50.0).clamp(-180.0, 180.0);
                            let mut e = RealEffect::new("hue");
                            e.degrees = Some(d);
                            effects.push(e);
                            notes.push(format!(
                                "{}: temp={temp:.0}/tint={tint:.0} approximated as hue(degrees={d:.1}); not a white-balance model",
                                node.label
                            ));
                        }
                    }
                    ColorOp::Curves(_) => {
                        return Err(DriverError::Unsupported(format!(
                            "node '{}': curves have no ffmpeg approximation here",
                            node.label
                        )))
                    }
                    ColorOp::Lut { path } => {
                        return Err(DriverError::Unsupported(format!(
                            "node '{}': LUT {path} is not applied by the approximation",
                            node.label
                        )))
                    }
                    ColorOp::ResolveFx { name, .. } => {
                        return Err(DriverError::Unsupported(format!(
                            "node '{}': Resolve FX '{name}' has no ffmpeg approximation",
                            node.label
                        )))
                    }
                }
            }
        }
        Ok((effects, notes))
    }

    /// Rendering a grade directly is always refused: no colour
    /// engine exists here. `execute_real` renders apply only the
    /// labelled ffmpeg approximation from `approx_effects`.
    pub fn render(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "rendering a colour grade is unsupported: no colour engine exists in Ali Studio (execute_real applies a labelled ffmpeg approximation only)".to_string(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_graph_is_legal() {
        assert!(ColorNodeGraph::new().validate().unwrap().is_empty());
    }

    #[test]
    fn starter_tree_validates_without_warnings() {
        let graph = ColorNodeGraph::starter_tree();
        assert_eq!(graph.nodes.len(), 5);
        assert!(graph.validate().unwrap().is_empty());
    }

    #[test]
    fn cycle_is_input_error_naming_nodes() {
        let mut g = ColorNodeGraph::new();
        let a = g.add_node(ColorNode::new("A", NodeKind::Serial));
        let b = g.add_node(ColorNode::new("B", NodeKind::Serial));
        g.link(a, b).unwrap();
        g.link(b, a).unwrap();
        let err = g.validate().unwrap_err();
        assert_eq!(err.mcp_kind(), "input");
        assert!(err.message().contains('A') && err.message().contains('B'));
    }

    #[test]
    fn empty_label_is_input_error() {
        let mut g = ColorNodeGraph::new();
        g.add_node(ColorNode::new("  ", NodeKind::Serial));
        assert_eq!(g.validate().unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn parallel_branches_sharing_upstream_pass() {
        let mut g = ColorNodeGraph::new();
        let input = g.add_node(ColorNode::new("Input", NodeKind::Serial));
        let warm = g.add_node(ColorNode::new("Warm highlights", NodeKind::Parallel));
        let cool = g.add_node(ColorNode::new("Cool shadows", NodeKind::Parallel));
        g.link(input, warm).unwrap();
        g.link(input, cool).unwrap();
        assert!(g.validate().is_ok());
        assert_eq!(ColorNodeGraph::parallel_mix_formula(2), "(A + B) / 2");
    }

    #[test]
    fn parallel_with_two_upstreams_is_input_error() {
        let mut g = ColorNodeGraph::new();
        let a = g.add_node(ColorNode::new("A", NodeKind::Serial));
        let b = g.add_node(ColorNode::new("B", NodeKind::Serial));
        let p = g.add_node(ColorNode::new("P", NodeKind::Parallel));
        g.link(a, p).unwrap();
        g.link(b, p).unwrap();
        assert_eq!(g.validate().unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn layer_mixer_requires_blend_mode() {
        let mut g = ColorNodeGraph::new();
        g.add_node(ColorNode::new("Glow", NodeKind::LayerMixer));
        assert_eq!(g.validate().unwrap_err().mcp_kind(), "input");
        let mut g = ColorNodeGraph::new();
        g.add_node(
            ColorNode::new("Glow", NodeKind::LayerMixer).with_blend_mode(BlendMode::Screen),
        );
        assert!(g.validate().is_ok());
    }

    #[test]
    fn unknown_blend_mode_is_input_error() {
        assert_eq!(BlendMode::parse("vivid").unwrap_err().mcp_kind(), "input");
        assert_eq!(BlendMode::parse("soft light").unwrap(), BlendMode::SoftLight);
    }

    #[test]
    fn outside_requires_keyed_predecessor() {
        let mut g = ColorNodeGraph::new();
        let subject = g.add_node(ColorNode::new("Subject", NodeKind::Serial));
        let outside = g.add_node(ColorNode::new("Background", NodeKind::Outside));
        g.link(subject, outside).unwrap();
        assert_eq!(g.validate().unwrap_err().mcp_kind(), "input");

        let mut g = ColorNodeGraph::new();
        let subject = g.add_node(
            ColorNode::new("Subject", NodeKind::Serial)
                .with_key(Key::HslQualifier { hue_min: 10.0, hue_max: 40.0 }),
        );
        let outside = g.add_node(ColorNode::new("Background", NodeKind::Outside));
        g.link(subject, outside).unwrap();
        assert!(g.validate().is_ok());
    }

    #[test]
    fn key_mixer_needs_two_keyed_predecessors() {
        let mut g = ColorNodeGraph::new();
        let a = g.add_node(
            ColorNode::new("Skin", NodeKind::Serial)
                .with_key(Key::LumaQualifier { min: 0.2, max: 0.8 }),
        );
        let mixer = g.add_node(ColorNode::new("Keys", NodeKind::KeyMixer));
        g.link(a, mixer).unwrap();
        assert_eq!(g.validate().unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn missing_lut_is_not_measured() {
        let mut g = ColorNodeGraph::new();
        g.add_node(
            ColorNode::new("Look", NodeKind::Serial)
                .with_op(ColorOp::Lut { path: "/nonexistent/look.cube".to_string() }),
        );
        assert_eq!(g.validate().unwrap_err().mcp_kind(), "not_measured");
    }

    #[test]
    fn existing_caller_lut_passes() {
        let path = std::env::temp_dir().join("ali-studio-test-look.cube");
        std::fs::write(&path, "TITLE \"test\"\n").unwrap();
        let mut g = ColorNodeGraph::new();
        g.add_node(
            ColorNode::new("Look", NodeKind::Serial)
                .with_op(ColorOp::Lut { path: path.to_string_lossy().into_owned() }),
        );
        let result = g.validate();
        let _ = std::fs::remove_file(&path);
        assert!(result.is_ok());
    }

    #[test]
    fn magic_mask_and_studio_fx_are_unsupported() {
        let mut g = ColorNodeGraph::new();
        g.add_node(ColorNode::new("Mask", NodeKind::Serial).with_key(Key::MagicMask));
        assert_eq!(g.validate().unwrap_err().mcp_kind(), "unsupported");

        let mut g = ColorNodeGraph::new();
        g.add_node(ColorNode::new("FX", NodeKind::Serial).with_op(ColorOp::ResolveFx {
            name: "Studio Glow".to_string(),
            studio_only: true,
        }));
        assert_eq!(g.validate().unwrap_err().mcp_kind(), "unsupported");
    }

    #[test]
    fn look_before_correction_is_warning_not_error() {
        let mut g = ColorNodeGraph::new();
        let look = g.add_node(ColorNode::new("Look", NodeKind::Serial));
        let balance = g.add_node(ColorNode::new("Balance", NodeKind::Serial));
        g.link(look, balance).unwrap();
        let warnings = g.validate().unwrap();
        assert_eq!(warnings.len(), 1);
    }

    #[test]
    fn compound_requires_and_validates_sub_graph() {
        let mut g = ColorNodeGraph::new();
        g.add_node(ColorNode::new("Group", NodeKind::Compound));
        assert_eq!(g.validate().unwrap_err().mcp_kind(), "input");

        let mut node = ColorNode::new("Group", NodeKind::Compound);
        node.sub_graph = Some(Box::new(ColorNodeGraph::starter_tree()));
        let mut g = ColorNodeGraph::new();
        g.add_node(node);
        assert!(g.validate().is_ok());
    }

    #[test]
    fn toggle_and_bypass_are_data() {
        let mut g = ColorNodeGraph::starter_tree();
        assert_eq!(g.enabled_count(), 5);
        assert!(!g.toggle_node(0).unwrap());
        assert_eq!(g.enabled_count(), 4);
        g.bypassed = true;
        assert_eq!(g.enabled_count(), 0);
        assert_eq!(g.toggle_node(99).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn render_is_unsupported() {
        let err = ColorNodeGraph::starter_tree().render().unwrap_err();
        assert_eq!(err.mcp_kind(), "unsupported");
    }
}
