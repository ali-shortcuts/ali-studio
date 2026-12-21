//! Export mapping — the Lottie bridge is the main value.
//!
//! Lottie JSON routes to the existing `lottie-author` +
//! `lottie-render` (light build only, 0 `eval(`) shapes; animated
//! SVG to Lane A; GIF/WebP to a plan with the ffmpeg command as
//! data; MP4 to the existing engine render/export under a
//! reels/shorts/tiktok delivery preset (resolved by the caller
//! through `tools::export::lookup_preset`); spritesheet to a plan
//! as data; Rive to the existing `rive` shape. One-clip rule: the
//! animation enters Timeline v0.2 as one clip.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportKind {
    LottieJson,
    AnimatedSvg,
    Gif,
    WebP,
    VideoMp4,
    Spritesheet,
    Rive,
}

impl ExportKind {
    pub fn name(&self) -> &'static str {
        match self {
            ExportKind::LottieJson => "lottie_json",
            ExportKind::AnimatedSvg => "animated_svg",
            ExportKind::Gif => "gif",
            ExportKind::WebP => "webp",
            ExportKind::VideoMp4 => "video_mp4",
            ExportKind::Spritesheet => "spritesheet",
            ExportKind::Rive => "rive",
        }
    }
}

/// Where each export goes inside Ali Studio (spec §4, the Lottie bridge).
pub fn route_export(kind: ExportKind) -> &'static str {
    match kind {
        ExportKind::LottieJson => {
            "lottie-author shape (authors Lottie JSON) + lottie-render shape (light build only, 0 eval) -> Lane A"
        }
        ExportKind::AnimatedSvg => {
            "Lane A seekable-HTML scene -> headless Chrome -> ffmpeg"
        }
        ExportKind::Gif | ExportKind::WebP => {
            "export plan as data; ffmpeg command as data, never executed by the shape"
        }
        ExportKind::VideoMp4 => {
            "existing engine render/export (reels/shorts/tiktok presets, -14 LUFS)"
        }
        ExportKind::Spritesheet => "plan as data (grid + frame list); rasterisation refused",
        ExportKind::Rive => {
            "rive shape (state machine frozen into an ahead-of-time input schedule)"
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ExportPlan {
    pub kind: ExportKind,
    pub route: &'static str,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub frames: u32,
    pub duration_ms: u64,
    /// Delivery preset name (`video_mp4` only, via `lookup_preset`).
    pub preset: Option<String>,
    /// Exact ffmpeg command as data where applicable; never executed here.
    pub ffmpeg_command: Option<String>,
    /// One clip rule: the animation enters Timeline v0.2 as one clip.
    pub timeline_clips: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn export_routes_cover_lottie_bridge() {
        assert!(route_export(ExportKind::LottieJson).contains("lottie-author"));
        assert!(route_export(ExportKind::LottieJson).contains("light build"));
        assert!(route_export(ExportKind::AnimatedSvg).contains("Lane A"));
        assert!(route_export(ExportKind::VideoMp4).contains("-14 LUFS"));
        assert!(route_export(ExportKind::Rive).contains("rive shape"));
        assert_eq!(ExportKind::LottieJson.name(), "lottie_json");
    }
}
