//! Nested-timeline project + workflow state machine (merge round 13
//! prep): Empty -> CanvasSet -> LayersAdded -> Keyframed -> Reviewed
//! -> ExportPlanned -> Delivered.
//!
//! Original re-expression of the Wick Editor workflow shape only.
//! Wick Editor is GPL-3.0 (reference only): no Wick code, text, or
//! asset is used here, and this is not a port, clone, importer, or
//! compatibility layer. A project is evaluated as a pure function of
//! frame number (the Lane A `seek(t)` contract). Scripts are refused
//! outright: there is no `eval` and no JavaScript engine, ever.
//!
//! DEDUP at merge: the work dir's `WickError` / `ErrorKind` are
//! dropped; errors are the crate's single
//! `driver_common::DriverError` (String variants, `Cancelled` unit —
//! so a cancelled message is not preserved), `Result` is
//! `crate::rust_form::Result`, and the review gate is the crate's
//! shared `rust_form::ReviewGate` (bar 8, max 3 rounds) scored via
//! `AxisScore`. Work-dir semantics preserved on top of the gate:
//! `review` returns `Ok(false)` for a below-bar round that may be
//! revised, the 3rd failed round is `Cancelled` and moves the
//! workflow to `WickState::Cancelled`, and a score of 0 is recorded
//! as axis 1 (the shared gate scores axes 1..=10; 0 is still below
//! bar 8, so pass/fail is unchanged).
//!
//! `WickEase` stays local on purpose: exactly four easings exist in
//! this shape (`none`/`in`/`out`/`in-out`, a subset of the GSAP set);
//! importing a wider easing type would silently accept easings this
//! shape must refuse as `Input`.

use crate::driver_common::DriverError;
use crate::rust_form::{AxisScore, Result, ReviewGate};
use crate::tools::export::Preset;

use super::export::WickExportPlan;
use super::{MAX_REVIEW_ROUNDS, REVIEW_BAR};

pub const MAX_NESTING_DEPTH: usize = 8;

/// Wick playheads are 1-indexed; this form is 0-based. Explicit
/// conversion: Wick frame `n` starts at `(n - 1) * 1000 / fps` ms.
pub fn wick_frame_to_ms(n: u32, fps: u32) -> Result<u64> {
    if n == 0 {
        return Err(DriverError::Input(
            "Wick frames are 1-indexed; frame 0 does not exist".to_string(),
        ));
    }
    if !(1..=120).contains(&fps) {
        return Err(DriverError::Input(format!("fps {fps} outside 1..=120")));
    }
    Ok(u64::from(n - 1) * 1000 / u64::from(fps))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WickEase {
    None,
    In,
    Out,
    InOut,
}

impl WickEase {
    /// Only the four Wick easings exist; anything else is `Input`.
    pub fn parse(s: &str) -> Result<Self> {
        match s {
            "none" => Ok(WickEase::None),
            "in" => Ok(WickEase::In),
            "out" => Ok(WickEase::Out),
            "in-out" => Ok(WickEase::InOut),
            other => Err(DriverError::Input(format!(
                "unknown easing '{other}'; only none/in/out/in-out exist"
            ))),
        }
    }

    pub fn apply(self, t: f64) -> f64 {
        let t = t.clamp(0.0, 1.0);
        match self {
            WickEase::None => t,
            WickEase::In => t * t,
            WickEase::Out => 1.0 - (1.0 - t) * (1.0 - t),
            WickEase::InOut => t * t * (3.0 - 2.0 * t),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WickTransform {
    pub x: f64,
    pub y: f64,
    pub scale: f64,
    pub rotation_deg: f64,
    pub opacity: f64,
}

impl Default for WickTransform {
    fn default() -> Self {
        Self { x: 0.0, y: 0.0, scale: 1.0, rotation_deg: 0.0, opacity: 1.0 }
    }
}

impl WickTransform {
    fn validate(&self) -> Result<()> {
        if ![self.x, self.y, self.scale, self.rotation_deg, self.opacity]
            .iter()
            .all(|v| v.is_finite())
        {
            return Err(DriverError::Input("transform values must be finite".to_string()));
        }
        if self.scale <= 0.0 {
            return Err(DriverError::Input("transform scale must be > 0".to_string()));
        }
        if !(0.0..=1.0).contains(&self.opacity) {
            return Err(DriverError::Input(
                "transform opacity must be within 0..=1".to_string(),
            ));
        }
        Ok(())
    }

    fn lerp(self, other: WickTransform, t: f64) -> WickTransform {
        let m = |a: f64, b: f64| a + (b - a) * t;
        WickTransform {
            x: m(self.x, other.x),
            y: m(self.y, other.y),
            scale: m(self.scale, other.scale),
            rotation_deg: m(self.rotation_deg, other.rotation_deg),
            opacity: m(self.opacity, other.opacity),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct WickTween {
    pub easing: WickEase,
    pub from: WickTransform,
    pub to: WickTransform,
}

impl WickTween {
    pub fn at(&self, progress: f64) -> WickTransform {
        self.from.lerp(self.to, self.easing.apply(progress))
    }
}

/// Caller-supplied vector geometry as data. Drawing tools are
/// refused; paths only ever enter from the caller.
#[derive(Debug, Clone, PartialEq)]
pub struct WickPath {
    pub id: String,
    pub points: Vec<(f64, f64)>,
    pub closed: bool,
    pub fill: Option<String>,
}

impl WickPath {
    fn validate(&self) -> Result<()> {
        if self.id.is_empty() {
            return Err(DriverError::Input("path id must not be empty".to_string()));
        }
        if self.points.len() < 2 {
            return Err(DriverError::Input(format!(
                "path '{}' needs at least 2 points",
                self.id
            )));
        }
        if self.points.iter().any(|(x, y)| !x.is_finite() || !y.is_finite()) {
            return Err(DriverError::Input(format!(
                "path '{}' has a non-finite point",
                self.id
            )));
        }
        if self.fill.is_some() && !self.closed {
            return Err(DriverError::Input(format!(
                "path '{}' has a fill but is not closed",
                self.id
            )));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WickClipMode {
    /// Playhead follows the parent frame offset.
    Synced,
    /// Frozen on one 0-based frame.
    SingleFrame(u32),
}

#[derive(Debug, Clone, PartialEq)]
pub struct WickFrame {
    /// Inclusive, 0-based.
    pub start: u32,
    /// Inclusive; length = end - start + 1.
    pub end: u32,
    pub paths: Vec<WickPath>,
    pub clips: Vec<WickClip>,
    pub tween: Option<WickTween>,
    /// Authoring-only; onion ghosts never appear in a scene state.
    pub onion_skinned: bool,
    /// Present only to be refused: scripts are never executed.
    pub script: Option<String>,
}

impl WickFrame {
    pub fn new(start: u32, end: u32) -> Self {
        Self {
            start,
            end,
            paths: Vec::new(),
            clips: Vec::new(),
            tween: None,
            onion_skinned: false,
            script: None,
        }
    }
    pub fn length(&self) -> u32 {
        self.end + 1 - self.start
    }
    fn contains(&self, frame: u32) -> bool {
        (self.start..=self.end).contains(&frame)
    }
    fn progress_at(&self, frame: u32) -> f64 {
        if self.end == self.start {
            1.0
        } else {
            f64::from(frame - self.start) / f64::from(self.end - self.start)
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct WickLayer {
    pub name: String,
    pub frames: Vec<WickFrame>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct WickTimeline {
    pub layers: Vec<WickLayer>,
}

impl WickTimeline {
    pub fn duration_frames(&self) -> u32 {
        self.layers
            .iter()
            .flat_map(|l| l.frames.iter().map(|f| f.end + 1))
            .max()
            .unwrap_or(0)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct WickClip {
    pub name: String,
    pub mode: WickClipMode,
    pub timeline: WickTimeline,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WickProject {
    pub width: u32,
    pub height: u32,
    /// Carried explicitly, never inherited silently (Wick's default
    /// is 12 fps on a 720x480 canvas).
    pub fps: u32,
    pub root: WickClip,
    pub onion_skin_enabled: bool,
}

impl Default for WickProject {
    fn default() -> Self {
        Self {
            width: 720,
            height: 480,
            fps: 12,
            root: WickClip {
                name: "root".into(),
                mode: WickClipMode::Synced,
                timeline: WickTimeline::default(),
            },
            onion_skin_enabled: false,
        }
    }
}

fn validate_clip(clip: &WickClip, depth: usize, ancestry: &mut Vec<String>) -> Result<()> {
    if depth > MAX_NESTING_DEPTH {
        return Err(DriverError::Input(format!(
            "clip nesting depth exceeds {MAX_NESTING_DEPTH}"
        )));
    }
    if clip.name.is_empty() {
        return Err(DriverError::Input("clip name must not be empty".to_string()));
    }
    if ancestry.iter().any(|n| n == &clip.name) {
        return Err(DriverError::Input(format!(
            "clip '{}' contains itself (cycle)",
            clip.name
        )));
    }
    ancestry.push(clip.name.clone());
    let result = (|| {
        for layer in &clip.timeline.layers {
            if layer.name.is_empty() {
                return Err(DriverError::Input("layer name must not be empty".to_string()));
            }
            let mut prev_end: Option<u32> = None;
            for frame in &layer.frames {
                if frame.end < frame.start {
                    return Err(DriverError::Input(format!(
                        "frame end {} < start {} in layer '{}'",
                        frame.end, frame.start, layer.name
                    )));
                }
                if let Some(prev) = prev_end {
                    if frame.start <= prev {
                        return Err(DriverError::Input(format!(
                            "frames in layer '{}' must be sorted and non-overlapping",
                            layer.name
                        )));
                    }
                }
                prev_end = Some(frame.end);
                if frame.script.is_some() {
                    return Err(DriverError::Unsupported(
                        "scripts are refused: no eval, no JavaScript engine, ever; \
                         bake behaviour into explicit keyframes"
                            .to_string(),
                    ));
                }
                for path in &frame.paths {
                    path.validate()?;
                }
                if let Some(tween) = &frame.tween {
                    tween.from.validate()?;
                    tween.to.validate()?;
                }
                for child in &frame.clips {
                    validate_clip(child, depth + 1, ancestry)?;
                }
            }
        }
        Ok(())
    })();
    ancestry.pop();
    result
}

impl WickProject {
    pub fn validate(&self) -> Result<()> {
        if !(1..=120).contains(&self.fps) {
            return Err(DriverError::Input(format!("fps {} outside 1..=120", self.fps)));
        }
        if !(1..=200_000).contains(&self.width) || !(1..=200_000).contains(&self.height) {
            return Err(DriverError::Input(
                "canvas width/height must be within 1..=200000".to_string(),
            ));
        }
        validate_clip(&self.root, 1, &mut Vec::new())
    }

    pub fn duration_frames(&self) -> u32 {
        self.root.timeline.duration_frames()
    }

    pub fn duration_ms(&self) -> u64 {
        u64::from(self.duration_frames()) * 1000 / u64::from(self.fps.max(1))
    }

    /// Pure function of frame number: no wall clock, no network, no
    /// random, no script execution. Onion-skin ghosts never appear.
    pub fn frame_state(&self, frame: u32) -> Result<WickSceneState> {
        self.validate()?;
        let mut items = Vec::new();
        collect_clip(&self.root, frame, 1, WickTransform::default(), &mut items);
        Ok(WickSceneState {
            frame,
            ms: u64::from(frame) * 1000 / u64::from(self.fps),
            items,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct WickSceneItem {
    pub clip: String,
    pub layer: String,
    pub path_id: String,
    pub points: Vec<(f64, f64)>,
    pub closed: bool,
    pub fill: Option<String>,
    pub transform: WickTransform,
    pub depth: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WickSceneState {
    pub frame: u32,
    pub ms: u64,
    pub items: Vec<WickSceneItem>,
}

fn collect_clip(
    clip: &WickClip,
    frame: u32,
    depth: usize,
    inherited: WickTransform,
    items: &mut Vec<WickSceneItem>,
) {
    for layer in &clip.timeline.layers {
        for f in &layer.frames {
            if !f.contains(frame) {
                continue;
            }
            let local = f
                .tween
                .as_ref()
                .map(|t| t.at(f.progress_at(frame)))
                .unwrap_or_default();
            let transform = WickTransform {
                x: inherited.x + local.x,
                y: inherited.y + local.y,
                scale: inherited.scale * local.scale,
                rotation_deg: inherited.rotation_deg + local.rotation_deg,
                opacity: inherited.opacity * local.opacity,
            };
            for path in &f.paths {
                items.push(WickSceneItem {
                    clip: clip.name.clone(),
                    layer: layer.name.clone(),
                    path_id: path.id.clone(),
                    points: path.points.clone(),
                    closed: path.closed,
                    fill: path.fill.clone(),
                    transform,
                    depth,
                });
            }
            for child in &f.clips {
                let child_frame = match child.mode {
                    WickClipMode::Synced => frame - f.start,
                    WickClipMode::SingleFrame(n) => n,
                };
                collect_clip(child, child_frame, depth + 1, transform, items);
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WickState {
    Empty,
    CanvasSet,
    LayersAdded,
    Keyframed,
    Reviewed,
    ExportPlanned,
    Delivered,
    Cancelled,
}

#[derive(Debug, Clone)]
pub struct WickWorkflow {
    pub state: WickState,
    project: Option<WickProject>,
    /// Shared review gate (bar 8, max 3 rounds).
    pub gate: ReviewGate,
    plan: Option<WickExportPlan>,
}

impl Default for WickWorkflow {
    fn default() -> Self {
        Self::new()
    }
}

impl WickWorkflow {
    pub fn new() -> Self {
        Self {
            state: WickState::Empty,
            project: None,
            gate: ReviewGate::new(REVIEW_BAR, MAX_REVIEW_ROUNDS).expect("valid gate"),
            plan: None,
        }
    }

    pub fn review_rounds(&self) -> u8 {
        self.gate.rounds_used
    }

    fn require(&self, expected: WickState, action: &str) -> Result<()> {
        if self.state == expected {
            Ok(())
        } else {
            Err(DriverError::Input(format!(
                "{action} requires state {expected:?}, currently {:?}",
                self.state
            )))
        }
    }

    pub fn set_canvas(&mut self, project: WickProject) -> Result<()> {
        self.require(WickState::Empty, "set_canvas")?;
        project.validate()?;
        self.project = Some(project);
        self.state = WickState::CanvasSet;
        Ok(())
    }

    pub fn add_layers(&mut self) -> Result<()> {
        self.require(WickState::CanvasSet, "add_layers")?;
        let project = self.project.as_ref().expect("canvas set");
        if project.root.timeline.layers.is_empty()
            || project.root.timeline.layers.iter().all(|l| l.frames.is_empty())
        {
            return Err(DriverError::Input("project has no layers with frames".to_string()));
        }
        self.state = WickState::LayersAdded;
        Ok(())
    }

    pub fn keyframe(&mut self) -> Result<()> {
        self.require(WickState::LayersAdded, "keyframe")?;
        self.state = WickState::Keyframed;
        Ok(())
    }

    /// Review gate: bar 8/10, max 3 rounds; `Ok(false)` means revise
    /// and review again, the 3rd failed round is `Cancelled`.
    pub fn review(&mut self, score: u8) -> Result<bool> {
        self.require(WickState::Keyframed, "review")?;
        if score > 10 {
            return Err(DriverError::Input(
                "review score must be within 0..=10".to_string(),
            ));
        }
        let passed = match self
            .gate
            .record_round(vec![AxisScore::new("overall", score.max(1))?])
        {
            Ok(p) => p,
            // The shared gate refuses a round past the cap as
            // Unsupported; here that is a cancellation.
            Err(_) => {
                self.state = WickState::Cancelled;
                return Err(DriverError::Cancelled);
            }
        };
        if passed {
            self.state = WickState::Reviewed;
            return Ok(true);
        }
        if self.gate.rounds_used >= MAX_REVIEW_ROUNDS {
            self.state = WickState::Cancelled;
            return Err(DriverError::Cancelled);
        }
        Ok(false)
    }

    pub fn export_plan(&mut self, preset: Preset) -> Result<WickExportPlan> {
        self.require(WickState::Reviewed, "export_plan")?;
        let project = self.project.as_ref().expect("canvas set");
        let plan = WickExportPlan::new(
            preset,
            project.fps,
            project.duration_frames(),
            project.duration_ms(),
        )?;
        self.plan = Some(plan.clone());
        self.state = WickState::ExportPlanned;
        Ok(plan)
    }

    /// Delivery only from a caller-supplied measured duration
    /// (±150 ms); unmeasured or disagreeing is `NotMeasured`.
    pub fn deliver(&mut self, measured_ms: Option<u64>) -> Result<()> {
        self.require(WickState::ExportPlanned, "deliver")?;
        let plan = self.plan.as_ref().expect("plan set");
        plan.verify(measured_ms)?;
        self.state = WickState::Delivered;
        Ok(())
    }

    // ---- Honest refusals -------------------------------------------------
    pub fn render(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "rendering a Wick project is refused; only a Lane A scene plan exists".to_string(),
        ))
    }
    pub fn import_wick_file(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            ".wick/.wickobj import is refused (no reader)".to_string(),
        ))
    }
    pub fn export_wick_file(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            ".wick/.wickobj export is refused (no writer)".to_string(),
        ))
    }
    pub fn run_script(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "scripts are refused: no eval, no JavaScript engine, ever".to_string(),
        ))
    }
    pub fn draw(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "drawing tools are authoring-only; paths enter as caller-supplied data".to_string(),
        ))
    }
    pub fn export_html_player(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "HTML/ZIP standalone player export is refused".to_string(),
        ))
    }
    pub fn transcribe(&self) -> Result<()> {
        Err(DriverError::Unsupported("transcribe is refused (no weights)".to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::export::lookup_preset;

    fn path(id: &str) -> WickPath {
        WickPath {
            id: id.into(),
            points: vec![(0.0, 0.0), (10.0, 0.0), (10.0, 10.0)],
            closed: true,
            fill: Some("#ff0000".into()),
        }
    }

    fn project() -> WickProject {
        let mut frame = WickFrame::new(0, 11);
        frame.paths.push(path("box"));
        frame.tween = Some(WickTween {
            easing: WickEase::Out,
            from: WickTransform::default(),
            to: WickTransform { x: 100.0, ..WickTransform::default() },
        });
        WickProject {
            root: WickClip {
                name: "root".into(),
                mode: WickClipMode::Synced,
                timeline: WickTimeline {
                    layers: vec![WickLayer { name: "main".into(), frames: vec![frame] }],
                },
            },
            ..WickProject::default()
        }
    }

    #[test]
    fn defaults_are_720x480_12fps() {
        let p = WickProject::default();
        assert_eq!((p.width, p.height, p.fps), (720, 480, 12));
    }

    #[test]
    fn wick_frame_conversion_is_explicit() {
        assert_eq!(wick_frame_to_ms(1, 12).unwrap(), 0);
        assert_eq!(wick_frame_to_ms(13, 12).unwrap(), 1000);
        assert_eq!(wick_frame_to_ms(0, 12).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn frame_state_is_pure_and_tweened() {
        let p = project();
        let a = p.frame_state(0).unwrap();
        let b = p.frame_state(11).unwrap();
        assert_eq!(a.items.len(), 1);
        assert_eq!(a.items[0].transform.x, 0.0);
        assert_eq!(b.items[0].transform.x, 100.0);
        assert_eq!(p.frame_state(11).unwrap(), b);
        assert_eq!(b.ms, 916);
    }

    #[test]
    fn easings_are_exactly_four() {
        for (s, e) in [("none", WickEase::None), ("in", WickEase::In),
                       ("out", WickEase::Out), ("in-out", WickEase::InOut)] {
            assert_eq!(WickEase::parse(s).unwrap(), e);
        }
        assert_eq!(WickEase::parse("bounce").unwrap_err().mcp_kind(), "input");
        assert_eq!(WickEase::In.apply(0.5), 0.25);
        assert_eq!(WickEase::Out.apply(0.5), 0.75);
        assert_eq!(WickEase::InOut.apply(0.5), 0.5);
    }

    #[test]
    fn script_in_frame_is_refused_unsupported() {
        let mut p = project();
        p.root.timeline.layers[0].frames[0].script = Some("this.x += 1".into());
        assert_eq!(p.validate().unwrap_err().mcp_kind(), "unsupported");
    }

    #[test]
    fn overlapping_frames_refused() {
        let mut p = project();
        p.root.timeline.layers[0].frames.push(WickFrame::new(5, 20));
        assert_eq!(p.validate().unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn end_before_start_refused() {
        let mut p = project();
        p.root.timeline.layers[0].frames[0].end = 0;
        p.root.timeline.layers[0].frames[0].start = 3;
        assert_eq!(p.validate().unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn bad_fps_and_canvas_refused() {
        let mut p = project();
        p.fps = 0;
        assert_eq!(p.validate().unwrap_err().mcp_kind(), "input");
        p.fps = 12;
        p.width = 200_001;
        assert_eq!(p.validate().unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn nested_synced_and_single_frame_clips() {
        let mut child_frame = WickFrame::new(0, 3);
        child_frame.paths.push(path("inner"));
        let synced = WickClip {
            name: "synced".into(),
            mode: WickClipMode::Synced,
            timeline: WickTimeline {
                layers: vec![WickLayer { name: "c".into(), frames: vec![child_frame] }],
            },
        };
        let frozen = WickClip {
            name: "frozen".into(),
            mode: WickClipMode::SingleFrame(2),
            timeline: synced.timeline.clone(),
        };
        let mut p = project();
        p.root.timeline.layers[0].frames[0].clips = vec![synced, frozen];
        let s = p.frame_state(2).unwrap();
        assert_eq!(s.items.iter().filter(|i| i.path_id == "inner").count(), 2);
        let s = p.frame_state(10).unwrap();
        assert_eq!(s.items.iter().filter(|i| i.path_id == "inner").count(), 1);
    }

    #[test]
    fn self_containing_clip_is_cycle_input() {
        let mut p = project();
        let inner = WickClip {
            name: "root".into(),
            mode: WickClipMode::Synced,
            timeline: WickTimeline::default(),
        };
        p.root.timeline.layers[0].frames[0].clips.push(inner);
        assert_eq!(p.validate().unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn nesting_depth_capped_at_eight() {
        fn nest(depth: usize) -> WickClip {
            let mut frame = WickFrame::new(0, 0);
            if depth > 1 {
                frame.clips.push(nest(depth - 1));
            }
            WickClip {
                name: format!("clip{depth}"),
                mode: WickClipMode::Synced,
                timeline: WickTimeline {
                    layers: vec![WickLayer { name: "l".into(), frames: vec![frame] }],
                },
            }
        }
        let mut p = WickProject::default();
        p.root = nest(8);
        assert!(p.validate().is_ok());
        p.root = nest(9);
        assert_eq!(p.validate().unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn onion_ghosts_never_render() {
        let mut p = project();
        p.onion_skin_enabled = true;
        p.root.timeline.layers[0].frames[0].onion_skinned = true;
        assert_eq!(p.frame_state(0).unwrap().items.len(), 1);
    }

    #[test]
    fn workflow_happy_path_delivers() {
        let mut w = WickWorkflow::new();
        w.set_canvas(project()).unwrap();
        w.add_layers().unwrap();
        w.keyframe().unwrap();
        assert!(!w.review(6).unwrap());
        assert!(w.review(9).unwrap());
        assert_eq!(w.review_rounds(), 2);
        let plan = w.export_plan(lookup_preset("reels").unwrap()).unwrap();
        assert_eq!(plan.frames, 12);
        assert_eq!(plan.duration_ms, 1000);
        assert_eq!(plan.loudness_lufs, -14.0);
        w.deliver(Some(1000)).unwrap();
        assert_eq!(w.state, WickState::Delivered);
    }

    #[test]
    fn review_third_failure_cancels() {
        let mut w = WickWorkflow::new();
        w.set_canvas(project()).unwrap();
        w.add_layers().unwrap();
        w.keyframe().unwrap();
        assert!(!w.review(5).unwrap());
        assert!(!w.review(6).unwrap());
        assert_eq!(w.review(7).unwrap_err().mcp_kind(), "cancelled");
        assert_eq!(w.state, WickState::Cancelled);
    }

    #[test]
    fn unmeasured_delivery_refused() {
        let mut w = WickWorkflow::new();
        w.set_canvas(project()).unwrap();
        w.add_layers().unwrap();
        w.keyframe().unwrap();
        w.review(9).unwrap();
        w.export_plan(lookup_preset("shorts").unwrap()).unwrap();
        assert_eq!(w.deliver(None).unwrap_err().mcp_kind(), "not_measured");
        assert_eq!(w.deliver(Some(5000)).unwrap_err().mcp_kind(), "not_measured");
    }

    #[test]
    fn out_of_order_actions_refused() {
        let mut w = WickWorkflow::new();
        assert_eq!(w.review(9).unwrap_err().mcp_kind(), "input");
        assert_eq!(
            w.export_plan(lookup_preset("reels").unwrap()).unwrap_err().mcp_kind(),
            "input"
        );
    }

    #[test]
    fn refusals_are_unsupported() {
        let w = WickWorkflow::new();
        for r in [w.render(), w.import_wick_file(), w.export_wick_file(),
                  w.run_script(), w.draw(), w.export_html_player(), w.transcribe()] {
            assert_eq!(r.unwrap_err().mcp_kind(), "unsupported");
        }
    }
}
