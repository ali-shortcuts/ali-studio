//! `frame.md` — the design system, translated for the camera.
//!
//! From the README: every brand has a `design.md`, none written for a
//! camera. `frame.md` inverts a web-context design spec for the frame:
//! the same tokens, the same rules, rewritten so an agent can compose
//! a promo video without guessing at scale. Atoms stay sacred,
//! composition stays free, numbers come from the script.
//!
//! This module is the *shape* of that translation: web tokens in,
//! frame tokens out, scaled by the frame width against the web
//! baseline. No brand values are invented — the caller supplies the
//! tokens; the only rule here is the scale math and its validation.

use crate::driver_common::DriverError;
use crate::rust_form::Result;

/// Web design baseline width in px: web type is usually set against a
/// ~1440 px canvas. Frame tokens scale by frame_width / 1440.
pub const WEB_BASELINE_PX: f64 = 1440.0;

/// One web design token set, as supplied by the caller.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct DesignTokens {
    /// Brand colour tokens, hex `#rrggbb`.
    pub colors: Vec<String>,
    /// Web font sizes in px (e.g. body 16, h1 48).
    pub font_sizes_px: Vec<f64>,
    /// Base spacing unit in px (e.g. 8).
    pub spacing_px: f64,
    /// Brand font family name.
    pub font_family: String,
}

impl DesignTokens {
    pub fn new(colors: Vec<String>, font_sizes_px: Vec<f64>, spacing_px: f64, font_family: impl Into<String>) -> Result<Self> {
        if colors.is_empty() {
            return Err(DriverError::Input("frame.md needs at least one colour token".to_string()));
        }
        for c in &colors {
            if !is_hex_color(c) {
                return Err(DriverError::Input(format!(
                    "colour token '{c}' is not a #rrggbb hex colour"
                )));
            }
        }
        if font_sizes_px.is_empty() || font_sizes_px.iter().any(|s| !(*s > 0.0)) {
            return Err(DriverError::Input(
                "font_sizes_px must be non-empty and every size > 0".to_string(),
            ));
        }
        if !(spacing_px > 0.0) {
            return Err(DriverError::Input("spacing_px must be > 0".to_string()));
        }
        Ok(Self {
            colors,
            font_sizes_px,
            spacing_px,
            font_family: font_family.into(),
        })
    }

    /// Translate the web tokens for a frame of `frame_width` px.
    /// Atoms stay sacred (colours and font family pass through
    /// unchanged); scale numbers come from the frame width.
    pub fn to_frame(&self, frame_width: u32) -> Result<FrameTokens> {
        if frame_width == 0 {
            return Err(DriverError::Input("frame width must be > 0".to_string()));
        }
        let scale = f64::from(frame_width) / WEB_BASELINE_PX;
        Ok(FrameTokens {
            colors: self.colors.clone(),
            font_family: self.font_family.clone(),
            font_sizes_px: self.font_sizes_px.iter().map(|s| (s * scale * 10.0).round() / 10.0).collect(),
            spacing_px: (self.spacing_px * scale * 10.0).round() / 10.0,
            scale,
        })
    }
}

/// Frame tokens: the same atoms, scaled for the camera.
#[derive(Debug, Clone, PartialEq)]
pub struct FrameTokens {
    pub colors: Vec<String>,
    pub font_family: String,
    pub font_sizes_px: Vec<f64>,
    pub spacing_px: f64,
    /// frame_width / 1440 — the one number the translation is.
    pub scale: f64,
}

fn is_hex_color(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 7
        && b[0] == b'#'
        && b[1..].iter().all(|c| c.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tokens() -> DesignTokens {
        DesignTokens::new(
            vec!["#FFD400".to_string(), "#111111".to_string()],
            vec![16.0, 48.0],
            8.0,
            "Inter",
        )
        .unwrap()
    }

    #[test]
    fn atoms_stay_sacred_scale_comes_from_frame() {
        let f = tokens().to_frame(1920).unwrap();
        assert_eq!(f.colors, vec!["#FFD400".to_string(), "#111111".to_string()]);
        assert_eq!(f.font_family, "Inter");
        // 1920 / 1440 = 1.333...
        assert!((f.scale - 4.0 / 3.0).abs() < 1e-9);
        assert_eq!(f.font_sizes_px, vec![21.3, 64.0]);
        assert_eq!(f.spacing_px, 10.7);
    }

    #[test]
    fn nine_sixteen_frame_scales_down() {
        let f = tokens().to_frame(1080).unwrap();
        assert!((f.scale - 0.75).abs() < 1e-9);
        assert_eq!(f.font_sizes_px, vec![12.0, 36.0]);
    }

    #[test]
    fn bad_hex_refused() {
        assert!(DesignTokens::new(vec!["red".to_string()], vec![16.0], 8.0, "Inter").is_err());
        assert!(DesignTokens::new(vec!["#FFD40".to_string()], vec![16.0], 8.0, "Inter").is_err());
    }

    #[test]
    fn empty_tokens_refused() {
        assert!(DesignTokens::new(vec![], vec![16.0], 8.0, "Inter").is_err());
        assert!(DesignTokens::new(vec!["#111111".to_string()], vec![], 8.0, "Inter").is_err());
        assert!(DesignTokens::new(vec!["#111111".to_string()], vec![16.0], 0.0, "Inter").is_err());
    }

    #[test]
    fn zero_frame_width_refused() {
        assert!(tokens().to_frame(0).is_err());
    }
}
