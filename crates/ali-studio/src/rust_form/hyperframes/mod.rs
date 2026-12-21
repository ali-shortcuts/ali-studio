//! HyperFrames wrapper (Agent AB, round 9).
//!
//! Rust-form workflow shape only — NOT a port of heygen-com/hyperframes'
//! code (Apache-2.0). Built from the README read as page text; the repo
//! itself was never cloned, installed, built, or run here. No repo text
//! was copied; no repo code was run.
//!
//! The shape: a video is an HTML composition with `data-*` timing
//! attributes; seekable animations (GSAP paused timeline, CSS, Lottie,
//! Three.js, Anime.js, WAAPI, custom frame adapter) are driven by
//! `seek(t)`; the renderer screenshots each frame in headless Chrome and
//! encodes with FFmpeg — the Lane A shape vawe / frame-motion /
//! claude-motion-design already proved (deterministic 2.000 s renders).
//! This wrapper produces the production-loop plan only; the render
//! itself is `render::render` for callers that already have the tools.
//!
//! DEDUP at merge: the work dir's own `ErrorKind` (7 kinds) +
//! `HyperframesError` struct were dropped for the crate's single
//! `driver_common::DriverError`. The work dir's `Result` alias is the
//! crate's `rust_form::Result` now. `Composition` / `Clip` / `SeekAdapter`
//! / `Review` / `DesignTokens` gained serde derives so the CLI/MCP
//! request can carry them; nothing else about them changed.
//!
//! Honest refusals, never faked: wall-clock animation (`seekable:
//! false`) and render-time CDN fetches are refused by lint as input
//! errors (the adapter's own `validate()` names them `unsupported`);
//! cloud / Lambda render, Studio Pro features and `share` stay
//! `Unsupported` (paid / account-gated); a composition with lint errors
//! blocks; delivery needs a caller-measured output duration within 0.15 s,
//! else `NotMeasured`.

pub mod composition;
pub mod frame_md;
pub mod lint;
pub mod project;
pub mod render;
pub mod seek;
pub mod skills;

use crate::rust_form::Result;
use composition::Composition;
use frame_md::DesignTokens;
use project::{HyperframesProject, Review};
use render::RenderPlan;
use seek::SeekAdapter;
use skills::{add_block, route_skill};
use std::path::PathBuf;

/// One HyperFrames run: brief -> compose -> lint -> preview -> frame
/// check -> review -> render plan -> deliver.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HyperframesRequest {
    pub brief: String,
    pub composition: Composition,
    /// Seek adapters bound to the composition (GSAP needs a timeline id).
    #[serde(default)]
    pub adapters: Vec<SeekAdapter>,
    /// Caller-measured frame hashes (time_s -> hash) for the frame check.
    #[serde(default)]
    pub frame_hashes: Vec<(f64, String)>,
    /// Review scores (7 axes, 1..=10 each); every axis needs >= 8.
    pub review: Review,
    /// Optional frame.md design tokens (web -> frame translation).
    #[serde(default)]
    pub design_tokens: Option<DesignTokens>,
    /// Optional skill to route (`hyperframes`, `media-use`, ...).
    #[serde(default)]
    pub skill: Option<String>,
    /// Optional README-named catalog block to add.
    #[serde(default)]
    pub block: Option<String>,
    /// Composition HTML page for the Lane A render plan.
    pub html: String,
    /// Output MP4 for the Lane A render plan.
    pub out: String,
    /// Render frame rate (1..=120).
    pub fps: u32,
    /// Caller-measured output duration in seconds for delivery.
    #[serde(default)]
    pub measured_s: Option<f64>,
    /// Round 4 opt-in real render (default false = plan only).
    /// Caller media: `real_frames` or `real_clips` (+
    /// `real_transitions`) or a single `source_path` rendered
    /// whole; result carries measured `real_output`.
    #[serde(flatten)]
    pub real: crate::rust_form::real_render::RealRenderFields,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HyperframesResult {
    pub state: String,
    pub clips: usize,
    pub frames: u32,
    pub duration_s: f64,
    pub fps: u32,
    pub width: u32,
    pub height: u32,
    pub html: String,
    pub out: String,
    /// Lint findings as `severity rule: message` (errors block).
    pub findings: Vec<String>,
    pub review_passed: bool,
    /// frame.md scale (frame_width / 1440), when tokens were supplied.
    #[serde(default)]
    pub frame_scale: Option<f64>,
    /// Routed skill's use-when summary, when requested.
    #[serde(default)]
    pub skill: Option<String>,
    /// Added catalog block's description, when requested.
    #[serde(default)]
    pub block: Option<String>,
    /// Round 4: measured real render, present only when
    /// `execute_real` rendered caller media.
    #[serde(default)]
    pub real_output: Option<crate::rust_form::real_render::RealOutput>,
}

pub fn run_hyperframes(req: HyperframesRequest) -> Result<HyperframesResult> {
    // Round 4 execute_real: caller media rendered for real;
    // default plan unchanged.
    let real_output = req.real.execute("hyperframes")?;
    let mut project = HyperframesProject::new(req.brief)?;
    project.compose(req.composition.clone(), req.adapters)?;
    let findings: Vec<String> = project
        .lint()?
        .iter()
        .map(|f| format!("{:?} {}: {}", f.severity, f.rule, f.message))
        .collect();
    project.preview()?;
    project.frame_check(req.frame_hashes)?;
    let review_passed = project.review(req.review)?;
    let frame_scale = match req.design_tokens {
        Some(tokens) => Some(tokens.to_frame(req.composition.width)?.scale),
        None => None,
    };
    let skill = match req.skill {
        Some(name) => Some(route_skill(&name)?.use_when.to_string()),
        None => None,
    };
    let block = match req.block {
        Some(name) => Some(add_block(&name)?.description.to_string()),
        None => None,
    };
    project.plan_render(PathBuf::from(&req.html), PathBuf::from(&req.out), req.fps)?;
    let plan: RenderPlan = project.render_plan.clone().unwrap();
    project.deliver(req.measured_s)?;
    Ok(HyperframesResult {
            real_output,
        state: format!("{:?}", project.stage),
        clips: req.composition.clips.len(),
        frames: plan.frame_count(),
        duration_s: plan.duration_s,
        fps: plan.fps,
        width: plan.width,
        height: plan.height,
        html: req.html,
        out: req.out,
        findings,
        review_passed,
        frame_scale,
        skill,
        block,
    })
}

#[cfg(test)]
mod wrapper_tests {
    use super::*;
    use crate::rust_form::hyperframes::composition::{Clip, ClipKind};

    fn sample_request() -> HyperframesRequest {
        let mut comp = Composition::new("launch", 1920, 1080, 6.0).unwrap();
        comp.add_clip(
            Clip::new(ClipKind::Video, 0.0, 6.0, 0)
                .unwrap()
                .with_id("intro")
                .with_src("intro.mp4"),
        )
        .unwrap();
        comp.add_clip(Clip::new(ClipKind::Text, 1.0, 4.0, 1).unwrap().with_id("title"))
            .unwrap();
        comp.add_clip(
            Clip::new(ClipKind::Audio, 0.0, 6.0, 2)
                .unwrap()
                .with_src("music.wav")
                .with_volume(0.5)
                .unwrap(),
        )
        .unwrap();
        HyperframesRequest {
            real: Default::default(),
            brief: "10-second product intro".to_string(),
            composition: comp,
            adapters: vec![
                SeekAdapter::new(seek::AdapterKind::Gsap).with_timeline("launch"),
            ],
            frame_hashes: vec![
                (0.0, "hash-0".to_string()),
                (3.0, "hash-3".to_string()),
                (5.9, "hash-59".to_string()),
            ],
            review: Review {
                hook: 9,
                readability: 9,
                motion_quality: 8,
                continuity: 8,
                rhythm: 9,
                originality: 8,
                ending: 8,
            },
            design_tokens: Some(
                DesignTokens::new(
                    vec!["#FFD400".to_string(), "#111111".to_string()],
                    vec![16.0, 48.0],
                    8.0,
                    "Inter",
                )
                .unwrap(),
            ),
            skill: Some("/hyperframes".to_string()),
            block: Some("flash-through-white".to_string()),
            html: "index.html".to_string(),
            out: "out.mp4".to_string(),
            fps: 30,
            measured_s: Some(6.0),
        }
    }

    #[test]
    fn hyperframes_delivers_readme_example() {
        let r = run_hyperframes(sample_request()).unwrap();
        assert_eq!(r.state, "Delivered");
        assert_eq!(r.clips, 3);
        assert_eq!(r.frames, 180);
        assert!(r.findings.is_empty());
        assert!(r.review_passed);
        assert!((r.frame_scale.unwrap() - 4.0 / 3.0).abs() < 1e-9);
        assert!(r.skill.as_deref().unwrap().contains("Read first"));
        assert_eq!(r.block.as_deref().unwrap(), "shader transition");
    }

    #[test]
    fn hyperframes_wall_clock_adapter_refused() {
        // The project flow surfaces a non-seekable adapter as a lint
        // ERROR finding, so lint() refuses with `input` (the adapter's
        // own validate() would say `unsupported`).
        let mut req = sample_request();
        let mut adapter = SeekAdapter::new(seek::AdapterKind::ThreeJs);
        adapter.seekable = false;
        req.adapters = vec![adapter];
        assert_eq!(run_hyperframes(req).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn hyperframes_missing_src_blocks_lint() {
        let mut req = sample_request();
        let mut comp = Composition::new("x", 1920, 1080, 2.0).unwrap();
        comp.add_clip(Clip::new(ClipKind::Video, 0.0, 2.0, 0).unwrap())
            .unwrap();
        req.composition = comp;
        req.frame_hashes = vec![(0.0, "a".to_string())];
        assert_eq!(run_hyperframes(req).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn hyperframes_unmeasured_delivery_refused() {
        let mut req = sample_request();
        req.measured_s = None;
        assert_eq!(
            run_hyperframes(req).unwrap_err().mcp_kind(),
            "not_measured"
        );
    }
}
