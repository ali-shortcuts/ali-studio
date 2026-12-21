//! The recreate workflow: reference video -> shot breakdown -> Motion.md
//! -> brand kit -> editable HTML scenes -> frame check -> render plan.
//!
//! State order is enforced: no step runs before the previous one. The
//! reference analysis itself is CALLER-SUPPLIED (shot boundaries and
//! descriptions): this module has no video analyser, and it never invents
//! shots. A reference with no shot data is `NotMeasured`, not a guessed
//! breakdown.

use super::motion_md::{compare, MotionMd};
use super::{FrameCheck, Shot};
use crate::driver_common::DriverError;
use crate::rust_form::{AxisScore, Result, ReviewGate, SceneSpec, TimeRangeMs};

/// The user's brand kit: colours, fonts and logo. Hex colours are validated.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BrandKit {
    pub name: String,
    pub primary_hex: String,
    pub secondary_hex: String,
    pub font_family: String,
    pub logo_path: Option<String>,
}

impl BrandKit {
    pub fn new(
        name: impl Into<String>,
        primary_hex: impl Into<String>,
        secondary_hex: impl Into<String>,
        font_family: impl Into<String>,
    ) -> Result<Self> {
        let primary_hex = primary_hex.into();
        let secondary_hex = secondary_hex.into();
        for hex in [&primary_hex, &secondary_hex] {
            if !is_hex_colour(hex) {
                return Err(DriverError::Input(format!(
                    "bad hex colour {hex:?}; expected #RRGGBB"
                )));
            }
        }
        Ok(Self {
            name: name.into(),
            primary_hex,
            secondary_hex,
            font_family: font_family.into(),
            logo_path: None,
        })
    }
}

fn is_hex_colour(s: &str) -> bool {
    s.len() == 7 && s.starts_with('#') && s[1..].chars().all(|c| c.is_ascii_hexdigit())
}

/// A reference video as loaded: path + measured duration. No analysis yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reference {
    pub path: String,
    pub duration_ms: u64,
}

/// One rebuilt scene: the shot it rebuilds plus its Lane A scene spec.
#[derive(Debug, Clone, PartialEq)]
pub struct RebuiltScene {
    pub shot_index: usize,
    pub spec: SceneSpec,
}

/// The render plan: aspect ratio, fps, loudness target and the ffmpeg
/// command returned as data (the command is a plan — nothing is executed
/// by this module).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct RenderPlan {
    pub aspect: AspectRatio,
    pub fps: u32,
    pub frames: u64,
    pub loudness_lufs: i32,
    pub ffmpeg_command: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum AspectRatio {
    Wide169,
    Vertical916,
    Square11,
}

impl AspectRatio {
    pub fn dimensions(&self) -> (u32, u32) {
        match self {
            Self::Wide169 => (1920, 1080),
            Self::Vertical916 => (1080, 1920),
            Self::Square11 => (1080, 1080),
        }
    }

    pub fn name(&self) -> &'static str {
        match self {
            Self::Wide169 => "16:9",
            Self::Vertical916 => "9:16",
            Self::Square11 => "1:1",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub enum Stage {
    Idle,
    ReferenceLoaded,
    Analysed,
    MotionMdWritten,
    BrandApplied,
    ScenesBuilt,
    FrameChecked,
    Rendered,
    Delivered,
}

/// The recreate state machine.
#[derive(Debug, Clone)]
pub struct RecreateProject {
    pub stage: Stage,
    pub reference: Option<Reference>,
    pub motion_md: Option<MotionMd>,
    pub brand: Option<BrandKit>,
    pub scenes: Vec<RebuiltScene>,
    pub review: ReviewGate,
    pub render_plan: Option<RenderPlan>,
}

impl RecreateProject {
    pub fn new() -> Self {
        Self {
            stage: Stage::Idle,
            reference: None,
            motion_md: None,
            brand: None,
            scenes: Vec::new(),
            review: ReviewGate::new(8, 3).expect("bar 8, max 3 are valid"),
            render_plan: None,
        }
    }

    fn require(&self, stage: Stage, what: &str) -> Result<()> {
        if self.stage != stage {
            return Err(DriverError::Input(format!(
                "cannot {what} at stage {:?}; expected {:?}",
                self.stage, stage
            )));
        }
        Ok(())
    }

    /// Load a reference video. The duration must be measured (e.g. by
    /// ffprobe) and supplied by the caller.
    pub fn load_reference(&mut self, path: impl Into<String>, duration_ms: u64) -> Result<()> {
        self.require(Stage::Idle, "load a reference")?;
        if duration_ms == 0 {
            return Err(DriverError::Input("reference duration is 0 ms".to_string()));
        }
        self.reference = Some(Reference {
            path: path.into(),
            duration_ms,
        });
        self.stage = Stage::ReferenceLoaded;
        Ok(())
    }

    /// Record the shot breakdown. The shots are CALLER-SUPPLIED analysis
    /// (from a transcript, a scene detector, or hand notes). With no shot
    /// data this is `NotMeasured` — the breakdown is never invented.
    pub fn analyse(&mut self, shots: Vec<Shot>) -> Result<()> {
        self.require(Stage::ReferenceLoaded, "analyse the reference")?;
        if shots.is_empty() {
            return Err(DriverError::NotMeasured(
                "no shot data supplied: the reference breakdown was never measured".to_string(),
            ));
        }
        let reference = self.reference.as_ref().unwrap();
        let doc = MotionMd::from_shots(shots)?;
        if doc.total_ms() != reference.duration_ms {
            return Err(DriverError::Input(format!(
                "shot list covers {} ms but the reference is {} ms",
                doc.total_ms(),
                reference.duration_ms
            )));
        }
        self.motion_md = Some(doc);
        self.stage = Stage::Analysed;
        Ok(())
    }

    /// Serialise the breakdown to Motion.md text.
    pub fn write_motion_md(&mut self) -> Result<String> {
        self.require(Stage::Analysed, "write Motion.md")?;
        let text = self.motion_md.as_ref().unwrap().to_text();
        self.stage = Stage::MotionMdWritten;
        Ok(text)
    }

    /// Apply the brand kit to the remake.
    pub fn apply_brand(&mut self, brand: BrandKit) -> Result<()> {
        self.require(Stage::MotionMdWritten, "apply the brand kit")?;
        self.brand = Some(brand);
        self.stage = Stage::BrandApplied;
        Ok(())
    }

    /// Build one Lane A scene per shot. Each scene spec is validated
    /// (seekable, no render-time fetch, assets vendored).
    pub fn build_scenes(&mut self, specs: Vec<SceneSpec>) -> Result<()> {
        self.require(Stage::BrandApplied, "build scenes")?;
        let shots = &self.motion_md.as_ref().unwrap().shots;
        if specs.len() != shots.len() {
            return Err(DriverError::Input(format!(
                "need one scene per shot: {} shots, {} specs",
                shots.len(),
                specs.len()
            )));
        }
        for spec in &specs {
            spec.validate()?;
        }
        self.scenes = specs
            .into_iter()
            .enumerate()
            .map(|(i, spec)| RebuiltScene {
                shot_index: i + 1,
                spec,
            })
            .collect();
        self.stage = Stage::ScenesBuilt;
        Ok(())
    }

    /// Frame check from measured values only. No measurement means
    /// `NotMeasured`, never a fake pass.
    pub fn frame_check(&mut self, check: FrameCheck) -> Result<bool> {
        self.require(Stage::ScenesBuilt, "check frames")?;
        let ok = check.verified()?;
        if !ok {
            return Err(DriverError::Input(
                "frame check failed: measured frames differ from expected".to_string(),
            ));
        }
        self.stage = Stage::FrameChecked;
        Ok(true)
    }

    /// Record a review round (bar 8/10, max 3 rounds). The
    /// shared gate scores axes, so one round is one "review" axis.
    pub fn review_round(&mut self, score: u8) -> Result<bool> {
        let axis = AxisScore::new("review", score)?;
        self.review.record_round(vec![axis])?;
        Ok(self.review.passed())
    }

    /// Produce the render plan. Requires a passed review first; the plan
    /// is data (ffmpeg command), not an executed render.
    pub fn render_plan(&mut self, aspect: AspectRatio, fps: u32) -> Result<RenderPlan> {
        self.require(Stage::FrameChecked, "plan the render")?;
        if !self.review.passed() {
            return Err(DriverError::Input(
                "render refused: no review round scored 8/10 or higher yet".to_string(),
            ));
        }
        if fps == 0 {
            return Err(DriverError::Input("fps is 0".to_string()));
        }
        let total_ms = self.motion_md.as_ref().unwrap().total_ms();
        let frames = total_ms * u64::from(fps) / 1000;
        let (w, h) = aspect.dimensions();
        let plan = RenderPlan {
            aspect,
            fps,
            frames,
            loudness_lufs: -14,
            ffmpeg_command: format!(
                "ffmpeg -framerate {fps} -i frame_%04d.png -i audio.wav -c:v libx264 -pix_fmt yuv420p -s {w}x{h} -c:a aac -loudnorm=I=-14:TP=-1:LRA=11 -movflags +faststart out.mp4"
            ),
        };
        self.render_plan = Some(plan.clone());
        self.stage = Stage::Rendered;
        Ok(plan)
    }

    /// Deliver. Compares the remake's Motion.md against the reference's:
    /// any structural mismatch is reported, never silently accepted.
    pub fn deliver(&mut self, remake_md: &MotionMd) -> Result<Vec<usize>> {
        self.require(Stage::Rendered, "deliver")?;
        let reference = self.motion_md.as_ref().unwrap();
        let mismatches = compare(reference, remake_md);
        self.stage = Stage::Delivered;
        Ok(mismatches)
    }

    /// The reference breakdown as a Timeline v0.2 shape: one video track,
    /// one clip per shot, positions derived as a cumulative sum, never stored.
    pub fn timeline_clips(&self) -> Vec<(usize, TimeRangeMs)> {
        match &self.motion_md {
            Some(doc) => doc
                .shots
                .iter()
                .enumerate()
                .map(|(i, s)| (i + 1, s.range))
                .collect(),
            None => Vec::new(),
        }
    }
}

impl Default for RecreateProject {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Shot, Transition};
    use super::*;

    fn shots() -> Vec<Shot> {
        vec![
            Shot {
                range: TimeRangeMs::new(0, 2000).unwrap(),
                description: "Logo on black".to_string(),
                transition_in: Transition::Cut,
            },
            Shot {
                range: TimeRangeMs::new(2000, 5000).unwrap(),
                description: "Product spin".to_string(),
                transition_in: Transition::Fade,
            },
        ]
    }

    fn scene(fps: u32, frames: u64) -> SceneSpec {
        // DEDUP (Agent W): the shared SceneSpec; `frames` becomes a
        // duration (frames * 1000 / fps).
        let mut spec =
            SceneSpec::from_range("scene", 0, frames * 1000 / u64::from(fps), fps).unwrap();
        spec.html_path = Some("scene.html".to_string());
        spec.width = Some(1920);
        spec.height = Some(1080);
        spec
    }

    fn built_project() -> RecreateProject {
        let mut p = RecreateProject::new();
        p.load_reference("ref.mp4", 5000).unwrap();
        p.analyse(shots()).unwrap();
        p.write_motion_md().unwrap();
        p.apply_brand(BrandKit::new("Acme", "#111111", "#EEEEEE", "Inter").unwrap())
            .unwrap();
        p.build_scenes(vec![scene(30, 60), scene(30, 90)]).unwrap();
        p.frame_check(FrameCheck {
            expected_frames: 150,
            measured_frames: Some(150),
            first_mid_last_differ: Some(true),
        })
        .unwrap();
        p
    }

    #[test]
    fn full_flow_delivers_with_no_mismatches() {
        let mut p = built_project();
        assert!(p.review_round(9).unwrap());
        let plan = p.render_plan(AspectRatio::Vertical916, 30).unwrap();
        assert_eq!(plan.frames, 150);
        assert_eq!(plan.loudness_lufs, -14);
        assert!(plan.ffmpeg_command.contains("1080x1920"));
        let md = MotionMd::from_shots(shots()).unwrap();
        assert!(p.deliver(&md).unwrap().is_empty());
        assert_eq!(p.stage, Stage::Delivered);
    }

    #[test]
    fn stage_order_enforced() {
        let mut p = RecreateProject::new();
        assert!(p.analyse(shots()).is_err());
        p.load_reference("ref.mp4", 5000).unwrap();
        assert!(p.write_motion_md().is_err());
        assert!(p
            .apply_brand(BrandKit::new("A", "#000000", "#FFFFFF", "X").unwrap())
            .is_err());
    }

    #[test]
    fn analyse_without_shots_is_not_measured() {
        let mut p = RecreateProject::new();
        p.load_reference("ref.mp4", 5000).unwrap();
        let err = p.analyse(vec![]).unwrap_err();
        assert_eq!(err.mcp_kind(), "not_measured");
    }

    #[test]
    fn analyse_rejects_duration_mismatch() {
        let mut p = RecreateProject::new();
        p.load_reference("ref.mp4", 6000).unwrap();
        assert!(p.analyse(shots()).is_err());
    }

    #[test]
    fn brand_rejects_bad_hex() {
        assert!(BrandKit::new("A", "red", "#FFFFFF", "X").is_err());
        assert!(BrandKit::new("A", "#12345", "#FFFFFF", "X").is_err());
        assert!(BrandKit::new("A", "#123456", "#FFFFFF", "X").is_ok());
    }

    #[test]
    fn build_scenes_needs_one_spec_per_shot() {
        let mut p = RecreateProject::new();
        p.load_reference("ref.mp4", 5000).unwrap();
        p.analyse(shots()).unwrap();
        p.write_motion_md().unwrap();
        p.apply_brand(BrandKit::new("A", "#000000", "#FFFFFF", "X").unwrap())
            .unwrap();
        assert!(p.build_scenes(vec![scene(30, 60)]).is_err());
        let mut bad = scene(30, 60);
        bad.seekable = false;
        assert!(p.build_scenes(vec![scene(30, 60), bad]).is_err());
    }

    #[test]
    fn render_needs_passed_review() {
        let mut p = built_project();
        assert!(p.render_plan(AspectRatio::Wide169, 30).is_err());
        p.review_round(5).unwrap();
        assert!(p.render_plan(AspectRatio::Wide169, 30).is_err());
        p.review_round(8).unwrap();
        assert!(p.render_plan(AspectRatio::Wide169, 30).is_ok());
    }

    #[test]
    fn deliver_reports_mismatches() {
        let mut p = built_project();
        p.review_round(8).unwrap();
        p.render_plan(AspectRatio::Wide169, 30).unwrap();
        let mut other = shots();
        other[1].transition_in = Transition::Slide;
        let remake = MotionMd::from_shots(other).unwrap();
        assert_eq!(p.deliver(&remake).unwrap(), vec![2]);
    }

    #[test]
    fn timeline_clips_derive_positions() {
        let p = built_project();
        assert_eq!(
            p.timeline_clips(),
            vec![
                (1, TimeRangeMs::new(0, 2000).unwrap()),
                (2, TimeRangeMs::new(2000, 5000).unwrap()),
            ]
        );
    }

    #[test]
    fn aspect_dimensions() {
        assert_eq!(AspectRatio::Wide169.dimensions(), (1920, 1080));
        assert_eq!(AspectRatio::Vertical916.dimensions(), (1080, 1920));
        assert_eq!(AspectRatio::Square11.dimensions(), (1080, 1080));
    }
}
