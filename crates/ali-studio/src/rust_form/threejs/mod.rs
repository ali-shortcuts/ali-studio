//! Three.js skills wrapper (Agent AB, round 9).
//!
//! Rust-form workflow shape only — NOT a port of CloudAI-X/threejs-skills'
//! code (MIT). Built from the 13-skill pack's workflow shape (seekable
//! scene spec, skill routing, Lane A render plan) re-expressed in
//! original Rust; no repo text was copied and no repo code was run,
//! installed, or built here. The pack is a Skill pack (Markdown
//! instructions), not a renderer — this module models its shape: a scene
//! spec that must be seekable, a source scan for wall-clock patterns, a
//! frame check on caller-measured frames, a review gate, and a Lane A
//! render plan.
//!
//! The shape: build a scene (three@0.186.1, vendored locally; WebGL2 via
//! SwiftShader in the work dir — the real render stays in the work dir,
//! the crate gets the plan) -> validate the source against the banned
//! wall-clock patterns -> frame check on caller-measured frames ->
//! render plan (headless Chrome + ffmpeg, exact command as data) ->
//! review (bar 8/10, max 3 rounds — the 3rd failed round itself is the
//! cancelling error, `Input`) -> deliver. The 13 skills are data:
//! 7 fit Lane A fully, 6 are refused (live user / WebGPU / React /
//! remote asset).
//!
//! DEDUP at merge: the work dir's own `ThreeError` struct and its
//! `Result` alias were dropped for the crate's single
//! `driver_common::DriverError` and `rust_form::Result`. The work dir's
//! local `ReviewGate` was dropped for the crate's shared
//! `rust_form::ReviewGate` (same bar-8 / 3-round semantics; the
//! three.js rule is preserved on top: the 3rd failed round itself is
//! the cancelling error, `Input`). `Vec3` / `GeometryKind` /
//! `MaterialKind` / `Light` / `LightKind` / `Camera` / `CameraKind` /
//! `Interpolation` / `KeyframeTrack` / `ProceduralMotion` / `Mesh` /
//! `LocalAsset` / `AssetKind` / `FrameCheck` gained serde derives so
//! the CLI/MCP request can carry them. The three.js-local
//! `KeyframeTrack` (per-property keyframes with `Interpolation`) is NOT
//! the crate's shared `rust_form::KeyframeTrack` — different shapes,
//! both kept. `ThreeScene.three_version` is `&'static str` and cannot
//! be deserialized, so the wrapper builds the scene from an input
//! struct instead of deserializing it directly.
//!
//! Honest refusals, never faked: wall-clock loops, `requestAnimationFrame`
//! without a seek, `Date.now()`, unseeded randomness, and CDN loads of
//! three.js are refused `Input` (the source scan names the pattern);
//! a frame check with no measurements is `NotMeasured`; the 6 refused
//! skills are recorded as refusals, never rendered; the real WebGL2
//! render is not done by this crate (no GPU / no SwiftShader here) —
//! the crate produces the plan only.

pub mod render;
pub mod scene;
pub mod seek;
pub mod skills;

use crate::driver_common::DriverError;
use crate::rust_form::Result;

pub use render::{FrameCheck, JobStage, RenderPlan, ThreeJob, CHROME_FLAGS, THREE_VERSION, VENDOR_PATH};
pub use scene::{
    AssetKind, Camera, CameraKind, GeometryKind, Interpolation, KeyframeTrack, Light, LightKind,
    LocalAsset, MaterialKind, Mesh, ProceduralMotion, ThreeScene, Vec3,
};
pub use seek::{validate_source, MixerSeek, SeekContract};
pub use skills::{full_fit_skills, refused_skills, route_skill, LaneFit, Skill, SKILLS};

/// One three.js run: build scene -> validate source -> frame check ->
/// render plan -> review -> deliver.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ThreeJsRequest {
    /// Scene input {name, duration_ms, fps, width, height, camera,
    /// lights, meshes, assets}.
    pub scene: ThreeSceneInput,
    /// Scene source text, scanned for wall-clock patterns.
    pub source: String,
    /// Frame check {expected_frames, expected_duration_ms, measured_*}.
    pub frame_check: FrameCheck,
    /// Output path for the Lane A render plan.
    pub output: String,
    /// Review scores 0..=10; a pass needs >= 8 and ends the loop.
    #[serde(default)]
    pub review_scores: Vec<u8>,
    /// Refusals to record (e.g. "live user", "WebGPU").
    #[serde(default)]
    pub refusals: Vec<String>,
    /// Round 4 opt-in real render (default false = plan only).
    /// Caller media: `real_frames` or `real_clips` (+
    /// `real_transitions`) or a single `source_path` rendered
    /// whole; result carries measured `real_output`.
    #[serde(flatten)]
    pub real: crate::rust_form::real_render::RealRenderFields,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ThreeSceneInput {
    pub name: String,
    pub duration_ms: u64,
    pub fps: u32,
    pub width: u32,
    pub height: u32,
    pub camera: Camera,
    #[serde(default)]
    pub lights: Vec<Light>,
    #[serde(default)]
    pub meshes: Vec<Mesh>,
    #[serde(default)]
    pub assets: Vec<LocalAsset>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ThreeJsResult {
    pub state: String,
    pub frames: u64,
    pub duration_ms: u64,
    pub ffmpeg_command: String,
    /// Draw calls from the frame check, when measured.
    #[serde(default)]
    pub draw_calls: Option<u64>,
    /// Triangles from the frame check, when measured.
    #[serde(default)]
    pub triangles: Option<u64>,
    pub delivered: bool,
    pub refusals: Vec<String>,
    /// Round 4: measured real render, present only when
    /// `execute_real` rendered caller media.
    #[serde(default)]
    pub real_output: Option<crate::rust_form::real_render::RealOutput>,
}

pub fn run_threejs(req: ThreeJsRequest) -> Result<ThreeJsResult> {
    // Round 4 execute_real: caller media rendered for real;
    // default plan unchanged.
    let real_output = req.real.execute("threejs")?;
    if req.review_scores.is_empty() {
        return Err(DriverError::Input(
            "threejs needs at least one review score (bar 8/10)".to_string(),
        ));
    }
    let mut scene = ThreeScene::new(req.scene.name, req.scene.duration_ms, req.scene.fps);
    scene.width = req.scene.width;
    scene.height = req.scene.height;
    scene.camera = req.scene.camera;
    scene.lights = req.scene.lights;
    scene.meshes = req.scene.meshes;
    scene.assets = req.scene.assets;
    let mut job = ThreeJob::new();
    job.build_scene(scene)?;
    let violations = validate_source(&req.source);
    job.validate(&violations)?;
    let frame_ok = job.frame_check(req.frame_check.clone())?;
    if !frame_ok {
        return Err(DriverError::NotMeasured(
            "threejs frame check failed: caller-measured frames do not match the scene".to_string(),
        ));
    }
    let plan = job.plan_render(&req.output)?;
    let mut delivered = false;
    for score in req.review_scores {
        if job.review(score)? {
            delivered = true;
            break;
        }
    }
    for refusal in req.refusals {
        job.refuse(refusal);
    }
    Ok(ThreeJsResult {
            real_output,
        state: format!("{:?}", job.stage),
        frames: plan.frames,
        duration_ms: job.scene.as_ref().map(|s| s.duration_ms).unwrap_or(0),
        ffmpeg_command: plan.ffmpeg_command.clone(),
        draw_calls: req.frame_check.draw_calls,
        triangles: req.frame_check.triangles,
        delivered,
        refusals: job.refusals.clone(),
    })
}

#[cfg(test)]
mod wrapper_tests {
    use super::*;
    use scene::{CameraKind, GeometryKind, MaterialKind, Vec3};

    fn sample_request() -> ThreeJsRequest {
        ThreeJsRequest {
            real: Default::default(),
            scene: ThreeSceneInput {
                name: "orbit".to_string(),
                duration_ms: 2_000,
                fps: 30,
                width: 640,
                height: 360,
                camera: Camera {
                    kind: CameraKind::Perspective { fov_deg: 45.0 },
                    position: Vec3::new(0.0, 0.0, 5.0),
                    look_at: Vec3::new(0.0, 0.0, 0.0),
                },
                lights: vec![],
                meshes: vec![Mesh {
                    name: "cube".to_string(),
                    geometry: GeometryKind::Box,
                    material: MaterialKind::Standard,
                    color_hex: 0xff0000,
                    position: Vec3::zero(),
                    rotation: Vec3::zero(),
                    scale: Vec3::new(1.0, 1.0, 1.0),
                    motions: vec![],
                    tracks: vec![],
                }],
                assets: vec![],
            },
            source: "function render(t) { scene.rotation.y = t; }".to_string(),
            frame_check: FrameCheck {
                expected_frames: 60,
                actual_frames: Some(60),
                draw_calls: Some(1),
                triangles: Some(12),
                geometries: None,
                textures: None,
            },
            output: "three.mp4".to_string(),
            review_scores: vec![9],
            refusals: vec!["live user".to_string()],
        }
    }

    #[test]
    fn threejs_delivers_sample() {
        let r = run_threejs(sample_request()).unwrap();
        assert_eq!(r.state, "Delivered");
        assert_eq!(r.frames, 60);
        assert_eq!(r.duration_ms, 2_000);
        assert!(r.ffmpeg_command.contains("three.mp4"));
        assert_eq!(r.draw_calls, Some(1));
        assert_eq!(r.triangles, Some(12));
        assert!(r.delivered);
        assert_eq!(r.refusals, vec!["live user".to_string()]);
    }

    #[test]
    fn threejs_wall_clock_source_refused() {
        let mut req = sample_request();
        req.source = "requestAnimationFrame(loop);".to_string();
        assert_eq!(run_threejs(req).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn threejs_unmeasured_frame_check_refused() {
        let mut req = sample_request();
        req.frame_check = FrameCheck {
            expected_frames: 60,
            actual_frames: None,
            draw_calls: None,
            triangles: None,
            geometries: None,
            textures: None,
        };
        assert_eq!(
            run_threejs(req).unwrap_err().mcp_kind(),
            "not_measured"
        );
    }
}
