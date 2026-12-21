//! Job state machine + render plan for one HTML file -> MP4.
//!
//! Shape from the skill: one HTML file, one paused timeline, deterministic
//! export. Aspect ratio changes the CANVAS height, never flat padding.

use super::error::{not_measured, unsupported, HtmlAnimError, Result};
use super::scene::SceneSpec;

/// The six motion languages. Tone decision, not a technical one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum MotionLanguage {
    /// Urgency, sport, news — arrives fast, brakes hard.
    Speed,
    /// Playful, product, consumer — grows from nothing, overshoots.
    Pop,
    /// Editorial, architectural — a hard edge uncovers it.
    Wipe,
    /// Premium, calm, luxury — barely moves, the fade does the work.
    Drift,
    /// Cinematic titles — comes up out of its own baseline.
    Rise,
    /// Photographic, dreamy — resolves from blurred.
    Focus,
}

impl MotionLanguage {
    pub fn from_name(name: &str) -> Result<Self> {
        match name {
            "speed" => Ok(MotionLanguage::Speed),
            "pop" => Ok(MotionLanguage::Pop),
            "wipe" => Ok(MotionLanguage::Wipe),
            "drift" => Ok(MotionLanguage::Drift),
            "rise" => Ok(MotionLanguage::Rise),
            "focus" => Ok(MotionLanguage::Focus),
            other => Err(HtmlAnimError::Input(format!(
                "unknown motion language '{other}'; one of speed/pop/wipe/drift/rise/focus"
            ))),
        }
    }

    pub fn name(&self) -> &'static str {
        match self {
            MotionLanguage::Speed => "speed",
            MotionLanguage::Pop => "pop",
            MotionLanguage::Wipe => "wipe",
            MotionLanguage::Drift => "drift",
            MotionLanguage::Rise => "rise",
            MotionLanguage::Focus => "focus",
        }
    }
}

/// Export aspect ratios. The canvas height varies; the width is fixed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum AspectRatio {
    /// 1:1 square.
    Square,
    /// 4:5 portrait.
    Portrait45,
    /// 9:16 vertical.
    Vertical916,
}

impl AspectRatio {
    pub fn from_name(name: &str) -> Result<Self> {
        match name {
            "1x1" | "1:1" => Ok(AspectRatio::Square),
            "4x5" | "4:5" => Ok(AspectRatio::Portrait45),
            "9x16" | "9:16" => Ok(AspectRatio::Vertical916),
            other => Err(HtmlAnimError::Input(format!(
                "unknown aspect ratio '{other}'; one of 1x1/4x5/9x16"
            ))),
        }
    }

    /// Canvas size for a 1080-wide internal coordinate space.
    pub fn canvas(&self) -> (u32, u32) {
        match self {
            AspectRatio::Square => (1080, 1080),
            AspectRatio::Portrait45 => (1080, 1350),
            AspectRatio::Vertical916 => (1080, 1920),
        }
    }

    pub fn name(&self) -> &'static str {
        match self {
            AspectRatio::Square => "1x1",
            AspectRatio::Portrait45 => "4x5",
            AspectRatio::Vertical916 => "9x16",
        }
    }
}

/// Job states. One step per transition; render only after verification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub enum JobState {
    Briefed,
    SceneBuilt,
    Verified,
    Rendered,
    Delivered,
}

/// The export contract: the three flags that decide platform acceptance.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ExportFlags {
    /// `yuv420p` — without it, platforms and QuickTime refuse to decode.
    pub pix_fmt_yuv420p: bool,
    /// `+faststart` — without it, playback waits for the whole download.
    pub faststart: bool,
    /// Silent audio track — some platforms reject video-only uploads.
    pub silent_audio: bool,
}

impl Default for ExportFlags {
    fn default() -> Self {
        ExportFlags {
            pix_fmt_yuv420p: true,
            faststart: true,
            silent_audio: true,
        }
    }
}

/// The render plan: frame count and the exact encoder flags.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct RenderPlan {
    pub aspect: AspectRatio,
    pub fps: u32,
    pub duration_s: f64,
    pub frames: u32,
    pub flags: ExportFlags,
}

impl RenderPlan {
    pub fn new(aspect: AspectRatio, fps: u32, duration_s: f64) -> Result<Self> {
        if fps == 0 || fps > 120 {
            return Err(HtmlAnimError::Input(format!(
                "fps {fps} out of range 1..=120"
            )));
        }
        if !(duration_s > 0.0) || duration_s > 600.0 {
            return Err(HtmlAnimError::Input(format!(
                "duration {duration_s}s out of range (0, 600]"
            )));
        }
        let frames = (duration_s * fps as f64).round() as u32;
        Ok(RenderPlan {
            aspect,
            fps,
            duration_s,
            frames,
            flags: ExportFlags::default(),
        })
    }
}

/// One HTML file -> MP4, as a state machine.
#[derive(Debug, serde::Serialize)]
pub struct HtmlAnimJob {
    pub state: JobState,
    pub language: MotionLanguage,
    pub scene: Option<SceneSpec>,
    pub plan: Option<RenderPlan>,
    /// Seconds of the longest motionless hold found by verification, if any.
    pub longest_still_s: Option<f64>,
}

impl HtmlAnimJob {
    pub fn new(language: MotionLanguage) -> Self {
        HtmlAnimJob {
            state: JobState::Briefed,
            language,
            scene: None,
            plan: None,
            longest_still_s: None,
        }
    }

    /// Build the scene: one HTML file, one paused timeline.
    pub fn build_scene(&mut self, scene: SceneSpec) -> Result<()> {
        if self.state != JobState::Briefed {
            return Err(HtmlAnimError::Input(
                "build_scene only from Briefed".to_string(),
            ));
        }
        scene.validate()?;
        self.scene = Some(scene);
        self.state = JobState::SceneBuilt;
        Ok(())
    }

    /// Verify by measuring. A motionless hold of >= 2 s reads as stuck and
    /// blocks the render; a still measurement is a number, not an opinion.
    pub fn verify(&mut self, longest_still_s: f64) -> Result<()> {
        if self.state != JobState::SceneBuilt {
            return Err(HtmlAnimError::Input(
                "verify only from SceneBuilt".to_string(),
            ));
        }
        if longest_still_s < 0.0 {
            return Err(HtmlAnimError::Input(
                "longest_still_s must be >= 0".to_string(),
            ));
        }
        self.longest_still_s = Some(longest_still_s);
        if longest_still_s >= 2.0 {
            return Err(HtmlAnimError::Input(format!(
                "scene holds motionless for {longest_still_s:.2}s (>= 2s reads as stuck); add a slow continuous drift"
            )));
        }
        self.state = JobState::Verified;
        Ok(())
    }

    /// Plan the export. Refuses anything the Lane A contract forbids.
    pub fn plan_render(&mut self, aspect: AspectRatio, fps: u32) -> Result<RenderPlan> {
        if self.state != JobState::Verified {
            return Err(HtmlAnimError::Input(
                "plan_render only after verify".to_string(),
            ));
        }
        let scene = self
            .scene
            .as_ref()
            .ok_or_else(|| HtmlAnimError::Input("no scene built".to_string()))?;
        let plan = RenderPlan::new(aspect, fps, scene.duration_s)?;
        self.plan = Some(plan.clone());
        self.state = JobState::Rendered;
        Ok(plan)
    }

    /// Deliver. The render itself is done by the Lane A driver (seek +
    /// screenshot + ffmpeg); this records the delivery, never fakes it.
    pub fn deliver(&mut self, measured_duration_s: Option<f64>) -> Result<()> {
        if self.state != JobState::Rendered {
            return Err(HtmlAnimError::Input(
                "deliver only from Rendered".to_string(),
            ));
        }
        let plan = self
            .plan
            .as_ref()
            .ok_or_else(|| HtmlAnimError::Input("no render plan".to_string()))?;
        match measured_duration_s {
            None => return Err(not_measured("no measured duration; delivery blocked")),
            Some(d) => {
                if (d - plan.duration_s).abs() > 0.15 {
                    return Err(HtmlAnimError::Input(format!(
                        "measured duration {d:.3}s differs from planned {:.3}s by > 0.15s",
                        plan.duration_s
                    )));
                }
            }
        }
        self.state = JobState::Delivered;
        Ok(())
    }

    /// Playwright export path: refused — Ali Studio's Lane A uses the cached
    /// headless Chrome directly, never the repo's export script.
    pub fn export_with_playwright(&self) -> Result<()> {
        Err(unsupported(
            "repo export.js (Playwright) is not used; Lane A screenshots via cached headless Chrome instead",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::super::scene::SceneSpec;
    use super::*;

    fn built_job() -> HtmlAnimJob {
        let mut job = HtmlAnimJob::new(MotionLanguage::Rise);
        job.build_scene(SceneSpec::new("wordmark", 2.0, 30))
            .unwrap();
        job
    }

    #[test]
    fn languages_round_trip() {
        for name in ["speed", "pop", "wipe", "drift", "rise", "focus"] {
            assert_eq!(MotionLanguage::from_name(name).unwrap().name(), name);
        }
        assert!(MotionLanguage::from_name("spin").is_err());
    }

    #[test]
    fn aspect_canvases() {
        assert_eq!(AspectRatio::Square.canvas(), (1080, 1080));
        assert_eq!(AspectRatio::Portrait45.canvas(), (1080, 1350));
        assert_eq!(AspectRatio::Vertical916.canvas(), (1080, 1920));
        assert!(AspectRatio::from_name("16x9").is_err());
    }

    #[test]
    fn still_hold_blocks_render() {
        let mut job = built_job();
        let err = job.verify(2.5).unwrap_err();
        assert!(matches!(err, HtmlAnimError::Input(_)));
        assert_eq!(job.state, JobState::SceneBuilt);
    }

    #[test]
    fn happy_path_delivers() {
        let mut job = built_job();
        job.verify(0.4).unwrap();
        let plan = job.plan_render(AspectRatio::Vertical916, 30).unwrap();
        assert_eq!(plan.frames, 60);
        assert!(plan.flags.pix_fmt_yuv420p && plan.flags.faststart && plan.flags.silent_audio);
        job.deliver(Some(2.0)).unwrap();
        assert_eq!(job.state, JobState::Delivered);
    }

    #[test]
    fn deliver_without_measurement_refused() {
        let mut job = built_job();
        job.verify(0.0).unwrap();
        job.plan_render(AspectRatio::Square, 30).unwrap();
        let err = job.deliver(None).unwrap_err();
        assert!(matches!(err, HtmlAnimError::NotMeasured(_)));
    }

    #[test]
    fn playwright_export_refused() {
        let job = built_job();
        assert!(matches!(
            job.export_with_playwright().unwrap_err(),
            HtmlAnimError::Unsupported(_)
        ));
    }
}
