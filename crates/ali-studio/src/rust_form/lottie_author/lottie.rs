//! Lottie scene model: structural validation + the job state machine.
//!
//! Validation is structural only (no JSON parser crate is available offline,
//! so the doc is validated from caller-supplied fields plus a raw-text scan
//! for the two banned patterns). The render driver in `render.rs` never
//! executes anything found in the JSON.

use crate::driver_common::DriverError;
use crate::rust_form::Result;


/// The minimal structural facts a Lottie document must carry.
/// Mirrors the Bodymovin header: version, frame rate, in/out points,
/// canvas size, and at least one layer.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LottieDoc {
    /// Bodymovin version string, e.g. "5.7.4".
    pub version: String,
    /// Frames per second (must be > 0).
    pub fps: f64,
    /// In-point frame.
    pub in_point: f64,
    /// Out-point frame (must be > in-point).
    pub out_point: f64,
    /// Canvas width in px (must be > 0).
    pub width: u32,
    /// Canvas height in px (must be > 0).
    pub height: u32,
    /// Number of layers (must be >= 1).
    pub layer_count: usize,
}

impl LottieDoc {
    /// Total frames of the composition: `op - ip`.
    pub fn frame_count(&self) -> u32 {
        (self.out_point - self.in_point).max(0.0) as u32
    }

    /// Duration in milliseconds, derived from frame count and fps.
    pub fn duration_ms(&self) -> u64 {
        if self.fps <= 0.0 {
            return 0;
        }
        ((self.frame_count() as f64 / self.fps) * 1000.0).round() as u64
    }

    /// Structural validation of the header facts.
    pub fn validate(&self) -> Result<()> {
        if self.version.trim().is_empty() {
            return Err(DriverError::Input("lottie doc has no version (v)".to_string()));
        }
        if !(self.fps > 0.0) {
            return Err(DriverError::Input("lottie doc fps must be > 0".to_string()));
        }
        if self.out_point <= self.in_point {
            return Err(DriverError::Input("lottie doc out-point must be greater than in-point".to_string()));
        }
        if self.width == 0 || self.height == 0 {
            return Err(DriverError::Input("lottie doc canvas size must be non-zero".to_string()));
        }
        if self.layer_count == 0 {
            return Err(DriverError::Input("lottie doc has no layers".to_string()));
        }
        Ok(())
    }
}

/// Scan raw Lottie JSON text for patterns Lane A must never execute.
///
/// - `"x": "..."` — an After Effects expression string. The skill itself
///   says to avoid expressions; the full lottie-web build runs them via
///   `eval(...)`. Refused as `Unsupported`.
/// - `http://` / `https://` inside an asset path — remote assets would be a
///   render-time network fetch, which Lane A forbids. Refused as `Input`.
pub fn scan_json_text(text: &str) -> Result<()> {
    // A bare `"x"` key followed by a string value is the expression carrier
    // in Bodymovin JSON (expressions live on keyframe `"x"` properties).
    // Whitespace-tolerant: look for `"x"` then `:` then a quote.
    let bytes = text.as_bytes();
    let mut i = 0;
    while i + 3 < bytes.len() {
        if bytes[i] == b'"' && bytes[i + 1] == b'x' && bytes[i + 2] == b'"' {
            let mut j = i + 3;
            while j < bytes.len() && (bytes[j] as char).is_whitespace() {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b':' {
                j += 1;
                while j < bytes.len() && (bytes[j] as char).is_whitespace() {
                    j += 1;
                }
                if j < bytes.len() && bytes[j] == b'"' {
                    return Err(DriverError::Unsupported(
                        "lottie doc contains an expression (\"x\" string); \
                         expressions are never executed — bake the values instead"
                            .to_string(),
                    ));
                }
            }
        }
        i += 1;
    }
    if text.contains("http://") || text.contains("https://") {
        return Err(DriverError::Input(
            "lottie doc references a remote asset URL; Lane A requires \
             local assets vendored next to the scene"
                .to_string(),
        ));
    }
    Ok(())
}

/// The Lane A contract for one Lottie scene, mirroring the player contract:
/// `public/projects/<project>/<scene>/lottie.json`, assets as bare filenames
/// next to it, fonts vendored next to it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SceneSpec {
    /// Project slug, e.g. "promo".
    pub project: String,
    /// Scene slug, e.g. "scene-1" (ordering comes from the trailing number).
    pub scene: String,
    /// Path to the `lottie.json` file, relative to the project dir.
    pub lottie_path: String,
    /// Bare filenames of image assets next to the scene (no URLs, no `..`).
    pub images: Vec<String>,
    /// Bare filenames of font files next to the scene.
    pub fonts: Vec<String>,
}

impl SceneSpec {
    pub fn validate(&self) -> Result<()> {
        if self.project.trim().is_empty() || self.scene.trim().is_empty() {
            return Err(DriverError::Input("scene spec needs a non-empty project and scene slug".to_string()));
        }
        if !self.lottie_path.ends_with("lottie.json") {
            return Err(DriverError::Input("scene spec lottie_path must end in lottie.json".to_string()));
        }
        for asset in self.images.iter().chain(self.fonts.iter()) {
            if asset.contains("://") || asset.contains("..") || asset.contains('/') {
                return Err(DriverError::Input(format!(
                    "asset {asset:?} must be a bare filename next to the scene"
                )));
            }
        }
        Ok(())
    }
}

/// A Lottie scene as Ali Studio sees it: validated doc + scene spec.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LottieScene {
    pub doc: LottieDoc,
    pub spec: SceneSpec,
}

impl LottieScene {
    pub fn validate(&self) -> Result<()> {
        self.doc.validate()?;
        self.spec.validate()
    }

    /// Frame count of the whole scene, for the render plan.
    pub fn frames(&self) -> u32 {
        self.doc.frame_count()
    }
}

/// Job state machine: brief -> authored -> validated -> frame-checked ->
/// rendered -> delivered. Steps never run out of order; a failed frame
/// check blocks the render, and delivery is blocked until verify passes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobState {
    Idle,
    Briefed,
    Authored,
    Validated,
    FrameChecked,
    Rendered,
    Delivered,
}

#[derive(Debug)]
pub struct LottieJob {
    pub state: JobState,
    pub scene: Option<LottieScene>,
    /// Caller-supplied review score (0-10); delivery needs >= 8, like the
    /// other Rust-form film jobs. None means not reviewed.
    pub review_score: Option<u8>,
    pub review_rounds: u8,
}

impl LottieJob {
    pub fn new() -> Self {
        Self { state: JobState::Idle, scene: None, review_score: None, review_rounds: 0 }
    }

    pub fn brief(&mut self) -> Result<()> {
        if self.state != JobState::Idle {
            return Err(DriverError::Input("brief() only from Idle".to_string()));
        }
        self.state = JobState::Briefed;
        Ok(())
    }

    /// Author the scene: ground it on real assets (SVG / data / screenshot),
    /// per the skill's prompt guide — never invent the geometry.
    pub fn author(&mut self, scene: LottieScene) -> Result<()> {
        if self.state != JobState::Briefed {
            return Err(DriverError::Input("author() only after brief()".to_string()));
        }
        scene.validate()?;
        self.scene = Some(scene);
        self.state = JobState::Authored;
        Ok(())
    }

    /// Validate the authored JSON text (expression + remote-asset scan).
    pub fn validate_json(&mut self, json_text: &str) -> Result<()> {
        if self.state != JobState::Authored {
            return Err(DriverError::Input("validate_json() only after author()".to_string()));
        }
        scan_json_text(json_text)?;
        self.state = JobState::Validated;
        Ok(())
    }

    /// Frame check: the caller supplies the measured frame count from a
    /// probe render; it must equal the doc's frame count. Unmeasured means
    /// `NotMeasured`, never a fake pass.
    pub fn frame_check(&mut self, measured_frames: Option<u32>) -> Result<()> {
        if self.state != JobState::Validated {
            return Err(DriverError::Input("frame_check() only after validate_json()".to_string()));
        }
        let expected = self.scene.as_ref().map(|s| s.frames()).unwrap_or(0);
        match measured_frames {
            None => return Err(DriverError::NotMeasured("frame check needs a measured frame count".to_string())),
            Some(got) if got != expected => {
                return Err(DriverError::Input(format!(
                    "frame check failed: expected {expected} frames, measured {got}"
                )))
            }
            Some(_) => {}
        }
        self.state = JobState::FrameChecked;
        Ok(())
    }

    /// Review gate: bar 8/10, max 3 rounds (same as the other film jobs).
    pub fn review(&mut self, score: u8) -> Result<bool> {
        if self.state != JobState::FrameChecked && self.state != JobState::Rendered {
            return Err(DriverError::Input("review() only after frame_check()/render()".to_string()));
        }
        self.review_rounds += 1;
        if self.review_rounds > 3 {
            return Err(DriverError::Input("review: max 3 rounds exceeded".to_string()));
        }
        self.review_score = Some(score);
        Ok(score >= 8)
    }

    pub fn render(&mut self) -> Result<()> {
        if self.state != JobState::FrameChecked {
            return Err(DriverError::Input("render() only after frame_check()".to_string()));
        }
        self.state = JobState::Rendered;
        Ok(())
    }

    pub fn deliver(&mut self) -> Result<()> {
        if self.state != JobState::Rendered {
            return Err(DriverError::Input("deliver() only after render()".to_string()));
        }
        match self.review_score {
            Some(score) if score >= 8 => {
                self.state = JobState::Delivered;
                Ok(())
            }
            Some(_) => Err(DriverError::Input("deliver() blocked: review score below 8/10".to_string())),
            None => Err(DriverError::Input("deliver() blocked: no review score recorded".to_string())),
        }
    }

    /// Export the scene the way the original tool does: a zip of
    /// `lottie.json` + images + fonts — NOT a video. The video is the
    /// adapted Lane A render, not the original export.
    pub fn export_zip_plan(&self) -> Result<Vec<String>> {
        let scene = self
            .scene
            .as_ref()
            .ok_or_else(|| DriverError::Input("export_zip_plan() needs an authored scene".to_string()))?;
        let mut files = vec![format!("animations/{}.json", scene.spec.scene)];
        for img in &scene.spec.images {
            files.push(format!("images/{img}"));
        }
        for font in &scene.spec.fonts {
            files.push(format!("fonts/{font}"));
        }
        Ok(files)
    }
}

impl Default for LottieJob {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub fn sample_doc() -> LottieDoc {
        LottieDoc {
            version: "5.7.4".to_string(),
            fps: 30.0,
            in_point: 0.0,
            out_point: 60.0,
            width: 640,
            height: 360,
            layer_count: 2,
        }
    }

    pub fn sample_scene() -> LottieScene {
        LottieScene {
            doc: sample_doc(),
            spec: SceneSpec {
                project: "promo".to_string(),
                scene: "scene-1".to_string(),
                lottie_path: "public/projects/promo/scene-1/lottie.json".to_string(),
                images: vec!["logo.svg".to_string()],
                fonts: vec![],
            },
        }
    }

    #[test]
    fn doc_frame_count_and_duration() {
        let doc = sample_doc();
        assert_eq!(doc.frame_count(), 60);
        assert_eq!(doc.duration_ms(), 2000);
    }

    #[test]
    fn doc_validation_rejects_bad_headers() {
        let mut doc = sample_doc();
        doc.fps = 0.0;
        assert_eq!(doc.validate().unwrap_err().mcp_kind(), "input");
        let mut doc = sample_doc();
        doc.out_point = 0.0;
        assert_eq!(doc.validate().unwrap_err().mcp_kind(), "input");
        let mut doc = sample_doc();
        doc.layer_count = 0;
        assert_eq!(doc.validate().unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn scan_accepts_plain_keyframe_json() {
        let text = r#"{"v":"5.7.4","fr":30,"ip":0,"op":60,"w":640,"h":360,
            "layers":[{"ty":4,"ks":{"p":{"a":1,"k":[{"t":0,"s":[0,0,0]}]}}}]}"#;
        assert!(scan_json_text(text).is_ok());
    }

    #[test]
    fn scan_refuses_expression_strings() {
        let text = r#"{"layers":[{"ty":4,"ks":{"p":{"a":1,"k":[{"t":0,"s":[0,0,0],
            "x":"$bm_mul(time, 100)"}]}}}]}"#;
        let err = scan_json_text(text).unwrap_err();
        assert_eq!(err.mcp_kind(), "unsupported");
    }

    #[test]
    fn scan_refuses_remote_assets() {
        let text = r#"{"assets":[{"p":"https://example.com/logo.svg"}]}"#;
        let err = scan_json_text(text).unwrap_err();
        assert_eq!(err.mcp_kind(), "input");
    }

    #[test]
    fn scene_spec_rejects_paths_and_urls() {
        let mut spec = sample_scene().spec;
        spec.images = vec!["../secret.png".to_string()];
        assert_eq!(spec.validate().unwrap_err().mcp_kind(), "input");
        let mut spec = sample_scene().spec;
        spec.images = vec!["https://example.com/a.png".to_string()];
        assert_eq!(spec.validate().unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn job_state_machine_enforces_order() {
        let mut job = LottieJob::new();
        assert!(job.author(sample_scene()).is_err());
        job.brief().unwrap();
        job.author(sample_scene()).unwrap();
        assert!(job.frame_check(Some(60)).is_err());
        job.validate_json("{}").unwrap();
        assert_eq!(
            job.frame_check(None).unwrap_err().mcp_kind(), "not_measured"
        );
        assert!(job.frame_check(Some(59)).is_err());
        job.frame_check(Some(60)).unwrap();
        assert_eq!(job.state, JobState::FrameChecked);
    }

    #[test]
    fn job_deliver_needs_review_score_8() {
        let mut job = LottieJob::new();
        job.brief().unwrap();
        job.author(sample_scene()).unwrap();
        job.validate_json("{}").unwrap();
        job.frame_check(Some(60)).unwrap();
        job.render().unwrap();
        assert!(job.deliver().is_err());
        assert!(!job.review(7).unwrap());
        assert!(job.deliver().is_err());
        assert!(job.review(9).unwrap());
        job.deliver().unwrap();
        assert_eq!(job.state, JobState::Delivered);
    }

    #[test]
    fn export_zip_plan_matches_original_shape() {
        let mut job = LottieJob::new();
        job.brief().unwrap();
        job.author(sample_scene()).unwrap();
        let files = job.export_zip_plan().unwrap();
        assert_eq!(
            files,
            vec!["animations/scene-1.json", "images/logo.svg"]
        );
    }
}
