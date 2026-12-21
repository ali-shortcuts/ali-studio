//! Job: an Anime.js animation as an Ali Studio Lane A render plan.
//!
//! Flow: brief -> timeline built -> frame-checked -> render planned ->
//! delivered. The render plan is data only (frame count, fps, size,
//! seek contract); the actual Chrome + ffmpeg render is done by the
//! Lane A driver in the main crate, never here.

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use crate::rust_form::animejs::timeline::Timeline;

/// Lane A scene contract for an Anime.js timeline: a self-contained HTML
/// page whose animation is a pure function of frame. No network fetches,
/// no CDN at render time, no wall clock.
#[derive(Debug, Clone, PartialEq)]
pub struct SceneSpec {
    /// Width in px.
    pub width: u32,
    /// Height in px.
    pub height: u32,
    /// Frames per second.
    pub fps: f64,
    /// Total frames to render.
    pub frames: u64,
    /// Local (vendored) path of the anime.js bundle, if any. Empty means
    /// the scene inlines its own tween code.
    pub anime_bundle: String,
    /// Local asset files only (bare filenames, no URLs).
    pub assets: Vec<String>,
}

impl SceneSpec {
    pub fn validate(&self) -> Result<()> {
        if self.width == 0 || self.height == 0 {
            return Err(DriverError::Input(
                "scene width/height must be > 0".to_string(),
            ));
        }
        if self.fps <= 0.0 || !self.fps.is_finite() {
            return Err(DriverError::Input(format!(
                "scene fps must be > 0, got {}",
                self.fps
            )));
        }
        if self.frames == 0 {
            return Err(DriverError::Input(
                "scene must render at least 1 frame".to_string(),
            ));
        }
        for a in &self.assets {
            if a.contains("://") || a.starts_with('/') || a.contains("..") {
                return Err(DriverError::Input(format!(
                    "scene assets must be bare local filenames, got {a:?}"
                )));
            }
        }
        Ok(())
    }
}

/// Render plan produced by a delivered job.
#[derive(Debug, Clone, PartialEq)]
pub struct RenderPlan {
    pub scene: SceneSpec,
    /// Duration in ms covered by the plan.
    pub duration_ms: f64,
    /// Target loudness (Lane A renders are silent by default; kept for
    /// the Ali Studio export contract).
    pub loudness_lufs: f64,
}

/// Job stages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobStage {
    Briefed,
    Timelined,
    Checked,
    RenderPlanned,
    Delivered,
}

/// An Anime.js animation job.
#[derive(Debug)]
pub struct AnimeJob {
    pub name: String,
    pub stage: JobStage,
    pub timeline: Timeline,
    /// Frame-check result: measured frame values, if the caller supplied
    /// them. `None` means not checked.
    pub checked_frames: Option<u64>,
    pub render_plan: Option<RenderPlan>,
}

impl AnimeJob {
    pub fn new(name: &str) -> Result<AnimeJob> {
        if name.is_empty() {
            return Err(DriverError::Input("job name must not be empty".to_string()));
        }
        Ok(AnimeJob {
            name: name.to_string(),
            stage: JobStage::Briefed,
            timeline: Timeline::new(),
            checked_frames: None,
            render_plan: None,
        })
    }

    fn require(&self, stage: JobStage, what: &str) -> Result<()> {
        if self.stage != stage {
            return Err(DriverError::Input(format!(
                "cannot {what} in stage {:?} (need {:?})",
                self.stage, stage
            )));
        }
        Ok(())
    }

    /// Attach the finished timeline. Moves Briefed -> Timelined.
    pub fn set_timeline(&mut self, timeline: Timeline) -> Result<()> {
        self.require(JobStage::Briefed, "set timeline")?;
        if timeline.entries.is_empty() {
            return Err(DriverError::Input(
                "timeline must have at least one entry".to_string(),
            ));
        }
        self.timeline = timeline;
        self.stage = JobStage::Timelined;
        Ok(())
    }

    /// Frame check: the caller renders (or dry-runs) `frames` frames and
    /// reports how many matched the expected values. Only caller-supplied
    /// measurements count; nothing is invented here.
    pub fn frame_check(&mut self, frames_rendered: u64, frames_matching: u64) -> Result<()> {
        self.require(JobStage::Timelined, "frame-check")?;
        if frames_matching > frames_rendered {
            return Err(DriverError::Input(
                "matching frames cannot exceed rendered frames".to_string(),
            ));
        }
        if frames_rendered == 0 {
            return Err(DriverError::NotMeasured(
                "no frames rendered, nothing checked".to_string(),
            ));
        }
        self.checked_frames = Some(frames_matching);
        self.stage = JobStage::Checked;
        Ok(())
    }

    /// Build the Lane A render plan. Moves Checked -> RenderPlanned.
    pub fn render_plan(&mut self, scene: SceneSpec) -> Result<RenderPlan> {
        self.require(JobStage::Checked, "build render plan")?;
        scene.validate()?;
        let duration_ms = self
            .timeline
            .total_ms()
            .ok_or_else(|| DriverError::Unsupported(
                "infinite loop in timeline: bound the frame count explicitly".to_string(),
            ))?;
        let expected_frames = self.timeline.frame_count(scene.fps)?;
        if scene.frames != expected_frames {
            return Err(DriverError::Input(format!(
                "scene frames {} do not cover timeline ({} frames at {} fps)",
                scene.frames, expected_frames, scene.fps
            )));
        }
        let plan = RenderPlan {
            scene,
            duration_ms,
            loudness_lufs: -14.0,
        };
        self.render_plan = Some(plan.clone());
        self.stage = JobStage::RenderPlanned;
        Ok(plan)
    }

    /// Deliver. Moves RenderPlanned -> Delivered.
    pub fn deliver(&mut self) -> Result<()> {
        self.require(JobStage::RenderPlanned, "deliver")?;
        self.stage = JobStage::Delivered;
        Ok(())
    }
}

/// Refused operations — Anime.js features that need a live browser event
/// loop or user input and therefore cannot be a Lane A seekable scene.
pub fn refuse_wall_clock_play() -> DriverError {
    DriverError::Unsupported(
        "wall-clock playback (play/pause on a live clock) is not seekable; use values_at_frame instead".to_string(),
    )
}

pub fn refuse_draggable() -> DriverError {
    DriverError::Unsupported(
        "draggable needs live pointer input; not a seekable scene".to_string(),
    )
}

pub fn refuse_scroll_observer() -> DriverError {
    DriverError::Unsupported(
        "scroll observer needs a live viewport; not a seekable scene".to_string(),
    )
}

pub fn refuse_waapi_playback() -> DriverError {
    DriverError::Unsupported(
        "WAAPI playback is driven by the browser compositor clock; not seekable here".to_string(),
    )
}

pub fn refuse_unseeded_random() -> DriverError {
    DriverError::Unsupported(
        "unseeded random() is not deterministic; use seeded_shuffle_delays with a fixed seed".to_string(),
    )
}

pub fn refuse_svg_morph() -> DriverError {
    DriverError::Unsupported(
        "SVG morphing needs path interpolation in a live DOM; not a seekable scene here".to_string(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rust_form::animejs::ease::Ease;
    use crate::rust_form::animejs::timeline::{Position, Timeline};
    use crate::rust_form::animejs::tween::{AnimValue, Tween};

    fn timeline_1s() -> Timeline {
        let mut tl = Timeline::new();
        let t = Tween::from_to(
            ".square",
            "x",
            AnimValue::Number(0.0),
            AnimValue::Number(320.0),
            1000.0,
            Ease::parse("inOutQuint").unwrap(),
        )
        .unwrap();
        tl.add(t, Position::At(0.0)).unwrap();
        tl
    }

    #[test]
    fn full_flow_delivers() {
        let mut job = AnimeJob::new("hero").unwrap();
        job.set_timeline(timeline_1s()).unwrap();
        assert_eq!(job.stage, JobStage::Timelined);
        job.frame_check(30, 30).unwrap();
        let scene = SceneSpec {
            width: 640,
            height: 360,
            fps: 30.0,
            frames: 30,
            anime_bundle: String::new(),
            assets: vec![],
        };
        let plan = job.render_plan(scene).unwrap();
        assert_eq!(plan.duration_ms, 1000.0);
        assert_eq!(plan.loudness_lufs, -14.0);
        job.deliver().unwrap();
        assert_eq!(job.stage, JobStage::Delivered);
    }

    #[test]
    fn stage_order_is_enforced() {
        let mut job = AnimeJob::new("hero").unwrap();
        assert!(job.frame_check(1, 1).is_err());
        assert!(job.deliver().is_err());
    }

    #[test]
    fn frame_mismatch_is_rejected() {
        let mut job = AnimeJob::new("hero").unwrap();
        job.set_timeline(timeline_1s()).unwrap();
        job.frame_check(30, 30).unwrap();
        let scene = SceneSpec {
            width: 640,
            height: 360,
            fps: 30.0,
            frames: 29,
            anime_bundle: String::new(),
            assets: vec![],
        };
        assert!(job.render_plan(scene).is_err());
    }

    #[test]
    fn scene_rejects_remote_assets() {
        let scene = SceneSpec {
            width: 640,
            height: 360,
            fps: 30.0,
            frames: 30,
            anime_bundle: String::new(),
            assets: vec!["https://cdn.example.com/a.png".to_string()],
        };
        assert!(scene.validate().is_err());
    }

    #[test]
    fn refusals_are_unsupported() {
        assert!(matches!(
            refuse_wall_clock_play(),
            DriverError::Unsupported(_)
        ));
        assert!(matches!(refuse_draggable(), DriverError::Unsupported(_)));
        assert!(matches!(
            refuse_scroll_observer(),
            DriverError::Unsupported(_)
        ));
        assert!(matches!(
            refuse_waapi_playback(),
            DriverError::Unsupported(_)
        ));
        assert!(matches!(
            refuse_unseeded_random(),
            DriverError::Unsupported(_)
        ));
        assert!(matches!(refuse_svg_morph(), DriverError::Unsupported(_)));
    }
}
