//! Lottie author wrapper (Agent AA, round 8).
//!
//! Rust-form workflow shape only — NOT a port of diffusionstudio/lottie's
//! code (MIT: a Skill + SolidJS/CanvasKit player that authors Lottie JSON
//! and exports a zip of `lottie.json` + images + fonts; it has NO video
//! export of its own). No repo text was copied; no repo code was run.
//!
//! The adapted form is the Lane A job: the Lottie scene becomes a
//! seekable render (`seek(frame)` via the LIGHT player build only,
//! screenshot per frame in headless Chrome, MP4 via ffmpeg) — proven by
//! the per-tool agent with its own minimal scene (60 frames, 640x360
//! @30fps, out.mp4 exactly 2.000 s, determinism true).
//!
//! DEDUP at merge: the work dir's own `ErrorKind` (7 kinds) and
//! `LottieError` struct were dropped for the crate's single
//! `driver_common::DriverError`. The work dir's `SceneSpec` stays
//! module-local: it is the Lottie project/scene/asset contract,
//! genuinely different from the shared Lane A `rust_form::SceneSpec`.
//!
//! Safety rules, from the skill itself and from the lottie-web agent:
//! - Lottie expressions are NEVER executed. Any `"x"` expression string
//!   in the JSON is refused as `Unsupported`.
//! - Only the light player build is used (`lottie_light`, 0 `eval(`
//!   occurrences on v5.13.0). The full `lottie.js` build is refused.
//! - Assets must be local files next to the scene (bare filenames).
//!   Remote URLs are refused as `Input`.

pub mod lottie;
pub mod render;

use crate::rust_form::Result;
use lottie::{LottieDoc, LottieJob, LottieScene, SceneSpec};
use render::RenderPlan;

/// One Lottie author run: brief -> author -> validate JSON -> frame
/// check (caller-measured frame count) -> render -> review (bar 8/10)
/// -> deliver -> export zip plan + Lane A render plan.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct LottieAuthorRequest {
    pub doc: LottieDoc,
    pub scene: SceneSpec,
    /// Raw Lottie JSON text to scan for expressions / remote assets.
    /// Absent: no scan runs (the doc is still validated structurally).
    #[serde(default)]
    pub json_text: Option<String>,
    /// Caller-measured frame count from a probe render. Absent: the
    /// frame check refuses `NotMeasured`, never a fake pass.
    #[serde(default)]
    pub measured_frames: Option<u32>,
    /// Review score 0..=10; delivery needs >= 8.
    pub review_score: u8,
    /// Output path for the Lane A render plan.
    pub output: String,

    /// Round 3 opt-in real render (default false = plan only).
    /// Caller media: `real_frames` (animation stills) or
    /// `real_clips` (timeline ranges, with `real_transitions`)
    /// or a single `source_path` rendered whole.
    #[serde(default)]
    pub execute_real: bool,
    #[serde(default)]
    pub source_path: Option<String>,
    #[serde(default)]
    pub output_path: Option<String>,
    #[serde(default)]
    pub work_dir: Option<String>,
    #[serde(default)]
    pub real_frames: Vec<crate::rust_form::real_render::RealFrame>,
    #[serde(default)]
    pub real_clips: Vec<crate::rust_form::real_render::RealClip>,
    #[serde(default)]
    pub real_transitions: Vec<crate::rust_form::real_render::RealTransition>,
    #[serde(default)]
    pub audio_path: Option<String>,
    #[serde(default)]
    pub real_width: Option<u32>,
    #[serde(default)]
    pub real_height: Option<u32>,
    #[serde(default)]
    pub real_vertical: bool,
    #[serde(default)]
    pub real_effects: Vec<crate::rust_form::real_render::RealEffect>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct LottieAuthorResult {
    pub state: String,
    pub frames: u32,
    pub duration_ms: u64,
    pub zip_files: Vec<String>,
    pub render: RenderPlan,

    #[serde(default)]
    pub real_output: Option<crate::rust_form::real_render::RealOutput>,
}

pub fn run_lottie_author(req: LottieAuthorRequest) -> Result<LottieAuthorResult> {
    // Round 3 execute_real: caller frames/clips/source rendered
    // for real via the shared renderer; default plan unchanged.
    let real_output = crate::rust_form::real_render::execute_generic(
        "lottie-author", req.execute_real, &req.source_path, &req.output_path,
        &req.work_dir, &req.real_frames, &req.real_clips,
        &req.real_transitions, &req.audio_path, req.real_width,
        req.real_height, req.real_vertical, &req.real_effects)?;
    let scene = LottieScene {
        doc: req.doc,
        spec: req.scene,
    };
    let mut job = LottieJob::new();
    job.brief()?;
    job.author(scene.clone())?;
    job.validate_json(req.json_text.as_deref().unwrap_or("{}"))?;
    job.frame_check(req.measured_frames)?;
    job.render()?;
    job.review(req.review_score)?;
    job.deliver()?;
    let zip_files = job.export_zip_plan()?;
    let render = RenderPlan::new(&scene, req.output)?;
    Ok(LottieAuthorResult {
        state: "Delivered".to_string(),
        frames: scene.frames(),
        duration_ms: scene.doc.duration_ms(),
        zip_files,
        render,
            real_output,
    })
}

#[cfg(test)]
mod wrapper_tests {
    use super::*;
    use crate::rust_form::lottie_author::lottie::{LottieDoc, SceneSpec};

    fn sample_request() -> LottieAuthorRequest {
        LottieAuthorRequest {
            doc: LottieDoc {
                version: "5.7.4".to_string(),
                fps: 30.0,
                in_point: 0.0,
                out_point: 60.0,
                width: 640,
                height: 360,
                layer_count: 2,
            },
            scene: SceneSpec {
                project: "promo".to_string(),
                scene: "scene-1".to_string(),
                lottie_path: "public/projects/promo/scene-1/lottie.json".to_string(),
                images: vec!["logo.svg".to_string()],
                fonts: vec![],
            },
            json_text: Some("{}".to_string()),
            measured_frames: Some(60),
            review_score: 9,
            output: "out.mp4".to_string(),
                    execute_real: false, source_path: None, output_path: None,
            work_dir: None, real_frames: Vec::new(), real_clips: Vec::new(),
            real_transitions: Vec::new(), audio_path: None,
            real_width: None, real_height: None, real_vertical: false, real_effects: Vec::new(),
}
    }

    #[test]
    fn lottie_author_delivers_with_zip_and_render_plan() {
        let r = run_lottie_author(sample_request()).unwrap();
        assert_eq!(r.state, "Delivered");
        assert_eq!(r.frames, 60);
        assert_eq!(r.duration_ms, 2000);
        assert_eq!(
            r.zip_files,
            vec!["animations/scene-1.json", "images/logo.svg"]
        );
        assert_eq!(r.render.player, render::PlayerBuild::Light);
        assert!(r.render.silent_audio);
    }

    #[test]
    fn lottie_author_expression_json_is_refused() {
        let mut req = sample_request();
        req.json_text = Some(
            r#"{"layers":[{"ks":{"p":{"k":[{"x":"$bm_mul(time, 100)"}]}}}]}"#.to_string(),
        );
        let err = run_lottie_author(req).unwrap_err();
        assert_eq!(err.mcp_kind(), "unsupported");
        assert!(err.message().contains("expression"));
    }

    #[test]
    fn lottie_author_unmeasured_frames_are_not_measured() {
        let mut req = sample_request();
        req.measured_frames = None;
        assert_eq!(
            run_lottie_author(req).unwrap_err().mcp_kind(),
            "not_measured"
        );
    }

    #[test]
    fn lottie_author_low_review_blocks_delivery() {
        let mut req = sample_request();
        req.review_score = 7;
        assert_eq!(run_lottie_author(req).unwrap_err().mcp_kind(), "input");
    }
}
