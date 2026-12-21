//! Agent-driven publishing: a finished render goes to a social
//! platform only after explicit confirmation, with a preview first.
//! Without confirmation the submit is refused — never published
//! silently.

use crate::driver_common::DriverError;
use crate::rust_form::Result;

/// The nine platforms OpenChatCut publishes to via Upload-Post.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    TikTok,
    Instagram,
    YouTube,
    LinkedIn,
    Facebook,
    X,
    Threads,
    Pinterest,
    Bluesky,
}

impl Platform {
    pub fn name(&self) -> &'static str {
        match self {
            Platform::TikTok => "TikTok",
            Platform::Instagram => "Instagram",
            Platform::YouTube => "YouTube",
            Platform::LinkedIn => "LinkedIn",
            Platform::Facebook => "Facebook",
            Platform::X => "X",
            Platform::Threads => "Threads",
            Platform::Pinterest => "Pinterest",
            Platform::Bluesky => "Bluesky",
        }
    }
}

/// A publish plan for one finished render on one platform.
#[derive(Debug, Clone)]
pub struct PublishPlan {
    pub platform: Platform,
    pub title: String,
    pub confirmed: bool,
}

impl PublishPlan {
    pub fn new(platform: Platform, title: impl Into<String>) -> Result<Self> {
        let title = title.into();
        if title.trim().is_empty() {
            return Err(DriverError::Input(
                "publish title must not be empty".to_string(),
            ));
        }
        Ok(Self {
            platform,
            title,
            confirmed: false,
        })
    }

    /// Explicit confirmation, after the preview. No confirmation, no
    /// publish — the plan stays unsubmitted.
    pub fn confirm(&mut self) {
        self.confirmed = true;
    }

    /// Submit the plan. Returns a queue receipt; nothing is actually
    /// uploaded by this module — the upload itself is a side effect
    /// outside the Rust form.
    pub fn submit(&self) -> Result<String> {
        if !self.confirmed {
            // DEDUP (Agent W): DriverError::Cancelled is a unit variant,
            // so the reason is not carried on the error. The message is
            // the same as the work-dir one: publish needs explicit
            // confirmation first.
            return Err(DriverError::Cancelled);
        }
        Ok(format!(
            "queued: {:?} \"{}\" -> {}",
            self.platform,
            self.title,
            self.platform.name()
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn submit_without_confirmation_is_refused() {
        let plan = PublishPlan::new(Platform::YouTube, "my cut").unwrap();
        let err = plan.submit().unwrap_err();
        assert_eq!(err.mcp_kind(), "cancelled");
    }

    #[test]
    fn confirmed_plan_submits() {
        let mut plan = PublishPlan::new(Platform::TikTok, "my short").unwrap();
        plan.confirm();
        let receipt = plan.submit().unwrap();
        assert!(receipt.contains("TikTok"));
    }

    #[test]
    fn empty_title_refused() {
        assert_eq!(
            PublishPlan::new(Platform::X, "  ").unwrap_err().mcp_kind(),
            "input"
        );
    }

    #[test]
    fn all_nine_platforms_have_names() {
        let all = [
            Platform::TikTok,
            Platform::Instagram,
            Platform::YouTube,
            Platform::LinkedIn,
            Platform::Facebook,
            Platform::X,
            Platform::Threads,
            Platform::Pinterest,
            Platform::Bluesky,
        ];
        assert_eq!(all.len(), 9);
        for p in all {
            assert!(!p.name().is_empty());
        }
    }
}
