//! Lottie player wrapper (Agent AB, round 9).
//!
//! Rust-form workflow shape only — NOT a port of airbnb/lottie-web's
//! code (MIT). Built from the lottie-web player workflow shape (seekable
//! player, light vs full build, frame check, Lane A render plan)
//! re-expressed in original Rust; no repo text was copied and no repo
//! code was run, installed, or built here. This module is the *player*
//! side: it validates a Lottie doc, plans a seekable Lane A render, and
//! verifies it from caller-measured frames. Authoring a Lottie doc is
//! the separate `lottie_author` module (Agent AA, diffusionstudio/lottie
//! shape); the two share only the light-build rule.
//!
//! The shape: load a Lottie JSON (header validation only) -> a player
//! (SVG / canvas / HTML, default SVG) -> a frame check on
//! caller-measured frames and duration -> a render plan (headless
//! Chrome + ffmpeg, light build only) -> a review gate (bar 8/10, max
//! 3 rounds — a pass consumes no round, the 3rd failed round is
//! `Unsupported`) -> deliver, verified from measurements only.
//!
//! DEDUP at merge: the work dir's own `LottieError` enum (Input /
//! Unsupported / NotMeasured) and its `Result` alias were dropped for
//! `driver_common::DriverError` and `rust_form::Result`. The work dir's
//! local `ReviewGate` was dropped for the crate's shared
//! `rust_form::ReviewGate` (same bar-8 / 3-round semantics; the
//! pass-consumes-no-round rule is preserved in `LottieJob::review_round`,
//! and the 3rd failed round is `Unsupported`). The work dir's own
//! `LottieDoc` / `Player` / `RenderPlan` / `FrameCheck` are kept — they
//! are the player shape, not duplicates of `lottie_author`'s authoring
//! shape. `LOTTIE_WEB_VERSION` and `LIGHT_BUILDS` are re-exported here;
//! `PRODUCT_NAME` is not (the crate owns it once).
//!
//! Honest refusals, never faked: the **full** lottie build is refused
//! `Unsupported` — it contains one `eval(` (verified in the work dir),
//! the light build contains zero, and only the light build may render
//! untrusted JSON; expressions (`"x"` strings in the JSON) are refused
//! `Unsupported`; remote asset URLs are refused `Input` (assets must be
//! bare filenames, vendored locally); a frame check whose measurements
//! do not match the plan delivers nothing (`verified: false`,
//! `delivered: false`), never a guessed pass.

pub mod doc;
pub mod job;
pub mod player;
pub mod render;

use crate::driver_common::DriverError;
use crate::rust_form::Result;

pub use doc::LottieDoc;
pub use job::{LottieJob, LottieJobStage};
pub use player::{Build, Player, PlayerState, Renderer};
pub use render::{FrameCheck, RenderPlan};

/// Pinned lottie-web version (the last maintained release; the project
/// stalled 2024-11-19 — pin 5.13.0, evaluate a maintained fork).
pub const LOTTIE_WEB_VERSION: &str = "5.13.0";

/// The three light builds (no `eval(`); the full build is refused.
pub const LIGHT_BUILDS: [&str; 3] = ["lottie_light.js", "lottie_light.min.js", "lottie_light_svg.js"];

/// One Lottie player run: load -> frame check -> rendered -> deliver.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct LottiePlayerRequest {
    /// Raw Lottie JSON text (scanned for expressions / remote assets).
    pub json_text: String,
    /// Renderer: svg | canvas | html.
    pub renderer: String,
    /// Output path for the Lane A render plan.
    pub output: String,
    /// Frame file pattern for the render plan (e.g. "frame_%04d.png").
    pub frame_pattern: String,
    /// Caller-measured frame count from a probe render.
    pub measured_frames: u32,
    /// Caller-measured output duration in ms.
    pub measured_duration_ms: f64,
    /// Review score 0..=10 (pass needs >= 8).
    pub review_score: u8,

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
pub struct LottiePlayerResult {
    pub state: String,
    pub frames: u32,
    pub duration_ms: f64,
    /// "light" — the full build is refused.
    pub build: String,
    pub renderer: String,
    pub ffmpeg_command: String,
    pub verified: bool,
    pub delivered: bool,

    #[serde(default)]
    pub real_output: Option<crate::rust_form::real_render::RealOutput>,
}

pub fn run_lottie_player(req: LottiePlayerRequest) -> Result<LottiePlayerResult> {
    // Round 3 execute_real: caller frames/clips/source rendered
    // for real via the shared renderer; default plan unchanged.
    let real_output = crate::rust_form::real_render::execute_generic(
        "lottie-player", req.execute_real, &req.source_path, &req.output_path,
        &req.work_dir, &req.real_frames, &req.real_clips,
        &req.real_transitions, &req.audio_path, req.real_width,
        req.real_height, req.real_vertical, &req.real_effects)?;
    let renderer = match req.renderer.as_str() {
        "svg" => Renderer::Svg,
        "canvas" => Renderer::Canvas,
        "html" => Renderer::Html,
        other => {
            return Err(DriverError::Input(format!(
                "unknown lottie renderer {other:?} (want svg|canvas|html)"
            )))
        }
    };
    let mut job = LottieJob::new(renderer);
    job.load(&req.json_text)?;
    let doc = job.doc.clone().unwrap();
    job.frame_check(&req.output, &req.frame_pattern)?;
    let plan = job.plan.clone().unwrap();
    job.rendered()?;
    let expected = FrameCheck::new(plan.frames.len() as u32, plan.duration_ms());
    let check = expected.with_measurements(req.measured_frames, req.measured_duration_ms);
    let verified = check.verified().unwrap_or(false);
    let delivered = job.deliver(req.review_score, &check)?;
    let build = match job.player.as_ref().map(|p| p.build) {
        Some(Build::Light) => "light".to_string(),
        Some(Build::Full) => "full".to_string(),
        None => "none".to_string(),
    };
    let _ = doc;
    Ok(LottiePlayerResult {
        state: format!("{:?}", job.stage),
        frames: plan.frames.len() as u32,
        duration_ms: plan.duration_ms(),
        build,
        renderer: format!("{:?}", job.renderer),
        ffmpeg_command: plan.ffmpeg_command.clone(),
        verified,
        delivered,
            real_output,
    })
}

#[cfg(test)]
mod wrapper_tests {
    use super::*;

    const DOC_JSON: &str = r#"{
        "v": "5.12.2", "fr": 30, "ip": 0, "op": 60, "w": 640, "h": 360,
        "layers": [
            { "ty": 4, "nm": "bg", "shapes": [] },
            { "ty": 4, "nm": "title", "shapes": [] }
        ],
        "assets": []
    }"#;

    fn sample_request() -> LottiePlayerRequest {
        LottiePlayerRequest {
            json_text: DOC_JSON.to_string(),
            renderer: "svg".to_string(),
            output: "lottie.mp4".to_string(),
            frame_pattern: "frame_%04d.png".to_string(),
            measured_frames: 60,
            measured_duration_ms: 2000.0,
            review_score: 9,
                    execute_real: false, source_path: None, output_path: None,
            work_dir: None, real_frames: Vec::new(), real_clips: Vec::new(),
            real_transitions: Vec::new(), audio_path: None,
            real_width: None, real_height: None, real_vertical: false, real_effects: Vec::new(),
}
    }

    #[test]
    fn lottie_player_delivers_sample() {
        let r = run_lottie_player(sample_request()).unwrap();
        assert_eq!(r.state, "Delivered");
        assert_eq!(r.frames, 60);
        assert!((r.duration_ms - 2000.0).abs() < 1e-9);
        assert_eq!(r.build, "light");
        assert_eq!(r.renderer, "Svg");
        assert!(r.ffmpeg_command.contains("lottie.mp4"));
        assert!(r.verified && r.delivered);
    }

    #[test]
    fn lottie_player_expression_refused() {
        let mut req = sample_request();
        req.json_text = DOC_JSON.replace("\"shapes\": []", "\"x\": \"[1, 2]\"");
        assert_eq!(
            run_lottie_player(req).unwrap_err().mcp_kind(),
            "unsupported"
        );
    }

    #[test]
    fn lottie_player_unmeasured_refused() {
        // Zero measured frames / duration is a failed frame check, not
        // an error: the job records verified=false and delivers nothing.
        let mut req = sample_request();
        req.measured_frames = 0;
        req.measured_duration_ms = 0.0;
        let r = run_lottie_player(req).unwrap();
        assert_eq!(r.state, "Rendered");
        assert!(!r.verified);
        assert!(!r.delivered);
    }
}
