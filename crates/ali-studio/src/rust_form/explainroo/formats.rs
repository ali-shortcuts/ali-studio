//! The four built-in formats, as data: a ready way of making one kind
//! of video, with its size, target length and caption mode.

use super::{ExplainrooError, Result, Size};

/// One of explainroo's four formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Format {
    /// A launch video of about a minute.
    ProductLaunch,
    /// One idea explained in about a minute.
    NarratedExplainer,
    /// A short for Shorts / TikTok / Reels, hook in the first second.
    VerticalShort,
    /// An ad of 15 to 30 seconds for a feed.
    ProductAd,
}

impl Format {
    pub fn name(self) -> &'static str {
        match self {
            Format::ProductLaunch => "product-launch",
            Format::NarratedExplainer => "narrated-explainer",
            Format::VerticalShort => "vertical-short",
            Format::ProductAd => "product-ad",
        }
    }

    pub fn from_name(name: &str) -> Result<Self> {
        match name {
            "product-launch" => Ok(Format::ProductLaunch),
            "narrated-explainer" => Ok(Format::NarratedExplainer),
            "vertical-short" => Ok(Format::VerticalShort),
            "product-ad" => Ok(Format::ProductAd),
            other => Err(ExplainrooError::Input(format!("unknown format '{other}'"))),
        }
    }

    pub fn size(self) -> Size {
        match self {
            Format::VerticalShort => Size::Vertical,
            _ => Size::Youtube,
        }
    }

    /// Target length in seconds (product-ad is a 15–30 s range).
    pub fn target_seconds(self) -> (u64, u64) {
        match self {
            Format::ProductLaunch => (60, 60),
            Format::NarratedExplainer => (60, 60),
            Format::VerticalShort => (60, 60),
            Format::ProductAd => (15, 30),
        }
    }

    /// Bold captions (2–4 big words at a time) for vertical shorts.
    pub fn bold_captions(self) -> bool {
        self == Format::VerticalShort
    }

    /// Hook title on the first frame (short-video shape).
    pub fn hook_first_frame(self) -> bool {
        self == Format::VerticalShort
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_table() {
        assert_eq!(
            Format::from_name("product-launch").unwrap(),
            Format::ProductLaunch
        );
        assert_eq!(Format::VerticalShort.size(), Size::Vertical);
        assert_eq!(Format::ProductAd.target_seconds(), (15, 30));
        assert!(Format::VerticalShort.bold_captions());
        assert!(Format::VerticalShort.hook_first_frame());
        assert!(!Format::NarratedExplainer.hook_first_frame());
        assert!(Format::from_name("nope").is_err());
    }
}
