//! Multi-round B (2026-12-16): node graph editor core.
//!
//! A user-authored DAG of media nodes — Source / Effect / Shape /
//! Decorate / Merge / Output — persisted in `.aliproject`
//! (`AliProject.node_graph`, additive serde-default field, version
//! stays 1) and executed by collapsing runs of effect nodes into
//! ONE `Vec<RealEffect>` + one ffmpeg pass per segment between
//! materialisation points (Source/Shape/Decorate/Merge/Output and
//! fan-out). Rendering each effect node separately would re-encode
//! and re-loudnorm per node and break fade/keyframe timing, so it
//! is never done. Shape nodes dispatch through the existing catalog
//! (`run_shape`, forced `execute_real`); plan-only shapes refuse
//! with their named blocker. Plan mode validates + orders the
//! graph and writes zero files.
//!
//! Honest limits v1: single implicit media port per node (no typed
//! ports, no PiP compositing — fan-in only via Merge concat/xfade),
//! shape params are spec JSON (like the shape browser), renders
//! loudnorm to -14 LUFS like every execute_real render except the
//! labelled copy case (Output with no effects/resize copies the
//! file and probes it — no re-encode).

use crate::decorate::{run_decorate, DecorateSpec};
use crate::driver_common::DriverError;
use crate::rust_form::catalog::{run_shape, shape_info};
use crate::rust_form::real_render::{
    effect_chains_dims, probe, render_clips, RealClip, RealEffect, RealOutput, RealTransition,
    RenderOpts,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

type Result<T> = std::result::Result<T, DriverError>;

fn inp(m: impl Into<String>) -> DriverError {
    DriverError::Input(m.into())
}

pub const MAX_NODES: usize = 1000;
pub const MAX_WIRES: usize = 5000;

/// The 20 real_effects kinds (GUI palette + validation messages).
pub const EFFECT_KINDS: &[&str] = &[
    "eq", "hue", "blur", "sharpen", "vignette", "chromakey", "crop", "zoom",
    "fade_in", "fade_out", "volume", "volume_keyframes", "brightness_keyframes",
    "zoom_keyframes", "zoompan", "opacity_keyframes", "eq_bands", "compressor",
    "reverb", "denoise",
];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum NodeKind {
    Source {
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        start_ms: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        end_ms: Option<u64>,
    },
    Effect {
        effect: RealEffect,
    },
    Shape {
        shape: String,
        #[serde(default)]
        spec: serde_json::Value,
    },
    Decorate {
        spec: DecorateSpec,
    },
    Merge {
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        transitions: Vec<RealTransition>,
    },
    Output {
        path: String,
        #[serde(default)]
        vertical: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        width: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        height: Option<u32>,
    },
}

impl NodeKind {
    pub fn name(&self) -> &'static str {
        match self {
            NodeKind::Source { .. } => "source",
            NodeKind::Effect { .. } => "effect",
            NodeKind::Shape { .. } => "shape",
            NodeKind::Decorate { .. } => "decorate",
            NodeKind::Merge { .. } => "merge",
            NodeKind::Output { .. } => "output",
        }
    }
    /// Short subtitle for GUI node boxes / plan rows.
    pub fn subtitle(&self) -> String {
        match self {
            NodeKind::Source { path, .. } => basename(path),
            NodeKind::Effect { effect } => effect.kind.clone(),
            NodeKind::Shape { shape, .. } => {
                let badge = match shape_info(shape) {
                    Some(info) if info.real_capable => "REAL",
                    Some(_) => "PLAN",
                    None => "UNKNOWN",
                };
                format!("{shape} [{badge}]")
            }
            NodeKind::Decorate { .. } => "titles/watermark/subtitles".into(),
            NodeKind::Merge { transitions } => {
                if transitions.is_empty() {
                    "concat".into()
                } else {
                    format!("{} transition(s)", transitions.len())
                }
            }
            NodeKind::Output { path, .. } => basename(path),
        }
    }
}

fn basename(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string())
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GraphNode {
    pub id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
    #[serde(default)]
    pub x: f32,
    #[serde(default)]
    pub y: f32,
    #[serde(flatten)]
    pub kind: NodeKind,
}

impl GraphNode {
    pub fn new(id: &str, kind: NodeKind, x: f32, y: f32) -> Self {
        Self { id: id.into(), label: String::new(), x, y, kind }
    }
    pub fn title(&self) -> String {
        if self.label.is_empty() {
            self.kind.name().to_string()
        } else {
            self.label.clone()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Wire {
    pub from: String,
    pub to: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct NodeGraph {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub nodes: Vec<GraphNode>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub wires: Vec<Wire>,
}

impl NodeGraph {
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty() && self.wires.is_empty()
    }
    pub fn node(&self, id: &str) -> Option<&GraphNode> {
        self.nodes.iter().find(|n| n.id == id)
    }
    /// Input node ids in wire declaration order.
    pub fn inputs_of(&self, id: &str) -> Vec<String> {
        self.wires
            .iter()
            .filter(|w| w.to == id)
            .map(|w| w.from.clone())
            .collect()
    }
    pub fn outputs_of(&self, id: &str) -> Vec<String> {
        self.wires
            .iter()
            .filter(|w| w.from == id)
            .map(|w| w.to.clone())
            .collect()
    }

    /// Structural validation + deterministic topological order
    /// (Kahn, ready set in declaration order). Cycle refusal names
    /// the remaining node ids. Does not touch the filesystem.
    pub fn validate(&self) -> Result<Vec<String>> {
        if self.nodes.len() > MAX_NODES {
            return Err(inp(format!("node graph: {} nodes > cap {MAX_NODES}", self.nodes.len())));
        }
        if self.wires.len() > MAX_WIRES {
            return Err(inp(format!("node graph: {} wires > cap {MAX_WIRES}", self.wires.len())));
        }
        if self.nodes.is_empty() {
            return Err(inp("node graph is empty"));
        }
        let mut ids: HashSet<&str> = HashSet::new();
        for n in &self.nodes {
            if n.id.trim().is_empty() {
                return Err(inp("node graph: node with empty id"));
            }
            if !ids.insert(n.id.as_str()) {
                return Err(inp(format!("node graph: duplicate node id {:?}", n.id)));
            }
            if !n.x.is_finite() || !n.y.is_finite() {
                return Err(inp(format!("node {}: position must be finite", n.id)));
            }
            match &n.kind {
                NodeKind::Source { path, start_ms, end_ms } => {
                    if path.trim().is_empty() {
                        return Err(inp(format!("node {}: source path is empty", n.id)));
                    }
                    if let (Some(a), Some(b)) = (start_ms, end_ms) {
                        if b <= a {
                            return Err(inp(format!(
                                "node {}: source end_ms {b} must exceed start_ms {a}",
                                n.id
                            )));
                        }
                    }
                }
                NodeKind::Effect { effect } => {
                    // Pre-validate with the execute_generic hint so an
                    // unknown kind / bad range refuses before render.
                    effect_chains_dims(std::slice::from_ref(effect), u64::MAX / 2, Some((640, 360)))
                        .map_err(|e| inp(format!("node {}: {}", n.id, e.message())))?;
                }
                NodeKind::Shape { shape, spec } => {
                    if shape_info(shape).is_none() {
                        return Err(DriverError::Unsupported(format!(
                            "node {}: unknown shape {shape:?} (not in the 82-shape catalog)",
                            n.id
                        )));
                    }
                    if !spec.is_object() && !spec.is_null() {
                        return Err(inp(format!("node {}: shape spec must be a JSON object", n.id)));
                    }
                }
                NodeKind::Output { path, .. } => {
                    if path.trim().is_empty() {
                        return Err(inp(format!("node {}: output path is empty", n.id)));
                    }
                }
                _ => {}
            }
        }
        let mut seen_wires: HashSet<(&str, &str)> = HashSet::new();
        for w in &self.wires {
            if !ids.contains(w.from.as_str()) || !ids.contains(w.to.as_str()) {
                return Err(inp(format!(
                    "node graph: wire {} -> {} references an unknown node",
                    w.from, w.to
                )));
            }
            if w.from == w.to {
                return Err(inp(format!("node graph: self-wire on node {}", w.from)));
            }
            if !seen_wires.insert((w.from.as_str(), w.to.as_str())) {
                return Err(inp(format!("node graph: duplicate wire {} -> {}", w.from, w.to)));
            }
        }
        // Arity.
        let mut output_count = 0usize;
        for n in &self.nodes {
            let inputs = self.inputs_of(&n.id).len();
            let outputs = self.outputs_of(&n.id).len();
            let want = match &n.kind {
                NodeKind::Source { .. } => {
                    if inputs != 0 {
                        return Err(inp(format!("node {} (source): takes no inputs, has {inputs}", n.id)));
                    }
                    None
                }
                NodeKind::Effect { .. } | NodeKind::Decorate { .. } | NodeKind::Output { .. } => {
                    Some(1)
                }
                NodeKind::Shape { .. } => {
                    if inputs > 1 {
                        return Err(inp(format!(
                            "node {} (shape): takes 0..=1 inputs, has {inputs} (fan-in only via merge)",
                            n.id
                        )));
                    }
                    None
                }
                NodeKind::Merge { transitions } => {
                    if inputs < 2 {
                        return Err(inp(format!(
                            "node {} (merge): needs >= 2 inputs, has {inputs}",
                            n.id
                        )));
                    }
                    if !transitions.is_empty() && transitions.len() != inputs - 1 {
                        return Err(inp(format!(
                            "node {} (merge): {} transition(s) for {inputs} inputs (need {} or 0)",
                            n.id,
                            transitions.len(),
                            inputs - 1
                        )));
                    }
                    None
                }
            };
            if let Some(want) = want {
                if inputs != want {
                    return Err(inp(format!(
                        "node {} ({}): needs exactly {want} input(s), has {inputs}",
                        n.id,
                        n.kind.name()
                    )));
                }
            }
            match &n.kind {
                NodeKind::Output { .. } => {
                    output_count += 1;
                    if outputs != 0 {
                        return Err(inp(format!("node {} (output): must not feed other nodes", n.id)));
                    }
                }
                _ => {
                    if outputs == 0 {
                        return Err(inp(format!(
                            "node {} ({}) is not wired to anything (dead end)",
                            n.id,
                            n.kind.name()
                        )));
                    }
                }
            }
        }
        if output_count == 0 {
            return Err(inp("node graph has no output node"));
        }
        // Output must not overwrite a source.
        for n in &self.nodes {
            if let NodeKind::Output { path, .. } = &n.kind {
                for m in &self.nodes {
                    if let NodeKind::Source { path: src, .. } = &m.kind {
                        if same_path(Path::new(path), Path::new(src)) {
                            return Err(inp(format!(
                                "node {}: output {path:?} would overwrite source of node {}",
                                n.id, m.id
                            )));
                        }
                    }
                }
            }
        }
        // Kahn topo sort, declaration order tie-break.
        let mut indegree: HashMap<&str, usize> = self.nodes.iter().map(|n| (n.id.as_str(), 0)).collect();
        for w in &self.wires {
            *indegree.get_mut(w.to.as_str()).unwrap() += 1;
        }
        let mut order: Vec<String> = Vec::new();
        let mut done: HashSet<&str> = HashSet::new();
        loop {
            let mut progressed = false;
            for n in &self.nodes {
                if done.contains(n.id.as_str()) || indegree[n.id.as_str()] != 0 {
                    continue;
                }
                done.insert(n.id.as_str());
                order.push(n.id.clone());
                for to in self.outputs_of(&n.id) {
                    *indegree.get_mut(to.as_str()).unwrap() -= 1;
                }
                progressed = true;
            }
            if order.len() == self.nodes.len() {
                break;
            }
            if !progressed {
                let remaining: Vec<&str> = self
                    .nodes
                    .iter()
                    .filter(|n| !done.contains(n.id.as_str()))
                    .map(|n| n.id.as_str())
                    .collect();
                return Err(inp(format!(
                    "node graph cycle involving nodes [{}]; refusing to run",
                    remaining.join(", ")
                )));
            }
        }
        Ok(order)
    }
}

fn same_path(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => false,
    }
}

// ---------------------------------------------------------------- request

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct NodeGraphRequest {
    /// Inline graph (GUI/CLI spec). Empty + project_path = load
    /// the graph persisted in that .aliproject.
    #[serde(default)]
    pub graph: NodeGraph,
    #[serde(default)]
    pub project_path: String,
    /// false = plan mode (validate + order, zero files written).
    #[serde(default)]
    pub execute_real: bool,
    #[serde(default)]
    pub work_dir: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct NodeRun {
    pub id: String,
    pub kind: String,
    /// planned | done
    pub status: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub output_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verified: Option<bool>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub effects_applied: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct NodeGraphResult {
    pub executed: bool,
    pub order: Vec<String>,
    pub nodes: Vec<NodeRun>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub outputs: Vec<RealOutput>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

fn scratch_name(id: &str) -> String {
    let safe: String = id
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect();
    format!("node-{safe}.mp4")
}

/// A resolved segment: materialised upstream file + pending effects.
struct Segment {
    upstream_id: String,
    effects: Vec<RealEffect>,
    effect_nodes: Vec<String>,
}

/// Walk upstream through Effect nodes from `node_id`'s single input.
fn segment_for(graph: &NodeGraph, node_id: &str) -> Segment {
    let mut effects = Vec::new();
    let mut effect_nodes = Vec::new();
    let mut cur = graph.inputs_of(node_id)[0].clone();
    loop {
        let node = graph.node(&cur).expect("validated");
        if let NodeKind::Effect { effect } = &node.kind {
            effects.push(effect.clone());
            effect_nodes.push(cur.clone());
            cur = graph.inputs_of(&cur)[0].clone();
        } else {
            break;
        }
    }
    effects.reverse();
    effect_nodes.reverse();
    Segment { upstream_id: cur, effects, effect_nodes }
}

pub fn run_node_graph(req: &NodeGraphRequest) -> Result<NodeGraphResult> {
    run_node_graph_cancel(req, None, None)
}

pub fn run_node_graph_cancel(
    req: &NodeGraphRequest,
    on_log: Option<&dyn Fn(String)>,
    cancel: Option<Arc<AtomicBool>>,
) -> Result<NodeGraphResult> {
    let graph = if !req.graph.nodes.is_empty() {
        req.graph.clone()
    } else if !req.project_path.is_empty() {
        let ap = crate::project_file::AliProject::load(Path::new(&req.project_path))
            .map_err(|e| inp(format!("node graph project: {e}")))?;
        if ap.node_graph.is_empty() {
            return Err(inp(format!(
                "project {} has no node graph saved",
                req.project_path
            )));
        }
        ap.node_graph
    } else {
        return Err(inp("node graph: needs graph (inline) or project_path (.aliproject)"));
    };
    let order = graph.validate()?;
    let log = |line: String| {
        if let Some(cb) = on_log {
            cb(line);
        }
    };
    let mut result = NodeGraphResult {
        executed: req.execute_real,
        order: order.clone(),
        ..Default::default()
    };

    if !req.execute_real {
        // Plan mode: order + per-node planned action, zero files.
        for id in &order {
            let node = graph.node(id).unwrap();
            let note = match &node.kind {
                NodeKind::Source { path, start_ms, end_ms } => format!(
                    "source {path}{}",
                    match (start_ms, end_ms) {
                        (Some(a), Some(b)) => format!(" [{a}..{b} ms]"),
                        _ => String::new(),
                    }
                ),
                NodeKind::Effect { effect } => {
                    format!("effect {} joins the next segment render (one ffmpeg pass)", effect.kind)
                }
                NodeKind::Shape { shape, .. } => match shape_info(shape) {
                    Some(info) if info.real_capable => {
                        format!("shape {shape} [REAL] execute_real")
                    }
                    Some(info) => format!(
                        "shape {shape} [PLAN] blocker: {}",
                        info.blocker.unwrap_or("plan-only")
                    ),
                    None => format!("shape {shape} [UNKNOWN]"),
                },
                NodeKind::Decorate { .. } => "decorate stage (titles/watermark/subtitles)".into(),
                NodeKind::Merge { .. } => {
                    format!("merge {} inputs (concat/xfade)", graph.inputs_of(id).len())
                }
                NodeKind::Output { path, .. } => format!("output {path}"),
            };
            result.nodes.push(NodeRun {
                id: id.clone(),
                kind: node.kind.name().into(),
                status: "planned".into(),
                note,
                ..Default::default()
            });
        }
        result.notes.push(
            "plan mode: validated + ordered, zero files written (execute_real renders)".into(),
        );
        return Ok(result);
    }

    // Execute.
    let work_dir = if req.work_dir.is_empty() {
        PathBuf::from("ali-studio-node-work")
    } else {
        PathBuf::from(&req.work_dir)
    };
    std::fs::create_dir_all(&work_dir)
        .map_err(|e| inp(format!("node graph work dir {}: {e}", work_dir.display())))?;

    // Materialised files + source ranges.
    let mut file_of: HashMap<String, PathBuf> = HashMap::new();
    let mut range_of: HashMap<String, (Option<u64>, Option<u64>)> = HashMap::new();
    let mut rows: BTreeMap<String, NodeRun> = BTreeMap::new();

    // Render a segment (upstream file + pending effects) to `out`.
    // Returns the RealOutput. Whole-file copy case is handled by
    // the Output arm before calling this.
    let render_segment = |graph: &NodeGraph,
                          file_of: &HashMap<String, PathBuf>,
                          range_of: &HashMap<String, (Option<u64>, Option<u64>)>,
                          seg: &Segment,
                          out: &Path,
                          vertical: bool,
                          width: Option<u32>,
                          height: Option<u32>|
     -> Result<RealOutput> {
        let upstream = file_of.get(&seg.upstream_id).ok_or_else(|| {
            inp(format!("node graph: upstream node {} produced no file", seg.upstream_id))
        })?;
        let (dur, _, _) = probe(upstream)?;
        let (start, end) = match range_of.get(&seg.upstream_id) {
            Some((a, b)) => (a.unwrap_or(0), b.unwrap_or(dur).min(dur)),
            None => (0, dur),
        };
        if end <= start {
            return Err(inp(format!(
                "node {}: source range {start}..{end} ms is empty (file {dur} ms)",
                seg.upstream_id
            )));
        }
        let clips = vec![RealClip {
            source: upstream.to_string_lossy().into_owned(),
            start_ms: start,
            end_ms: end,
        }];
        let opts = RenderOpts {
            vertical,
            width,
            height,
            effects: seg.effects.clone(),
            ..Default::default()
        };
        let _ = graph;
        render_clips(&clips, &[], &opts, out, "node-graph")
    };

    for id in &order {
        if let Some(flag) = &cancel {
            if flag.load(Ordering::SeqCst) {
                return Err(DriverError::Cancelled);
            }
        }
        let node = graph.node(id).unwrap().clone();
        match &node.kind {
            NodeKind::Source { path, start_ms, end_ms } => {
                if !Path::new(path).is_file() {
                    return Err(inp(format!("node {id}: source not found: {path}")));
                }
                file_of.insert(id.clone(), PathBuf::from(path));
                range_of.insert(id.clone(), (*start_ms, *end_ms));
                rows.insert(id.clone(), NodeRun {
                    id: id.clone(),
                    kind: "source".into(),
                    status: "done".into(),
                    output_path: path.clone(),
                    note: "source file (range folds into the next segment)".into(),
                    ..Default::default()
                });
                log(format!("node {id}: source {path}"));
            }
            NodeKind::Effect { effect } => {
                // Only materialises on fan-out; otherwise it joins
                // the downstream segment render.
                if graph.outputs_of(id).len() > 1 {
                    let seg = segment_for(&graph, id);
                    // segment_for walks past this node; rebuild with
                    // this node's own effect included.
                    let mut seg = seg;
                    seg.effects.push(effect.clone());
                    seg.effect_nodes.push(id.clone());
                    let out = work_dir.join(scratch_name(id));
                    let rendered = render_segment(
                        &graph, &file_of, &range_of, &seg, &out, false, None, None,
                    )
                    .map_err(|e| inp(format!("node {id}: {}", e.message())))?;
                    file_of.insert(id.clone(), out.clone());
                    rows.insert(id.clone(), NodeRun {
                        id: id.clone(),
                        kind: "effect".into(),
                        status: "done".into(),
                        output_path: out.to_string_lossy().into_owned(),
                        duration_ms: Some(rendered.duration_ms),
                        verified: Some(rendered.verified),
                        effects_applied: rendered.effects_applied,
                        note: "fan-out: segment materialised once for all branches".into(),
                    });
                    log(format!("node {id}: effect {} materialised (fan-out)", effect.kind));
                } else {
                    rows.insert(id.clone(), NodeRun {
                        id: id.clone(),
                        kind: "effect".into(),
                        status: "done".into(),
                        note: format!(
                            "effect {} collapsed into the downstream segment render",
                            effect.kind
                        ),
                        ..Default::default()
                    });
                }
            }
            NodeKind::Shape { shape, spec } => {
                let info = shape_info(shape).unwrap();
                if !info.real_capable {
                    return Err(DriverError::Unsupported(format!(
                        "node {id}: shape {shape} is plan-only: {}",
                        info.blocker.unwrap_or("no execute_real")
                    )));
                }
                if shape == "openvideogen" {
                    return Err(DriverError::Unsupported(format!(
                        "node {id}: openvideogen is CLI-only by design (generation)"
                    )));
                }
                let mut spec = match spec {
                    serde_json::Value::Object(map) => serde_json::Value::Object(map.clone()),
                    serde_json::Value::Null => serde_json::json!({}),
                    _ => return Err(inp(format!("node {id}: shape spec must be an object"))),
                };
                let scratch = work_dir.join(scratch_name(id));
                if !graph.inputs_of(id).is_empty() {
                    let seg = segment_for(&graph, id);
                    let upstream_file = if seg.effects.is_empty()
                        && range_of.get(&seg.upstream_id).map(|(a, b)| a.is_none() && b.is_none()).unwrap_or(true)
                    {
                        file_of[&seg.upstream_id].clone()
                    } else {
                        let seg_out = work_dir.join(format!("node-{id}-in.mp4"));
                        render_segment(&graph, &file_of, &range_of, &seg, &seg_out, false, None, None)
                            .map_err(|e| inp(format!("node {id}: {}", e.message())))?;
                        seg_out
                    };
                    let obj = spec.as_object_mut().unwrap();
                    if obj.contains_key("source_path") {
                        log(format!(
                            "node {id}: upstream file overrides spec source_path"
                        ));
                    }
                    let upstream = upstream_file.to_string_lossy().into_owned();
                    obj.insert(
                        "source_path".into(),
                        serde_json::json!(upstream),
                    );
                    // Shapes name their source differently; when
                    // the caller spec carries one of these keys,
                    // the upstream file is the real source.
                    for key in ["source", "input_path"] {
                        if obj.contains_key(key) {
                            obj.insert(key.into(), serde_json::json!(upstream));
                        }
                    }
                    if let Some(clips) = obj.get_mut("real_clips").and_then(|v| v.as_array_mut()) {
                        if let Some(first) = clips.first_mut().and_then(|v| v.as_object_mut()) {
                            first.insert("source".into(), serde_json::json!(upstream));
                        }
                    }
                }
                {
                    let obj = spec.as_object_mut().unwrap();
                    obj.insert("execute_real".into(), serde_json::json!(true));
                    obj.insert(
                        "output_path".into(),
                        serde_json::json!(scratch.to_string_lossy()),
                    );
                    obj.entry("work_dir".to_string())
                        .or_insert_with(|| serde_json::json!(work_dir.to_string_lossy()));
                }
                let shape_result = run_shape(shape, spec)
                    .map_err(|e| inp(format!("node {id} (shape {shape}): {}", e.message())))?;
                let real = shape_result.get("real_output").ok_or_else(|| {
                    DriverError::NotMeasured(format!(
                        "node {id}: shape {shape} produced no real_output (refusing to guess a path)"
                    ))
                })?;
                let path = real
                    .get("path")
                    .and_then(|v| v.as_str())
                    .filter(|p| Path::new(p).is_file())
                    .ok_or_else(|| {
                        DriverError::NotMeasured(format!(
                            "node {id}: shape {shape} real_output path missing/not a file"
                        ))
                    })?
                    .to_string();
                file_of.insert(id.clone(), PathBuf::from(&path));
                rows.insert(id.clone(), NodeRun {
                    id: id.clone(),
                    kind: "shape".into(),
                    status: "done".into(),
                    output_path: path,
                    duration_ms: real.get("duration_ms").and_then(|v| v.as_u64()),
                    verified: real.get("verified").and_then(|v| v.as_bool()),
                    effects_applied: real
                        .get("effects_applied")
                        .and_then(|v| v.as_array())
                        .map(|a| {
                            a.iter()
                                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                                .collect()
                        })
                        .unwrap_or_default(),
                    note: format!("shape {shape} execute_real"),
                });
                log(format!("node {id}: shape {shape} done"));
            }
            NodeKind::Decorate { spec } => {
                let seg = segment_for(&graph, id);
                let upstream_file = if seg.effects.is_empty()
                    && range_of.get(&seg.upstream_id).map(|(a, b)| a.is_none() && b.is_none()).unwrap_or(true)
                {
                    file_of[&seg.upstream_id].clone()
                } else {
                    let seg_out = work_dir.join(format!("node-{id}-in.mp4"));
                    render_segment(&graph, &file_of, &range_of, &seg, &seg_out, false, None, None)
                        .map_err(|e| inp(format!("node {id}: {}", e.message())))?;
                    seg_out
                };
                let scratch = work_dir.join(scratch_name(id));
                let mut spec = spec.clone();
                spec.source_path = upstream_file.to_string_lossy().into_owned();
                spec.output_path = scratch.to_string_lossy().into_owned();
                if spec.work_dir.is_none() {
                    spec.work_dir = Some(work_dir.to_string_lossy().into_owned());
                }
                let d = run_decorate(&spec)
                    .map_err(|e| inp(format!("node {id} (decorate): {}", e.message())))?;
                file_of.insert(id.clone(), PathBuf::from(&d.path));
                rows.insert(id.clone(), NodeRun {
                    id: id.clone(),
                    kind: "decorate".into(),
                    status: "done".into(),
                    output_path: d.path,
                    duration_ms: Some(d.duration_ms),
                    verified: Some(d.verified),
                    effects_applied: d.applied,
                    note: "decorate stage".into(),
                });
                log(format!("node {id}: decorate done"));
            }
            NodeKind::Merge { transitions } => {
                let mut clips = Vec::new();
                for input_id in graph.inputs_of(id) {
                    // Each branch: resolve its segment (effects
                    // upstream of the branch head materialise here).
                    let head = graph.node(&input_id).unwrap();
                    let branch_file = if matches!(head.kind, NodeKind::Effect { .. }) {
                        let seg = segment_for(&graph, &input_id);
                        let mut seg = seg;
                        if let NodeKind::Effect { effect } = &head.kind {
                            seg.effects.push(effect.clone());
                            seg.effect_nodes.push(input_id.clone());
                        }
                        let out = work_dir.join(format!("node-{input_id}-branch.mp4"));
                        render_segment(&graph, &file_of, &range_of, &seg, &out, false, None, None)
                            .map_err(|e| inp(format!("node {id}: {}", e.message())))?;
                        out
                    } else if let Some((a, b)) = range_of.get(&input_id) {
                        if a.is_some() || b.is_some() {
                            // Ranged source branch: fold range into clip.
                            let f = file_of[&input_id].clone();
                            let (dur, _, _) = probe(&f)?;
                            clips.push(RealClip {
                                source: f.to_string_lossy().into_owned(),
                                start_ms: a.unwrap_or(0),
                                end_ms: b.unwrap_or(dur).min(dur),
                            });
                            continue;
                        }
                        file_of[&input_id].clone()
                    } else {
                        file_of[&input_id].clone()
                    };
                    let (dur, _, _) = probe(&branch_file)?;
                    clips.push(RealClip {
                        source: branch_file.to_string_lossy().into_owned(),
                        start_ms: 0,
                        end_ms: dur,
                    });
                }
                let scratch = work_dir.join(scratch_name(id));
                let opts = RenderOpts {
                    transitions: transitions.clone(),
                    ..Default::default()
                };
                let rendered = render_clips(&clips, &[], &opts, &scratch, "node-graph")
                    .map_err(|e| inp(format!("node {id} (merge): {}", e.message())))?;
                file_of.insert(id.clone(), scratch.clone());
                rows.insert(id.clone(), NodeRun {
                    id: id.clone(),
                    kind: "merge".into(),
                    status: "done".into(),
                    output_path: scratch.to_string_lossy().into_owned(),
                    duration_ms: Some(rendered.duration_ms),
                    verified: Some(rendered.verified),
                    effects_applied: rendered.effects_applied,
                    note: format!("merged {} inputs", clips.len()),
                });
                log(format!("node {id}: merge done"));
            }
            NodeKind::Output { path, vertical, width, height } => {
                let seg = segment_for(&graph, id);
                let upstream = file_of[&seg.upstream_id].clone();
                let whole_file = range_of
                    .get(&seg.upstream_id)
                    .map(|(a, b)| a.is_none() && b.is_none())
                    .unwrap_or(true);
                let out_path = PathBuf::from(path);
                if let Some(parent) = out_path.parent() {
                    if !parent.as_os_str().is_empty() {
                        std::fs::create_dir_all(parent)
                            .map_err(|e| inp(format!("node {id}: output dir: {e}")))?;
                    }
                }
                let rendered = if seg.effects.is_empty()
                    && !*vertical
                    && width.is_none()
                    && height.is_none()
                    && whole_file
                {
                    // Labelled copy case: no re-encode, probe-verify.
                    if same_path(&out_path, &upstream) {
                        return Err(inp(format!(
                            "node {id}: output would overwrite its input {}",
                            upstream.display()
                        )));
                    }
                    std::fs::copy(&upstream, &out_path).map_err(|e| {
                        inp(format!("node {id}: copy to {}: {e}", out_path.display()))
                    })?;
                    let (duration_ms, w, h) = probe(&out_path)?;
                    RealOutput {
                        path: path.clone(),
                        duration_ms,
                        width: w,
                        height: h,
                        loudness_lufs: crate::rust_form::real_render::measure_lufs(&out_path),
                        verified: true,
                        effects_applied: vec!["copy (no re-encode)".into()],
                    }
                } else {
                    render_segment(
                        &graph, &file_of, &range_of, &seg, &out_path, *vertical, *width, *height,
                    )
                    .map_err(|e| inp(format!("node {id} (output): {}", e.message())))?
                };
                rows.insert(id.clone(), NodeRun {
                    id: id.clone(),
                    kind: "output".into(),
                    status: "done".into(),
                    output_path: rendered.path.clone(),
                    duration_ms: Some(rendered.duration_ms),
                    verified: Some(rendered.verified),
                    effects_applied: rendered.effects_applied.clone(),
                    note: if seg.effect_nodes.is_empty() {
                        "output".into()
                    } else {
                        format!(
                            "segment of {} effect node(s) rendered in one pass",
                            seg.effect_nodes.len()
                        )
                    },
                });
                log(format!("node {id}: output {} verified={}", rendered.path, rendered.verified));
                result.outputs.push(rendered);
            }
        }
    }
    result.nodes = order
        .iter()
        .filter_map(|id| rows.remove(id))
        .collect();
    result.notes.push(format!(
        "scratch files kept in {} (named per node); segment renders loudnorm -14 LUFS except the labelled copy case",
        work_dir.display()
    ));
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn src(id: &str, path: &str) -> GraphNode {
        GraphNode::new(id, NodeKind::Source { path: path.into(), start_ms: None, end_ms: None }, 0.0, 0.0)
    }
    fn fx(id: &str, kind: &str) -> GraphNode {
        let mut e = RealEffect::new(kind);
        match kind {
            "eq" => e.contrast = Some(1.1),
            "blur" => e.radius = Some(2.0),
            "fade_out" => e.duration_ms = Some(500),
            _ => {}
        }
        GraphNode::new(id, NodeKind::Effect { effect: e }, 0.0, 0.0)
    }
    fn out(id: &str, path: &str) -> GraphNode {
        GraphNode::new(id, NodeKind::Output { path: path.into(), vertical: false, width: None, height: None }, 0.0, 0.0)
    }
    fn wire(a: &str, b: &str) -> Wire {
        Wire { from: a.into(), to: b.into() }
    }

    #[test]
    fn serde_round_trip_flatten_tagged() {
        let g = NodeGraph {
            nodes: vec![src("n1", "a.mp4"), fx("n2", "eq"), out("n3", "b.mp4")],
            wires: vec![wire("n1", "n2"), wire("n2", "n3")],
        };
        let json = serde_json::to_string(&g).unwrap();
        assert!(json.contains("\"kind\":\"source\""), "{json}");
        let back: NodeGraph = serde_json::from_str(&json).unwrap();
        assert_eq!(g, back);
        assert_eq!(g.validate().unwrap(), vec!["n1", "n2", "n3"]);
    }

    #[test]
    fn cycle_refusal_names_nodes() {
        let g = NodeGraph {
            nodes: vec![fx("a", "eq"), fx("b", "blur"), out("o", "x.mp4")],
            wires: vec![wire("a", "b"), wire("b", "a"), wire("b", "o")],
        };
        // b has 2 outputs (a and o) — arity passes, cycle must refuse.
        let err = g.validate().unwrap_err();
        assert!(err.message().contains("cycle"), "{err}");
        assert!(err.message().contains('a') && err.message().contains('b'));
    }

    #[test]
    fn arity_and_unknown_refusals() {
        // Effect with no input.
        let g = NodeGraph {
            nodes: vec![fx("e", "eq"), out("o", "x.mp4")],
            wires: vec![wire("e", "o")],
        };
        assert!(g.validate().unwrap_err().message().contains("exactly 1"));
        // Unknown shape.
        let g = NodeGraph {
            nodes: vec![
                GraphNode::new("s", NodeKind::Shape { shape: "nope".into(), spec: serde_json::json!({}) }, 0.0, 0.0),
                out("o", "x.mp4"),
            ],
            wires: vec![wire("s", "o")],
        };
        assert_eq!(g.validate().unwrap_err().mcp_kind(), "unsupported");
        // Unknown effect kind.
        let g = NodeGraph {
            nodes: vec![src("a", "a.mp4"), fx("e", "sparkle"), out("o", "x.mp4")],
            wires: vec![wire("a", "e"), wire("e", "o")],
        };
        assert!(g.validate().is_err());
        // Merge with one input.
        let g = NodeGraph {
            nodes: vec![
                src("a", "a.mp4"),
                GraphNode::new("m", NodeKind::Merge { transitions: vec![] }, 0.0, 0.0),
                out("o", "x.mp4"),
            ],
            wires: vec![wire("a", "m"), wire("m", "o")],
        };
        assert!(g.validate().unwrap_err().message().contains(">= 2"));
        // Output overwrites source.
        let g = NodeGraph {
            nodes: vec![src("a", "same.mp4"), out("o", "same.mp4")],
            wires: vec![wire("a", "o")],
        };
        assert!(g.validate().unwrap_err().message().contains("overwrite"));
        // Dead end.
        let g = NodeGraph {
            nodes: vec![src("a", "a.mp4"), src("b", "b.mp4"), out("o", "x.mp4")],
            wires: vec![wire("a", "o")],
        };
        assert!(g.validate().unwrap_err().message().contains("dead end"));
    }

    #[test]
    fn plan_mode_writes_nothing_and_names_blocker() {
        let g = NodeGraph {
            nodes: vec![
                src("a", "missing.mp4"),
                GraphNode::new("s", NodeKind::Shape {
                    shape: "transcribe-cpp".into(),
                    spec: serde_json::json!({}),
                }, 0.0, 0.0),
                out("o", "x.mp4"),
            ],
            wires: vec![wire("a", "s"), wire("s", "o")],
        };
        let r = run_node_graph(&NodeGraphRequest {
            graph: g,
            execute_real: false,
            ..Default::default()
        })
        .unwrap();
        assert!(!r.executed);
        assert!(r.outputs.is_empty());
        assert!(r.nodes.iter().any(|n| n.note.contains("PLAN") && n.note.contains("weights")));
    }
}
