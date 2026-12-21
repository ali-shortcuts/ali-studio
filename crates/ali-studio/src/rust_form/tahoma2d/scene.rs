//! Tahoma2D scene wrapper — delta only, over the shared OpenToonz
//! xsheet core.
//!
//! DEDUP: the exposure table, levels, pegbars, keyframed transforms,
//! and FX DAG are NOT redefined here. This scene holds the shared
//! core types from `crate::rust_form::opentoonz` (`Xsheet`,
//! `XsheetColumn`, `Pegbar`, `FxGraph`, ...) and validates/evaluates
//! them through the core (`Xsheet::validate`, `validate_pegbars`,
//! `pegbar_world_transform`, `FxGraph::validate`). What is Tahoma2D's
//! own: the scene identity (name/fps/frame count/canvas), the stage
//! machine, and the delta attachments — stop-motion plan, lipsync
//! plan, MyPaint brush data.
//!
//! Stage machine: `Empty → LevelsLoaded → Timed → Animated →
//! EffectsPlanned → Reviewed → RenderPlanned → Delivered` (a 3rd
//! failed review round → `Cancelled`, unit `DriverError::Cancelled`).
//! Delivery is a plan + receipt only; no media is produced.

use super::brush::BrushStroke;
use super::lipsync::LipsyncPlan;
use super::stop_motion::StopMotionPlan;
use super::{MAX_REVIEW_ROUNDS, REVIEW_BAR};
use crate::driver_common::DriverError;
use crate::rust_form::opentoonz::{
    pegbar_world_transform, validate_pegbars, ColumnKind, FrameTransform, FxGraph, FxKind, Pegbar,
    Xsheet, XsheetColumn,
};
use crate::rust_form::{AxisScore, Result, ReviewGate};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tahoma2dStage {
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

/// One layer's state at one frame (shared-core evaluation).
#[derive(Debug, Clone, PartialEq)]
pub struct Tahoma2dLayerState {
    pub column: String,
    pub drawing: Option<String>,
    pub transform: FrameTransform,
    pub visible_render: bool,
}

/// Delivery receipt: plan facts only, no media.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tahoma2dDeliveryReceipt {
    pub scene_name: String,
    pub fps: u32,
    pub frame_count: u32,
    pub duration_ms: u64,
    pub columns: usize,
    pub drawings_referenced: usize,
    pub stop_motion_frames: u32,
    pub lipsync_cues: usize,
    pub brush_strokes: usize,
    pub output_format: String,
    /// Caller-supplied assets the plan uses (drawings + stills).
    pub assets_used: Vec<String>,
}

/// One Tahoma2D shot: shared xsheet core + Tahoma2D delta plans.
#[derive(Debug, Clone)]
pub struct Tahoma2dScene {
    pub name: String,
    pub fps: u32,
    pub frame_count: u32,
    pub canvas_width: u32,
    pub canvas_height: u32,
    /// Shared core: frame-exact exposure table (OpenToonz module).
    pub xsheet: Xsheet,
    /// Shared core: motion parents (OpenToonz module).
    pub pegbars: Vec<Pegbar>,
    /// Shared core: FX node DAG plan (OpenToonz module).
    pub fx_graph: Option<FxGraph>,
    /// Delta: stop-motion capture plan (capture itself refused).
    pub stop_motion: Option<StopMotionPlan>,
    /// Delta: lipsync-script plan (generation refused).
    pub lipsync: Option<LipsyncPlan>,
    /// Delta: MyPaint brush strokes as data (engine refused).
    pub brush_strokes: Vec<BrushStroke>,
    pub stage: Tahoma2dStage,
    /// Shared crate review gate (bar 8/10, max 3 rounds).
    pub review_gate: ReviewGate,
    output_format: Option<String>,
}

impl Tahoma2dScene {
    pub fn new(
        name: impl Into<String>,
        fps: u32,
        frame_count: u32,
        canvas_width: u32,
        canvas_height: u32,
    ) -> Result<Self> {
        let name = name.into();
        if name.trim().is_empty() {
            return Err(DriverError::Input("scene name must not be empty".into()));
        }
        if !(1..=120).contains(&fps) {
            return Err(DriverError::Input(format!("fps {fps} outside 1..=120")));
        }
        if frame_count == 0 {
            return Err(DriverError::Input("frame_count must be >= 1".into()));
        }
        if canvas_width == 0 || canvas_height == 0 {
            return Err(DriverError::Input(
                "canvas width/height must be >= 1".into(),
            ));
        }
        Ok(Self {
            name,
            fps,
            frame_count,
            canvas_width,
            canvas_height,
            xsheet: Xsheet::default(),
            pegbars: Vec::new(),
            fx_graph: None,
            stop_motion: None,
            lipsync: None,
            brush_strokes: Vec::new(),
            stage: Tahoma2dStage::Empty,
            review_gate: ReviewGate::new(REVIEW_BAR, MAX_REVIEW_ROUNDS)?,
            output_format: None,
        })
    }

    /// Time is frames: `ms = frame * 1000 / fps`, integer arithmetic.
    pub fn frame_ms(&self, frame: u32) -> u64 {
        u64::from(frame) * 1000 / u64::from(self.fps)
    }

    pub fn duration_ms(&self) -> u64 {
        self.frame_ms(self.frame_count)
    }

    fn expect(&self, stage: Tahoma2dStage, action: &str) -> Result<()> {
        if self.stage == Tahoma2dStage::Cancelled {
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

    // ---- Delta attachments (validated against the scene range) ----

    pub fn attach_stop_motion(&mut self, plan: StopMotionPlan) -> Result<()> {
        plan.validate()?;
        if plan.frames > self.frame_count {
            return Err(DriverError::Input(format!(
                "stop-motion plan {} frames exceeds scene {} frames",
                plan.frames, self.frame_count
            )));
        }
        self.stop_motion = Some(plan);
        Ok(())
    }

    pub fn attach_lipsync(&mut self, plan: LipsyncPlan) -> Result<()> {
        plan.validate(self.frame_count)?;
        self.lipsync = Some(plan);
        Ok(())
    }

    pub fn add_brush_stroke(&mut self, stroke: BrushStroke) -> Result<()> {
        stroke.validate()?;
        self.brush_strokes.push(stroke);
        Ok(())
    }

    // ---- Shared-core steps ----

    /// Empty → LevelsLoaded. Columns/pegbars are shared-core types;
    /// a stop-motion-only scene may have no columns.
    pub fn load_levels(&mut self, columns: Vec<XsheetColumn>, pegbars: Vec<Pegbar>) -> Result<()> {
        self.expect(Tahoma2dStage::Empty, "load levels")?;
        if columns.is_empty() && self.stop_motion.is_none() {
            return Err(DriverError::Input(
                "no xsheet columns and no stop-motion plan".into(),
            ));
        }
        for (i, column) in columns.iter().enumerate() {
            if column.name.trim().is_empty() {
                return Err(DriverError::Input("column name must not be empty".into()));
            }
            if columns[..i].iter().any(|c| c.name == column.name) {
                return Err(DriverError::Input(format!(
                    "duplicate column name '{}'",
                    column.name
                )));
            }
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
        self.stage = Tahoma2dStage::LevelsLoaded;
        Ok(())
    }

    /// LevelsLoaded → Timed: shared-core exposure validation.
    pub fn time(&mut self) -> Result<()> {
        self.expect(Tahoma2dStage::LevelsLoaded, "time the xsheet")?;
        for column in &self.xsheet.columns {
            if column.kind != ColumnKind::Sound && column.cells.is_empty() {
                return Err(DriverError::Input(format!(
                    "column '{}' has no exposed cells",
                    column.name
                )));
            }
        }
        self.xsheet.validate(self.frame_count)?;
        self.stage = Tahoma2dStage::Timed;
        Ok(())
    }

    /// Timed → Animated: a transform track, a stop-motion plan, or
    /// lipsync cues must exist — a wholly static scene is refused.
    pub fn animate(&mut self) -> Result<()> {
        self.expect(Tahoma2dStage::Timed, "animate")?;
        let animated = self.pegbars.iter().any(|p| !p.transform.keys.is_empty())
            || self
                .xsheet
                .columns
                .iter()
                .any(|c| c.transform.as_ref().is_some_and(|t| !t.keys.is_empty()))
            || self.stop_motion.is_some()
            || self.lipsync.as_ref().is_some_and(|l| !l.cues.is_empty());
        if !animated {
            return Err(DriverError::Input(
                "no transform track, stop-motion plan, or lipsync cues; \
                 the scene is static, not animated"
                    .into(),
            ));
        }
        self.stage = Tahoma2dStage::Animated;
        Ok(())
    }

    /// Animated → EffectsPlanned: shared-core FX DAG validation.
    pub fn plan_effects(&mut self, graph: FxGraph) -> Result<()> {
        self.expect(Tahoma2dStage::Animated, "plan effects")?;
        graph.validate()?;
        for node in &graph.nodes {
            if let FxKind::ColumnSource(column) = &node.kind {
                if !self.xsheet.columns.iter().any(|c| &c.name == column) {
                    return Err(DriverError::Input(format!(
                        "FX column source '{}' names unknown column '{}'",
                        node.id, column
                    )));
                }
            }
        }
        self.fx_graph = Some(graph);
        self.stage = Tahoma2dStage::EffectsPlanned;
        Ok(())
    }

    /// EffectsPlanned → Reviewed, via the shared `ReviewGate`
    /// (bar 8/10, max 3 rounds; score 0 maps to axis score 1, the
    /// 3rd failed round cancels with unit `DriverError::Cancelled`).
    pub fn review(&mut self, score: u8) -> Result<()> {
        self.expect(Tahoma2dStage::EffectsPlanned, "review")?;
        if score > 10 {
            return Err(DriverError::Input(format!(
                "review score {score} is over 10"
            )));
        }
        let passed = self
            .review_gate
            .record_round(vec![AxisScore::new("scene", score.max(1))?])?;
        if passed {
            self.stage = Tahoma2dStage::Reviewed;
            return Ok(());
        }
        if self.review_gate.rounds_used >= self.review_gate.max_rounds {
            self.stage = Tahoma2dStage::Cancelled;
            return Err(DriverError::Cancelled);
        }
        Err(DriverError::Input(format!(
            "review score {score}/10 is under the {REVIEW_BAR}/10 bar (round {} of {MAX_REVIEW_ROUNDS})",
            self.review_gate.rounds_used
        )))
    }

    pub fn review_rounds(&self) -> u8 {
        self.review_gate.rounds_used
    }

    /// Reviewed → RenderPlanned: output format as plan data only
    /// (image sequence or a named container; writers are refused).
    pub fn plan_render(&mut self, output_format: &str) -> Result<()> {
        self.expect(Tahoma2dStage::Reviewed, "plan the render")?;
        let format = output_format.trim().to_ascii_lowercase();
        match format.as_str() {
            "png" | "tif" | "tiff" | "tga" | "mov" | "avi" | "gif" | "mp4" | "webm" => {}
            other => {
                return Err(DriverError::Input(format!(
                "unknown output format {other:?} (png | tif | tga | mov | avi | gif | mp4 | webm)"
            )))
            }
        }
        self.output_format = Some(format);
        self.stage = Tahoma2dStage::RenderPlanned;
        Ok(())
    }

    /// RenderPlanned → Delivered: plan + receipt only. Every drawing
    /// the shared xsheet references and every planned stop-motion
    /// still must be caller-supplied; missing assets are
    /// `NotMeasured`, never silently substituted.
    pub fn deliver(&mut self, supplied_drawings: &[String]) -> Result<Tahoma2dDeliveryReceipt> {
        self.expect(Tahoma2dStage::RenderPlanned, "deliver")?;
        if let Some(sm) = &self.stop_motion {
            sm.check_complete()?;
        }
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
        let mut assets_used = referenced.clone();
        if let Some(sm) = &self.stop_motion {
            assets_used.extend(sm.stills.iter().cloned());
        }
        let receipt = Tahoma2dDeliveryReceipt {
            scene_name: self.name.clone(),
            fps: self.fps,
            frame_count: self.frame_count,
            duration_ms: self.duration_ms(),
            columns: self.xsheet.columns.len(),
            drawings_referenced: referenced.len(),
            stop_motion_frames: self.stop_motion.as_ref().map_or(0, |s| s.frames),
            lipsync_cues: self.lipsync.as_ref().map_or(0, |l| l.cues.len()),
            brush_strokes: self.brush_strokes.len(),
            output_format: self
                .output_format
                .clone()
                .expect("RenderPlanned implies output format"),
            assets_used,
        };
        self.stage = Tahoma2dStage::Delivered;
        Ok(receipt)
    }

    /// Frame check: every column's drawing + world transform at
    /// `frame`, evaluated by the shared core. Pure function of frame.
    pub fn frame_state(&self, frame: u32) -> Result<Vec<Tahoma2dLayerState>> {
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
            states.push(Tahoma2dLayerState {
                column: column.name.clone(),
                drawing: column.drawing_at(frame).map(str::to_string),
                transform,
                visible_render: column.visible_render,
            });
        }
        Ok(states)
    }

    // ---- Honest refusals (Unsupported, kind named) ----

    pub fn render_scene(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "rendering a Tahoma2D scene refused: no compositor/renderer for it in Ali Studio; plan only".into(),
        ))
    }
    pub fn load_tnz(&self, _path: &str) -> Result<()> {
        Err(DriverError::Unsupported(
            "loading .tnz refused: no reader; caller-opaque format".into(),
        ))
    }
    pub fn load_level(&self, _path: &str) -> Result<()> {
        Err(DriverError::Unsupported(
            "loading .pli/.tlv levels refused: no reader; caller-opaque formats".into(),
        ))
    }
    pub fn draw(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "drawing/painting/cleanup/vectorisation refused: no drawing engine".into(),
        ))
    }
    pub fn execute_fx(&self, name: &str) -> Result<()> {
        Err(DriverError::Unsupported(format!(
            "executing FX node '{name}' refused: FX are named plans with parameters as data only"
        )))
    }
    pub fn export_writers(&self, kind: &str) -> Result<()> {
        Err(DriverError::Unsupported(format!(
            "{kind} writer refused: OCA/TVPaint JSON/xsheet-PDF/video export are plan only"
        )))
    }
    pub fn transcribe(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "transcribe refused: no speech model weights".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::super::brush::BrushPoint;
    use super::super::lipsync::{LipsyncCue, ScriptEncoding};
    use super::*;
    use crate::rust_form::opentoonz::{
        DrawingLevel, LevelKind, TransformKeyframe, TransformTrack, XsheetCell,
    };

    fn scene() -> Tahoma2dScene {
        let mut s = Tahoma2dScene::new("shot-1", 24, 48, 1920, 1080).unwrap();
        s.attach_stop_motion(
            StopMotionPlan::new(
                "caller camera",
                500,
                48,
                true,
                (0..48).map(|i| format!("still-{i:03}.png")).collect(),
            )
            .unwrap(),
        )
        .unwrap();
        s.attach_lipsync(
            LipsyncPlan::new(
                "voice.wav",
                "lipsync.txt",
                ScriptEncoding::Utf8,
                vec![LipsyncCue {
                    frame: 0,
                    mouth_shape: "rest".into(),
                }],
                48,
            )
            .unwrap(),
        )
        .unwrap();
        s.add_brush_stroke(
            BrushStroke::new(
                "caller brush",
                vec![
                    BrushPoint {
                        x: 0.0,
                        y: 0.0,
                        pressure: 0.5,
                        tilt_deg: 0.0,
                    },
                    BrushPoint {
                        x: 1.0,
                        y: 1.0,
                        pressure: 0.5,
                        tilt_deg: 0.0,
                    },
                ],
                0.0,
            )
            .unwrap(),
        )
        .unwrap();
        s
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

    fn to_effects(s: &mut Tahoma2dScene) {
        s.load_levels(columns(), pegbars()).unwrap();
        s.time().unwrap();
        s.animate().unwrap();
        s.plan_effects(FxGraph::passthrough(&["BG".into(), "A".into()]))
            .unwrap();
    }

    #[test]
    fn full_flow_delivers_receipt_over_shared_core() {
        let mut s = scene();
        to_effects(&mut s);
        // Shared-core frame check: pegbar moves column A.
        assert_eq!(s.frame_state(0).unwrap()[1].transform.x, -100.0);
        assert_eq!(
            s.frame_state(47).unwrap()[1].drawing.as_deref(),
            Some("A-002")
        );
        assert_eq!(s.review(6).unwrap_err().mcp_kind(), "input");
        s.review(9).unwrap();
        s.plan_render("png").unwrap();
        let supplied: Vec<String> = vec!["BG-001".into(), "A-001".into(), "A-002".into()];
        let r = s.deliver(&supplied).unwrap();
        assert_eq!(s.stage, Tahoma2dStage::Delivered);
        assert_eq!(r.duration_ms, 2000);
        assert_eq!((r.columns, r.drawings_referenced), (2, 3));
        assert_eq!(r.stop_motion_frames, 48);
        assert_eq!(r.lipsync_cues, 1);
        assert_eq!(r.brush_strokes, 1);
        assert_eq!(r.assets_used.len(), 51); // 3 drawings + 48 stills
    }

    #[test]
    fn review_third_failure_cancels_unit() {
        let mut s = scene();
        to_effects(&mut s);
        assert!(s.review(5).is_err());
        assert!(s.review(5).is_err());
        assert_eq!(s.review(5).unwrap_err().mcp_kind(), "cancelled");
        assert_eq!(s.stage, Tahoma2dStage::Cancelled);
        assert_eq!(s.plan_render("png").unwrap_err().mcp_kind(), "cancelled");
    }

    #[test]
    fn out_of_order_and_missing_assets_refused() {
        let mut s = scene();
        assert_eq!(s.time().unwrap_err().mcp_kind(), "input");
        to_effects(&mut s);
        s.review(10).unwrap();
        s.plan_render("png").unwrap();
        assert_eq!(s.deliver(&[]).unwrap_err().mcp_kind(), "not_measured");
        assert_eq!(s.stage, Tahoma2dStage::RenderPlanned);
    }

    #[test]
    fn delta_bounds_validated_against_scene() {
        let mut s = scene();
        let too_long = StopMotionPlan::new("cam", 500, 49, false, vec![]).unwrap();
        assert!(s.attach_stop_motion(too_long).is_err());
        assert!(Tahoma2dScene::new("s", 0, 48, 1920, 1080).is_err());
        assert!(Tahoma2dScene::new("s", 121, 48, 1920, 1080).is_err());
        assert!(Tahoma2dScene::new("s", 24, 48, 0, 1080).is_err());
    }

    #[test]
    fn incomplete_stills_block_delivery_not_measured() {
        let mut s = Tahoma2dScene::new("sm", 24, 48, 1920, 1080).unwrap();
        s.attach_stop_motion(
            StopMotionPlan::new("cam", 500, 48, true, vec!["still-000.png".into()]).unwrap(),
        )
        .unwrap();
        // Stop-motion-only scene: no columns needed.
        s.load_levels(vec![], vec![]).unwrap();
        s.time().unwrap();
        s.animate().unwrap();
        s.plan_effects(FxGraph::passthrough(&[])).unwrap();
        s.review(9).unwrap();
        s.plan_render("png").unwrap();
        assert_eq!(s.deliver(&[]).unwrap_err().mcp_kind(), "not_measured");
    }

    #[test]
    fn refusals_are_unsupported() {
        let s = scene();
        for r in [
            s.render_scene(),
            s.load_tnz("a.tnz"),
            s.load_level("a.pli"),
            s.draw(),
            s.execute_fx("blur"),
            s.export_writers("oca"),
            s.transcribe(),
        ] {
            assert_eq!(r.unwrap_err().mcp_kind(), "unsupported");
        }
    }
}
