//! Anime.js wrapper (Agent AD, round 11).
//!
//! Rust-form workflow shape only — NOT a port of juliangarnier/anime's
//! code (MIT, v5.0.0). No Anime.js code, text, or easing implementation
//! was copied: the shapes below (animate / timeline / stagger /
//! easings) are re-derived from the public API names and standard
//! easing mathematics so an animation can be evaluated as a pure
//! function of frame for Ali Studio Lane A (seekable scenes).
//!
//! DEDUP at merge: the work dir's `AnimeError` was dropped for the
//! crate's single `driver_common::DriverError`; its `SceneSpec`
//! (job.rs) stays module-local — it is a genuinely different shape
//! from the shared Lane A `SceneSpec` (width/height/fps-as-f64/
//! frames/anime_bundle/assets), gsap `GsapSceneSpec` precedent
//! (round 6). The module lives under `animejs` (not `anime`) so it
//! cannot clash with the GSAP module.
//!
//! Lane A contract: every animated value is `value_at(frame)`; there
//! is no wall-clock playback, no `requestAnimationFrame`, no DOM.
//! Anything that needs a live browser event loop (draggable, scroll
//! observer, WAAPI playback, live `random()`) is refused as
//! `Unsupported` — the `refuse_*` helpers in `job.rs` record exactly
//! which ones.

pub mod ease;
pub mod job;
pub mod stagger;
pub mod timeline;
pub mod tween;

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use ease::Ease;
use job::{AnimeJob, JobStage};
use stagger::{Stagger, StaggerFrom};
use timeline::{Position, Timeline};
use tween::{AnimValue, LoopMode, Tween};

/// One frame of an animation: which target, which property, which value.
#[derive(Debug, Clone, PartialEq)]
pub struct FrameValue {
    pub target: String,
    pub property: String,
    pub value: tween::AnimValue,
}

/// Milliseconds per frame at a given fps. fps must be > 0.
pub fn frame_ms(fps: f64) -> Result<f64> {
    if fps <= 0.0 || !fps.is_finite() {
        return Err(DriverError::Input(format!("fps must be > 0, got {fps}")));
    }
    Ok(1000.0 / fps)
}

/// A stagger expansion for one tween spec: repeat the tween over
/// `count` targets `{target}-{i}` with staggered delays.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct AnimeStaggerSpec {
    pub step_ms: f64,
    /// first | last | center | index:<n>.
    pub from: String,
    pub count: usize,
}

/// One tween, as written in the CLI spec.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct AnimeTweenSpec {
    pub target: String,
    pub property: String,
    pub from: f64,
    pub to: f64,
    pub duration_ms: f64,
    /// Ease name, e.g. "inOutQuint", "linear", "steps(5)".
    pub ease: String,
    #[serde(default)]
    pub delay_ms: Option<f64>,
    /// Extra repeats after the first play (absent: 0, play once).
    #[serde(default)]
    pub loop_count: Option<u32>,
    #[serde(default)]
    pub alternate: Option<bool>,
    /// at:<ms> | after_end | label:<name> | after:<name>; absent: at:0.
    #[serde(default)]
    pub position: Option<String>,
    #[serde(default)]
    pub stagger: Option<AnimeStaggerSpec>,
}

/// One Anime.js animation job: timeline -> frame check -> plan -> deliver.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct AnimejsRequest {
    pub name: String,
    #[serde(default)]
    pub labels: Vec<(String, f64)>,
    pub tweens: Vec<AnimeTweenSpec>,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    /// Caller-measured frames rendered / matching in the frame check.
    pub frames_checked: u64,
    pub frames_matching: u64,
    /// Optional seek probe: value of this target/property at this frame.
    #[serde(default)]
    pub probe_frame: Option<u64>,
    #[serde(default)]
    pub probe_target: Option<String>,
    #[serde(default)]
    pub probe_property: Option<String>,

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

/// A probed animated value (numbers only in the CLI spec).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub enum AnimeProbeValue {
    Number(f64),
    Color([f64; 4]),
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct AnimejsResult {
    pub state: String,
    pub name: String,
    pub duration_ms: f64,
    pub frames: u64,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub loudness_lufs: f64,
    #[serde(default)]
    pub probe: Option<AnimeProbeValue>,

    #[serde(default)]
    pub real_output: Option<crate::rust_form::real_render::RealOutput>,
}

fn parse_position(spec: &Option<String>) -> Result<Position> {
    let Some(s) = spec.as_deref() else {
        return Ok(Position::At(0.0));
    };
    if let Some(ms) = s.strip_prefix("at:") {
        let ms: f64 = ms.parse().map_err(|_| {
            DriverError::Input(format!("timeline position {s:?} has a non-numeric ms"))
        })?;
        return Ok(Position::At(ms));
    }
    match s {
        "after_end" => Ok(Position::AfterEnd),
        _ => {
            if let Some(name) = s.strip_prefix("label:") {
                Ok(Position::Label(name.to_string()))
            } else if let Some(name) = s.strip_prefix("after:") {
                Ok(Position::After(name.to_string()))
            } else {
                Err(DriverError::Input(format!(
                    "unknown timeline position {s:?} (at:<ms> | after_end | label:<name> | after:<name>)"
                )))
            }
        }
    }
}

fn parse_stagger_from(from: &str) -> Result<StaggerFrom> {
    match from {
        "first" => Ok(StaggerFrom::First),
        "last" => Ok(StaggerFrom::Last),
        "center" => Ok(StaggerFrom::Center),
        _ => {
            if let Some(n) = from.strip_prefix("index:") {
                let i: usize = n.parse().map_err(|_| {
                    DriverError::Input(format!("stagger from {from:?} has a non-numeric index"))
                })?;
                Ok(StaggerFrom::Index(i))
            } else {
                Err(DriverError::Input(format!(
                    "unknown stagger from {from:?} (first | last | center | index:<n>)"
                )))
            }
        }
    }
}

fn build_tween(spec: &AnimeTweenSpec, target: &str, delay_ms: f64) -> Result<Tween> {
    let ease = Ease::parse(&spec.ease)?;
    let mut tween = Tween::from_to(
        target,
        &spec.property,
        AnimValue::Number(spec.from),
        AnimValue::Number(spec.to),
        spec.duration_ms,
        ease,
    )?;
    tween = tween.with_delay(delay_ms)?;
    if let Some(n) = spec.loop_count {
        tween = tween.with_loop(LoopMode::Repeat(n), spec.alternate.unwrap_or(false));
    } else if spec.alternate.unwrap_or(false) {
        tween = tween.with_loop(LoopMode::Once, true);
    }
    Ok(tween)
}

pub fn run_animejs(req: AnimejsRequest) -> Result<AnimejsResult> {
    // Round 3 execute_real: caller frames/clips/source rendered
    // for real via the shared renderer; default plan unchanged.
    let real_output = crate::rust_form::real_render::execute_generic(
        "animejs", req.execute_real, &req.source_path, &req.output_path,
        &req.work_dir, &req.real_frames, &req.real_clips,
        &req.real_transitions, &req.audio_path, req.real_width,
        req.real_height, req.real_vertical, &req.real_effects)?;
    let mut tl = Timeline::new();
    for (name, ms) in &req.labels {
        tl.label(name, *ms)?;
    }
    for spec in &req.tweens {
        let position = parse_position(&spec.position)?;
        let base_delay = spec.delay_ms.unwrap_or(0.0);
        if let Some(st) = &spec.stagger {
            let stagger = Stagger::new(st.step_ms, parse_stagger_from(&st.from)?)?;
            let delays = stagger.delays(st.count)?;
            for (i, d) in delays.iter().enumerate() {
                let target = format!("{}-{i}", spec.target);
                let tween = build_tween(spec, &target, base_delay + d)?;
                tl.add(tween, position.clone())?;
            }
        } else {
            let tween = build_tween(spec, &spec.target, base_delay)?;
            tl.add(tween, position)?;
        }
    }
    let mut job = AnimeJob::new(&req.name)?;
    job.set_timeline(tl)?;
    let frames = job.timeline.frame_count(req.fps)?;
    job.frame_check(req.frames_checked, req.frames_matching)?;
    let scene = job::SceneSpec {
        width: req.width,
        height: req.height,
        fps: req.fps,
        frames,
        anime_bundle: String::new(),
        assets: vec![],
    };
    let plan = job.render_plan(scene)?;
    job.deliver()?;
    let probe = match (req.probe_frame, req.probe_target, req.probe_property) {
        (Some(frame), Some(target), Some(property)) => {
            let values = job.timeline.values_at_frame(frame, req.fps)?;
            let found = values
                .iter()
                .find(|v| v.target == target && v.property == property)
                .ok_or_else(|| {
                    DriverError::Input(format!(
                        "probe target {target:?} property {property:?} not found at frame {frame}"
                    ))
                })?;
            Some(match &found.value {
                AnimValue::Number(v) => AnimeProbeValue::Number(*v),
                AnimValue::Color(c) => AnimeProbeValue::Color(*c),
            })
        }
        _ => None,
    };
    Ok(AnimejsResult {
        state: format!("{:?}", JobStage::Delivered),
        name: req.name,
        duration_ms: plan.duration_ms,
        frames: plan.scene.frames,
        width: plan.scene.width,
        height: plan.scene.height,
        fps: plan.scene.fps,
        loudness_lufs: plan.loudness_lufs,
        probe,
            real_output,
    })
}

#[cfg(test)]
mod wrapper_tests {
    use super::*;

    fn sample_request() -> AnimejsRequest {
        AnimejsRequest {
            name: "readme-example".to_string(),
            labels: vec![],
            tweens: vec![
                AnimeTweenSpec {
                    target: ".square".to_string(),
                    property: "x".to_string(),
                    from: 0.0,
                    to: 320.0,
                    duration_ms: 1250.0,
                    ease: "inOutQuint".to_string(),
                    delay_ms: None,
                    loop_count: Some(1),
                    alternate: Some(true),
                    position: None,
                    stagger: Some(AnimeStaggerSpec {
                        step_ms: 65.0,
                        from: "center".to_string(),
                        count: 5,
                    }),
                },
                AnimeTweenSpec {
                    target: ".square".to_string(),
                    property: "rotate".to_string(),
                    from: -180.0,
                    to: 0.0,
                    duration_ms: 1250.0,
                    ease: "inOutQuint".to_string(),
                    delay_ms: None,
                    loop_count: Some(1),
                    alternate: Some(true),
                    position: None,
                    stagger: Some(AnimeStaggerSpec {
                        step_ms: 65.0,
                        from: "center".to_string(),
                        count: 5,
                    }),
                },
            ],
            width: 640,
            height: 360,
            fps: 30.0,
            frames_checked: 75,
            frames_matching: 75,
            probe_frame: Some(20),
            probe_target: Some(".square-2".to_string()),
            probe_property: Some("x".to_string()),
                    execute_real: false, source_path: None, output_path: None,
            work_dir: None, real_frames: Vec::new(), real_clips: Vec::new(),
            real_transitions: Vec::new(), audio_path: None,
            real_width: None, real_height: None, real_vertical: false, real_effects: Vec::new(),
}
    }

    #[test]
    fn animejs_delivers_readme_example_shape() {
        let r = run_animejs(sample_request()).unwrap();
        assert_eq!(r.state, "Delivered");
        // 1250 ms * 2 plays + 130 ms max stagger delay = 2630 ms.
        assert!((r.duration_ms - 2630.0).abs() < 1e-6);
        assert_eq!(r.frames, 79); // ceil(2630 * 30 / 1000)
        assert_eq!(r.width, 640);
        assert_eq!(r.loudness_lufs, -14.0);
        // Centre square (.square-2) at frame 20 (666 ms): delay 130 ms,
        // local progress (666-130)/1250 = 0.429, inOutQuint eased.
        match r.probe {
            Some(AnimeProbeValue::Number(v)) => {
                assert!(v > 0.0 && v < 320.0, "probe x = {v}");
            }
            other => panic!("unexpected probe {other:?}"),
        }
    }

    #[test]
    fn animejs_frame_check_without_measurement_is_not_measured() {
        let mut req = sample_request();
        req.frames_checked = 0;
        req.frames_matching = 0;
        assert_eq!(
            run_animejs(req).unwrap_err().mcp_kind(),
            "not_measured"
        );
    }

    #[test]
    fn animejs_unknown_ease_is_input() {
        let mut req = sample_request();
        req.tweens[0].ease = "wobble".to_string();
        assert_eq!(run_animejs(req).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn animejs_wall_clock_play_stays_unsupported() {
        assert_eq!(
            job::refuse_wall_clock_play().mcp_kind(),
            "unsupported"
        );
        assert_eq!(job::refuse_draggable().mcp_kind(), "unsupported");
        assert_eq!(job::refuse_scroll_observer().mcp_kind(), "unsupported");
    }

    #[test]
    fn animejs_labels_place_entries() {
        let mut req = sample_request();
        req.tweens = vec![AnimeTweenSpec {
            target: ".a".to_string(),
            property: "x".to_string(),
            from: 0.0,
            to: 100.0,
            duration_ms: 500.0,
            ease: "linear".to_string(),
            delay_ms: None,
            loop_count: None,
            alternate: None,
            position: Some("label:hook".to_string()),
            stagger: None,
        }];
        req.labels = vec![("hook".to_string(), 250.0)];
        req.frames_checked = 23;
        req.frames_matching = 23;
        req.probe_frame = None;
        req.probe_target = None;
        req.probe_property = None;
        let r = run_animejs(req).unwrap();
        assert_eq!(r.duration_ms, 750.0);
        assert_eq!(r.frames, 23);
    }
}
