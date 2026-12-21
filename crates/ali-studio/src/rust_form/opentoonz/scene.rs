//! The scene: one shot, plus its state machine, output plan, frame
//! checks, and honest refusals.
//!
//! State machine:
//! `Empty → LevelsLoaded → Timed → Animated → EffectsPlanned → Reviewed
//!  → RenderPlanned → Delivered` (a 3rd failed review round → `Cancelled`).
//!
//! Delivery is a plan + frame-check receipt only. No media is produced
//! by this shape: rendering, drawing, scanning, effect execution,
//! `.tnz`/level loading, video export, audio mixing, and transcription
//! are all refused `Unsupported`.

use super::fx::FxGraph;
use super::transform::{
    pegbar_world_transform, validate_pegbars, FrameTransform, Pegbar, TransformTrack,
};
use super::xsheet::{ColumnKind, Xsheet, XsheetColumn};
use super::{MAX_REVIEW_ROUNDS, REVIEW_BAR};
use crate::driver_common::DriverError;
use crate::rust_form::Result;
use crate::rust_form::{AxisScore, ReviewGate};

/// A camera: size, dpi-aware real scale (data only), keyframed
/// transform, background alpha (0 = transparent, needed for alpha export).
#[derive(Debug, Clone, PartialEq)]
pub struct SceneCamera {
    pub id: String,
    pub width_px: u32,
    pub height_px: u32,
    pub dpi: f32,
    pub transform: TransformTrack,
    pub background_alpha: u8,
}

impl SceneCamera {
    pub fn new(id: impl Into<String>, width_px: u32, height_px: u32) -> Self {
        Self {
            id: id.into(),
            width_px,
            height_px,
            dpi: 72.0,
            transform: TransformTrack::default(),
            background_alpha: 255,
        }
    }
}

/// Output format. MP4/WebM exist only when FFmpeg is configured in the
/// source workflow — recorded as a precondition, never assumed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OutputFormat {
    ImageSequence(String), // e.g. "png", "tif", "tga"
    Avi,
    Mov,
    Gif,
    Mp4Ffmpeg,
    WebmFfmpeg,
}

impl OutputFormat {
    pub fn needs_ffmpeg(&self) -> bool {
        matches!(self, OutputFormat::Mp4Ffmpeg | OutputFormat::WebmFfmpeg)
    }
}

/// Render → Output Settings, as validated data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutputPlan {
    pub camera: String,
    pub start_frame: u32,
    pub end_frame: u32,   // exclusive
    pub step: u32,        // >= 1; render every n-th frame
    pub shrink: u32,      // >= 1; resolution divisor for previews
    pub channel_bits: u8, // 8 | 16
    pub format: OutputFormat,
    /// Whether FFmpeg is configured. MP4/WebM without it is
    /// `MissingTool`, never silently downgraded to an image sequence.
    pub ffmpeg_configured: bool,
}

impl OutputPlan {
    pub fn validate(&self, frame_count: u32, camera_id: &str) -> Result<()> {
        if self.camera != camera_id {
            return Err(DriverError::Input(format!(
                "output plan names camera '{}', scene camera is '{}'",
                self.camera, camera_id
            )));
        }
        if self.start_frame >= self.end_frame || self.end_frame > frame_count {
            return Err(DriverError::Input(format!(
                "output frame range [{}, {}) is outside the scene [0, {})",
                self.start_frame, self.end_frame, frame_count
            )));
        }
        if self.step == 0 {
            return Err(DriverError::Input("output step must be >= 1".to_string()));
        }
        if self.shrink == 0 {
            return Err(DriverError::Input("output shrink must be >= 1".to_string()));
        }
        if self.channel_bits != 8 && self.channel_bits != 16 {
            return Err(DriverError::Input(format!(
                "channel_bits must be 8 or 16, got {}",
                self.channel_bits
            )));
        }
        if self.format.needs_ffmpeg() && !self.ffmpeg_configured {
            return Err(DriverError::MissingTool(
                "MP4/WebM output requires FFmpeg configured; refusing instead of \
                 silently downgrading to an image sequence"
                    .to_string(),
            ));
        }
        Ok(())
    }

    /// Frames the plan would render, honouring `step`.
    pub fn rendered_frames(&self) -> Vec<u32> {
        (self.start_frame..self.end_frame)
            .step_by(self.step as usize)
            .collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SceneStage {
    Empty,
    LevelsLoaded,
    Timed,
    Animated,
    EffectsPlanned,
    Reviewed,
    RenderPlanned,
    Delivered,
    Cancelled,
}

/// One layer's state at one frame — the Lane A stills-plan unit.
#[derive(Debug, Clone, PartialEq)]
pub struct LayerState {
    pub column: String,
    pub drawing: Option<String>,
    pub transform: FrameTransform,
    pub visible_render: bool,
}

/// Delivery receipt: plan facts only, no media.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeliveryReceipt {
    pub fps: u32,
    pub frame_count: u32,
    pub duration_ms: u64,
    pub columns: usize,
    pub drawings_referenced: usize,
    pub frames_to_render: usize,
}

/// One shot: fps, frame range, camera, Xsheet, pegbars, FX graph, output.
#[derive(Debug, Clone)]
pub struct OpenToonzScene {
    pub fps: u32,
    pub frame_count: u32,
    pub camera: SceneCamera,
    pub xsheet: Xsheet,
    pub pegbars: Vec<Pegbar>,
    pub fx_graph: Option<FxGraph>,
    pub output: Option<OutputPlan>,
    pub stage: SceneStage,
    /// Shared crate review gate (bar 8/10, max 3 rounds).
    pub review_gate: ReviewGate,
}

impl OpenToonzScene {
    pub fn new(fps: u32, frame_count: u32, camera: SceneCamera) -> Result<Self> {
        if fps == 0 {
            return Err(DriverError::Input("fps must be >= 1".to_string()));
        }
        if frame_count == 0 {
            return Err(DriverError::Input("frame_count must be >= 1".to_string()));
        }
        camera.transform.validate(frame_count)?;
        Ok(Self {
            fps,
            frame_count,
            camera,
            xsheet: Xsheet::default(),
            pegbars: Vec::new(),
            fx_graph: None,
            output: None,
            stage: SceneStage::Empty,
            review_gate: ReviewGate::new(REVIEW_BAR, MAX_REVIEW_ROUNDS)?,
        })
    }

    /// Time is frames: `ms = frame * 1000 / fps`, integer arithmetic.
    pub fn frame_ms(&self, frame: u32) -> u64 {
        frame as u64 * 1000 / self.fps as u64
    }

    pub fn duration_ms(&self) -> u64 {
        self.frame_ms(self.frame_count)
    }

    fn expect(&self, stage: SceneStage, action: &str) -> Result<()> {
        if self.stage == SceneStage::Cancelled {
            // `DriverError::Cancelled` is a unit variant: the
            // "scene is cancelled; cannot {action}" message is lost
            // by design (crate policy).
            let _ = action;
            return Err(DriverError::Cancelled);
        }
        if self.stage != stage {
            return Err(DriverError::Input(format!(
                "cannot {action} from stage {:?} (needs {:?})",
                self.stage, stage
            )));
        }
        Ok(())
    }

    /// Empty → LevelsLoaded: >= 1 column, no empty level columns,
    /// pegbar chains valid, every column's pegbar exists.
    pub fn load_levels(&mut self, columns: Vec<XsheetColumn>, pegbars: Vec<Pegbar>) -> Result<()> {
        self.expect(SceneStage::Empty, "load levels")?;
        if columns.is_empty() {
            return Err(DriverError::Input(
                "a scene needs at least one column".to_string(),
            ));
        }
        for column in &columns {
            if column.kind == ColumnKind::Level && column.level.is_none() {
                return Err(DriverError::Input(format!(
                    "column '{}' is a level column with no level",
                    column.name
                )));
            }
            if let Some(pegbar) = &column.pegbar {
                if !pegbars.iter().any(|p| &p.id == pegbar) {
                    return Err(DriverError::Input(format!(
                        "column '{}' parents to unknown pegbar '{}'",
                        column.name, pegbar
                    )));
                }
            }
        }
        validate_pegbars(&pegbars, self.frame_count)?;
        self.xsheet = Xsheet { columns };
        self.pegbars = pegbars;
        self.stage = SceneStage::LevelsLoaded;
        Ok(())
    }

    /// LevelsLoaded → Timed: every non-sound column has >= 1 cell, no
    /// overlaps, nothing past the scene end.
    pub fn time(&mut self) -> Result<()> {
        self.expect(SceneStage::LevelsLoaded, "time the xsheet")?;
        for column in &self.xsheet.columns {
            if column.kind != ColumnKind::Sound && column.cells.is_empty() {
                return Err(DriverError::Input(format!(
                    "column '{}' has no exposed cells",
                    column.name
                )));
            }
        }
        self.xsheet.validate(self.frame_count)?;
        self.stage = SceneStage::Timed;
        Ok(())
    }

    /// Timed → Animated: >= 1 transform track present (column, pegbar,
    /// or camera). A wholly static scene is refused here — say so
    /// honestly instead of pretending it is animated.
    pub fn animate(&mut self) -> Result<()> {
        self.expect(SceneStage::Timed, "animate")?;
        let animated = !self.camera.transform.keys.is_empty()
            || self.pegbars.iter().any(|p| !p.transform.keys.is_empty())
            || self
                .xsheet
                .columns
                .iter()
                .any(|c| c.transform.as_ref().is_some_and(|t| !t.keys.is_empty()));
        if !animated {
            return Err(DriverError::Input(
                "no transform track on any column, pegbar, or the camera; \
                 the scene is static, not animated"
                    .to_string(),
            ));
        }
        self.stage = SceneStage::Animated;
        Ok(())
    }

    /// Animated → EffectsPlanned: FX graph validated acyclic, every
    /// effect named, column sources naming real columns.
    pub fn plan_effects(&mut self, graph: FxGraph) -> Result<()> {
        self.expect(SceneStage::Animated, "plan effects")?;
        graph.validate()?;
        for node in &graph.nodes {
            if let super::fx::FxKind::ColumnSource(column) = &node.kind {
                if !self.xsheet.columns.iter().any(|c| &c.name == column) {
                    return Err(DriverError::Input(format!(
                        "FX column source '{}' names unknown column '{}'",
                        node.id, column
                    )));
                }
            }
        }
        self.fx_graph = Some(graph);
        self.stage = SceneStage::EffectsPlanned;
        Ok(())
    }

    /// EffectsPlanned → Reviewed, via the shared `ReviewGate`
    /// (bar 8/10, max 3 rounds; score 0 maps to axis score 1, the
    /// 3rd failed round cancels the scene with the unit
    /// `DriverError::Cancelled`).
    pub fn review(&mut self, score: u8) -> Result<()> {
        self.expect(SceneStage::EffectsPlanned, "review")?;
        if score > 10 {
            return Err(DriverError::Input(format!(
                "review score {score} is over 10"
            )));
        }
        let passed = self
            .review_gate
            .record_round(vec![AxisScore::new("scene", score.max(1))?])?;
        if passed {
            self.stage = SceneStage::Reviewed;
            return Ok(());
        }
        if self.review_gate.rounds_used >= self.review_gate.max_rounds {
            self.stage = SceneStage::Cancelled;
            return Err(DriverError::Cancelled);
        }
        Err(DriverError::Input(format!(
            "review score {score}/10 is under the {REVIEW_BAR}/10 bar (round {} of {MAX_REVIEW_ROUNDS})",
            self.review_gate.rounds_used
        )))
    }

    /// Review rounds recorded so far (shared gate).
    pub fn review_rounds(&self) -> u8 {
        self.review_gate.rounds_used
    }

    /// Reviewed → RenderPlanned: output plan validated.
    pub fn plan_render(&mut self, output: OutputPlan) -> Result<()> {
        self.expect(SceneStage::Reviewed, "plan the render")?;
        output.validate(self.frame_count, &self.camera.id)?;
        self.output = Some(output);
        self.stage = SceneStage::RenderPlanned;
        Ok(())
    }

    /// RenderPlanned → Delivered: plan + receipt only. Every drawing
    /// the Xsheet references must be caller-supplied; a missing one is
    /// `NotMeasured`, never rendered as blank without saying so.
    pub fn deliver(&mut self, supplied_drawings: &[String]) -> Result<DeliveryReceipt> {
        self.expect(SceneStage::RenderPlanned, "deliver")?;
        let referenced = self.xsheet.referenced_drawings();
        let missing: Vec<&String> = referenced
            .iter()
            .filter(|d| !supplied_drawings.contains(d))
            .collect();
        if !missing.is_empty() {
            return Err(DriverError::NotMeasured(format!(
                "drawings not supplied by the caller: {}; refusing to deliver \
                 blanks in their place",
                missing
                    .iter()
                    .map(|d| d.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )));
        }
        let output = self.output.as_ref().expect("RenderPlanned implies output");
        let receipt = DeliveryReceipt {
            fps: self.fps,
            frame_count: self.frame_count,
            duration_ms: self.duration_ms(),
            columns: self.xsheet.columns.len(),
            drawings_referenced: referenced.len(),
            frames_to_render: output.rendered_frames().len(),
        };
        self.stage = SceneStage::Delivered;
        Ok(receipt)
    }

    /// Frame check: every column's drawing + world transform at `frame`.
    /// Pure function of frame — the Lane A stills plan.
    pub fn frame_state(&self, frame: u32) -> Result<Vec<LayerState>> {
        if frame >= self.frame_count {
            return Err(DriverError::Input(format!(
                "frame {frame} is outside the scene [0, {})",
                self.frame_count
            )));
        }
        let mut states = Vec::new();
        for column in &self.xsheet.columns {
            let own = column
                .transform
                .as_ref()
                .map(|t| t.value_at(frame))
                .unwrap_or_else(FrameTransform::identity);
            let transform = match &column.pegbar {
                Some(pegbar) => own.under(&pegbar_world_transform(&self.pegbars, pegbar, frame)?),
                None => own,
            };
            states.push(LayerState {
                column: column.name.clone(),
                drawing: column.drawing_at(frame).map(str::to_string),
                transform,
                visible_render: column.visible_render,
            });
        }
        Ok(states)
    }

    // ---- Honest refusals -------------------------------------------------
    // No renderer, drawing tools, scanner path, effect execution, file
    // readers, or speech model exists for this shape in Ali Studio.

    pub fn render_scene(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "rendering an OpenToonz-shaped scene (rasterising levels, compositing \
             the FX DAG, camera moves) — no such renderer exists in Ali Studio"
                .to_string(),
        ))
    }

    pub fn draw(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "drawing tools / ink and paint — drawings enter only as caller-supplied frames"
                .to_string(),
        ))
    }

    pub fn cleanup(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "cleanup and centreline vectorisation of scanned drawings".to_string(),
        ))
    }

    pub fn scan_gts(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "GTS scanning (TWAIN scanner workflow, Windows only)".to_string(),
        ))
    }

    pub fn apply_effect(&self, name: &str) -> Result<()> {
        Err(DriverError::Unsupported(format!(
            "executing FX effect '{name}' — effects are named plan nodes only"
        )))
    }

    pub fn load_tnz(&self, _path: &str) -> Result<()> {
        Err(DriverError::Unsupported(
            "reading .tnz scene files — scenes enter only as caller-supplied plans".to_string(),
        ))
    }

    pub fn load_level(&self, _path: &str) -> Result<()> {
        Err(DriverError::Unsupported(
            "reading .pli/.tlv level files — drawings enter only as caller-supplied frames"
                .to_string(),
        ))
    }

    pub fn export_video(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "producing MP4/WebM from the scene itself — Ali Studio render/export \
             work on caller-supplied media, not on this scene"
                .to_string(),
        ))
    }

    pub fn mix_audio(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "mixing sound columns — a sound column is data (file + offset) only".to_string(),
        ))
    }

    pub fn transcribe(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "transcribe — no speech model weights in this environment".to_string(),
        ))
    }
}

/// Back-compat aliases (pre-merge `Ot*` names).
pub type OtScene = OpenToonzScene;
pub type OtCamera = SceneCamera;
pub type OtOutputPlan = OutputPlan;

#[cfg(test)]
mod tests {
    use super::super::fx::FxGraph;
    use super::super::transform::{TransformKeyframe, TransformTrack};
    use super::super::xsheet::{DrawingLevel, LevelKind, XsheetCell};
    use super::*;

    fn scene() -> OpenToonzScene {
        OpenToonzScene::new(24, 48, SceneCamera::new("cam1", 1920, 1080)).unwrap()
    }

    fn columns() -> Vec<XsheetColumn> {
        vec![
            XsheetColumn::level(
                "BG",
                DrawingLevel::new(LevelKind::Raster, vec!["BG-001".into()]),
                vec![XsheetCell::new("BG-001", 0, 48)],
            ),
            XsheetColumn::level(
                "A",
                DrawingLevel::new(LevelKind::ToonzRaster, vec!["A-001".into(), "A-002".into()]),
                vec![
                    XsheetCell::new("A-001", 0, 24),
                    XsheetCell::new("A-002", 24, 24),
                ],
            )
            .parented_to("pegA"),
        ]
    }

    fn pegbars() -> Vec<Pegbar> {
        vec![Pegbar::new(
            "pegA",
            TransformTrack::new(vec![
                TransformKeyframe::new(0, -100.0, 0.0),
                TransformKeyframe::new(47, 100.0, 0.0),
            ])
            .unwrap(),
        )]
    }

    fn output() -> OutputPlan {
        OutputPlan {
            camera: "cam1".into(),
            start_frame: 0,
            end_frame: 48,
            step: 1,
            shrink: 1,
            channel_bits: 8,
            format: OutputFormat::ImageSequence("png".into()),
            ffmpeg_configured: false,
        }
    }

    fn reviewed_scene() -> OpenToonzScene {
        let mut s = scene();
        s.load_levels(columns(), pegbars()).unwrap();
        s.time().unwrap();
        s.animate().unwrap();
        s.plan_effects(FxGraph::passthrough(&["BG".into(), "A".into()]))
            .unwrap();
        s.review(9).unwrap();
        s
    }

    #[test]
    fn frame_ms_is_integer_arithmetic() {
        let s = scene();
        assert_eq!(s.frame_ms(0), 0);
        assert_eq!(s.frame_ms(24), 1000);
        assert_eq!(s.frame_ms(1), 41); // 1000/24, no float drift
        assert_eq!(s.duration_ms(), 2000);
    }

    #[test]
    fn happy_path_to_delivered_receipt() {
        let mut s = reviewed_scene();
        s.plan_render(output()).unwrap();
        let supplied: Vec<String> = vec!["BG-001".into(), "A-001".into(), "A-002".into()];
        let receipt = s.deliver(&supplied).unwrap();
        assert_eq!(s.stage, SceneStage::Delivered);
        assert_eq!(receipt.duration_ms, 2000);
        assert_eq!(receipt.columns, 2);
        assert_eq!(receipt.drawings_referenced, 3);
        assert_eq!(receipt.frames_to_render, 48);
    }

    #[test]
    fn frame_state_is_pure_and_pegbar_moves_column() {
        let mut s = scene();
        s.load_levels(columns(), pegbars()).unwrap();
        let at0 = s.frame_state(0).unwrap();
        let at47 = s.frame_state(47).unwrap();
        assert_eq!(at0[1].drawing.as_deref(), Some("A-001"));
        assert_eq!(at47[1].drawing.as_deref(), Some("A-002"));
        assert_eq!(at0[1].transform.x, -100.0);
        assert_eq!(at47[1].transform.x, 100.0);
        assert_eq!(s.frame_state(0).unwrap(), at0); // seekable, deterministic
        assert!(s.frame_state(48).is_err());
    }

    #[test]
    fn stage_order_enforced() {
        let mut s = scene();
        assert!(s.time().is_err());
        assert!(s.review(9).is_err());
        s.load_levels(columns(), pegbars()).unwrap();
        assert!(s.animate().is_err()); // must time first
    }

    #[test]
    fn static_scene_refused_at_animate() {
        let mut s = scene();
        let cols = vec![XsheetColumn::level(
            "BG",
            DrawingLevel::new(LevelKind::Raster, vec!["BG-001".into()]),
            vec![XsheetCell::new("BG-001", 0, 48)],
        )];
        s.load_levels(cols, vec![]).unwrap();
        s.time().unwrap();
        let err = s.animate().unwrap_err();
        assert!(format!("{err:?}").contains("static"));
    }

    #[test]
    fn review_gate_bar_and_cancellation() {
        let mut s = scene();
        s.load_levels(columns(), pegbars()).unwrap();
        s.time().unwrap();
        s.animate().unwrap();
        s.plan_effects(FxGraph::passthrough(&["BG".into(), "A".into()]))
            .unwrap();
        assert!(s.review(7).is_err());
        assert!(s.review(7).is_err());
        let err = s.review(7).unwrap_err();
        assert_eq!(err.mcp_kind(), "cancelled");
        assert_eq!(s.stage, SceneStage::Cancelled);
        assert!(s.plan_render(output()).is_err());
    }

    #[test]
    fn mp4_without_ffmpeg_is_missing_tool() {
        let mut s = reviewed_scene();
        let mut out = output();
        out.format = OutputFormat::Mp4Ffmpeg;
        let err = s.plan_render(out.clone()).unwrap_err();
        assert_eq!(err.mcp_kind(), "missing_tool");
        out.ffmpeg_configured = true;
        s.plan_render(out).unwrap();
    }

    #[test]
    fn output_plan_validation() {
        let mut out = output();
        out.step = 0;
        assert!(out.validate(48, "cam1").is_err());
        let mut out = output();
        out.channel_bits = 12;
        assert!(out.validate(48, "cam1").is_err());
        let mut out = output();
        out.end_frame = 49;
        assert!(out.validate(48, "cam1").is_err());
        let mut out = output();
        out.step = 2;
        assert_eq!(out.rendered_frames().len(), 24);
    }

    #[test]
    fn deliver_with_missing_drawings_is_not_measured() {
        let mut s = reviewed_scene();
        s.plan_render(output()).unwrap();
        let err = s.deliver(&["BG-001".into()]).unwrap_err();
        assert_eq!(err.mcp_kind(), "not_measured");
        assert!(format!("{err:?}").contains("A-001"));
        assert_eq!(s.stage, SceneStage::RenderPlanned); // not delivered
    }

    #[test]
    fn refusals_are_unsupported() {
        let s = scene();
        for err in [
            s.render_scene().unwrap_err(),
            s.draw().unwrap_err(),
            s.cleanup().unwrap_err(),
            s.scan_gts().unwrap_err(),
            s.apply_effect("blur").unwrap_err(),
            s.load_tnz("scene.tnz").unwrap_err(),
            s.load_level("a.pli").unwrap_err(),
            s.export_video().unwrap_err(),
            s.mix_audio().unwrap_err(),
            s.transcribe().unwrap_err(),
        ] {
            assert_eq!(err.mcp_kind(), "unsupported");
        }
    }
}
