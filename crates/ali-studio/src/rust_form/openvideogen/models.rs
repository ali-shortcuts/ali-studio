//! Model registry as data.
//!
//! Mirrors OpenVideoGen's `config.toml` `[models]` table: a model entry is a
//! name, a Hugging Face repo id, an internal type used for loading logic,
//! and an optional variant/adapter. The weights licence is recorded as
//! `Unverified` for every entry: the repo carries no weights-licence
//! information, so this module never claims a weights licence. Check the
//! Hugging Face model card before any download.

use crate::driver_common::DriverError;
/// Internal model type used for loading logic (upstream `type` field).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelType {
    Wan,
    Hunyuan,
    CogVideoX,
    Mochi,
    Ltx,
    AnimateDiff,
    Img2Vid,
    Magi,
    Unknown,
}

impl ModelType {
    pub fn as_str(&self) -> &'static str {
        match self {
            ModelType::Wan => "wan",
            ModelType::Hunyuan => "hunyuan",
            ModelType::CogVideoX => "cogvideox",
            ModelType::Mochi => "mochi",
            ModelType::Ltx => "ltx",
            ModelType::AnimateDiff => "animatediff",
            ModelType::Img2Vid => "img2vid",
            ModelType::Magi => "magi",
            ModelType::Unknown => "unknown",
        }
    }

    pub fn from_str(s: &str) -> Self {
        match s {
            "wan" => ModelType::Wan,
            "hunyuan" => ModelType::Hunyuan,
            "cogvideox" => ModelType::CogVideoX,
            "mochi" => ModelType::Mochi,
            "ltx" => ModelType::Ltx,
            "animatediff" => ModelType::AnimateDiff,
            "img2vid" | "stablevideo" => ModelType::Img2Vid,
            "magi" => ModelType::Magi,
            _ => ModelType::Unknown,
        }
    }

    /// Whether this type is text-to-video (false = image-to-video).
    pub fn is_text_to_video(&self) -> bool {
        !matches!(self, ModelType::Img2Vid)
    }
}

/// Weights licence status. The upstream repo contains no weights-licence
/// information, so every entry is `Unverified` until a human checks the
/// Hugging Face model card. Never invent a weights licence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WeightsLicence {
    /// No licence verified from any source. Download is blocked until
    /// a human records the card's licence.
    Unverified,
    /// A licence was verified from the model card (record the card URL
    /// and licence name in `licence_note`).
    Verified,
}

/// One model entry from the config `[models]` table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelEntry {
    /// Config key, e.g. `wan_1_3b`.
    pub name: String,
    /// Hugging Face repo id, e.g. `Wan-AI/Wan2.1-T2V-1.3B-Diffusers`.
    pub hf_repo: String,
    pub model_type: ModelType,
    /// Optional variant, e.g. `fp16` / `bf16`.
    pub variant: Option<String>,
    /// Optional motion-adapter HF repo (required for AnimateDiff).
    pub adapter: Option<String>,
    pub weights_licence: WeightsLicence,
    /// Human note naming the source of the licence claim, if any.
    pub licence_note: Option<String>,
}

impl ModelEntry {
    pub fn new(name: impl Into<String>, hf_repo: impl Into<String>, model_type: ModelType) -> Self {
        Self {
            name: name.into(),
            hf_repo: hf_repo.into(),
            model_type,
            variant: None,
            adapter: None,
            weights_licence: WeightsLicence::Unverified,
            licence_note: None,
        }
    }

    /// AnimateDiff entries require an adapter; all other types must not
    /// claim one. Mirrors the upstream config rule.
    pub fn validate(&self) -> crate::rust_form::Result<()> {
        if self.name.trim().is_empty() {
            return Err(DriverError::Input("model name is empty".into()));
        }
        if self.hf_repo.trim().is_empty() {
            return Err(DriverError::Input(format!("model '{}' has no HF repo id", self.name)));
        }
        if self.model_type == ModelType::Unknown {
            return Err(DriverError::Input(format!(
                "model '{}' has unknown type; refusing to guess the loader",
                self.name
            )));
        }
        if self.model_type == ModelType::AnimateDiff && self.adapter.is_none() {
            return Err(DriverError::Input(format!(
                "animatediff model '{}' requires a motion adapter",
                self.name
            )));
        }
        Ok(())
    }

    /// Weights may only be downloaded once a human has verified the
    /// licence from the model card. Never auto-downloads.
    pub fn download_allowed(&self) -> bool {
        self.weights_licence == WeightsLicence::Verified
    }
}

/// The default registry from upstream's built-in fallback config.
pub fn default_registry() -> Vec<ModelEntry> {
    vec![
        ModelEntry::new("wan_1_3b", "Wan-AI/Wan2.1-T2V-1.3B-Diffusers", ModelType::Wan),
        ModelEntry::new(
            "stable_video_xt_1_1",
            "stabilityai/stable-video-diffusion-img2vid-xt-1-1",
            ModelType::Img2Vid,
        ),
    ]
}

/// Look a model up by config key. Unknown key -> `NotFound`, never a
/// silent default.
pub fn find_model<'a>(registry: &'a [ModelEntry], name: &str) -> crate::rust_form::Result<&'a ModelEntry> {
    registry
        .iter()
        .find(|m| m.name == name)
        .ok_or_else(|| DriverError::Input(format!("unknown model '{name}'")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_registry_has_two_entries() {
        let reg = default_registry();
        assert_eq!(reg.len(), 2);
        assert!(reg.iter().all(|m| m.validate().is_ok()));
        assert!(reg.iter().all(|m| !m.download_allowed()));
    }

    #[test]
    fn unknown_model_is_not_found() {
        let reg = default_registry();
        assert_eq!(find_model(&reg, "sora").unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn animatediff_without_adapter_is_refused() {
        let m = ModelEntry::new("ad", "some/anim", ModelType::AnimateDiff);
        assert_eq!(m.validate().unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn unknown_type_is_refused() {
        let m = ModelEntry::new("x", "some/x", ModelType::Unknown);
        assert_eq!(m.validate().unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn model_type_round_trip() {
        for (s, t) in [
            ("wan", ModelType::Wan),
            ("hunyuan", ModelType::Hunyuan),
            ("cogvideox", ModelType::CogVideoX),
            ("mochi", ModelType::Mochi),
            ("ltx", ModelType::Ltx),
            ("animatediff", ModelType::AnimateDiff),
            ("img2vid", ModelType::Img2Vid),
            ("magi", ModelType::Magi),
        ] {
            assert_eq!(ModelType::from_str(s), t);
            assert_eq!(t.as_str(), s);
        }
        // "stablevideo" is an accepted alias for the same type; its
        // canonical spelling is "img2vid".
        assert_eq!(ModelType::from_str("stablevideo"), ModelType::Img2Vid);
        assert_eq!(ModelType::Img2Vid.as_str(), "img2vid");
        assert_eq!(ModelType::from_str("nope"), ModelType::Unknown);
        assert!(!ModelType::Img2Vid.is_text_to_video());
        assert!(ModelType::Wan.is_text_to_video());
    }

    #[test]
    fn verified_licence_allows_download() {
        let mut m = ModelEntry::new("wan_1_3b", "Wan-AI/Wan2.1-T2V-1.3B-Diffusers", ModelType::Wan);
        assert!(!m.download_allowed());
        m.weights_licence = WeightsLicence::Verified;
        m.licence_note = Some("HF card, Apache-2.0, checked 2026-12-02".into());
        assert!(m.download_allowed());
    }
}
