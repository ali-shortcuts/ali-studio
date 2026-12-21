//! Request validation, mirroring upstream `PromptValidator` and the
//! request models (`TextVideoGenerationRequest`,
//! `ImageVideoGenerationRequest`, `MultiPromptVideoRequest`).
//!
//! Rules kept from the upstream code, re-expressed here:
//! - prompt max 5000 chars, negative prompt max 2000 chars (truncate with
//!   a warning flag, never silently keep the overflow),
//! - control characters stripped, whitespace normalised,
//! - empty prompt refused,
//! - dimensions must be positive and even (diffusion VAE constraint),
//! - multi-prompt jobs are a simple concatenation of prompts.

use crate::driver_common::DriverError;
/// Upstream limits.
pub const MAX_PROMPT_LENGTH: usize = 5000;
pub const MAX_NEGATIVE_PROMPT_LENGTH: usize = 2000;

/// Result of sanitising a prompt: the cleaned text plus whether it was
/// truncated (upstream logs a warning in that case).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sanitised {
    pub text: String,
    pub truncated: bool,
}

/// Strip control characters and normalise whitespace, truncating to
/// `max_length`. Mirrors `PromptValidator.sanitize`.
pub fn sanitise(text: &str, max_length: usize) -> Sanitised {
    let cleaned: String = text
        .chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let truncated = cleaned.chars().count() > max_length;
    let text = if truncated {
        cleaned.chars().take(max_length).collect()
    } else {
        cleaned
    };
    Sanitised { text, truncated }
}

/// Validate a prompt is non-empty after sanitising.
pub fn validate_prompt(text: &str) -> crate::rust_form::Result<Sanitised> {
    let s = sanitise(text, MAX_PROMPT_LENGTH);
    if s.text.is_empty() {
        return Err(DriverError::Input("prompt cannot be empty".into()));
    }
    Ok(s)
}

/// Validate a negative prompt (may be absent).
pub fn validate_negative_prompt(text: Option<&str>) -> crate::rust_form::Result<Option<Sanitised>> {
    match text {
        None => Ok(None),
        Some(t) => Ok(Some(sanitise(t, MAX_NEGATIVE_PROMPT_LENGTH))),
    }
}

/// Generation parameters shared by T2V and I2V requests.
#[derive(Debug, Clone, PartialEq)]
pub struct GenParams {
    pub nb_frames: u32,
    pub fps: u32,
    pub width: u32,
    pub height: u32,
    pub steps: u32,
    pub guidance_scale: f32,
}

impl GenParams {
    pub fn validate(&self) -> crate::rust_form::Result<()> {
        if self.nb_frames == 0 {
            return Err(DriverError::Input("nb_frames must be > 0".into()));
        }
        if self.fps == 0 || self.fps > 60 {
            return Err(DriverError::Input("fps must be 1..=60".into()));
        }
        if self.width == 0 || self.height == 0 {
            return Err(DriverError::Input("width and height must be > 0".into()));
        }
        if self.width % 2 != 0 || self.height % 2 != 0 {
            return Err(DriverError::Input(
                "width and height must be even (diffusion VAE constraint)".into(),
            ));
        }
        if self.steps == 0 || self.steps > 200 {
            return Err(DriverError::Input("steps must be 1..=200".into()));
        }
        if !(0.0..=30.0).contains(&self.guidance_scale) {
            return Err(DriverError::Input("guidance_scale must be 0..=30".into()));
        }
        Ok(())
    }

    /// Duration in milliseconds implied by frames and fps.
    pub fn duration_ms(&self) -> u64 {
        (self.nb_frames as u64 * 1000) / self.fps as u64
    }
}

/// A validated text-to-video request (upstream `/submit`).
#[derive(Debug, Clone, PartialEq)]
pub struct TextToVideoRequest {
    pub prompt: Sanitised,
    pub negative_prompt: Option<Sanitised>,
    pub model_name: String,
    pub params: GenParams,
}

impl TextToVideoRequest {
    pub fn new(
        prompt: &str,
        negative_prompt: Option<&str>,
        model_name: impl Into<String>,
        params: GenParams,
    ) -> crate::rust_form::Result<Self> {
        let prompt = validate_prompt(prompt)?;
        let negative_prompt = validate_negative_prompt(negative_prompt)?;
        params.validate()?;
        let model_name = model_name.into();
        if model_name.trim().is_empty() {
            return Err(DriverError::Input("model_name is empty".into()));
        }
        Ok(Self { prompt, negative_prompt, model_name, params })
    }
}

/// A validated image-to-video request (upstream `/submit_image_video`).
/// The image is referenced by path only; it is never read here.
#[derive(Debug, Clone, PartialEq)]
pub struct ImageToVideoRequest {
    pub image_path: String,
    pub prompt: Sanitised,
    pub model_name: String,
    pub params: GenParams,
    /// SVD-specific: motion bucket id, 0..=255.
    pub motion_bucket_id: Option<u8>,
    /// SVD-specific: noise augmentation strength, 0..=1.
    pub noise_aug_strength: Option<f32>,
}

impl ImageToVideoRequest {
    pub fn new(
        image_path: impl Into<String>,
        prompt: &str,
        model_name: impl Into<String>,
        params: GenParams,
    ) -> crate::rust_form::Result<Self> {
        let image_path = image_path.into();
        if image_path.trim().is_empty() {
            return Err(DriverError::Input("image path is empty".into()));
        }
        let prompt = validate_prompt(prompt)?;
        params.validate()?;
        Ok(Self {
            image_path,
            prompt,
            model_name: model_name.into(),
            params,
            motion_bucket_id: None,
            noise_aug_strength: None,
        })
    }
}

/// A multi-prompt request (upstream `/submit_multi`): prompts are simply
/// concatenated, in order, with a single space.
#[derive(Debug, Clone, PartialEq)]
pub struct MultiPromptRequest {
    pub prompts: Vec<Sanitised>,
    pub model_name: String,
    pub params: GenParams,
}

impl MultiPromptRequest {
    pub fn new(prompts: &[&str], model_name: impl Into<String>, params: GenParams) -> crate::rust_form::Result<Self> {
        if prompts.is_empty() {
            return Err(DriverError::Input("at least one prompt is required".into()));
        }
        let mut out = Vec::new();
        for p in prompts {
            out.push(validate_prompt(p)?);
        }
        params.validate()?;
        Ok(Self { prompts: out, model_name: model_name.into(), params })
    }

    pub fn concatenated_prompt(&self) -> String {
        self.prompts.iter().map(|p| p.text.as_str()).collect::<Vec<_>>().join(" ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params() -> GenParams {
        GenParams { nb_frames: 60, fps: 12, width: 832, height: 480, steps: 50, guidance_scale: 7.0 }
    }

    #[test]
    fn sanitise_strips_control_chars_and_normalises() {
        let s = sanitise("  hello\x07   world\n", 5000);
        assert_eq!(s.text, "hello world");
        assert!(!s.truncated);
    }

    #[test]
    fn sanitise_truncates_long_prompts() {
        let s = sanitise(&"a".repeat(6000), 5000);
        assert_eq!(s.text.chars().count(), 5000);
        assert!(s.truncated);
    }

    #[test]
    fn empty_prompt_is_refused() {
        assert_eq!(validate_prompt("   ").unwrap_err().mcp_kind(), "input");
        assert_eq!(validate_prompt("").unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn odd_dimensions_are_refused() {
        let mut p = params();
        p.width = 831;
        assert_eq!(p.validate().unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn duration_ms_from_frames_and_fps() {
        assert_eq!(params().duration_ms(), 5000);
    }

    #[test]
    fn t2v_request_validates() {
        let r = TextToVideoRequest::new("Astronaut riding a horse", Some("blurry"), "wan_1_3b", params())
            .unwrap();
        assert_eq!(r.prompt.text, "Astronaut riding a horse");
        assert_eq!(r.params.duration_ms(), 5000);
    }

    #[test]
    fn multi_prompt_concatenates_in_order() {
        let r = MultiPromptRequest::new(&["first scene", "second scene"], "wan_1_3b", params()).unwrap();
        assert_eq!(r.concatenated_prompt(), "first scene second scene");
    }

    #[test]
    fn multi_prompt_empty_list_is_refused() {
        assert_eq!(
            MultiPromptRequest::new(&[], "wan_1_3b", params()).unwrap_err().mcp_kind(),
            "input"
        );
    }

    #[test]
    fn i2v_request_validates() {
        let r = ImageToVideoRequest::new("/tmp/frame.png", "a cat", "stable_video_xt_1_1", params()).unwrap();
        assert_eq!(r.image_path, "/tmp/frame.png");
    }
}
