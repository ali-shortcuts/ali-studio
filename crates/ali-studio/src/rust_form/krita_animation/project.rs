//! Document / storyboard / animated layers / frame-sequence clip and
//! the project state machine: Empty -> DocumentCreated -> Storyboarded
//! -> LayersAnimated -> Reviewed -> RenderPlanned -> Delivered
//! (3rd failed review round -> Cancelled).
//!
//! Rust-form workflow shape only — NOT a port of Krita's code
//! (GPL-3.0-only, reference only). Drawings are caller-supplied
//! stills; this shape plans, never draws or renders.
//!
//! DEDUP at merge: the work dir's local `Error` / `ErrorKind` /
//! `Result` and its inline review counter are dropped; the crate's
//! single `driver_common::DriverError` is used via
//! `crate::rust_form::Result`, and the review gate is the crate's
//! shared `rust_form::ReviewGate` (bar 8, max 3 rounds). Observable
//! semantics preserved on top of the shared gate: a score of 0 is
//! recorded as axis 1 (shared axes are 1..=10; 0 is still below bar
//! 8); the 3rd failed round sets state `Cancelled` and returns
//! `DriverError::Cancelled` (a unit variant, so the cancelled
//! message is not preserved); a review call in state `Cancelled`
//! is `Cancelled` before the score is validated, as in the work
//! dir. `review_rounds` stays a public field synced to
//! `gate.rounds_used` (opencut/shotcut precedent).

use super::onion::OnionSkin;
use super::render::RenderPlan;
use super::{MAX_REVIEW_ROUNDS, REVIEW_BAR};
use crate::driver_common::DriverError;
use crate::rust_form::{AxisScore, Result, ReviewGate};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Background {
    CanvasColour,
    Transparent,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KritaDoc {
    pub width_px: u32,
    pub height_px: u32,
    pub fps: u32, // 1..=120; Krita default 24, beginner advice 12
    pub clip_start_frame: u32,
    pub clip_end_frame: u32,
    pub background: Background,
}

impl KritaDoc {
    pub fn validate(&self) -> Result<()> {
        if self.width_px == 0 || self.height_px == 0 {
            return Err(DriverError::Input(
                "canvas dimensions must be > 0".to_string(),
            ));
        }
        if !(1..=120).contains(&self.fps) {
            return Err(DriverError::Input("fps must be within 1..=120".to_string()));
        }
        if self.clip_end_frame <= self.clip_start_frame {
            return Err(DriverError::Input(
                "clip_end_frame must be > clip_start_frame".to_string(),
            ));
        }
        Ok(())
    }
    pub fn clip_frames(&self) -> u32 {
        self.clip_end_frame - self.clip_start_frame + 1
    }
    pub fn duration_ms(&self) -> u64 {
        self.clip_frames() as u64 * 1000 / self.fps as u64
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoryboardShot {
    pub index: u32,
    pub note: String,
    pub frame_ref: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameKind {
    Blank,
    Duplicate,
    Hold,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Label {
    Blue,
    Green,
    Yellow,
    Orange,
    Red,
    Violet,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub index: u32,
    pub kind: FrameKind,
    pub keyframe: bool,
    pub label: Option<Label>,
    /// Caller-supplied raster still (path/id), never generated here.
    pub image: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnimLayer {
    pub name: String,
    pub pinned: bool,
    pub onion_skin: bool,
    /// Caller attestation: layer is semi-transparent in empty bits
    /// (white counts as a colour, not transparency).
    pub semi_transparent: bool,
    pub frames: Vec<Frame>,
}

impl AnimLayer {
    pub fn validate(&self, doc: &KritaDoc) -> Result<()> {
        if self.onion_skin && !self.semi_transparent {
            return Err(DriverError::Input(format!(
                "layer '{}': onion skin requires a semi-transparent layer",
                self.name
            )));
        }
        for (i, f) in self.frames.iter().enumerate() {
            if f.index < doc.clip_start_frame || f.index > doc.clip_end_frame {
                return Err(DriverError::Input(format!(
                    "frame {} outside clip range",
                    f.index
                )));
            }
            if i > 0 && f.index <= self.frames[i - 1].index {
                return Err(DriverError::Input(
                    "frame indices must be strictly increasing, no duplicates".to_string(),
                ));
            }
            if f.kind == FrameKind::Hold && i == 0 {
                return Err(DriverError::Input(
                    "a Hold frame cannot be the first frame of a layer".to_string(),
                ));
            }
        }
        Ok(())
    }

    /// Effective still shown at `index`: Blank clears, Duplicate/Hold
    /// repeat the previous drawing. Pure function of frame.
    pub fn image_at(&self, index: u32) -> Option<String> {
        let mut current: Option<String> = None;
        for f in &self.frames {
            if f.index > index {
                break;
            }
            match f.kind {
                FrameKind::Blank => current = f.image.clone(),
                FrameKind::Duplicate => {
                    if f.image.is_some() {
                        current = f.image.clone();
                    }
                }
                FrameKind::Hold => {}
            }
        }
        current
    }
}

/// Frame-sequence-as-a-clip: ordered stills + fps, the shape an FFmpeg
/// image-sequence input understands. One entry per clip frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipFrame {
    pub index: u32,
    /// One slot per layer, bottom-to-top; None = empty at this frame.
    pub layer_images: Vec<Option<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrameSequenceClip {
    pub fps: u32,
    pub width_px: u32,
    pub height_px: u32,
    pub frames: Vec<ClipFrame>,
}

impl FrameSequenceClip {
    pub fn build(doc: &KritaDoc, layers: &[AnimLayer]) -> Result<Self> {
        doc.validate()?;
        if layers.is_empty() {
            return Err(DriverError::Input(
                "frame sequence clip needs at least one layer".to_string(),
            ));
        }
        for l in layers {
            l.validate(doc)?;
        }
        let frames = (doc.clip_start_frame..=doc.clip_end_frame)
            .map(|index| ClipFrame {
                index,
                layer_images: layers.iter().map(|l| l.image_at(index)).collect(),
            })
            .collect();
        Ok(Self {
            fps: doc.fps,
            width_px: doc.width_px,
            height_px: doc.height_px,
            frames,
        })
    }
    pub fn duration_ms(&self) -> u64 {
        self.frames.len() as u64 * 1000 / self.fps as u64
    }
    /// Unique stills in order (Only Unique Frames export shape).
    pub fn unique_stills(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for f in &self.frames {
            for img in f.layer_images.iter().flatten() {
                if !out.contains(img) {
                    out.push(img.clone());
                }
            }
        }
        out
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectState {
    Empty,
    DocumentCreated,
    Storyboarded,
    LayersAnimated,
    Reviewed,
    RenderPlanned,
    Delivered,
    Cancelled,
}

#[derive(Debug, Clone)]
pub struct KritaProject {
    pub state: ProjectState,
    pub doc: Option<KritaDoc>,
    pub storyboard: Vec<StoryboardShot>,
    pub layers: Vec<AnimLayer>,
    pub onion: OnionSkin,
    pub render_plan: Option<RenderPlan>,
    /// Review rounds used, synced to `gate.rounds_used`.
    pub review_rounds: u8,
    /// Shared review gate (bar 8, max 3 rounds).
    pub gate: ReviewGate,
}

impl Default for KritaProject {
    fn default() -> Self {
        Self::new()
    }
}

impl KritaProject {
    pub fn new() -> Self {
        Self {
            state: ProjectState::Empty,
            doc: None,
            storyboard: Vec::new(),
            layers: Vec::new(),
            onion: OnionSkin::default(),
            render_plan: None,
            review_rounds: 0,
            gate: ReviewGate::new(REVIEW_BAR, MAX_REVIEW_ROUNDS).expect("bar 8, max 3 are valid"),
        }
    }

    fn expect(&self, s: ProjectState) -> Result<()> {
        if self.state == ProjectState::Cancelled {
            return Err(DriverError::Cancelled);
        }
        if self.state != s {
            return Err(DriverError::Input(format!(
                "expected state {s:?}, in {:?}",
                self.state
            )));
        }
        Ok(())
    }

    pub fn create_document(&mut self, doc: KritaDoc) -> Result<()> {
        self.expect(ProjectState::Empty)?;
        doc.validate()?;
        self.doc = Some(doc);
        self.state = ProjectState::DocumentCreated;
        Ok(())
    }

    pub fn add_storyboard(&mut self, shots: Vec<StoryboardShot>) -> Result<()> {
        self.expect(ProjectState::DocumentCreated)?;
        if shots.is_empty() {
            return Err(DriverError::Input(
                "storyboard needs at least one shot".to_string(),
            ));
        }
        self.storyboard = shots;
        self.state = ProjectState::Storyboarded;
        Ok(())
    }

    pub fn add_layers(&mut self, layers: Vec<AnimLayer>) -> Result<()> {
        self.expect(ProjectState::Storyboarded)?;
        let doc = self.doc.clone().unwrap();
        if layers.is_empty() || layers.iter().all(|l| l.frames.is_empty()) {
            return Err(DriverError::Input(
                "need at least one animated layer with at least one frame".to_string(),
            ));
        }
        for l in &layers {
            l.validate(&doc)?;
        }
        self.onion.validate()?;
        self.layers = layers;
        self.state = ProjectState::LayersAnimated;
        Ok(())
    }

    /// Review bar 8/10, max 3 rounds; 3rd failure -> Cancelled.
    /// Runs on the shared `ReviewGate`: a score of 0 is recorded as
    /// axis 1 (shared axes are 1..=10, still below bar 8).
    pub fn review(&mut self, score: u8) -> Result<()> {
        self.expect(ProjectState::LayersAnimated)?;
        if score > 10 {
            return Err(DriverError::Input(
                "review score must be within 0..=10".to_string(),
            ));
        }
        let passed = match self
            .gate
            .record_round(vec![AxisScore::new("overall", score.max(1))?])
        {
            Ok(passed) => passed,
            // The shared gate refuses a round past the cap as
            // Unsupported; here that is a cancellation.
            Err(_) => {
                self.state = ProjectState::Cancelled;
                return Err(DriverError::Cancelled);
            }
        };
        self.review_rounds = self.gate.rounds_used;
        if passed {
            self.state = ProjectState::Reviewed;
            Ok(())
        } else if self.review_rounds >= MAX_REVIEW_ROUNDS {
            self.state = ProjectState::Cancelled;
            Err(DriverError::Cancelled)
        } else {
            Err(DriverError::Input(format!(
                "review {score}/10 below bar {REVIEW_BAR}/10, round {}",
                self.review_rounds
            )))
        }
    }

    pub fn plan_render(&mut self, plan: RenderPlan, memory_budget: Option<u64>) -> Result<()> {
        self.expect(ProjectState::Reviewed)?;
        plan.validate()?;
        plan.check_memory(self.layers.len() as u32, memory_budget)?;
        self.render_plan = Some(plan);
        self.state = ProjectState::RenderPlanned;
        Ok(())
    }

    pub fn deliver(&mut self) -> Result<FrameSequenceClip> {
        self.expect(ProjectState::RenderPlanned)?;
        let clip = FrameSequenceClip::build(self.doc.as_ref().unwrap(), &self.layers)?;
        self.state = ProjectState::Delivered;
        Ok(clip)
    }

    // Honest refusals — never faked.
    pub fn draw(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "drawing/inbetweening is a human skill; no brush engine here".to_string(),
        ))
    }
    pub fn import_kra(&self, _path: &str) -> Result<()> {
        Err(DriverError::Unsupported(
            ".kra import refused; no reader is built".to_string(),
        ))
    }
    pub fn transform_mask_render(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "transform-mask curve is a plan; no compositor in this shape".to_string(),
        ))
    }
    pub fn transcribe(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "transcribe refused here; route audio to existing engine tools".to_string(),
        ))
    }
    pub fn montage(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "no video/audio montage in this shape; route to concat/render".to_string(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc() -> KritaDoc {
        KritaDoc {
            width_px: 1280,
            height_px: 720,
            fps: 12,
            clip_start_frame: 0,
            clip_end_frame: 11,
            background: Background::CanvasColour,
        }
    }
    fn layer() -> AnimLayer {
        AnimLayer {
            name: "walk".into(),
            pinned: true,
            onion_skin: true,
            semi_transparent: true,
            frames: vec![
                Frame {
                    index: 0,
                    kind: FrameKind::Blank,
                    keyframe: true,
                    label: Some(Label::Blue),
                    image: Some("f0.png".into()),
                },
                Frame {
                    index: 3,
                    kind: FrameKind::Hold,
                    keyframe: false,
                    label: None,
                    image: None,
                },
                Frame {
                    index: 6,
                    kind: FrameKind::Duplicate,
                    keyframe: true,
                    label: Some(Label::Green),
                    image: Some("f6.png".into()),
                },
            ],
        }
    }
    fn plan() -> RenderPlan {
        RenderPlan {
            first_frame: 0,
            last_frame: 11,
            width_px: 1280,
            height_px: 720,
            fps: 12,
            sequence_only: false,
            only_unique_frames: false,
            video_format: crate::rust_form::krita_animation::render::VideoFormat::Mp4,
            scaling_filter: crate::rust_form::krita_animation::render::Filter::Bicubic,
            include_audio: false,
            delete_sequence_after: false,
            transparent_video: false,
        }
    }

    #[test]
    fn doc_validation() {
        doc().validate().unwrap();
        assert_eq!(doc().duration_ms(), 1000);
        let mut d = doc();
        d.fps = 0;
        assert!(d.validate().is_err());
        d = doc();
        d.clip_end_frame = 0;
        assert!(d.validate().is_err());
    }

    #[test]
    fn hold_repeats_previous_and_blank_clears() {
        let l = layer();
        assert_eq!(l.image_at(0).as_deref(), Some("f0.png"));
        assert_eq!(l.image_at(5).as_deref(), Some("f0.png")); // held
        assert_eq!(l.image_at(11).as_deref(), Some("f6.png"));
    }

    #[test]
    fn layer_validation_rules() {
        let mut l = layer();
        l.semi_transparent = false;
        assert!(l.validate(&doc()).is_err()); // onion skin needs transparency
        let mut h = layer();
        h.frames[0].kind = FrameKind::Hold;
        assert!(h.validate(&doc()).is_err());
        let mut dup = layer();
        dup.frames[1].index = 0;
        assert!(dup.validate(&doc()).is_err());
    }

    #[test]
    fn frame_sequence_clip() {
        let clip = FrameSequenceClip::build(&doc(), &[layer()]).unwrap();
        assert_eq!(clip.frames.len(), 12);
        assert_eq!(clip.duration_ms(), 1000);
        assert_eq!(
            clip.unique_stills(),
            vec!["f0.png".to_string(), "f6.png".to_string()]
        );
    }

    #[test]
    fn full_flow_to_delivered() {
        let mut p = KritaProject::new();
        p.create_document(doc()).unwrap();
        p.add_storyboard(vec![StoryboardShot {
            index: 0,
            note: "walk cycle".into(),
            frame_ref: Some(0),
        }])
        .unwrap();
        p.add_layers(vec![layer()]).unwrap();
        assert!(p.review(6).is_err());
        p.review(9).unwrap();
        p.plan_render(plan(), Some(u64::MAX)).unwrap();
        let clip = p.deliver().unwrap();
        assert_eq!(p.state, ProjectState::Delivered);
        assert_eq!(clip.frames.len(), 12);
    }

    #[test]
    fn review_cancels_after_three_failures() {
        let mut p = KritaProject::new();
        p.create_document(doc()).unwrap();
        p.add_storyboard(vec![StoryboardShot {
            index: 0,
            note: "x".into(),
            frame_ref: None,
        }])
        .unwrap();
        p.add_layers(vec![layer()]).unwrap();
        assert!(p.review(5).is_err());
        assert!(p.review(5).is_err());
        assert_eq!(p.review(5).unwrap_err().mcp_kind(), "cancelled");
        assert_eq!(p.state, ProjectState::Cancelled);
    }

    #[test]
    fn refusals_are_unsupported() {
        let p = KritaProject::new();
        for e in [
            p.draw(),
            p.import_kra("a.kra"),
            p.transform_mask_render(),
            p.transcribe(),
            p.montage(),
        ] {
            assert_eq!(e.unwrap_err().mcp_kind(), "unsupported");
        }
    }

    #[test]
    fn out_of_order_steps_refused() {
        let mut p = KritaProject::new();
        assert!(p.review(9).is_err());
        assert!(p.deliver().is_err());
    }
}
