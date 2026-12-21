//! A motlab project as a Rust state machine.
//!
//! Workflow (motlab's shape, re-expressed): brief + references → plan the
//! shots → write the scene pages → review in the viewer (frame by frame,
//! notes on the frames) → revise from the notes → export MP4.
//!
//! State order is enforced: a project cannot render before its scenes are
//! built and frame-checked, and notes send it back to scene building.
//! Versions sit side by side: a second cut never overwrites the first, so
//! `render` takes an explicit version label.

use super::review::{ReviewGate, Selection};
use super::scene::{FrameCheck, ScenePage};
use crate::driver_common::DriverError;
use crate::rust_form::Result;

/// One audio file in the project: file, start time, volume.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct AudioCue {
    pub file: String,
    /// Start time in seconds within the whole video.
    pub start_s: f64,
    /// Volume 0.0–1.0.
    pub volume: f64,
}

impl AudioCue {
    pub fn new(file: impl Into<String>, start_s: f64, volume: f64) -> Result<Self> {
        if start_s < 0.0 {
            return Err(DriverError::Input("audio start must be >= 0".to_string()));
        }
        if !(0.0..=1.0).contains(&volume) {
            return Err(DriverError::Input(format!(
                "audio volume must be 0.0–1.0, got {volume}"
            )));
        }
        Ok(Self {
            file: file.into(),
            start_s,
            volume,
        })
    }
}

/// Export size. motlab renders 720p, 1080p, 1440p or 4K.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum RenderScale {
    /// 1280x720.
    P720,
    /// 1920x1080.
    P1080,
    /// 2560x1440.
    P1440,
    /// 3840x2160.
    P4k,
}

impl RenderScale {
    pub fn dimensions(self) -> (u32, u32) {
        match self {
            RenderScale::P720 => (1280, 720),
            RenderScale::P1080 => (1920, 1080),
            RenderScale::P1440 => (2560, 1440),
            RenderScale::P4k => (3840, 2160),
        }
    }
}

/// The project spec: `project.json` as data.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ProjectSpec {
    pub name: String,
    pub fps: u32,
    pub scenes: Vec<ScenePage>,
    pub audio: Vec<AudioCue>,
    pub scale: RenderScale,
    /// Constant QP for encoders that support it (motlab default 18 H.264).
    pub qp: u32,
}

impl ProjectSpec {
    pub fn new(name: impl Into<String>, fps: u32) -> Result<Self> {
        if fps == 0 || fps > 120 {
            return Err(DriverError::Input(format!("fps must be 1–120, got {fps}")));
        }
        Ok(Self {
            name: name.into(),
            fps,
            scenes: Vec::new(),
            audio: Vec::new(),
            scale: RenderScale::P1080,
            qp: 18,
        })
    }

    /// Total length in seconds: the sum of every scene's TOTAL. Scenes
    /// play in list order; a scene's start is the sum of the TOTALs
    /// before it.
    pub fn total_s(&self) -> f64 {
        self.scenes.iter().map(|s| s.total_s).sum()
    }

    /// Total frames: the sum of every scene's frame count.
    pub fn total_frames(&self) -> u32 {
        self.scenes.iter().map(|s| s.frame_count(self.fps)).sum()
    }

    /// Start time of scene `idx` in the whole video.
    pub fn scene_start_s(&self, idx: usize) -> Result<f64> {
        if idx >= self.scenes.len() {
            return Err(DriverError::Input(format!(
                "scene index {idx} out of range ({} scenes)",
                self.scenes.len()
            )));
        }
        Ok(self.scenes[..idx].iter().map(|s| s.total_s).sum())
    }

    pub fn validate(&self) -> Result<()> {
        if self.scenes.is_empty() {
            return Err(DriverError::Input("project has no scenes".to_string()));
        }
        let (w, h) = (self.scenes[0].width, self.scenes[0].height);
        for scene in &self.scenes {
            scene.validate()?;
            if scene.width != w || scene.height != h {
                return Err(DriverError::Input(format!(
                    "scene {} is {}x{} but the project canvas is {}x{}: all scenes need the same canvas size",
                    scene.path, scene.width, scene.height, w, h
                )));
            }
        }
        Ok(())
    }
}

/// The render plan: what a render will produce, as data. The plan is
/// computed; the actual encode is refused here (see `render`).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RenderPlan {
    pub project_name: String,
    pub version: String,
    pub output: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub total_frames: u32,
    pub duration_s: f64,
    pub scene_frames: Vec<u32>,
    pub audio_files: usize,
    pub qp: u32,
}

/// Project state. Steps never run out of order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub enum ProjectState {
    Idle,
    Briefed,
    ScenesBuilt,
    FrameChecked,
    Reviewed,
    Rendered,
    Delivered,
}

/// A motlab project, as a state machine over its `ProjectSpec`.
#[derive(Debug)]
pub struct MotlabProject {
    pub spec: ProjectSpec,
    pub state: ProjectState,
    pub selection: Selection,
    pub gate: ReviewGate,
    pub frame_check: Option<FrameCheck>,
}

impl MotlabProject {
    pub fn new(spec: ProjectSpec) -> Self {
        Self {
            spec,
            state: ProjectState::Idle,
            selection: Selection::new(),
            gate: ReviewGate::new(),
            frame_check: None,
        }
    }

    /// Brief + references: plan the shots. Needs at least one scene page
    /// listed before the project can be built.
    pub fn brief(&mut self) -> Result<()> {
        if self.state != ProjectState::Idle {
            return Err(DriverError::Input("brief runs once, from Idle".to_string()));
        }
        self.spec.validate()?;
        self.state = ProjectState::Briefed;
        Ok(())
    }

    /// The agent writes the scene pages (each a `renderAt(t)` page).
    pub fn build_scenes(&mut self) -> Result<()> {
        if self.state != ProjectState::Briefed && self.state != ProjectState::Reviewed {
            return Err(DriverError::Input(
                "build_scenes runs after brief, or after review notes".to_string(),
            ));
        }
        self.spec.validate()?;
        self.state = ProjectState::ScenesBuilt;
        Ok(())
    }

    /// Frame check: stills at chosen times, verified against measurements.
    /// A check with no measurements is `NotMeasured`, never a fake pass.
    pub fn frame_check(&mut self, check: FrameCheck) -> Result<bool> {
        if self.state != ProjectState::ScenesBuilt {
            return Err(DriverError::Input(
                "frame_check runs after build_scenes".to_string(),
            ));
        }
        let ok = check.verified()?;
        self.frame_check = Some(check);
        self.state = ProjectState::FrameChecked;
        Ok(ok)
    }

    /// Review in the viewer: notes on frames. Notes send the project back
    /// to scene building; an empty selection (nothing to fix) passes.
    pub fn review(&mut self, selection: Selection) -> Result<()> {
        if self.state != ProjectState::FrameChecked {
            return Err(DriverError::Input(
                "review runs after frame_check".to_string(),
            ));
        }
        self.selection = selection;
        self.state = ProjectState::Reviewed;
        Ok(())
    }

    /// Apply one revision round for the notes, then rebuild the scenes.
    /// Refused when the gate's 3 rounds are spent.
    pub fn revise(&mut self) -> Result<()> {
        if self.state != ProjectState::Reviewed {
            return Err(DriverError::Input("revise runs after review".to_string()));
        }
        if !self.selection.unaddressed().is_empty() {
            self.gate.spend_round()?;
            for note in &mut self.selection.notes {
                note.addressed = true;
            }
        }
        self.build_scenes()
    }

    /// Build the render plan. The plan is real data; the encode itself is
    /// refused here: motlab is a separate Node/Chrome engine and is not
    /// vendored into Ali Studio. Run the published `@motlab/cli` for a
    /// real render (proven in the install test: 9.000 s, 1920x1080@30).
    pub fn render_plan(&self, version: &str) -> Result<RenderPlan> {
        if self.state != ProjectState::FrameChecked && self.state != ProjectState::Reviewed {
            return Err(DriverError::Input(
                "render_plan runs after frame_check (or after review)".to_string(),
            ));
        }
        if self.state == ProjectState::Reviewed && !self.gate.passed(&self.selection) {
            return Err(DriverError::Input(
                "cannot render with unaddressed review notes".to_string(),
            ));
        }
        if version.trim().is_empty() {
            return Err(DriverError::Input(
                "render version must not be empty".to_string(),
            ));
        }
        let (width, height) = self.spec.scale.dimensions();
        Ok(RenderPlan {
            project_name: self.spec.name.clone(),
            version: version.to_string(),
            output: format!("out/{}-{}.mp4", self.spec.name, version),
            width,
            height,
            fps: self.spec.fps,
            total_frames: self.spec.total_frames(),
            duration_s: self.spec.total_s(),
            scene_frames: self
                .spec
                .scenes
                .iter()
                .map(|s| s.frame_count(self.spec.fps))
                .collect(),
            audio_files: self.spec.audio.len(),
            qp: self.spec.qp,
        })
    }

    /// Mark the plan rendered and deliver it. Delivery is blocked until
    /// every review note is addressed.
    pub fn deliver(&mut self, plan: &RenderPlan) -> Result<()> {
        if self.state != ProjectState::FrameChecked && self.state != ProjectState::Reviewed {
            return Err(DriverError::Input(
                "deliver runs after render_plan".to_string(),
            ));
        }
        if self.state == ProjectState::Reviewed && !self.gate.passed(&self.selection) {
            return Err(DriverError::Input(
                "cannot deliver with unaddressed review notes".to_string(),
            ));
        }
        if plan.project_name != self.spec.name {
            return Err(DriverError::Input(
                "render plan is for a different project".to_string(),
            ));
        }
        self.state = ProjectState::Delivered;
        Ok(())
    }

    /// Depth maps (`motlab depth`, Depth Anything V2 Small, ~70 MB model
    /// download): refused — no model is downloaded here.
    pub fn depth_map(&self, _image: &str) -> Result<()> {
        Err(DriverError::Unsupported(
            "depth maps need the Depth Anything V2 Small model (~70 MB download); not available here".to_string(),
        ))
    }

    /// Object mattes (`motlab matte`, SAM 2.1 tiny, ~80 MB model
    /// download): refused — no model is downloaded here.
    pub fn matte(&self, _clip: &str) -> Result<()> {
        Err(DriverError::Unsupported(
            "object mattes need the SAM 2.1 tiny model (~80 MB download); not available here"
                .to_string(),
        ))
    }

    /// Beat detection (`beats.py`): refused — no beat model here.
    pub fn beats(&self, _audio: &str) -> Result<()> {
        Err(DriverError::Unsupported(
            "beat detection needs the beats helper and its model; not available here".to_string(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::super::review::{NoteKind, ReviewNote};
    use super::*;

    fn spec() -> ProjectSpec {
        let mut s = ProjectSpec::new("demo", 30).unwrap();
        s.scenes
            .push(ScenePage::new("scenes/01.html", 3.5, 1920, 1080));
        s.scenes
            .push(ScenePage::new("scenes/02.html", 3.0, 1920, 1080));
        s.scenes
            .push(ScenePage::new("scenes/03.html", 2.5, 1920, 1080));
        s.audio
            .push(AudioCue::new("audio/musik.wav", 0.0, 0.6).unwrap());
        s
    }

    fn checked_project() -> MotlabProject {
        let mut p = MotlabProject::new(spec());
        p.brief().unwrap();
        p.build_scenes().unwrap();
        let check = FrameCheck::new(270, 9.0).with_measured(270, 9.0);
        assert!(p.frame_check(check).unwrap());
        p
    }

    #[test]
    fn total_is_sum_of_scene_totals() {
        let s = spec();
        assert!((s.total_s() - 9.0).abs() < 1e-9);
        assert_eq!(s.total_frames(), 270);
        assert!((s.scene_start_s(1).unwrap() - 3.5).abs() < 1e-9);
        assert!((s.scene_start_s(2).unwrap() - 6.5).abs() < 1e-9);
    }

    #[test]
    fn mixed_canvas_sizes_refused() {
        let mut s = spec();
        s.scenes
            .push(ScenePage::new("scenes/04.html", 1.0, 1280, 720));
        assert!(s.validate().is_err());
    }

    #[test]
    fn full_flow_without_notes_delivers() {
        let mut p = checked_project();
        let plan = p.render_plan("v1").unwrap();
        assert_eq!(plan.total_frames, 270);
        assert!((plan.duration_s - 9.0).abs() < 1e-9);
        assert_eq!(plan.scene_frames, vec![105, 90, 75]);
        assert_eq!(plan.output, "out/demo-v1.mp4");
        p.deliver(&plan).unwrap();
        assert_eq!(p.state, ProjectState::Delivered);
    }

    #[test]
    fn notes_send_project_back_and_gate_blocks_delivery() {
        let mut p = checked_project();
        let mut sel = Selection::new();
        sel.add(ReviewNote::new(1, 0, 1.2, NoteKind::Box, "logo too small").unwrap())
            .unwrap();
        p.review(sel).unwrap();
        assert!(p.render_plan("v1").is_err());
        p.revise().unwrap();
        assert_eq!(p.state, ProjectState::ScenesBuilt);
        let check = FrameCheck::new(270, 9.0).with_measured(270, 9.0);
        assert!(p.frame_check(check).unwrap());
        let plan = p.render_plan("v2").unwrap();
        assert_eq!(plan.version, "v2");
        p.deliver(&plan).unwrap();
        assert_eq!(p.state, ProjectState::Delivered);
    }

    #[test]
    fn render_scales_have_right_dimensions() {
        assert_eq!(RenderScale::P720.dimensions(), (1280, 720));
        assert_eq!(RenderScale::P4k.dimensions(), (3840, 2160));
    }

    #[test]
    fn model_features_refused() {
        let p = checked_project();
        assert!(p.depth_map("photo.jpg").is_err());
        assert!(p.matte("clip.mp4").is_err());
        assert!(p.beats("music.wav").is_err());
    }
}
