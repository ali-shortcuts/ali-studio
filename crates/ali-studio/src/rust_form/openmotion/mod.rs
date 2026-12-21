//! Rust-form re-expression of the nexu-io/openmotion workflow shape.
//!
//! OpenMotion (nexu-io/openmotion) is an open-source agentic video studio:
//! a reference video is broken down into shots, the shot order / timing /
//! transitions are recorded in Motion.md, the shots are rebuilt as editable
//! HTML/CSS/JS motion graphics with the user's own brand kit, and the result
//! renders to MP4. This module is an ORIGINAL Rust re-expression of that
//! workflow's shape, built from the project's public description only.
//! It is NOT a port of the repo's code: the clone, the tarball and the
//! GitHub API all failed in this VM, so no repo file was ever read.
//! Licence is Apache-2.0 per secondary sources (NOT verified from the
//! LICENSE file itself — see INSTALL-REPORT.md).

pub mod motion_md;
pub mod recreate;
pub mod templates;

// DEDUP (Agent W merge, round 5): the local `ErrorKind` enum, the
// `OpenMotionError` struct (+ `Display` / `Error` impls), the local
// `Result<T>` alias, the local `TimeRangeMs`, the local `SceneSpec`,
// the local `PaidService` and the local `ReviewGate` are DROPPED.
// Errors are the crate's single `driver_common::DriverError`;
// `TimeRangeMs`, `PaidService`, `ReviewGate` and `SceneSpec` are the
// shared `rust_form` types. The local `SceneSpec` (html_path +
// width/height/fps/frames) maps onto the shared one: `frames` becomes
// a duration (`frames * 1000 / fps`), `no_network_fetch` becomes
// `fetches_at_render: false`. The local `PaidService::request()`
// becomes the shared `PaidService::refuse()`; the local gate's
// single-score rounds become shared single-axis rounds. `Shot`,
// `Transition` and `FrameCheck` stay here: `FrameCheck` is
// module-local by the same precedent as the other lanes'
// frame checks. This module is a re-expression of OpenMotion's
// workflow shape in Rust, NOT a port of its code. Licence:
// Apache-2.0 per secondary sources only — NOT verified from the
// LICENSE file itself, so no repo text or template is reused here.

use crate::driver_common::DriverError;
use crate::rust_form::{Result, SceneSpec, TimeRangeMs};
use recreate::{AspectRatio, BrandKit, RecreateProject, RenderPlan};
/// One shot of a reference video: its time range, a caller-supplied
/// description, and the transition into the next shot.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Shot {
    pub range: TimeRangeMs,
    pub description: String,
    /// Transition INTO this shot from the previous one ("cut" for shot 1).
    pub transition_in: Transition,
}

/// Transitions OpenMotion records in Motion.md. Unknown names are refused,
/// never guessed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Transition {
    Cut,
    Fade,
    Slide,
    Zoom,
    Wipe,
}

impl Transition {
    pub fn from_name(name: &str) -> Result<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "cut" => Ok(Self::Cut),
            "fade" => Ok(Self::Fade),
            "slide" => Ok(Self::Slide),
            "zoom" => Ok(Self::Zoom),
            "wipe" => Ok(Self::Wipe),
            other => Err(DriverError::Input(format!(
                "unknown transition {other:?}; known: cut, fade, slide, zoom, wipe"
            ))),
        }
    }

    pub fn name(&self) -> &'static str {
        match self {
            Self::Cut => "cut",
            Self::Fade => "fade",
            Self::Slide => "slide",
            Self::Zoom => "zoom",
            Self::Wipe => "wipe",
        }
    }
}

/// A frame check computed from MEASURED values only. No measurement means
/// `NotMeasured`, never a fake pass.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FrameCheck {
    pub expected_frames: u64,
    pub measured_frames: Option<u64>,
    pub first_mid_last_differ: Option<bool>,
}

impl FrameCheck {
    pub fn verified(&self) -> Result<bool> {
        let measured = self.measured_frames.ok_or_else(|| {
            DriverError::NotMeasured("frame count was never measured".to_string())
        })?;
        let differ = self.first_mid_last_differ.ok_or_else(|| {
            DriverError::NotMeasured("frame difference was never measured".to_string())
        })?;
        Ok(measured == self.expected_frames && differ)
    }
}

/// Request for the `openmotion` CLI / MCP tool.
///
/// The shot breakdown is caller-supplied analysis (from a
/// transcript, a scene detector, or hand notes) — never invented.
/// Paid BYOK generation (GPT Image, Seedance, Suno, ElevenLabs)
/// and the Cloud MCP connection are refused (`Unsupported`).
/// Licence: Apache-2.0 per secondary sources only, NOT verified
/// from the LICENSE file itself.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct OpenMotionRequest {
    #[serde(default)]
    pub template_id: Option<String>,
    #[serde(default)]
    pub slug: Option<String>,
    pub reference_path: String,
    pub reference_duration_ms: u64,
    pub shots: Vec<Shot>,
    pub brand: BrandKit,
    pub scenes: Vec<SceneSpec>,
    pub frame_check: FrameCheck,
    pub review_score: u8,
    pub aspect: String,
    pub fps: u32,
    /// Round 4 opt-in real render (default false = plan only).
    /// Caller media: `real_frames` or `real_clips` (+
    /// `real_transitions`) or a single `source_path` rendered
    /// whole; result carries measured `real_output`.
    #[serde(flatten)]
    pub real: crate::rust_form::real_render::RealRenderFields,
}

/// Result of an openmotion run.
#[derive(Debug, Clone, serde::Serialize)]
pub struct OpenMotionResult {
    #[serde(default)]
    pub project_id: Option<String>,
    pub motion_md: String,
    pub scenes_built: usize,
    pub review_passed: bool,
    pub render_plan: RenderPlan,
    pub mismatches: Vec<usize>,
    pub delivered: bool,
    /// Round 4: measured real render, present only when
    /// `execute_real` rendered caller media.
    #[serde(default)]
    pub real_output: Option<crate::rust_form::real_render::RealOutput>,
}

pub fn run_openmotion(req: OpenMotionRequest) -> Result<OpenMotionResult> {
    // Round 4 execute_real: caller media rendered for real;
    // default plan unchanged.
    let real_output = req.real.execute("openmotion")?;
    use templates::TemplateLibrary;
    let mut project_id = None;
    if let (Some(template_id), Some(slug)) = (&req.template_id, &req.slug) {
        // No library is bundled here: the template must be one of the
        // two shipped starters, named by id.
        let library = TemplateLibrary::new(vec![
            templates::Template {
                id: "product-launch".to_string(),
                name: "Product Launch".to_string(),
                description: "Hero + feature shots".to_string(),
                aspect: "16:9".to_string(),
            },
            templates::Template {
                id: "vertical-short".to_string(),
                name: "Vertical Short".to_string(),
                description: "9:16 remake starter".to_string(),
                aspect: "9:16".to_string(),
            },
        ]);
        project_id = Some(templates::create_project(&library, template_id, slug)?);
    }
    let mut project = RecreateProject::new();
    project.load_reference(&req.reference_path, req.reference_duration_ms)?;
    project.analyse(req.shots.clone())?;
    let motion_md = project.write_motion_md()?;
    project.apply_brand(req.brand)?;
    project.build_scenes(req.scenes)?;
    let scenes_built = project.scenes.len();
    project.frame_check(req.frame_check)?;
    let review_passed = project.review_round(req.review_score)?;
    let aspect = match req.aspect.as_str() {
        "16:9" => AspectRatio::Wide169,
        "9:16" => AspectRatio::Vertical916,
        "1:1" => AspectRatio::Square11,
        other => {
            return Err(DriverError::Input(format!(
                "unknown aspect {other:?}; known: 16:9, 9:16, 1:1"
            )))
        }
    };
    let render_plan = project.render_plan(aspect, req.fps)?;
    let remake = motion_md::MotionMd::from_shots(req.shots)?;
    let mismatches = project.deliver(&remake)?;
    Ok(OpenMotionResult {
            real_output,
        project_id,
        motion_md,
        scenes_built,
        review_passed,
        render_plan,
        mismatches,
        delivered: project.stage == recreate::Stage::Delivered,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_range_is_the_shared_type() {
        // DEDUP (Agent W): TimeRangeMs is the shared rust_form type now.
        assert!(TimeRangeMs::new(1000, 1000).is_err());
        assert!(TimeRangeMs::new(2000, 1000).is_err());
        assert_eq!(TimeRangeMs::new(0, 2000).unwrap().duration_ms(), 2000);
        let a = TimeRangeMs::new(0, 1000).unwrap();
        let b = TimeRangeMs::new(999, 2000).unwrap();
        let c = TimeRangeMs::new(1000, 2000).unwrap();
        assert!(a.overlaps(&b));
        assert!(!a.overlaps(&c));
    }

    #[test]
    fn transition_names_round_trip() {
        for name in ["cut", "fade", "slide", "zoom", "wipe"] {
            assert_eq!(Transition::from_name(name).unwrap().name(), name);
        }
        assert!(Transition::from_name("dissolve").is_err());
    }

    #[test]
    fn paid_services_all_refused() {
        // DEDUP (Agent W): the shared PaidService; GPT Image and
        // Seedance are not named variants there, so they are
        // `Other(..)` — refused the same way, never called.
        use crate::rust_form::PaidService;
        for svc in [
            PaidService::Other("GPT Image".to_string()),
            PaidService::Other("Seedance".to_string()),
            PaidService::Suno,
            PaidService::ElevenLabs,
        ] {
            assert_eq!(svc.refuse().mcp_kind(), "unsupported");
        }
    }

    #[test]
    fn review_gate_bar_and_rounds() {
        // DEDUP (Agent W): the shared ReviewGate with single-axis
        // rounds (one "review" axis per round). Same behaviour: a
        // round passes only at >= 8, max 3 rounds.
        use crate::rust_form::{AxisScore, ReviewGate};
        let mut gate = ReviewGate::new(8, 3).unwrap();
        gate.record_round(vec![AxisScore::new("review", 6).unwrap()])
            .unwrap();
        assert!(!gate.passed());
        gate.record_round(vec![AxisScore::new("review", 8).unwrap()])
            .unwrap();
        assert!(gate.passed());
        gate.record_round(vec![AxisScore::new("review", 9).unwrap()])
            .unwrap();
        assert!(gate
            .record_round(vec![AxisScore::new("review", 9).unwrap()])
            .is_err());
    }

    #[test]
    fn frame_check_needs_measurement() {
        let unmeasured = FrameCheck {
            expected_frames: 60,
            measured_frames: None,
            first_mid_last_differ: None,
        };
        assert_eq!(
            unmeasured.verified().unwrap_err().mcp_kind(),
            "not_measured"
        );
        let ok = FrameCheck {
            expected_frames: 60,
            measured_frames: Some(60),
            first_mid_last_differ: Some(true),
        };
        assert_eq!(ok.verified().unwrap(), true);
        let bad = FrameCheck {
            expected_frames: 60,
            measured_frames: Some(59),
            first_mid_last_differ: Some(true),
        };
        assert_eq!(bad.verified().unwrap(), false);
    }

    #[test]
    fn scene_spec_validation() {
        // DEDUP (Agent W): the shared SceneSpec; `frames` becomes a
        // duration (60 frames @30 fps = 2000 ms).
        use crate::rust_form::SceneSpec;
        let mut base = SceneSpec::from_range("scene", 0, 2000, 30).unwrap();
        base.html_path = Some("scene.html".to_string());
        base.width = Some(1920);
        base.height = Some(1080);
        assert!(base.validate().is_ok());
        let mut not_seekable = base.clone();
        not_seekable.seekable = false;
        assert!(not_seekable.validate().is_err());
        let mut fetches = base.clone();
        fetches.fetches_at_render = true;
        assert!(fetches.validate().is_err());
    }
}
