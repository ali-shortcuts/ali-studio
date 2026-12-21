//! GSAP timeline/tween/ease wrapper (Agent X, round 6).
//!
//! Rust-form workflow shape only — NOT a port of GSAP's code and it does
//! NOT vendor, copy, or run GSAP. GSAP 3.15.1 is distributed under
//! Webflow's proprietary Standard "no charge" license (no LICENSE file,
//! NOT OSI open source); Ali Studio must never bundle GSAP. What is
//! re-expressed here is only the *shape* of the API — tweens, timelines,
//! eases as pure functions of time, implemented from standard easing
//! mathematics — so a GSAP-style motion plan can be described, checked,
//! and rendered by Ali Studio's own Lane A driver (seek + screenshot +
//! ffmpeg) without any GSAP runtime. `gsap_runtime()` refuses the
//! runtime itself. ScrollTrigger, plugins and the GSAP runtime are all
//! `Unsupported` here.

pub mod ease;
pub mod job;
pub mod scene;
pub mod timeline;
pub mod tween;

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use ease::Ease;
use job::{GsapJob, RenderPlan};
use timeline::{Position, Timeline};
use tween::Tween;

/// Refuse the GSAP runtime itself. Never vendored, never executed.
pub fn gsap_runtime() -> Result<()> {
    Err(DriverError::Unsupported(
        "GSAP runtime is not vendored or executed: proprietary Standard \
         'no charge' license (https://gsap.com/standard-license), no LICENSE \
         file, not OSI open source; using it inside an animation-building \
         tool is licence-gated. Use the Rust-form timeline/tween/ease shape \
         in this crate instead."
            .to_string(),
    ))
}

/// One tween in a request. Exactly one of `at_s`, `label`, `at_end`,
/// `after_end_s` must be set (the position on the timeline).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct TweenSpec {
    pub property: String,
    pub from: f64,
    pub to: f64,
    pub duration_ms: f64,
    pub ease: String,
    #[serde(default)]
    pub delay_ms: f64,
    #[serde(default)]
    pub repeat: u32,
    #[serde(default)]
    pub yoyo: bool,
    #[serde(default)]
    pub repeat_delay_ms: f64,
    #[serde(default)]
    pub at_s: Option<f64>,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub at_end: Option<bool>,
    #[serde(default)]
    pub after_end_s: Option<f64>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct LabelSpec {
    pub name: String,
    #[serde(default)]
    pub at_s: Option<f64>,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub at_end: Option<bool>,
    #[serde(default)]
    pub after_end_s: Option<f64>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct StaggerSpec {
    pub property: String,
    pub from: f64,
    pub to: f64,
    pub duration_ms: f64,
    pub ease: String,
    pub base_name: String,
    pub count: usize,
    pub step_s: f64,
    #[serde(default)]
    pub at_s: Option<f64>,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub at_end: Option<bool>,
    #[serde(default)]
    pub after_end_s: Option<f64>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SampleSpec {
    pub property: String,
    pub frame: u32,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct GsapTimelineRequest {
    pub brief: String,
    pub fps: f64,
    pub width: u32,
    pub height: u32,
    pub out_path: String,
    #[serde(default)]
    pub tweens: Vec<TweenSpec>,
    #[serde(default)]
    pub labels: Vec<LabelSpec>,
    #[serde(default)]
    pub stagger: Option<StaggerSpec>,
    /// Frames inspected against the seek contract (0 = NotMeasured).
    pub frames_checked: u32,
    #[serde(default)]
    pub sample: Vec<SampleSpec>,
    /// Round 4 opt-in real render (default false = plan only).
    /// Caller media: `real_frames` or `real_clips` (+
    /// `real_transitions`) or a single `source_path` rendered
    /// whole; result carries measured `real_output`.
    #[serde(flatten)]
    pub real: crate::rust_form::real_render::RealRenderFields,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SampledValue {
    pub property: String,
    pub frame: u32,
    pub value: f64,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct GsapTimelineResult {
    pub state: String,
    pub total_frames: u32,
    pub duration_ms: u64,
    pub render_plan: RenderPlan,
    pub sampled: Vec<SampledValue>,
    /// Round 4: measured real render, present only when
    /// `execute_real` rendered caller media.
    #[serde(default)]
    pub real_output: Option<crate::rust_form::real_render::RealOutput>,
}

fn position(
    at_s: Option<f64>,
    label: Option<String>,
    at_end: Option<bool>,
    after_end_s: Option<f64>,
) -> Result<Position> {
    let mut set = 0;
    if at_s.is_some() {
        set += 1;
    }
    if label.is_some() {
        set += 1;
    }
    if at_end.unwrap_or(false) {
        set += 1;
    }
    if after_end_s.is_some() {
        set += 1;
    }
    if set != 1 {
        return Err(DriverError::Input(
            "exactly one of at_s / label / at_end / after_end_s must be set".to_string(),
        ));
    }
    if let Some(at) = at_s {
        return Ok(Position::At(at));
    }
    if let Some(name) = label {
        return Ok(Position::Label(name));
    }
    if at_end.unwrap_or(false) {
        return Ok(Position::AtEnd);
    }
    Ok(Position::AfterEnd(after_end_s.unwrap()))
}

pub fn run_gsap_timeline(req: GsapTimelineRequest) -> Result<GsapTimelineResult> {
    // Round 4 execute_real: caller media rendered for real;
    // default plan unchanged.
    let real_output = req.real.execute("gsap-timeline")?;
    let mut timeline = Timeline::new();
    for spec in &req.tweens {
        let ease = Ease::parse(&spec.ease)
            .map_err(|e| DriverError::Input(format!("ease {:?}: {e}", spec.ease)))?;
        let mut tween = Tween::new(&spec.property, spec.from, spec.to, spec.duration_ms, ease)?;
        tween.delay_ms = spec.delay_ms;
        tween.repeat = spec.repeat;
        tween.yoyo = spec.yoyo;
        tween.repeat_delay_ms = spec.repeat_delay_ms;
        let pos = position(spec.at_s, spec.label.clone(), spec.at_end, spec.after_end_s)?;
        timeline.add(tween, pos)?;
    }
    for label in &req.labels {
        let pos = position(
            label.at_s,
            label.label.clone(),
            label.at_end,
            label.after_end_s,
        )?;
        timeline.add_label(&label.name, pos)?;
    }
    if let Some(stag) = &req.stagger {
        let ease = Ease::parse(&stag.ease)
            .map_err(|e| DriverError::Input(format!("ease {:?}: {e}", stag.ease)))?;
        let base = Tween::new(&stag.property, stag.from, stag.to, stag.duration_ms, ease)?;
        let pos = position(stag.at_s, stag.label.clone(), stag.at_end, stag.after_end_s)?;
        timeline.stagger(&base, &stag.base_name, stag.count, stag.step_s, pos)?;
    }

    let mut job = GsapJob::new(req.brief);
    job.plan(timeline, req.fps, req.width, req.height)?;
    job.build_scene()?;
    job.frame_check(req.frames_checked)?;
    let plan = job.render_plan(&req.out_path)?;
    let total_frames = plan.frames;
    let duration_ms = plan.duration_ms;
    // Sample values from the built scene before delivering.
    let mut sampled = Vec::new();
    if let Some(scene) = job.scene.as_ref() {
        for s in &req.sample {
            let value = scene
                .timeline
                .value_at_frame(&s.property, s.frame, req.fps)?;
            sampled.push(SampledValue {
                property: s.property.clone(),
                frame: s.frame,
                value,
            });
        }
    }
    job.deliver()?;
    Ok(GsapTimelineResult {
            real_output,
        state: format!("{:?}", job.state),
        total_frames,
        duration_ms,
        render_plan: plan,
        sampled,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_request() -> GsapTimelineRequest {
        GsapTimelineRequest {
            real: Default::default(),
            brief: "title rises in".to_string(),
            fps: 30.0,
            width: 1920,
            height: 1080,
            out_path: "out/gsap.mp4".to_string(),
            tweens: vec![
                TweenSpec {
                    property: "y".to_string(),
                    from: 100.0,
                    to: 0.0,
                    duration_ms: 1_000.0,
                    ease: "power2.out".to_string(),
                    delay_ms: 0.0,
                    repeat: 0,
                    yoyo: false,
                    repeat_delay_ms: 0.0,
                    at_s: Some(0.0),
                    label: None,
                    at_end: None,
                    after_end_s: None,
                },
                TweenSpec {
                    property: "opacity".to_string(),
                    from: 0.0,
                    to: 1.0,
                    duration_ms: 500.0,
                    ease: "none".to_string(),
                    delay_ms: 0.0,
                    repeat: 0,
                    yoyo: false,
                    repeat_delay_ms: 0.0,
                    at_s: None,
                    label: None,
                    at_end: Some(true),
                    after_end_s: None,
                },
            ],
            labels: vec![],
            stagger: None,
            frames_checked: 3,
            sample: vec![SampleSpec {
                property: "y".to_string(),
                frame: 15,
            }],
        }
    }

    #[test]
    fn gsap_timeline_delivers_and_samples() {
        let r = run_gsap_timeline(sample_request()).unwrap();
        assert_eq!(r.state, "Delivered");
        assert_eq!(r.total_frames, 45);
        assert_eq!(r.duration_ms, 1_500);
        assert_eq!(r.sampled.len(), 1);
        // power2.out at 0.5 progress is 0.75 of the way: 100 -> 25.0
        assert!((r.sampled[0].value - 25.0).abs() < 0.01);
        assert_eq!(r.render_plan.loudness_lufs, -14.0);
    }

    #[test]
    fn gsap_runtime_is_refused() {
        assert_eq!(gsap_runtime().unwrap_err().mcp_kind(), "unsupported");
    }

    #[test]
    fn gsap_unknown_ease_is_input_error() {
        let mut req = sample_request();
        req.tweens[0].ease = "wiggle".to_string();
        assert_eq!(run_gsap_timeline(req).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn gsap_zero_frames_checked_is_not_measured() {
        let mut req = sample_request();
        req.frames_checked = 0;
        assert_eq!(
            run_gsap_timeline(req).unwrap_err().mcp_kind(),
            "not_measured"
        );
    }
}
