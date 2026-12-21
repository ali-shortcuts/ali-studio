//! Canvas + project state machine:
//! Empty -> CanvasSet -> LayersAdded -> Keyframed -> Reviewed
//! (shared gate, bar 8/10, max 3 rounds, 3rd failure ->
//! `Cancelled`) -> ExportPlanned -> Delivered (measured duration
//! only, ±150 ms, else `NotMeasured`).

use std::collections::HashSet;

use super::export::{route_export, ExportKind, ExportPlan};
use super::layers::{any_tween, validate_layers, GlaxLayer};
use super::track::Point;
use crate::driver_common::DriverError;
use crate::rust_form::{AxisScore, Result, ReviewGate};
use crate::tools::export::Preset;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlaxCanvas {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub duration_ms: u64,
}

impl GlaxCanvas {
    pub fn validate(&self) -> Result<()> {
        if self.width == 0 || self.height == 0 {
            return Err(DriverError::Input("canvas width/height must be > 0".into()));
        }
        if !(1..=120).contains(&self.fps) {
            return Err(DriverError::Input("fps must be in 1..=120".into()));
        }
        if self.duration_ms == 0 {
            return Err(DriverError::Input("duration_ms must be > 0".into()));
        }
        // Frame-boundary rule: duration must land on a whole frame.
        if (self.duration_ms * self.fps as u64) % 1000 != 0 {
            return Err(DriverError::Input(
                "duration_ms must land on a frame boundary (ms * fps % 1000 == 0)".into(),
            ));
        }
        Ok(())
    }

    pub fn frame_count(&self) -> u32 {
        (self.duration_ms * self.fps as u64 / 1000) as u32
    }
}

/// One layer's state at one frame (flattened; groups/precomps expanded).
#[derive(Debug, Clone, PartialEq)]
pub struct LayerState {
    pub name: String,
    pub kind: &'static str,
    pub depth: usize,
    pub visible: bool,
    pub opacity: f64,
    pub position: Point,
    pub mask_target: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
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
pub struct GlaxProject {
    pub state: State,
    pub canvas: Option<GlaxCanvas>,
    pub layers: Vec<GlaxLayer>, // bottom -> top
    /// Shared review gate (bar 8/10, max 3 rounds).
    pub gate: ReviewGate,
    pub export_plan: Option<ExportPlan>,
}

impl Default for GlaxProject {
    fn default() -> Self {
        Self::new()
    }
}

impl GlaxProject {
    pub fn new() -> Self {
        Self {
            state: State::Empty,
            canvas: None,
            layers: Vec::new(),
            gate: ReviewGate::default(),
            export_plan: None,
        }
    }

    pub fn review_rounds(&self) -> u8 {
        self.gate.rounds_used
    }

    fn expect(&self, want: State, action: &str) -> Result<()> {
        if self.state != want {
            return Err(DriverError::Input(format!(
                "cannot {action} in state {:?}; expected {want:?}",
                self.state
            )));
        }
        Ok(())
    }

    pub fn set_canvas(&mut self, canvas: GlaxCanvas) -> Result<()> {
        self.expect(State::Empty, "set canvas")?;
        canvas.validate()?;
        self.canvas = Some(canvas);
        self.state = State::CanvasSet;
        Ok(())
    }

    pub fn add_layers(&mut self, layers: Vec<GlaxLayer>) -> Result<()> {
        self.expect(State::CanvasSet, "add layers")?;
        if layers.is_empty() {
            return Err(DriverError::Input("at least one layer is required".into()));
        }
        validate_layers(&layers, 0, &mut HashSet::new())?;
        self.layers = layers;
        self.state = State::LayersAdded;
        Ok(())
    }

    /// Mark keyframing done; requires at least one track with >= 2 keys
    /// somewhere in the tree (tweening must actually be exercised).
    pub fn mark_keyframed(&mut self) -> Result<()> {
        self.expect(State::LayersAdded, "mark keyframed")?;
        if !any_tween(&self.layers) {
            return Err(DriverError::Input(
                "no keyframe track with at least 2 keys; nothing tweens".into(),
            ));
        }
        self.state = State::Keyframed;
        Ok(())
    }

    /// One review round through the shared gate (bar 8/10, max 3
    /// rounds). Returns Ok(true) on pass, Ok(false) on a failing
    /// round with rounds left; the 3rd failure cancels the project
    /// (`DriverError::Cancelled`, a unit variant — no message).
    /// Scores are `AxisScore`s, so 0 is refused `Input` (1..=10).
    pub fn review(&mut self, score: u8) -> Result<bool> {
        self.expect(State::Keyframed, "review")?;
        let passed = self
            .gate
            .record_round(vec![AxisScore::new("overall", score)?])?;
        if passed {
            self.state = State::Reviewed;
            return Ok(true);
        }
        if self.gate.rounds_used >= self.gate.max_rounds {
            self.state = State::Cancelled;
            return Err(DriverError::Cancelled);
        }
        Ok(false)
    }

    /// Missing font file at render/export time is MissingTool, never a
    /// silent fallback (spec §2).
    pub fn check_fonts(&self) -> Result<()> {
        fn walk(layers: &[GlaxLayer]) -> Result<()> {
            for layer in layers {
                match layer {
                    GlaxLayer::Text(t) if t.font_file.is_none() => {
                        return Err(DriverError::MissingTool(format!(
                            "text layer '{}' font '{}' has no caller-supplied font file",
                            t.common.name, t.font_name
                        )));
                    }
                    GlaxLayer::Group(g) => walk(&g.children)?,
                    GlaxLayer::Precomp(p) => walk(&p.layers)?,
                    _ => {}
                }
            }
            Ok(())
        }
        walk(&self.layers)
    }

    /// Plan the export. `preset` is the delivery preset resolved by
    /// the caller through `tools::export::lookup_preset`; it is
    /// required for `video_mp4` (the engine render/export route)
    /// and refused for every other kind, whose size stays the
    /// authored canvas size.
    pub fn plan_export(&mut self, kind: ExportKind, preset: Option<Preset>) -> Result<ExportPlan> {
        self.expect(State::Reviewed, "plan export")?;
        self.check_fonts()?;
        let canvas = self.canvas.as_ref().unwrap();
        let preset = match (kind, preset) {
            (ExportKind::VideoMp4, Some(p)) => {
                if canvas.duration_ms as f64 > p.duration_cap_s * 1000.0 {
                    return Err(DriverError::Input(format!(
                        "duration {} ms exceeds the {} preset cap of {} s",
                        canvas.duration_ms, p.name, p.duration_cap_s
                    )));
                }
                Some(p)
            }
            (ExportKind::VideoMp4, None) => {
                return Err(DriverError::Input(
                    "video_mp4 export needs a delivery preset (reels | shorts | tiktok)".into(),
                ));
            }
            (_, Some(p)) => {
                return Err(DriverError::Input(format!(
                    "preset {} applies to video_mp4 only; {} keeps the authored canvas size",
                    p.name,
                    kind.name()
                )));
            }
            (_, None) => None,
        };
        let ffmpeg_command = match kind {
            ExportKind::Gif => Some(format!(
                "ffmpeg -framerate {} -i frame_%04d.png -vf scale={}:{} out.gif",
                canvas.fps, canvas.width, canvas.height
            )),
            ExportKind::WebP => Some(format!(
                "ffmpeg -framerate {} -i frame_%04d.png -c:v libwebp_anim out.webp",
                canvas.fps
            )),
            ExportKind::VideoMp4 => {
                let p = preset.unwrap();
                Some(format!(
                    "ffmpeg -framerate {} -i frame_%04d.png -vf scale={}:{} -c:v libx264 -pix_fmt yuv420p out.mp4",
                    canvas.fps, p.width, p.height
                ))
            }
            _ => None,
        };
        let plan = ExportPlan {
            kind,
            route: route_export(kind),
            width: canvas.width,
            height: canvas.height,
            fps: canvas.fps,
            frames: canvas.frame_count(),
            duration_ms: canvas.duration_ms,
            preset: preset.map(|p| p.name.to_string()),
            ffmpeg_command,
            timeline_clips: 1,
        };
        self.export_plan = Some(plan.clone());
        self.state = State::ExportPlanned;
        Ok(plan)
    }

    /// Delivery is a plan + receipt only, verified from a caller-supplied
    /// measured duration (±150 ms); unmeasured is NotMeasured, never faked.
    pub fn deliver(&mut self, measured_duration_ms: Option<u64>) -> Result<()> {
        self.expect(State::ExportPlanned, "deliver")?;
        let planned = self.export_plan.as_ref().unwrap().duration_ms;
        let measured = measured_duration_ms.ok_or_else(|| {
            DriverError::NotMeasured("delivery requires a caller-measured duration".into())
        })?;
        if measured.abs_diff(planned) > 150 {
            return Err(DriverError::Input(format!(
                "measured duration {measured} ms differs from planned {planned} ms by more than 150 ms"
            )));
        }
        self.state = State::Delivered;
        Ok(())
    }

    /// Pure function of frame (Lane A seek contract): flattened layer
    /// states, groups/precomps expanded, invisible subtrees still listed
    /// with `visible: false` so callers decide.
    pub fn frame_state(&self, frame: u32) -> Vec<LayerState> {
        fn walk(layers: &[GlaxLayer], frame: u32, depth: usize, out: &mut Vec<LayerState>) {
            for layer in layers {
                let c = layer.common();
                out.push(LayerState {
                    name: c.name.clone(),
                    kind: layer.kind_name(),
                    depth,
                    visible: c.visible,
                    opacity: c.opacity.value_at(frame, 1.0),
                    position: c.position_at(frame),
                    mask_target: c.mask_target.clone(),
                });
                match layer {
                    GlaxLayer::Group(g) => walk(&g.children, frame, depth + 1, out),
                    GlaxLayer::Precomp(p) => walk(&p.layers, frame, depth + 1, out),
                    _ => {}
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.layers, frame, 0, &mut out);
        out
    }

    // ------------------------------------------------------ honest refusals

    pub fn render(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "rendering a Glaxnimate project: no vector rasteriser in Ali Studio".into(),
        ))
    }
    pub fn load_native_json(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "loading the native Glaxnimate JSON format is refused (GPL reference only)".into(),
        ))
    }
    pub fn save_native_json(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "saving the native Glaxnimate JSON format is refused".into(),
        ))
    }
    pub fn import_aep(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            ".aep/.aepx import is refused (proprietary After Effects format)".into(),
        ))
    }
    pub fn decode_riv(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            ".riv decoding is refused; use the rive shape's input schedule".into(),
        ))
    }
    pub fn image_trace(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "image tracing (raster to vector) is refused".into(),
        ))
    }
    pub fn render_mask(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "masking render is refused; masks are layer relationships as data".into(),
        ))
    }
    pub fn run_python_script(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "Python scripting/plugins execution is refused".into(),
        ))
    }
    pub fn transcribe(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "transcribe: no weights; not a Glaxnimate capability".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::super::layers::{LayerCommon, ShapeKind, ShapeLayer, TextLayer};
    use super::super::track::{
        Color, Ease, Fill, Gradient, GradientStop, KeyTrack, Keyframe, MotionPath,
    };
    use super::*;

    fn track(keys: &[(u32, f64, Ease)]) -> KeyTrack<f64> {
        KeyTrack::new(
            keys.iter()
                .map(|&(frame, value, ease)| Keyframe { frame, value, ease })
                .collect(),
        )
        .unwrap()
    }

    fn demo_project() -> GlaxProject {
        let mut p = GlaxProject::new();
        p.set_canvas(GlaxCanvas {
            width: 640,
            height: 360,
            fps: 30,
            duration_ms: 2000,
        })
        .unwrap();
        let mut ball = LayerCommon::new("ball");
        ball.x = track(&[(0, 0.0, Ease::Linear), (60, 600.0, Ease::Linear)]);
        ball.opacity = track(&[(0, 0.0, Ease::Linear), (30, 1.0, Ease::Hold)]);
        let mut label = LayerCommon::new("label");
        label.motion_path = Some(MotionPath {
            p0: Point { x: 0.0, y: 300.0 },
            p1: Point { x: 200.0, y: 100.0 },
            p2: Point { x: 400.0, y: 100.0 },
            p3: Point { x: 600.0, y: 300.0 },
            progress: track(&[(0, 0.0, Ease::Linear), (60, 1.0, Ease::Linear)]),
        });
        p.add_layers(vec![
            GlaxLayer::Shape(ShapeLayer {
                common: ball,
                shape: ShapeKind::Ellipse { rx: 20.0, ry: 20.0 },
                fill: Fill::Gradient(Gradient {
                    stops: vec![
                        GradientStop {
                            offset: 0.0,
                            color: Color::rgb(255, 0, 0),
                        },
                        GradientStop {
                            offset: 1.0,
                            color: Color::rgb(0, 0, 255),
                        },
                    ],
                }),
                stroke: None,
            }),
            GlaxLayer::Text(TextLayer {
                common: label,
                text: "Ali Studio".into(),
                font_name: "DejaVu Sans".into(),
                font_file: Some("/caller/fonts/DejaVuSans.ttf".into()),
                size: 32.0,
            }),
        ])
        .unwrap();
        p
    }

    #[test]
    fn canvas_validation() {
        assert!(GlaxCanvas {
            width: 0,
            height: 360,
            fps: 30,
            duration_ms: 2000
        }
        .validate()
        .is_err());
        assert!(GlaxCanvas {
            width: 640,
            height: 360,
            fps: 121,
            duration_ms: 2000
        }
        .validate()
        .is_err());
        assert!(GlaxCanvas {
            width: 640,
            height: 360,
            fps: 30,
            duration_ms: 0
        }
        .validate()
        .is_err());
        // 2010 ms at 30 fps is off-frame.
        assert!(GlaxCanvas {
            width: 640,
            height: 360,
            fps: 30,
            duration_ms: 2010
        }
        .validate()
        .is_err());
        assert_eq!(
            GlaxCanvas {
                width: 640,
                height: 360,
                fps: 30,
                duration_ms: 2000
            }
            .frame_count(),
            60
        );
    }

    #[test]
    fn motion_path_endpoints_and_midpoint() {
        let p = demo_project();
        let s0 = p.frame_state(0);
        let s30 = p.frame_state(30);
        let s60 = p.frame_state(60);
        assert_eq!(s0[0].position.x, 0.0);
        assert_eq!(s30[0].position.x, 300.0);
        assert_eq!(s30[0].opacity, 1.0);
        assert_eq!(s60[1].position, Point { x: 600.0, y: 300.0 });
        assert!((s30[1].position.x - 300.0).abs() < 1e-9);
        assert!((s30[1].position.y - 150.0).abs() < 1e-9);
    }

    #[test]
    fn full_workflow_to_lottie_plan_and_delivery() {
        let mut p = demo_project();
        p.mark_keyframed().unwrap();
        assert!(!p.review(6).unwrap());
        assert!(p.review(9).unwrap());
        assert_eq!(p.review_rounds(), 2);
        let plan = p.plan_export(ExportKind::LottieJson, None).unwrap();
        assert!(plan.route.contains("lottie-author"));
        assert!(plan.route.contains("lottie-render"));
        assert_eq!(plan.frames, 60);
        assert_eq!(plan.timeline_clips, 1);
        assert_eq!(plan.preset, None);
        assert_eq!(p.deliver(None).unwrap_err().mcp_kind(), "not_measured");
        assert!(p.deliver(Some(2600)).is_err());
        p.deliver(Some(2050)).unwrap();
        assert_eq!(p.state, State::Delivered);
    }

    #[test]
    fn review_gate_cancels_after_three_failures() {
        let mut p = demo_project();
        p.mark_keyframed().unwrap();
        assert!(!p.review(5).unwrap());
        assert!(!p.review(7).unwrap());
        // Cancelled is a unit variant: kind only, no message preserved.
        assert_eq!(p.review(7).unwrap_err(), DriverError::Cancelled);
        assert_eq!(p.state, State::Cancelled);
    }

    #[test]
    fn missing_font_file_is_missing_tool() {
        let mut p = GlaxProject::new();
        p.set_canvas(GlaxCanvas {
            width: 640,
            height: 360,
            fps: 30,
            duration_ms: 1000,
        })
        .unwrap();
        let mut common = LayerCommon::new("t");
        common.x = track(&[(0, 0.0, Ease::Linear), (30, 10.0, Ease::Linear)]);
        p.add_layers(vec![GlaxLayer::Text(TextLayer {
            common,
            text: "hi".into(),
            font_name: "Nope".into(),
            font_file: None,
            size: 16.0,
        })])
        .unwrap();
        p.mark_keyframed().unwrap();
        p.review(10).unwrap();
        assert_eq!(
            p.plan_export(ExportKind::AnimatedSvg, None)
                .unwrap_err()
                .mcp_kind(),
            "missing_tool"
        );
    }

    #[test]
    fn refusals_are_unsupported() {
        let p = demo_project();
        for r in [
            p.render(),
            p.load_native_json(),
            p.save_native_json(),
            p.import_aep(),
            p.decode_riv(),
            p.image_trace(),
            p.render_mask(),
            p.run_python_script(),
            p.transcribe(),
        ] {
            assert_eq!(r.unwrap_err().mcp_kind(), "unsupported");
        }
    }

    #[test]
    fn state_machine_order_enforced() {
        let mut p = GlaxProject::new();
        assert!(p.mark_keyframed().is_err());
        assert!(p.review(9).is_err());
        assert!(p.plan_export(ExportKind::Gif, None).is_err());
        assert!(p.deliver(Some(0)).is_err());
    }
}
