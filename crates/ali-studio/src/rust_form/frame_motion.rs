//! Rust-form re-expression of frame-motion's workflow shape (original code).
//!
//! frame-motion (venthewise/frame-motion, MIT) is a Python skill: a scene is
//! an HTML page whose `window.seek(t)` draws the whole frame for time `t`,
//! Playwright screenshots it frame by frame, ffmpeg encodes the MP4.
//! This module is NOT a port of its code — the repo's scripts were never run
//! here (its content failed an execution-risk check) — it is the workflow's
//! shape in Rust, over Ali Studio's Lane A contract and existing tools.
//!
//! What maps where:
//!   probe / poster / sheet  -> SceneSpec + probe_times (stills via Lane A)
//!   draft / full            -> RenderPlan (seek + screenshot + ffmpeg)
//!   determinism             -> DeterminismCheck (same t twice, hashes equal)
//!   beats                   -> BeatMap (bpm -> beat times)
//!   audio loudnorm / mux    -> Ali Studio loudness (-14 LUFS) + export
//!   pops / loop / parallel  -> refused as Unsupported (no frame-diff or
//!                              multi-process driver in Ali Studio yet)

use crate::driver_common::DriverError;
use crate::rust_form::{Result, SceneSpec};

/// Aspect presets, exactly as frame-motion defines them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Preset {
    SixteenNine,
    NineSixteen,
    FourFive,
    OneOne,
}

impl Preset {
    pub fn size(self) -> (u32, u32) {
        match self {
            Preset::SixteenNine => (1920, 1080),
            Preset::NineSixteen => (1080, 1920),
            Preset::FourFive => (1080, 1350),
            Preset::OneOne => (1080, 1080),
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Preset::SixteenNine => "16:9",
            Preset::NineSixteen => "9:16",
            Preset::FourFive => "4:5",
            Preset::OneOne => "1:1",
        }
    }
}

/// A render job: draft (half-res, fast) or full (final).
#[derive(Debug, Clone, PartialEq)]
pub struct RenderPlan {
    pub scene: SceneSpec,
    pub preset: Preset,
    pub fps: u32,
    pub draft: bool,
    /// Subframes per frame for motion blur. sub == 1 means no blur.
    /// sub > 1 is refused until a blur-averaging driver exists.
    pub subframes: u32,
    /// Crf for the x264 encode (frame-motion default 16).
    pub crf: u32,
}

impl RenderPlan {
    pub fn new(scene: SceneSpec, preset: Preset, fps: u32, draft: bool) -> Result<Self> {
        scene.validate()?;
        if scene.html_path.as_deref().map_or(true, |p| p.is_empty()) {
            return Err(DriverError::Input(
                "frame-motion scene needs an html_path (the seek(t) page)".to_string(),
            ));
        }
        if fps == 0 || fps > 120 {
            return Err(DriverError::Input("fps must be 1..=120".to_string()));
        }
        Ok(Self {
            scene,
            preset,
            fps,
            draft,
            subframes: 1,
            crf: 16,
        })
    }

    pub fn with_motion_blur(mut self, subframes: u32) -> Result<Self> {
        if subframes > 1 {
            return Err(DriverError::Unsupported(
                "motion blur (subframes > 1) needs a subframe-averaging driver, \
                 not implemented in Ali Studio yet"
                    .to_string(),
            ));
        }
        self.subframes = subframes;
        Ok(self)
    }

    /// Output pixel size: draft renders at half resolution, same layout.
    pub fn output_size(&self) -> (u32, u32) {
        let (w, h) = self.preset.size();
        if self.draft {
            (w / 2, h / 2)
        } else {
            (w, h)
        }
    }

    pub fn frame_count(&self) -> Result<u32> {
        Ok(u32::try_from(self.scene.frame_count()).unwrap_or(u32::MAX))
    }
}

/// Beat grid from a BPM value: beat i lands at i * 60 / bpm seconds.
#[derive(Debug, Clone, PartialEq)]
pub struct BeatMap {
    pub bpm: f64,
    pub duration_s: f64,
}

impl BeatMap {
    pub fn new(bpm: f64, duration_s: f64) -> Result<Self> {
        if !(70.0..=220.0).contains(&bpm) {
            return Err(DriverError::Input("bpm must be 70..=220".to_string()));
        }
        if !(duration_s > 0.0) {
            return Err(DriverError::Input("duration_s must be > 0".to_string()));
        }
        Ok(Self { bpm, duration_s })
    }

    pub fn beat_times(&self) -> Vec<f64> {
        let step = 60.0 / self.bpm;
        let mut times = Vec::new();
        let mut t = 0.0;
        while t < self.duration_s {
            times.push((t * 1000.0).round() / 1000.0);
            t += step;
        }
        times
    }
}

/// frame-motion's `determinism` check in Rust form: capture the same time
/// twice; the two frame hashes must be identical, otherwise the scene leaks
/// state between frames. The capture function is supplied by the caller so
/// this stays testable without a browser.
pub struct DeterminismCheck;

impl DeterminismCheck {
    pub fn check<F>(t: f64, mut capture: F) -> Result<bool>
    where
        F: FnMut(f64) -> Result<String>,
    {
        let first = capture(t)?;
        let second = capture(t)?;
        if first == second {
            Ok(true)
        } else {
            Err(DriverError::NotMeasured(format!(
                "scene is not deterministic at t={t}: two captures differ"
            )))
        }
    }
}

/// frame-motion's `pops`, `loop` and `parallel` commands are refused until
/// their drivers exist: pops needs frame-diff pixels, loop needs a seam
/// comparison, parallel needs multi-process orchestration.
pub fn pops_check(_video_path: &str) -> Result<()> {
    Err(DriverError::Unsupported(
        "pops check needs a frame-diff driver over decoded pixels, \
         not implemented in Ali Studio yet"
            .to_string(),
    ))
}

pub fn loop_check(_scene: &SceneSpec) -> Result<()> {
    Err(DriverError::Unsupported(
        "loop seam check needs first/last-frame position and velocity \
         comparison, not implemented in Ali Studio yet"
            .to_string(),
    ))
}

pub fn parallel_render(_plan: &RenderPlan, _jobs: u32) -> Result<()> {
    Err(DriverError::Unsupported(
        "parallel render needs multi-process browser orchestration, \
         not implemented in Ali Studio yet"
            .to_string(),
    ))
}

/// Loudness target for mux, shared with Ali Studio's loudness tool.
pub const MUX_LUFS: f64 = -14.0;

#[cfg(test)]
mod tests {
    use super::*;

    fn spec() -> SceneSpec {
        let mut s = SceneSpec::new("scene", 2000, 30).unwrap();
        s.html_path = Some("scene.html".to_string());
        s.width = Some(1920);
        s.height = Some(1080);
        s
    }

    #[test]
    fn valid_scene_passes() {
        assert!(spec().validate().is_ok());
        assert_eq!(spec().frame_count(), 60);
    }

    #[test]
    fn non_seekable_scene_refused() {
        let mut s = spec();
        s.seekable = false;
        let e = s.validate().unwrap_err();
        assert_eq!(e.mcp_kind(), "unsupported");
    }

    #[test]
    fn network_scene_refused() {
        let mut s = spec();
        s.fetches_at_render = true;
        assert_eq!(s.validate().unwrap_err().mcp_kind(), "unsupported");
    }

    #[test]
    fn draft_is_half_res() {
        let plan = RenderPlan::new(spec(), Preset::SixteenNine, 30, true).unwrap();
        assert_eq!(plan.output_size(), (960, 540));
        assert_eq!(plan.frame_count().unwrap(), 60);
    }

    #[test]
    fn motion_blur_refused() {
        let plan = RenderPlan::new(spec(), Preset::SixteenNine, 30, false).unwrap();
        let e = plan.with_motion_blur(3).unwrap_err();
        assert_eq!(e.mcp_kind(), "unsupported");
    }

    #[test]
    fn beat_map_120bpm_2s() {
        let beats = BeatMap::new(120.0, 2.0).unwrap().beat_times();
        assert_eq!(beats, vec![0.0, 0.5, 1.0, 1.5]);
    }

    #[test]
    fn determinism_passes_on_stable_capture() {
        let ok = DeterminismCheck::check(1.3, |t| Ok(format!("frame-{t}"))).unwrap();
        assert!(ok);
    }

    #[test]
    fn determinism_fails_on_leaking_capture() {
        let mut n = 0;
        let r = DeterminismCheck::check(1.3, |_t| {
            n += 1;
            Ok(format!("frame-{n}"))
        });
        assert_eq!(r.unwrap_err().mcp_kind(), "not_measured");
    }

    #[test]
    fn review_gate_bar_8() {
        // Shared ReviewGate (Agent T dedup): bar 8, max 3 rounds, 7 axes.
        use crate::rust_form::{AxisScore, ReviewGate};
        let mut gate = ReviewGate::new(8, 3).unwrap();
        let scores = vec![
            AxisScore::new("hook", 8).unwrap(),
            AxisScore::new("readability", 9).unwrap(),
            AxisScore::new("motion_quality", 8).unwrap(),
            AxisScore::new("continuity", 8).unwrap(),
            AxisScore::new("rhythm", 9).unwrap(),
            AxisScore::new("originality", 8).unwrap(),
            AxisScore::new("ending", 8).unwrap(),
        ];
        assert!(gate.record_round(scores).unwrap());
        assert!(gate.passed());
        let mut low = ReviewGate::new(8, 3).unwrap();
        let low_scores = vec![
            AxisScore::new("hook", 8).unwrap(),
            AxisScore::new("readability", 9).unwrap(),
            AxisScore::new("motion_quality", 8).unwrap(),
            AxisScore::new("continuity", 8).unwrap(),
            AxisScore::new("rhythm", 7).unwrap(),
            AxisScore::new("originality", 8).unwrap(),
            AxisScore::new("ending", 8).unwrap(),
        ];
        assert!(!low.record_round(low_scores).unwrap());
        assert!(!low.passed());
    }

    #[test]
    fn pops_loop_parallel_refused() {
        assert_eq!(pops_check("x.mp4").unwrap_err().mcp_kind(), "unsupported");
        assert_eq!(loop_check(&spec()).unwrap_err().mcp_kind(), "unsupported");
        let plan = RenderPlan::new(spec(), Preset::SixteenNine, 30, false).unwrap();
        assert_eq!(
            parallel_render(&plan, 4).unwrap_err().mcp_kind(),
            "unsupported"
        );
    }
}

impl Preset {
    /// Parse a preset name ("16:9" | "9:16" | "4:5" | "1:1").
    /// Anything else is an Input error, never a guessed size.
    pub fn from_name(name: &str) -> Result<Self> {
        match name {
            "16:9" => Ok(Preset::SixteenNine),
            "9:16" => Ok(Preset::NineSixteen),
            "4:5" => Ok(Preset::FourFive),
            "1:1" => Ok(Preset::OneOne),
            other => Err(DriverError::Input(format!(
                "unknown frame-motion preset {other:?} (16:9 | 9:16 | 4:5 | 1:1)"
            ))),
        }
    }
}

/// Request for a one-shot frame-motion run (CLI / VideoEngine
/// wrapper). The scene is a seek(t) HTML page; the plan is
/// deterministic (draft = half resolution). With `render_out`
/// the plan is actually rendered through the vawe Lane A driver
/// (headless-Chrome screenshots + ffmpeg); without it the run
/// returns the plan only. Motion blur (subframes > 1), pops,
/// loop and parallel checks are refused `Unsupported`.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct FrameMotionRequest {
    pub html_path: String,
    #[serde(default = "default_preset_name")]
    pub preset: String,
    pub duration_s: f64,
    #[serde(default = "default_fps")]
    pub fps: u32,
    #[serde(default)]
    pub draft: bool,
    #[serde(default = "default_true")]
    pub seekable: bool,
    #[serde(default)]
    pub needs_network: bool,
    #[serde(default = "default_true")]
    pub assets_vendored: bool,
    /// Beats per minute for the beat grid, if any (70..=220).
    #[serde(default)]
    pub bpm: Option<f64>,
    /// Render the plan to this MP4 (Lane A). None = plan only.
    #[serde(default)]
    pub render_out: Option<std::path::PathBuf>,
}

fn default_preset_name() -> String {
    "16:9".to_string()
}

fn default_fps() -> u32 {
    30
}

fn default_true() -> bool {
    true
}

/// Result of a frame-motion run.
#[derive(Debug, Clone, serde::Serialize)]
pub struct FrameMotionResult {
    pub frames: u32,
    pub width: u32,
    pub height: u32,
    pub draft: bool,
    pub beat_times: Option<Vec<f64>>,
    /// Lane A render outcome, when `render_out` was given.
    pub rendered: Option<super::vawe::RenderReport>,
}

/// Build the render plan (and the beat grid, if a BPM was given),
/// and render it through vawe when `render_out` is set.
pub fn run_frame_motion(req: FrameMotionRequest) -> Result<FrameMotionResult> {
    let preset = Preset::from_name(&req.preset)?;
    let duration_ms = (req.duration_s * 1000.0).round() as u64;
    let mut scene = SceneSpec::new("frame-motion-scene", duration_ms, req.fps)?;
    scene.html_path = Some(req.html_path.clone());
    let (w, h) = preset.size();
    scene.width = Some(w);
    scene.height = Some(h);
    scene.seekable = req.seekable;
    scene.fetches_at_render = req.needs_network;
    scene.assets_vendored = req.assets_vendored;
    let plan = RenderPlan::new(scene, preset, req.fps, req.draft)?;
    let frames = plan.frame_count()?;
    let (width, height) = plan.output_size();
    let beat_times = match req.bpm {
        Some(bpm) => Some(BeatMap::new(bpm, req.duration_s)?.beat_times()),
        None => None,
    };
    let rendered = match &req.render_out {
        Some(out) => {
            let spec = super::vawe::RenderSpec {
                html: std::path::PathBuf::from(&req.html_path),
                out: out.clone(),
                duration_s: req.duration_s,
                fps: req.fps,
                width,
                height,
            };
            let (chrome, ffmpeg, ffprobe) = super::vawe::tool_paths();
            let workdir = out
                .parent()
                .map(|p| p.join("frames"))
                .unwrap_or_else(|| std::path::PathBuf::from("frames"));
            Some(super::vawe::render(
                &spec, &chrome, &ffmpeg, &ffprobe, &workdir,
            )?)
        }
        None => None,
    };
    Ok(FrameMotionResult {
        frames,
        width,
        height,
        draft: req.draft,
        beat_times,
        rendered,
    })
}
