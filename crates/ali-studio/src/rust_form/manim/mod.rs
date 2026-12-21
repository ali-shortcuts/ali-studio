//! Manim wrapper (Agent AD, round 11).
//!
//! Rust-form workflow shape only — NOT a port of Manim Community
//! Edition's Python code (MIT). No Manim code was copied, installed,
//! run, or vendored here. The scene/animation shape (Scene with a
//! `construct()` sequence of `play(Animation)` steps rendered frame
//! by frame and encoded to video) is re-expressed as original Rust
//! over Ali Studio's Lane A contract (everything a pure function of
//! frame).
//!
//! DEDUP at merge: the work dir's `ManimError` was dropped for the
//! crate's single `driver_common::DriverError`; its `ReviewGate`
//! (bar f32, single-score rounds) was dropped for the crate's shared
//! `rust_form::ReviewGate` (bar 8, max 3 rounds, axis scores
//! 1..=10) — see `scene.rs::ManimScene::review` for the mapping. The
//! work dir's `Ms` / `Fps` types live here (module-local: Manim's
//! fps range 1..=240 is its own).
//!
//! Honest limits: LaTeX (`Tex` / `MathTex`) needs a TeX installation
//! and is refused `Unsupported` at add time; the OpenGL renderer
//! needs a GPU and is refused at plan time; 3-D mobjects are refused
//! the same way. Nothing here renders real pixels — `RenderPlan` is
//! a plan (exact ffmpeg command as data) that Lane A executes.

pub mod animation;
pub mod config;
pub mod mobject;
pub mod rate;
pub mod scene;

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use animation::{Animation, AnimationKind};
use config::{Quality, RenderConfig, Renderer};
use mobject::{Mobject, MobjectKind, Point};
use rate::RateFn;
use scene::{ManimScene, SceneStage};

/// Milliseconds of a timeline position; a pure value, no clock.
pub type Ms = u64;

/// Frames per second of a render; must be a positive, sane value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fps(pub u32);

impl Fps {
    pub fn new(v: u32) -> Result<Self> {
        if v == 0 || v > 240 {
            return Err(DriverError::Input(format!("fps {v} out of 1..=240")));
        }
        Ok(Self(v))
    }

    /// Whole frames in `duration_ms` at this fps (Manim renders one frame
    /// per 1/fps step; a partial final frame is dropped, never invented).
    pub fn frames_in(&self, duration_ms: Ms) -> u64 {
        duration_ms * u64::from(self.0) / 1000
    }

    /// Frame index at a time position (clamped to the last frame).
    pub fn frame_at(&self, time_ms: Ms, total_frames: u64) -> u64 {
        if total_frames == 0 {
            return 0;
        }
        (time_ms * u64::from(self.0) / 1000).min(total_frames - 1)
    }
}

/// One mobject, as written in the CLI spec.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ManimMobjectSpec {
    /// circle | square | rectangle | line | polygon | arrow | text |
    /// tex | mathtex | axes | valuetracker | group | threed.
    pub kind: String,
    /// radius / side / width / value, depending on kind.
    #[serde(default)]
    pub param: Option<f64>,
    /// height (rectangle only).
    #[serde(default)]
    pub param2: Option<f64>,
    /// content / source / name / description (text kinds).
    #[serde(default)]
    pub text: Option<String>,
    /// points (line / arrow / polygon: [x, y] pairs).
    #[serde(default)]
    pub points: Option<Vec<[f64; 2]>>,
    /// children (group only).
    #[serde(default)]
    pub children: Option<Vec<ManimMobjectSpec>>,
}

/// One step of the constructed timeline, as written in the CLI spec.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ManimStepSpec {
    /// create | fadein | fadeout | write | growfrompoint |
    /// growfromcenter | indicate | flash | rotate | transform | wait.
    pub kind: String,
    pub run_time_ms: u64,
    /// Rate-function name (e.g. "smooth", "linear"); absent: smooth.
    #[serde(default)]
    pub rate: Option<String>,
    /// Target mobject indices (play kinds).
    #[serde(default)]
    pub targets: Option<Vec<usize>>,
    /// Angle in radians (rotate only).
    #[serde(default)]
    pub angle_rad: Option<f64>,
    /// Transform endpoints (transform only).
    #[serde(default)]
    pub from: Option<ManimMobjectSpec>,
    #[serde(default)]
    pub to: Option<ManimMobjectSpec>,
}

/// One Manim scene run: build -> construct -> review -> plan -> deliver.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ManimRequest {
    pub name: String,
    /// low | medium | high | production; absent: high (1080p60).
    #[serde(default)]
    pub quality: Option<String>,
    /// cairo | opengl; absent: cairo (OpenGL is refused: no GPU).
    #[serde(default)]
    pub renderer: Option<String>,
    #[serde(default)]
    pub mobjects: Vec<ManimMobjectSpec>,
    pub steps: Vec<ManimStepSpec>,
    /// Review score 0..=10 (pass needs >= 8).
    pub review_score: f32,
    /// Caller-measured output duration in ms (absent: not_measured).
    #[serde(default)]
    pub measured_duration_ms: Option<u64>,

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

/// One animation state at a sampled frame: (step, draw, opacity, rotation).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ManimFrameState {
    pub step: usize,
    pub draw_proportion: f64,
    pub opacity: f64,
    pub rotation_rad: f64,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ManimResult {
    pub state: String,
    pub name: String,
    pub duration_ms: u64,
    pub frames: u64,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub ffmpeg_command: String,
    pub loudness_lufs: f32,
    /// Frame state at the middle frame (seek check, pure function).
    pub mid_frame: u64,
    pub mid_frame_state: Vec<ManimFrameState>,

    #[serde(default)]
    pub real_output: Option<crate::rust_form::real_render::RealOutput>,
}

fn parse_mobject(spec: &ManimMobjectSpec) -> Result<Mobject> {
    let kind = match spec.kind.as_str() {
        "circle" => MobjectKind::Circle {
            radius: spec.param.ok_or_else(|| {
                DriverError::Input("circle needs param (radius)".into())
            })?,
        },
        "square" => MobjectKind::Square {
            side: spec.param.ok_or_else(|| {
                DriverError::Input("square needs param (side)".into())
            })?,
        },
        "rectangle" => MobjectKind::Rectangle {
            width: spec.param.ok_or_else(|| {
                DriverError::Input("rectangle needs param (width)".into())
            })?,
            height: spec.param2.ok_or_else(|| {
                DriverError::Input("rectangle needs param2 (height)".into())
            })?,
        },
        "line" | "arrow" => {
            let pts = spec.points.clone().ok_or_else(|| {
                DriverError::Input(format!("{} needs points [[x, y], [x, y]]", spec.kind))
            })?;
            if pts.len() < 2 {
                return Err(DriverError::Input(format!(
                    "{} needs at least 2 points",
                    spec.kind
                )));
            }
            let start = Point::new(pts[0][0], pts[0][1]);
            let end = Point::new(pts[1][0], pts[1][1]);
            if spec.kind == "line" {
                MobjectKind::Line { start, end }
            } else {
                MobjectKind::Arrow { start, end }
            }
        }
        "polygon" => {
            let pts = spec.points.clone().ok_or_else(|| {
                DriverError::Input("polygon needs points [[x, y], ...]".into())
            })?;
            MobjectKind::Polygon {
                points: pts.iter().map(|p| Point::new(p[0], p[1])).collect(),
            }
        }
        "text" => MobjectKind::Text {
            content: spec.text.clone().ok_or_else(|| {
                DriverError::Input("text needs text (content)".into())
            })?,
        },
        "tex" => MobjectKind::Tex {
            source: spec.text.clone().ok_or_else(|| {
                DriverError::Input("tex needs text (source)".into())
            })?,
        },
        "mathtex" => MobjectKind::MathTex {
            source: spec.text.clone().ok_or_else(|| {
                DriverError::Input("mathtex needs text (source)".into())
            })?,
        },
        "axes" => MobjectKind::Axes,
        "valuetracker" => MobjectKind::ValueTracker {
            name: spec.text.clone().ok_or_else(|| {
                DriverError::Input("valuetracker needs text (name)".into())
            })?,
            value: spec.param.unwrap_or(0.0),
        },
        "group" => {
            let mut children = Vec::new();
            for c in spec.children.clone().unwrap_or_default() {
                children.push(parse_mobject(&c)?);
            }
            MobjectKind::Group { children }
        }
        "threed" => MobjectKind::ThreeD {
            description: spec.text.clone().unwrap_or_default(),
        },
        other => {
            return Err(DriverError::Input(format!(
                "unknown mobject kind {other:?} (circle | square | rectangle | line | polygon | arrow | text | tex | mathtex | axes | valuetracker | group | threed)"
            )))
        }
    };
    Mobject::new(kind)
}

fn parse_rate(name: &Option<String>) -> Result<RateFn> {
    match name.as_deref() {
        None => Ok(RateFn::Smooth),
        Some(n) => RateFn::parse(n).ok_or_else(|| {
            DriverError::Input(format!("unknown rate function {n:?}"))
        }),
    }
}

fn parse_animation(step: &ManimStepSpec) -> Result<Animation> {
    let rate = parse_rate(&step.rate)?;
    let kind = match step.kind.as_str() {
        "create" => AnimationKind::Create,
        "fadein" => AnimationKind::FadeIn,
        "fadeout" => AnimationKind::FadeOut,
        "write" => AnimationKind::Write,
        "growfrompoint" => AnimationKind::GrowFromPoint,
        "growfromcenter" => AnimationKind::GrowFromCenter,
        "indicate" => AnimationKind::Indicate,
        "flash" => AnimationKind::Flash,
        "rotate" => AnimationKind::Rotate {
            angle_rad: step.angle_rad.ok_or_else(|| {
                DriverError::Input("rotate needs angle_rad".into())
            })?,
        },
        "transform" => {
            let from_spec = step.from.as_ref().ok_or_else(|| {
                DriverError::Input("transform needs from (mobject spec)".into())
            })?;
            let to_spec = step.to.as_ref().ok_or_else(|| {
                DriverError::Input("transform needs to (mobject spec)".into())
            })?;
            AnimationKind::Transform {
                from: parse_mobject(from_spec)?,
                to: parse_mobject(to_spec)?,
            }
        }
        other => {
            return Err(DriverError::Input(format!(
                "unknown animation kind {other:?} (create | fadein | fadeout | write | growfrompoint | growfromcenter | indicate | flash | rotate | transform | wait)"
            )))
        }
    };
    let anim = Animation::with_rate(kind, step.run_time_ms, rate)?;
    Ok(match step.targets.clone() {
        Some(t) => anim.with_targets(t),
        None => anim,
    })
}

pub fn run_manim(req: ManimRequest) -> Result<ManimResult> {
    // Round 3 execute_real: caller frames/clips/source rendered
    // for real via the shared renderer; default plan unchanged.
    let real_output = crate::rust_form::real_render::execute_generic(
        "manim", req.execute_real, &req.source_path, &req.output_path,
        &req.work_dir, &req.real_frames, &req.real_clips,
        &req.real_transitions, &req.audio_path, req.real_width,
        req.real_height, req.real_vertical, &req.real_effects)?;
    let quality = match req.quality.as_deref().unwrap_or("high") {
        "low" => Quality::Low,
        "medium" => Quality::Medium,
        "high" => Quality::High,
        "production" => Quality::Production,
        other => {
            return Err(DriverError::Input(format!(
                "unknown quality {other:?} (low | medium | high | production)"
            )))
        }
    };
    let renderer = match req.renderer.as_deref().unwrap_or("cairo") {
        "cairo" => Renderer::Cairo,
        "opengl" => Renderer::OpenGl,
        other => {
            return Err(DriverError::Input(format!(
                "unknown renderer {other:?} (cairo | opengl)"
            )))
        }
    };
    let config = RenderConfig {
        quality,
        renderer,
        ..Default::default()
    };
    let mut scene = ManimScene::new(&req.name)?.with_config(config)?;
    for m in &req.mobjects {
        scene.add(parse_mobject(m)?)?;
    }
    for step in &req.steps {
        if step.kind == "wait" {
            scene.wait(step.run_time_ms)?;
        } else {
            scene.play(parse_animation(step)?)?;
        }
    }
    scene.finish_construct()?;
    if !scene.review(req.review_score)? {
        return Err(DriverError::Input(
            "review score below bar 8/10; revise and re-review".into(),
        ));
    }
    let plan = scene.render_plan()?;
    scene.deliver(req.measured_duration_ms)?;
    let mid = plan.frames / 2;
    let mid_state = scene
        .frame_state(mid)
        .into_iter()
        .map(|(step, draw, opacity, rotation)| ManimFrameState {
            step,
            draw_proportion: draw,
            opacity,
            rotation_rad: rotation,
        })
        .collect();
    Ok(ManimResult {
        state: format!("{:?}", SceneStage::Delivered),
        name: req.name,
        duration_ms: plan.duration_ms,
        frames: plan.frames,
        width: plan.width,
        height: plan.height,
        fps: plan.fps,
        ffmpeg_command: plan.ffmpeg_command,
        loudness_lufs: plan.loudness_lufs,
        mid_frame: mid,
        mid_frame_state: mid_state,
            real_output,
    })
}

#[cfg(test)]
mod wrapper_tests {
    use super::*;

    fn sample_request() -> ManimRequest {
        ManimRequest {
            name: "SquareToCircle".to_string(),
            quality: None,
            renderer: None,
            mobjects: vec![
                ManimMobjectSpec {
                    kind: "square".to_string(),
                    param: Some(2.0),
                    param2: None,
                    text: None,
                    points: None,
                    children: None,
                },
                ManimMobjectSpec {
                    kind: "circle".to_string(),
                    param: Some(1.0),
                    param2: None,
                    text: None,
                    points: None,
                    children: None,
                },
            ],
            steps: vec![
                ManimStepSpec {
                    kind: "create".to_string(),
                    run_time_ms: 1000,
                    rate: None,
                    targets: None,
                    angle_rad: None,
                    from: None,
                    to: None,
                },
                ManimStepSpec {
                    kind: "wait".to_string(),
                    run_time_ms: 500,
                    rate: None,
                    targets: None,
                    angle_rad: None,
                    from: None,
                    to: None,
                },
                ManimStepSpec {
                    kind: "transform".to_string(),
                    run_time_ms: 1000,
                    rate: None,
                    targets: None,
                    angle_rad: None,
                    from: Some(ManimMobjectSpec {
                        kind: "square".to_string(),
                        param: Some(2.0),
                        param2: None,
                        text: None,
                        points: None,
                        children: None,
                    }),
                    to: Some(ManimMobjectSpec {
                        kind: "square".to_string(),
                        param: Some(3.0),
                        param2: None,
                        text: None,
                        points: None,
                        children: None,
                    }),
                },
                ManimStepSpec {
                    kind: "fadeout".to_string(),
                    run_time_ms: 500,
                    rate: Some("linear".to_string()),
                    targets: None,
                    angle_rad: None,
                    from: None,
                    to: None,
                },
            ],
            review_score: 9.0,
            measured_duration_ms: Some(3000),
                    execute_real: false, source_path: None, output_path: None,
            work_dir: None, real_frames: Vec::new(), real_clips: Vec::new(),
            real_transitions: Vec::new(), audio_path: None,
            real_width: None, real_height: None, real_vertical: false, real_effects: Vec::new(),
}
    }

    #[test]
    fn manim_delivers_square_to_circle_shape() {
        let r = run_manim(sample_request()).unwrap();
        assert_eq!(r.state, "Delivered");
        assert_eq!(r.duration_ms, 3000);
        assert_eq!(r.frames, 180); // 60 fps
        assert_eq!(r.width, 1920);
        assert_eq!(r.fps, 60);
        assert!(r.ffmpeg_command.contains("libx264"));
        // Mid frame (90) is inside the transform (frames 90..150).
        assert_eq!(r.mid_frame, 90);
        assert!(!r.mid_frame_state.is_empty());
    }

    #[test]
    fn manim_tex_is_refused_at_add() {
        let mut req = sample_request();
        req.mobjects = vec![ManimMobjectSpec {
            kind: "mathtex".to_string(),
            param: None,
            param2: None,
            text: Some("E=mc^2".to_string()),
            points: None,
            children: None,
        }];
        assert_eq!(
            run_manim(req).unwrap_err().mcp_kind(),
            "unsupported"
        );
    }

    #[test]
    fn manim_opengl_is_refused_at_plan() {
        let mut req = sample_request();
        req.renderer = Some("opengl".to_string());
        assert_eq!(
            run_manim(req).unwrap_err().mcp_kind(),
            "unsupported"
        );
    }

    #[test]
    fn manim_review_below_bar_blocks_delivery() {
        let mut req = sample_request();
        req.review_score = 5.0;
        assert_eq!(run_manim(req).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn manim_unmeasured_delivery_is_not_measured() {
        let mut req = sample_request();
        req.measured_duration_ms = None;
        assert_eq!(
            run_manim(req).unwrap_err().mcp_kind(),
            "not_measured"
        );
    }

    #[test]
    fn manim_low_quality_changes_frames() {
        let mut req = sample_request();
        req.quality = Some("low".to_string());
        let r = run_manim(req).unwrap();
        assert_eq!(r.frames, 45); // 15 fps * 3 s
        assert_eq!(r.width, 854);
    }
}
