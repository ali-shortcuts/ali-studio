//! Provider selection and tool routing.
//!
//! Verified from the README:
//! - 7-dimension scored selection: task fit 30%, output quality 20%,
//!   control features 15%, reliability 15%, cost efficiency 10%,
//!   latency 5%, continuity 5%. The winning provider and its score are
//!   logged in the decision trail with all alternatives considered.
//! - 7 tool categories (from the Architecture tree): video, audio,
//!   graphics, enhancement, analysis, avatar, subtitle.
//! - 100+ tools, 60+ provider integrations, 20+ JSON schemas.
//!
//! Routing rule in this module: a capability Ali Studio already has
//! (probe, cut, concat, caption, overlay, loudness, export,
//! scene-detect, silence-trim, verify, render) routes to an
//! `AliStudioOp`. Everything needing an LLM, a paid cloud API, or a
//! generation model (video/image/music/TTS/avatar/lip-sync/upscale)
//! refuses as `Unsupported` — the provider is named, never called.
//! Scores are computed from caller-supplied per-dimension scores only;
//! no provider is probed, ranked live, or contacted.

use crate::driver_common::DriverError;
use crate::rust_form::Result;

/// The 7 tool categories from the OpenMontage Architecture tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ToolCategory {
    /// 20+ generation providers + compose, stitch, trim.
    Video,
    /// 10+ speech providers + music, mixing, enhancement.
    Audio,
    /// 15+ image providers + diagrams, code snippets, math.
    Graphics,
    /// Upscale, bg remove, face enhance, color grade.
    Enhancement,
    /// Transcription, scene detect, frame sampling.
    Analysis,
    /// Talking head, lip sync.
    Avatar,
    /// SRT/VTT generation.
    Subtitle,
}

impl ToolCategory {
    pub fn name(&self) -> &'static str {
        match self {
            ToolCategory::Video => "video",
            ToolCategory::Audio => "audio",
            ToolCategory::Graphics => "graphics",
            ToolCategory::Enhancement => "enhancement",
            ToolCategory::Analysis => "analysis",
            ToolCategory::Avatar => "avatar",
            ToolCategory::Subtitle => "subtitle",
        }
    }

    pub fn all() -> [ToolCategory; 7] {
        [
            ToolCategory::Video,
            ToolCategory::Audio,
            ToolCategory::Graphics,
            ToolCategory::Enhancement,
            ToolCategory::Analysis,
            ToolCategory::Avatar,
            ToolCategory::Subtitle,
        ]
    }
}

/// One provider's 7-dimension score (each 0.0..=1.0, caller-supplied).
/// Weights are the README's: fit .30, quality .20, control .15,
/// reliability .15, cost .10, latency .05, continuity .05.
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct ProviderScore {
    pub task_fit: f64,
    pub output_quality: f64,
    pub control: f64,
    pub reliability: f64,
    pub cost_efficiency: f64,
    pub latency: f64,
    pub continuity: f64,
}

impl ProviderScore {
    pub fn new(
        task_fit: f64,
        output_quality: f64,
        control: f64,
        reliability: f64,
        cost_efficiency: f64,
        latency: f64,
        continuity: f64,
    ) -> Result<Self> {
        for (label, v) in [
            ("task_fit", task_fit),
            ("output_quality", output_quality),
            ("control", control),
            ("reliability", reliability),
            ("cost_efficiency", cost_efficiency),
            ("latency", latency),
            ("continuity", continuity),
        ] {
            if !(0.0..=1.0).contains(&v) {
                return Err(DriverError::Input(format!(
                    "{label} score {v} out of range 0..=1"
                )));
            }
        }
        Ok(Self {
            task_fit,
            output_quality,
            control,
            reliability,
            cost_efficiency,
            latency,
            continuity,
        })
    }

    /// Weighted total, 0.0..=1.0. Weights sum to 1.00.
    pub fn total(&self) -> f64 {
        self.task_fit * 0.30
            + self.output_quality * 0.20
            + self.control * 0.15
            + self.reliability * 0.15
            + self.cost_efficiency * 0.10
            + self.latency * 0.05
            + self.continuity * 0.05
    }
}

/// Pick the best of the candidates by weighted total. Ties break
/// towards the first listed (deterministic, never random). Returns the
/// winner's index and score; the caller logs all alternatives in the
/// decision trail.
pub fn select_best(candidates: &[(String, ProviderScore)]) -> Result<(usize, f64)> {
    if candidates.is_empty() {
        return Err(DriverError::Input(
            "provider selection with no candidates".to_string(),
        ));
    }
    let mut best = 0usize;
    let mut best_score = candidates[0].1.total();
    for (i, (_, s)) in candidates.iter().enumerate().skip(1) {
        let t = s.total();
        if t > best_score {
            best = i;
            best_score = t;
        }
    }
    Ok((best, best_score))
}

/// An Ali Studio operation a tool call can route to. These are the
/// crate's existing `VideoEngine` methods (merged) plus the merged
/// Rust-form commands — nothing new is invented here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub enum AliStudioOp {
    Probe,
    Cut,
    Concat,
    Caption,
    Overlay,
    Loudness,
    Export,
    SceneDetect,
    SilenceTrim,
    Verify,
    Render,
    TranscriptEdit,
    Shorts,
    TakeOne,
    DeclarativeEdit,
}

/// Route one OpenMontage tool name to Ali Studio or refuse it.
/// Names are the tool ids used in the manifests / README (e.g.
/// `video_compose`, `tts_selector`, `scene_detect`, `video_stitch`,
/// `audio_mixer`, `subtitle_gen`, `video_trimmer`).
/// Unknown names are an `Input` error, never a guessed route.
// DEDUP (Agent W): the work-dir version returned a nested
// `Result<Result<AliStudioOp, MontageError>>` (routed vs refused
// as inner Ok/Err). Merged, the refusal IS the error: routed ops
// are `Ok(op)`, refused tools are `Err(DriverError)`.
pub fn route_tool(tool: &str) -> Result<AliStudioOp> {
    match tool {
        // Analysis / post-production tools Ali Studio already has.
        "scene_detect" => Ok(AliStudioOp::SceneDetect),
        "video_trimmer" | "cut" => Ok(AliStudioOp::Cut),
        "video_stitch" | "video_compose" => Ok(AliStudioOp::Concat),
        "subtitle_gen" | "caption" => Ok(AliStudioOp::Caption),
        "audio_mixer" => Ok(AliStudioOp::Loudness),
        "export_bundle" => Ok(AliStudioOp::Export),
        "frame_sampler" | "video_analyzer" => Ok(AliStudioOp::Probe),
        "transcript_fetcher" => Ok(AliStudioOp::TranscriptEdit),
        // Selectors pick a provider; the selection itself is local and
        // scored, but the selected provider's work is generation.
        "tts_selector" | "image_selector" | "video_selector" | "music_gen" => Err(
            // DEDUP (Agent W): `paid_refusal` was a MontageError
            // constructor; the message is the same one it built.
            DriverError::Unsupported(format!(
                "{tool} is a provider selector: the selected provider's work is paid generation, refused here"
            )),
        ),
        // Generation / cloud / avatar work: refused, never called.
        "video_gen" | "image_gen" | "talking_head" | "lip_sync" | "avatar_gen"
        | "upscale" | "bg_remove" | "face_enhance" | "face_restore" | "color_grade"
        | "video_understand" | "transcriber" | "math_animate" | "diagram_gen"
        | "code_snippet" | "hyperframes_compose" | "remotion_compose" => Err(
            DriverError::Unsupported(format!(
                "{tool} needs a generation model, a paid cloud provider, or a render runtime Ali Studio does not run; unsupported here"
            )),
        ),
        _ => Err(DriverError::Input(format!("unknown tool '{tool}'"))),
    }
}

/// The provider families named in the README, split by whether Ali
/// Studio may ever call them. The free/local column is still
/// `Unsupported` here until a real local engine exists — the split
/// records the README's claim, it does not claim a working call.
pub fn provider_family(provider: &str) -> Result<&'static str> {
    match provider {
        // Free / local per the README (Piper TTS, Archive.org/NASA/
        // Wikimedia/Pexels/Pixabay/Unsplash stock, Remotion, HyperFrames,
        // FFmpeg, local GPU models WAN/Hunyuan/CogVideo/LTX).
        "piper" | "pexels" | "pixabay" | "unsplash" | "archive_org" | "nasa" | "wikimedia"
        | "remotion" | "hyperframes" | "ffmpeg" | "wan" | "hunyuan" | "cogvideo" | "ltx"
        | "manim" => Ok("free/local"),
        // Paid cloud per the README (fal.ai, Kling, Veo, Suno,
        // ElevenLabs, OpenAI, Google, Runway, HeyGen, Higgsfield...).
        "fal" | "kling" | "veo" | "suno" | "elevenlabs" | "openai" | "google" | "runway"
        | "heygen" | "higgsfield" | "minimax" | "seedance" | "grok" | "atlas" | "ark" | "sora" => {
            Ok("paid/cloud")
        }
        _ => Err(DriverError::Input(format!("unknown provider '{provider}'"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seven_categories() {
        assert_eq!(ToolCategory::all().len(), 7);
        assert_eq!(ToolCategory::Video.name(), "video");
        assert_eq!(ToolCategory::Subtitle.name(), "subtitle");
    }

    #[test]
    fn weights_sum_to_one() {
        let perfect = ProviderScore::new(1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0).unwrap();
        assert!((perfect.total() - 1.0).abs() < 1e-12);
        let zero = ProviderScore::new(0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0).unwrap();
        assert_eq!(zero.total(), 0.0);
        // task_fit weighs 0.30: fit-only beats quality-only.
        let fit = ProviderScore::new(1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0).unwrap();
        let quality = ProviderScore::new(0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0).unwrap();
        assert!(fit.total() > quality.total());
        assert!((fit.total() - 0.30).abs() < 1e-12);
    }

    #[test]
    fn score_range_checked() {
        assert!(ProviderScore::new(1.1, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0).is_err());
        assert!(ProviderScore::new(0.0, 0.0, 0.0, 0.0, 0.0, 0.0, -0.1).is_err());
    }

    #[test]
    fn select_best_is_deterministic() {
        let c = vec![
            (
                "a".to_string(),
                ProviderScore::new(0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5).unwrap(),
            ),
            (
                "b".to_string(),
                ProviderScore::new(0.9, 0.9, 0.9, 0.9, 0.9, 0.9, 0.9).unwrap(),
            ),
            (
                "c".to_string(),
                ProviderScore::new(0.9, 0.9, 0.9, 0.9, 0.9, 0.9, 0.9).unwrap(),
            ),
        ];
        // b wins; tie with c breaks to the first listed (b).
        let (idx, score) = select_best(&c).unwrap();
        assert_eq!(idx, 1);
        assert!((score - 0.9).abs() < 1e-12);
        assert!(select_best(&[]).is_err());
    }

    #[test]
    fn route_local_tools_to_ali_studio() {
        assert_eq!(
            route_tool("scene_detect").unwrap(),
            AliStudioOp::SceneDetect
        );
        assert_eq!(route_tool("video_stitch").unwrap(), AliStudioOp::Concat);
        assert_eq!(route_tool("subtitle_gen").unwrap(), AliStudioOp::Caption);
        assert_eq!(route_tool("audio_mixer").unwrap(), AliStudioOp::Loudness);
        assert_eq!(route_tool("export_bundle").unwrap(), AliStudioOp::Export);
    }

    #[test]
    fn route_generation_tools_refuse() {
        let err = route_tool("tts_selector").unwrap_err();
        assert_eq!(err.mcp_kind(), "unsupported");
        let err = route_tool("video_gen").unwrap_err();
        assert_eq!(err.mcp_kind(), "unsupported");
        // Unknown tool names are never guessed.
        assert!(route_tool("teleport").is_err());
    }

    #[test]
    fn provider_families_match_readme() {
        assert_eq!(provider_family("piper").unwrap(), "free/local");
        assert_eq!(provider_family("ffmpeg").unwrap(), "free/local");
        assert_eq!(provider_family("veo").unwrap(), "paid/cloud");
        assert_eq!(provider_family("elevenlabs").unwrap(), "paid/cloud");
        assert!(provider_family("mystery").is_err());
    }
}
