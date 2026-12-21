//! Lane A render plan and frame check for a three.js scene.
//!
//! The render itself is done by the adapted driver (`render.py` in the work
//! dir): vendored `three@0.186.1` served over loopback HTTP, one
//! chrome-headless-shell screenshot per frame (SwiftShader WebGL2), ffmpeg
//! mux. This module holds the plan as data, the job state machine, and the
//! frame check — which is verified only from caller-supplied measurements
//! (`renderer.info` counters, frame counts), never from claims.

use super::scene::ThreeScene;
use crate::driver_common::DriverError;
use crate::rust_form::{AxisScore, Result, ReviewGate};

/// The vendored three.js build this module renders with. No CDN, no network.
pub const VENDOR_PATH: &str = "vendor/build/three.module.js";
pub const THREE_VERSION: &str = "0.186.1";

/// Chrome flags the adapted driver needs in this VM. `--use-gl=angle
/// --use-angle=swiftshader` is what makes WebGL2 work in the headless shell
/// here; plain `--disable-gpu` gives no WebGL context at all.
pub const CHROME_FLAGS: &[&str] = &[
    "--headless",
    "--no-sandbox",
    "--use-gl=angle",
    "--use-angle=swiftshader",
];

/// A Lane A render plan for a validated scene: one screenshot per frame.
#[derive(Debug, Clone, PartialEq)]
pub struct RenderPlan {
    pub scene_name: String,
    pub fps: u32,
    pub frames: u64,
    pub width: u32,
    pub height: u32,
    pub three_version: &'static str,
    pub vendor_path: &'static str,
    /// The exact ffmpeg command, as data — never executed by this module.
    pub ffmpeg_command: String,
}

impl RenderPlan {
    pub fn from_scene(scene: &ThreeScene, out_path: &str) -> Result<Self> {
        scene.validate()?;
        let frames = scene.frame_count();
        Ok(Self {
            scene_name: scene.name.clone(),
            fps: scene.fps,
            frames,
            width: scene.width,
            height: scene.height,
            three_version: THREE_VERSION,
            vendor_path: VENDOR_PATH,
            ffmpeg_command: format!(
                "ffmpeg -y -framerate {} -i frames/f%04d.png -c:v libx264 -pix_fmt yuv420p -an {out_path}",
                scene.fps
            ),
        })
    }
}

/// Frame check from the threejs-performance skill's counters.
///
/// `renderer.info` is read after `render()` in the scene page and exposed as
/// `window.__threeInfo`; the driver (or caller) supplies the numbers. If
/// nothing was measured, the check is `NotMeasured` — never "passed" by
/// default.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FrameCheck {
    pub expected_frames: u64,
    pub actual_frames: Option<u64>,
    pub draw_calls: Option<u64>,
    pub triangles: Option<u64>,
    pub geometries: Option<u64>,
    pub textures: Option<u64>,
}

impl FrameCheck {
    /// Verify from measurements only. `actual_frames` must be supplied;
    /// counters are recorded when present and never guessed.
    pub fn verified(&self) -> Result<bool> {
        let actual = match self.actual_frames {
            Some(n) => n,
            None => {
                return Err(DriverError::NotMeasured(
                    "no frames were measured; frame check cannot pass".to_string(),
                ))
            }
        };
        Ok(actual == self.expected_frames)
    }
}

/// Job stages for a three.js render job.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobStage {
    Briefed,
    SceneBuilt,
    Validated,
    FrameChecked,
    Rendered,
    Delivered,
}

/// A three.js render job: brief → scene → validate → frame check → render →
/// deliver, with the review gate (bar 8/10, max 3 rounds) before delivery.
#[derive(Debug, Clone)]
pub struct ThreeJob {
    pub scene: Option<ThreeScene>,
    pub stage: JobStage,
    pub review_rounds: u8,
    pub gate: ReviewGate,
    pub frame_check: Option<FrameCheck>,
    pub render_plan: Option<RenderPlan>,
    pub refusals: Vec<String>,
}

impl ThreeJob {
    pub fn new() -> Self {
        Self {
            scene: None,
            stage: JobStage::Briefed,
            review_rounds: 0,
            gate: ReviewGate::new(8, 3).unwrap(),
            frame_check: None,
            render_plan: None,
            refusals: Vec::new(),
        }
    }

    pub fn build_scene(&mut self, scene: ThreeScene) -> Result<()> {
        if self.stage != JobStage::Briefed {
            return Err(DriverError::Input("scene can only be built from Briefed".to_string()));
        }
        scene.validate()?;
        self.scene = Some(scene);
        self.stage = JobStage::SceneBuilt;
        Ok(())
    }

    /// Validate the scene's source (no wall-clock patterns) and mark it
    /// Validated. `violations` comes from [`super::seek::validate_source`].
    pub fn validate(&mut self, violations: &[(String, String)]) -> Result<()> {
        if self.stage != JobStage::SceneBuilt {
            return Err(DriverError::Input("validate needs a built scene".to_string()));
        }
        if !violations.is_empty() {
            let first = &violations[0];
            return Err(DriverError::Input(format!(
                "scene source refused: {} ({})",
                first.0, first.1
            )));
        }
        self.stage = JobStage::Validated;
        Ok(())
    }

    pub fn frame_check(&mut self, check: FrameCheck) -> Result<bool> {
        if self.stage != JobStage::Validated {
            return Err(DriverError::Input("frame check needs a validated scene".to_string()));
        }
        let ok = check.verified()?;
        self.frame_check = Some(check);
        if ok {
            self.stage = JobStage::FrameChecked;
        }
        Ok(ok)
    }

    pub fn plan_render(&mut self, out_path: &str) -> Result<RenderPlan> {
        if self.stage != JobStage::FrameChecked {
            return Err(DriverError::Input("render plan needs a passed frame check".to_string()));
        }
        let scene = self.scene.as_ref().unwrap();
        let plan = RenderPlan::from_scene(scene, out_path)?;
        self.render_plan = Some(plan.clone());
        self.stage = JobStage::Rendered;
        Ok(plan)
    }

    /// Deliver after a review round. A failed round returns `Ok(false)` and
    /// the job stays Rendered; after the third failed round the job is
    /// refused as `Cancelled` (returned as an error).
    ///
    /// The shared `rust_form::ReviewGate` stores the rounds (bar 8/10,
    /// max 3); three.js's own rule is preserved on top of it: the third
    /// failed round itself is the cancelling error (`Input`, as the work
    /// dir's gate did), not merely the fourth call. A score of 0 is
    /// recorded as axis 1 (still below the bar of 8, so pass/fail is
    /// unchanged — the shared gate scores axes 1..=10).
    pub fn review(&mut self, score: u8) -> Result<bool> {
        if self.stage != JobStage::Rendered {
            return Err(DriverError::Input(
                "review needs a rendered job".to_string(),
            ));
        }
        if score > 10 {
            return Err(DriverError::Input(
                "review score must be 0..=10".to_string(),
            ));
        }
        self.review_rounds += 1;
        let axis = AxisScore::new("review", score.max(1))?;
        let passed = self.gate.record_round(vec![axis])?;
        if passed {
            self.stage = JobStage::Delivered;
            return Ok(true);
        }
        if self.review_rounds >= self.gate.max_rounds {
            return Err(DriverError::Input(
                "review failed 3 rounds; job cancelled, not delivered".to_string(),
            ));
        }
        Ok(false)
    }

    /// Record an honest refusal (live user, WebGPU, React, remote asset...).
    /// Refusals never become renders.
    pub fn refuse(&mut self, what: impl Into<String>) {
        self.refusals.push(what.into());
    }

    pub fn delivered(&self) -> bool {
        self.stage == JobStage::Delivered
    }
}

impl Default for ThreeJob {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::scene::{Camera, CameraKind, GeometryKind, MaterialKind, Mesh, Vec3};
    use super::super::seek::SeekContract;

    fn demo_scene() -> ThreeScene {
        let mut s = ThreeScene::new("demo", 2000, 30);
        s.meshes.push(Mesh {
            name: "cube".to_string(),
            geometry: GeometryKind::Box,
            material: MaterialKind::Standard,
            color_hex: 0x4488ff,
            position: Vec3::zero(),
            rotation: Vec3::zero(),
            scale: Vec3::new(1.0, 1.0, 1.0),
            motions: vec![],
            tracks: vec![],
        });
        s.camera = Camera {
            kind: CameraKind::Perspective { fov_deg: 50.0 },
            position: Vec3::new(0.0, 2.0, 8.0),
            look_at: Vec3::zero(),
        };
        s
    }

    #[test]
    fn render_plan_counts_frames() {
        let plan = RenderPlan::from_scene(&demo_scene(), "out.mp4").unwrap();
        assert_eq!(plan.frames, 60);
        assert_eq!(plan.three_version, "0.186.1");
        assert!(plan.ffmpeg_command.contains("-framerate 30"));
        assert!(plan.ffmpeg_command.contains("out.mp4"));
    }

    #[test]
    fn chrome_flags_enable_swiftshader_webgl() {
        assert!(CHROME_FLAGS.contains(&"--use-gl=angle"));
        assert!(CHROME_FLAGS.contains(&"--use-angle=swiftshader"));
    }

    #[test]
    fn frame_check_needs_measurements() {
        let c = FrameCheck {
            expected_frames: 60,
            actual_frames: None,
            draw_calls: None,
            triangles: None,
            geometries: None,
            textures: None,
        };
        assert_eq!(c.verified().unwrap_err().mcp_kind(), "not_measured");
        let ok = FrameCheck { actual_frames: Some(60), ..c.clone() };
        assert!(ok.verified().unwrap());
        let short = FrameCheck { actual_frames: Some(59), ..c };
        assert!(!short.verified().unwrap());
    }

    #[test]
    fn seek_contract_matches_render_plan() {
        let c = SeekContract::new(30, 2000).unwrap();
        let plan = RenderPlan::from_scene(&demo_scene(), "out.mp4").unwrap();
        assert_eq!(c.frame_count(), plan.frames);
    }

    #[test]
    fn job_happy_path_delivers() {
        let mut job = ThreeJob::new();
        job.build_scene(demo_scene()).unwrap();
        job.validate(&[]).unwrap();
        assert!(job
            .frame_check(FrameCheck {
                expected_frames: 60,
                actual_frames: Some(60),
                draw_calls: Some(3),
                triangles: Some(36),
                geometries: Some(2),
                textures: Some(0),
            })
            .unwrap());
        job.plan_render("out.mp4").unwrap();
        assert!(!job.review(7).unwrap()); // round 1 fails
        assert!(job.review(9).unwrap()); // round 2 passes
        assert!(job.delivered());
    }

    #[test]
    fn job_refuses_wall_clock_source() {
        let mut job = ThreeJob::new();
        job.build_scene(demo_scene()).unwrap();
        let v = super::super::seek::validate_source("renderer.setAnimationLoop(animate);");
        assert!(job.validate(&v).is_err());
    }

    #[test]
    fn job_cancels_after_three_failed_reviews() {
        let mut job = ThreeJob::new();
        job.build_scene(demo_scene()).unwrap();
        job.validate(&[]).unwrap();
        job.frame_check(FrameCheck {
            expected_frames: 60,
            actual_frames: Some(60),
            draw_calls: None,
            triangles: None,
            geometries: None,
            textures: None,
        })
        .unwrap();
        job.plan_render("out.mp4").unwrap();
        assert!(!job.review(5).unwrap());
        assert!(!job.review(6).unwrap());
        assert!(job.review(7).is_err());
        assert!(!job.delivered());
    }

    #[test]
    fn refusals_are_recorded_not_rendered() {
        let mut job = ThreeJob::new();
        job.refuse("interaction: raycasting needs a live user");
        job.refuse("react-three-fiber: React runtime refused");
        assert_eq!(job.refusals.len(), 2);
        assert!(!job.delivered());
    }
}
