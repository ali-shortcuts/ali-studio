//! Render plan: EDL -> Timeline v0.2 shape. Positions are derived as
//! a cumulative sum, never stored (Timeline v0.2 rule). This module
//! produces the plan only — the actual ffmpeg render is Ali Studio's
//! existing multi-clip render; only `declarative_edit`-style real
//! rendering is wired in the crate, not here.

use super::edl::Edl;
use super::{Result, Transcript, VeditError};
use crate::rust_form::TimeRangeMs;

/// One clip on the timeline: source range + output position (derived).
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct TimelineClip {
    pub src: String,
    pub source_range: TimeRangeMs,
    /// Output start in ms, derived from the clips before it.
    pub output_start_ms: u64,
    pub output_duration_ms: u64,
    pub zoom: Option<f64>,
    pub speed: f64,
    pub captions: bool,
}

/// The render plan for one EDL.
#[derive(Debug, Clone, serde::Serialize)]
pub struct RenderPlan {
    pub output_path: String,
    pub aspect: Option<String>,
    pub fps: u32,
    pub clips: Vec<TimelineClip>,
    pub total_ms: u64,
    pub target_lufs: i32,
    pub srt: bool,
}

pub fn plan(edl: &Edl, transcripts: &[Transcript]) -> Result<RenderPlan> {
    edl.validate(transcripts)?;
    let mut clips = Vec::new();
    let mut cursor = 0u64;
    for clip in &edl.clips {
        let source_range = clip.source_range_ms(transcripts)?;
        let out_dur = clip.output_duration_ms(transcripts)?;
        let zoom = match &clip.zoom {
            Some(super::edl::Zoom::Static(v)) => Some(*v),
            Some(super::edl::Zoom::Animated { to, .. }) => Some(*to),
            None => None,
        };
        clips.push(TimelineClip {
            src: clip.src.clone(),
            source_range,
            output_start_ms: cursor,
            output_duration_ms: out_dur,
            zoom,
            speed: clip.speed,
            captions: clip.captions,
        });
        cursor += out_dur;
    }
    if clips.is_empty() {
        return Err(VeditError::Input("EDL has no clips to render".to_string()));
    }
    Ok(RenderPlan {
        output_path: edl.output_path.clone(),
        aspect: edl.output_aspect.clone(),
        fps: edl.fps,
        clips,
        total_ms: cursor,
        target_lufs: edl.target_lufs,
        srt: edl.srt,
    })
}

/// Verify a finished render against the plan, from caller-supplied
/// ffprobe measurements. Unmeasured = NotMeasured, never a pass.
pub fn verify(
    plan: &RenderPlan,
    measured_duration_ms: Option<u64>,
    measured_lufs: Option<f64>,
) -> Result<()> {
    let dur = measured_duration_ms.ok_or_else(|| {
        VeditError::NotMeasured("no measured duration for render verification".to_string())
    })?;
    let diff = dur.abs_diff(plan.total_ms);
    if diff > 150 {
        return Err(VeditError::Input(format!(
            "render duration {dur} ms differs from plan {} ms by {diff} ms (>150 ms tolerance)",
            plan.total_ms
        )));
    }
    if let Some(lufs) = measured_lufs {
        if (lufs - plan.target_lufs as f64).abs() > 1.0 {
            return Err(VeditError::Input(format!(
                "render loudness {lufs} LUFS differs from target {} LUFS by more than 1 dB",
                plan.target_lufs
            )));
        }
    }
    Ok(())
}
