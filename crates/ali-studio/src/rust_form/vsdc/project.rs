//! Project state machine: Empty -> MediaImported -> ObjectsPlaced ->
//! Styled -> Reviewed -> ExportPlanned -> Delivered (+ Cancelled).
//!
//! Rust-form workflow shape, NOT a port of VSDC (proprietary,
//! Flash-Integro LLC EULA): original re-expression of the publicly
//! described workflow shape only; no VSDC code, preset, template,
//! effect, or documentation text was copied or reused.
//!
//! DEDUP at merge (merge checklist item 1):
//! - the work dir's local `VsdcError` / `VsdcErrorKind` are dropped;
//!   the crate's single `driver_common::DriverError` and
//!   `rust_form::Result` are used. `DriverError::Cancelled` is a unit
//!   variant, so the cancelled message is not preserved (opencut
//!   precedent); the kind `cancelled` is unchanged.
//! - the work dir's local review counter is dropped; the review gate
//!   is the crate's shared `rust_form::ReviewGate` (bar 8, max 3
//!   rounds, one `AxisScore` named "overall" per round). A score of
//!   0 is recorded as axis 1 (shared axes are 1..=10; 0 is still
//!   below bar 8, so pass/fail is unchanged — opencut precedent).
//!   The 3rd failed round still cancels the project and returns
//!   `Cancelled`, exactly as the work dir did.
//! - the work dir's local `ExportPreset` enum is dropped; export
//!   plans carry the crate's single `tools::export::Preset`
//!   (`lookup_preset`; reels 90 s / shorts 180 s / tiktok 600 s,
//!   1080x1920). Note the kind change that follows from the dedup:
//!   an unknown preset name is refused by `lookup_preset` as
//!   `Unsupported`, not `Input` (opencut precedent).

use super::scene::{route_effect, Canvas, EffectRoute, ObjectState, PlacedObject};
use super::{DELIVER_TOLERANCE_MS, MAX_REVIEW_ROUNDS, REVIEW_BAR};
use crate::driver_common::DriverError;
use crate::rust_form::{AxisScore, Result, ReviewGate};
use crate::tools::export::Preset;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectStage {
    Empty,
    MediaImported,
    ObjectsPlaced,
    Styled,
    Reviewed,
    ExportPlanned,
    Delivered,
    Cancelled,
}

/// Export plan as data — never an executed render.
#[derive(Debug, Clone, PartialEq)]
pub struct ExportPlan {
    pub preset: Preset,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub duration_ms: u64,
    pub loudness_lufs: f32,
    pub object_count: usize,
    /// Exact ffmpeg command as data, never executed by this module.
    pub ffmpeg_command: String,
}

pub struct VsdcProject {
    canvas: Canvas,
    objects: Vec<PlacedObject>,
    stage: ProjectStage,
    /// Shared review gate (bar 8, max 3 rounds).
    gate: ReviewGate,
}

impl VsdcProject {
    pub fn new(canvas: Canvas) -> Result<Self> {
        Ok(Self {
            canvas,
            objects: Vec::new(),
            stage: ProjectStage::Empty,
            gate: ReviewGate::new(REVIEW_BAR, MAX_REVIEW_ROUNDS)?,
        })
    }

    pub fn stage(&self) -> ProjectStage {
        self.stage
    }

    pub fn object_count(&self) -> usize {
        self.objects.len()
    }

    pub fn review_rounds(&self) -> u8 {
        self.gate.rounds_used
    }

    /// Project duration is the latest object end (free placement: objects
    /// may overlap arbitrarily; there is no linear sequence).
    pub fn duration_ms(&self) -> u64 {
        self.objects.iter().map(|o| o.end_ms()).max().unwrap_or(0)
    }

    fn require(&self, allowed: &[ProjectStage], action: &str) -> Result<()> {
        if self.stage == ProjectStage::Cancelled {
            return Err(DriverError::Cancelled);
        }
        if allowed.contains(&self.stage) {
            Ok(())
        } else {
            Err(DriverError::Input(format!(
                "cannot {action} in stage {:?}",
                self.stage
            )))
        }
    }

    pub fn import_media(&mut self, count: usize) -> Result<()> {
        self.require(&[ProjectStage::Empty], "import media")?;
        if count == 0 {
            return Err(DriverError::Input("import_media count must be > 0".into()));
        }
        self.stage = ProjectStage::MediaImported;
        Ok(())
    }

    pub fn place_object(&mut self, object: PlacedObject) -> Result<()> {
        self.require(
            &[ProjectStage::MediaImported, ProjectStage::ObjectsPlaced],
            "place object",
        )?;
        object.validate(&self.canvas)?;
        self.objects.push(object);
        self.stage = ProjectStage::ObjectsPlaced;
        Ok(())
    }

    /// Validate every object's effect stack against the routing table.
    /// A refused effect is `Unsupported` and the project stays unstyled.
    pub fn style(&mut self) -> Result<()> {
        self.require(&[ProjectStage::ObjectsPlaced], "style")?;
        for object in &self.objects {
            for id in &object.effects {
                if let EffectRoute::Refused(reason) = route_effect(id)? {
                    return Err(DriverError::Unsupported(format!("{id}: {reason}")));
                }
            }
        }
        self.stage = ProjectStage::Styled;
        Ok(())
    }

    /// Review gate: bar 8/10, max 3 rounds, 3rd failure -> Cancelled.
    /// Returns true when the bar is met.
    pub fn review(&mut self, score: u8) -> Result<bool> {
        self.require(&[ProjectStage::Styled], "review")?;
        if score > 10 {
            return Err(DriverError::Input("review score must be in 0..=10".into()));
        }
        // Shared gate axes are 1..=10; 0 records as 1 (still below
        // the bar, so pass/fail is unchanged).
        let passed = self
            .gate
            .record_round(vec![AxisScore::new("overall", score.max(1))?])?;
        if passed {
            self.stage = ProjectStage::Reviewed;
            return Ok(true);
        }
        if self.gate.rounds_used >= MAX_REVIEW_ROUNDS {
            self.stage = ProjectStage::Cancelled;
            return Err(DriverError::Cancelled);
        }
        Ok(false)
    }

    pub fn export_plan(&mut self, preset: Preset) -> Result<ExportPlan> {
        self.require(&[ProjectStage::Reviewed], "plan export")?;
        let duration_ms = self.duration_ms();
        let cap_ms = (preset.duration_cap_s * 1000.0) as u64;
        if duration_ms > cap_ms {
            return Err(DriverError::Input(format!(
                "duration {duration_ms} ms exceeds {} cap {cap_ms} ms",
                preset.name
            )));
        }
        let plan = ExportPlan {
            preset,
            width: preset.width,
            height: preset.height,
            fps: self.canvas.fps,
            duration_ms,
            loudness_lufs: -14.0,
            object_count: self.objects.len(),
            ffmpeg_command: format!(
                "ffmpeg -i scene.mp4 -vf scale={}:{} -r {} -af loudnorm=I=-14:TP=-1:LRA=11 -t {}.{:03} out-{}.mp4",
                preset.width,
                preset.height,
                self.canvas.fps,
                duration_ms / 1000,
                duration_ms % 1000,
                preset.name
            ),
        };
        self.stage = ProjectStage::ExportPlanned;
        Ok(plan)
    }

    /// Delivery verifies only from a caller-supplied measured duration.
    pub fn deliver(&mut self, measured_ms: Option<u64>) -> Result<()> {
        self.require(&[ProjectStage::ExportPlanned], "deliver")?;
        let measured = measured_ms.ok_or_else(|| {
            DriverError::NotMeasured("delivery needs a caller-supplied measured duration".into())
        })?;
        let expected = self.duration_ms();
        if measured.abs_diff(expected) > DELIVER_TOLERANCE_MS {
            return Err(DriverError::Input(format!(
                "measured {measured} ms differs from planned {expected} ms by more than {DELIVER_TOLERANCE_MS} ms"
            )));
        }
        self.stage = ProjectStage::Delivered;
        Ok(())
    }

    /// Pure function of frame: which objects are active, with keyframed
    /// opacity evaluated at that frame. Deterministic; seek, never play.
    pub fn scene_state_at(&self, frame: u64) -> Vec<ObjectState> {
        let ms = self.canvas.frame_to_ms(frame);
        self.objects
            .iter()
            .enumerate()
            .filter(|(_, o)| ms >= o.start_ms && ms < o.end_ms())
            .map(|(index, o)| ObjectState {
                index,
                kind: o.kind,
                x: o.x,
                y: o.y,
                opacity: o.opacity.value_at(frame),
            })
            .collect()
    }

    // --- Honest refusals, by design -------------------------------------

    pub fn render(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "no free-placement compositor exists in Ali Studio; export is a plan only".into(),
        ))
    }

    pub fn transcribe(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "transcribe needs speech weights; none downloaded".into(),
        ))
    }

    pub fn import_project_file(&self, _path: &str) -> Result<()> {
        Err(DriverError::Unsupported(
            "VSDC project format is proprietary; no reader may be built".into(),
        ))
    }

    pub fn multicam(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "multicam is a gap: no multicam shape exists in Ali Studio yet".into(),
        ))
    }

    pub fn set_speed(&self, speed: f32) -> Result<()> {
        if (speed - 1.0).abs() < f32::EPSILON {
            Ok(())
        } else {
            Err(DriverError::Unsupported(
                "speed != 1.0 is not supported".into(),
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::scene::{KeyframeTrack, ObjectKind};
    use super::*;
    use crate::tools::export::lookup_preset;

    fn project() -> VsdcProject {
        VsdcProject::new(Canvas::new(1920, 1080, 30).unwrap()).unwrap()
    }

    fn video(start_ms: u64, duration_ms: u64) -> PlacedObject {
        let mut o = PlacedObject::new(ObjectKind::Video, start_ms, duration_ms);
        o.width = 1920.0;
        o.height = 1080.0;
        o
    }

    fn styled() -> VsdcProject {
        let mut p = project();
        p.import_media(2).unwrap();
        p.place_object(video(0, 2000)).unwrap();
        let mut text = PlacedObject::new(ObjectKind::Text, 1000, 2000);
        text.x = 100.5;
        text.y = 900.25;
        text.width = 800.0;
        text.height = 80.0;
        text.opacity = KeyframeTrack::new(vec![(30, 0.0), (60, 1.0)]).unwrap();
        text.effects = vec!["object-transformation".into()];
        p.place_object(text).unwrap();
        p.style().unwrap();
        p
    }

    #[test]
    fn happy_path_to_delivered() {
        let mut p = styled();
        assert_eq!(p.stage(), ProjectStage::Styled);
        assert_eq!(p.duration_ms(), 3000);
        assert!(p.review(9).unwrap());
        let plan = p.export_plan(lookup_preset("reels").unwrap()).unwrap();
        assert_eq!(plan.duration_ms, 3000);
        assert_eq!((plan.width, plan.height), (1080, 1920));
        assert_eq!(plan.loudness_lufs, -14.0);
        assert_eq!(plan.object_count, 2);
        assert_eq!(plan.preset.name, "reels");
        p.deliver(Some(3050)).unwrap();
        assert_eq!(p.stage(), ProjectStage::Delivered);
    }

    #[test]
    fn stage_order_enforced() {
        let mut p = project();
        assert!(p.place_object(video(0, 1000)).is_err());
        assert!(p.import_media(0).is_err());
        p.import_media(1).unwrap();
        assert!(p.style().is_err());
        assert!(p.review(9).is_err());
        assert!(p.export_plan(lookup_preset("reels").unwrap()).is_err());
        assert!(p.deliver(Some(1000)).is_err());
    }

    #[test]
    fn refused_effect_blocks_styling() {
        let mut p = project();
        p.import_media(1).unwrap();
        let mut o = video(0, 1000);
        o.effects = vec!["chroma-key-basic".into()];
        p.place_object(o).unwrap();
        let err = p.style().unwrap_err();
        assert_eq!(err.mcp_kind(), "unsupported");
        assert_eq!(p.stage(), ProjectStage::ObjectsPlaced);

        let mut p = project();
        p.import_media(1).unwrap();
        let mut o = video(0, 1000);
        o.effects = vec!["bogus".into()];
        p.place_object(o).unwrap();
        assert_eq!(p.style().unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn review_gate_bar_and_cancellation() {
        let mut p = styled();
        assert!(!p.review(6).unwrap());
        assert!(!p.review(7).unwrap());
        assert!(p.review(8).unwrap());
        assert_eq!(p.stage(), ProjectStage::Reviewed);
        assert_eq!(p.review_rounds(), 3);

        let mut p = styled();
        assert!(!p.review(5).unwrap());
        assert!(!p.review(5).unwrap());
        let err = p.review(5).unwrap_err();
        assert_eq!(err.mcp_kind(), "cancelled");
        assert_eq!(p.stage(), ProjectStage::Cancelled);
        assert_eq!(p.review(10).unwrap_err().mcp_kind(), "cancelled");

        let mut p = styled();
        assert_eq!(p.review(11).unwrap_err().mcp_kind(), "input");
        // Score 0 records as axis 1 on the shared gate: still a fail.
        assert!(!p.review(0).unwrap());
    }

    #[test]
    fn export_cap_enforced() {
        let mut p = project();
        p.import_media(1).unwrap();
        p.place_object(video(0, 100_000)).unwrap(); // 100 s > reels 90 s
        p.style().unwrap();
        p.review(9).unwrap();
        assert_eq!(
            p.export_plan(lookup_preset("reels").unwrap())
                .unwrap_err()
                .mcp_kind(),
            "input"
        );
        assert!(p.export_plan(lookup_preset("shorts").unwrap()).is_ok());
        // Unknown preset: lookup_preset refuses as Unsupported (dedup
        // kind change, documented in the module header).
        assert_eq!(lookup_preset("4k").unwrap_err().mcp_kind(), "unsupported");
    }

    #[test]
    fn deliver_needs_measured_duration() {
        let mut p = styled();
        p.review(9).unwrap();
        p.export_plan(lookup_preset("reels").unwrap()).unwrap();
        assert_eq!(p.deliver(None).unwrap_err().mcp_kind(), "not_measured");
        assert_eq!(p.deliver(Some(9000)).unwrap_err().mcp_kind(), "input");
        p.deliver(Some(3000)).unwrap();
    }

    #[test]
    fn scene_state_is_pure_function_of_frame() {
        let p = styled();
        // Frame 0 (0 ms): only the video object.
        let s = p.scene_state_at(0);
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].kind, ObjectKind::Video);
        // Frame 45 (1500 ms): video + text, text opacity halfway 0->1.
        let s = p.scene_state_at(45);
        assert_eq!(s.len(), 2);
        assert_eq!(s[1].opacity, 0.5);
        assert_eq!(s[1].x, 100.5);
        // Deterministic: same frame, same state.
        assert_eq!(p.scene_state_at(45), s);
        // Frame 90 (3000 ms): everything ended.
        assert!(p.scene_state_at(90).is_empty());
    }

    #[test]
    fn honest_refusals() {
        let p = styled();
        for err in [
            p.render().unwrap_err(),
            p.transcribe().unwrap_err(),
            p.import_project_file("x.vsd").unwrap_err(),
            p.multicam().unwrap_err(),
            p.set_speed(2.0).unwrap_err(),
        ] {
            assert_eq!(err.mcp_kind(), "unsupported");
        }
        assert!(p.set_speed(1.0).is_ok());
    }
}
