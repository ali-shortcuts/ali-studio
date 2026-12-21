//! Ali Studio design system — dark cinematic / light / high-contrast.
//! (i18n/theme round, 2026-12-15.)
//!
//! One palette struct, chosen from settings (theme dark|light,
//! accent amber|sky|green|violet|rose, high_contrast on/off) and
//! installed as the current palette; app code reads `pal()` every
//! frame so a settings change repaints immediately, no restart.
//! No hard-coded colours outside this file (preview gradient and
//! clip fills derive from the palette too).

use egui::{Color32, CornerRadius, FontFamily, FontId, Stroke, TextStyle, Visuals};
use std::sync::RwLock;

pub const RADIUS: u8 = 10;
pub const RADIUS_SM: u8 = 6;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Palette {
    pub bg: Color32,
    pub panel: Color32,
    pub panel_2: Color32,
    pub panel_3: Color32,
    pub border: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub accent: Color32,
    pub accent_2: Color32,
    pub green: Color32,
    pub red: Color32,
    pub clip_video: Color32,
    pub clip_audio: Color32,
    pub clip_caption: Color32,
    pub dark: bool,
}

const fn rgb(r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgb(r, g, b)
}

/// Accent choices. Light-theme variants are darkened so accent
/// text keeps contrast on light panels (amber #F59E0B on white
/// is ~2:1; the light amber #B45309 is ~4.6:1).
fn accent_color(accent: &str, dark: bool, high_contrast: bool) -> Color32 {
    match (accent, dark) {
        ("sky", true) => rgb(0x38, 0xBD, 0xF8),
        ("sky", false) => rgb(0x03, 0x69, 0xA1),
        ("green", true) => rgb(0x34, 0xD3, 0x99),
        ("green", false) => rgb(0x04, 0x78, 0x57),
        ("violet", true) => rgb(0xA7, 0x8B, 0xFA),
        ("violet", false) => rgb(0x6D, 0x28, 0xD9),
        ("rose", true) => rgb(0xFB, 0x71, 0x85),
        ("rose", false) => rgb(0xBE, 0x12, 0x3C),
        // amber (default) and anything unknown — settings
        // validation refuses unknown accents before this point.
        (_, true) => {
            if high_contrast {
                rgb(0xFF, 0xC0, 0x2E)
            } else {
                rgb(0xF5, 0x9E, 0x0B)
            }
        }
        (_, false) => rgb(0xB4, 0x53, 0x09),
    }
}

pub fn palette(theme: &str, accent: &str, high_contrast: bool) -> Palette {
    let dark = theme != "light";
    let accent_c = accent_color(accent, dark, high_contrast);
    if high_contrast {
        // Accessibility palette: pure black/white extremes,
        // strong borders, saturated status colours.
        return if dark {
            Palette {
                bg: rgb(0x00, 0x00, 0x00),
                panel: rgb(0x0A, 0x0A, 0x0A),
                panel_2: rgb(0x1A, 0x1A, 0x1A),
                panel_3: rgb(0x2E, 0x2E, 0x2E),
                border: rgb(0xD4, 0xD4, 0xD4),
                text: rgb(0xFF, 0xFF, 0xFF),
                muted: rgb(0xE5, 0xE5, 0xE5),
                accent: accent_c,
                accent_2: rgb(0x7D, 0xD3, 0xFC),
                green: rgb(0x4A, 0xDE, 0x80),
                red: rgb(0xFF, 0x6B, 0x6B),
                clip_video: rgb(0x0C, 0x4A, 0x6E),
                clip_audio: rgb(0x06, 0x4D, 0x2E),
                clip_caption: rgb(0x4C, 0x1D, 0x95),
                dark: true,
            }
        } else {
            Palette {
                bg: rgb(0xFF, 0xFF, 0xFF),
                panel: rgb(0xFF, 0xFF, 0xFF),
                panel_2: rgb(0xF0, 0xF0, 0xF0),
                panel_3: rgb(0xDD, 0xDD, 0xDD),
                border: rgb(0x1A, 0x1A, 0x1A),
                text: rgb(0x00, 0x00, 0x00),
                muted: rgb(0x26, 0x26, 0x26),
                accent: accent_c,
                accent_2: rgb(0x03, 0x69, 0xA1),
                green: rgb(0x04, 0x78, 0x57),
                red: rgb(0xB9, 0x1C, 0x1C),
                clip_video: rgb(0xBA, 0xE6, 0xFD),
                clip_audio: rgb(0xA7, 0xF3, 0xD0),
                clip_caption: rgb(0xDD, 0xD6, 0xFE),
                dark: false,
            }
        };
    }
    if dark {
        // Original dark cinematic palette (pre-round values).
        Palette {
            bg: rgb(0x0B, 0x0D, 0x12),
            panel: rgb(0x13, 0x16, 0x1F),
            panel_2: rgb(0x1A, 0x1F, 0x2B),
            panel_3: rgb(0x22, 0x29, 0x3A),
            border: rgb(0x2A, 0x32, 0x45),
            text: rgb(0xE8, 0xEC, 0xF4),
            muted: rgb(0x8B, 0x94, 0xA7),
            accent: accent_c,
            accent_2: rgb(0x38, 0xBD, 0xF8),
            green: rgb(0x34, 0xD3, 0x99),
            red: rgb(0xF8, 0x71, 0x71),
            clip_video: rgb(0x1D, 0x4E, 0x6B),
            clip_audio: rgb(0x14, 0x4D, 0x3A),
            clip_caption: rgb(0x4A, 0x35, 0x6B),
            dark: true,
        }
    } else {
        Palette {
            bg: rgb(0xE9, 0xEC, 0xF2),
            panel: rgb(0xF7, 0xF8, 0xFA),
            panel_2: rgb(0xED, 0xF0, 0xF5),
            panel_3: rgb(0xDE, 0xE4, 0xEE),
            border: rgb(0xC3, 0xCB, 0xDA),
            text: rgb(0x17, 0x1C, 0x26),
            muted: rgb(0x55, 0x60, 0x73),
            accent: accent_c,
            accent_2: rgb(0x03, 0x69, 0xA1),
            green: rgb(0x04, 0x78, 0x57),
            red: rgb(0xB9, 0x1C, 0x1C),
            clip_video: rgb(0xBA, 0xE6, 0xFD),
            clip_audio: rgb(0xA7, 0xF3, 0xD0),
            clip_caption: rgb(0xDD, 0xD6, 0xFE),
            dark: false,
        }
    }
}

static CURRENT: RwLock<Option<Palette>> = RwLock::new(None);

/// Current palette (dark amber until settings are applied).
pub fn pal() -> Palette {
    CURRENT
        .read()
        .ok()
        .and_then(|g| *g)
        .unwrap_or_else(|| palette("dark", "amber", false))
}

pub fn set_palette(p: Palette) {
    if let Ok(mut g) = CURRENT.write() {
        *g = Some(p);
    }
}

/// Apply palette + UI scale to egui. Scale uses egui's zoom
/// factor (whole-UI magnification, accessibility slider
/// 0.75..=1.75); text styles stay at the base scale so zoom
/// is the single magnification source.
pub fn apply(ctx: &egui::Context, p: Palette, ui_scale: f32) {
    set_palette(p);
    let mut v = if p.dark { Visuals::dark() } else { Visuals::light() };
    v.panel_fill = p.panel;
    v.window_fill = p.panel;
    v.extreme_bg_color = p.bg;
    v.faint_bg_color = p.panel_2;
    v.widgets.noninteractive.bg_fill = p.panel_2;
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, p.text);
    v.widgets.inactive.bg_fill = p.panel_2;
    v.widgets.inactive.weak_bg_fill = p.panel_2;
    v.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, p.text);
    v.widgets.hovered.bg_fill = p.panel_3;
    v.widgets.hovered.weak_bg_fill = p.panel_3;
    v.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, p.text);
    v.widgets.active.bg_fill = p.accent;
    // egui derives strong_text_color() from widgets.active, so
    // this must stay readable on panels (headings, strong
    // labels), not just on accent-filled pressed buttons.
    v.widgets.active.fg_stroke = Stroke::new(1.0_f32, p.text);
    v.override_text_color = Some(p.text);
    v.selection.bg_fill =
        Color32::from_rgba_unmultiplied(p.accent.r(), p.accent.g(), p.accent.b(), 60);
    v.selection.stroke = Stroke::new(1.0_f32, p.accent);
    v.hyperlink_color = p.accent_2;
    for w in [
        &mut v.widgets.noninteractive,
        &mut v.widgets.inactive,
        &mut v.widgets.hovered,
        &mut v.widgets.active,
        &mut v.widgets.open,
    ] {
        w.corner_radius = CornerRadius::same(RADIUS_SM);
        w.bg_stroke = Stroke::new(1.0_f32, p.border);
    }
    v.window_corner_radius = CornerRadius::same(RADIUS);
    ctx.set_visuals(v);

    let mut style = (*ctx.style()).clone();
    style.text_styles = [
        (TextStyle::Heading, FontId::new(20.0, FontFamily::Proportional)),
        (TextStyle::Body, FontId::new(13.5, FontFamily::Proportional)),
        (TextStyle::Button, FontId::new(13.0, FontFamily::Proportional)),
        (TextStyle::Small, FontId::new(11.5, FontFamily::Proportional)),
        (TextStyle::Monospace, FontId::new(12.0, FontFamily::Monospace)),
    ]
    .into();
    style.spacing.item_spacing = egui::vec2(8.0, 6.0);
    style.spacing.button_padding = egui::vec2(10.0, 5.0);
    ctx.set_style(style);
    ctx.set_zoom_factor(ui_scale.clamp(0.75, 1.75));
}

/// Bundled Vazirmatn (SIL OFL 1.1, assets/OFL.txt). egui has no
/// complex-text shaping, so Persian labels go through
/// persian::fa_display (reshape + bidi, display-only) in fa
/// mode; English is never shaped.
pub fn install_fonts(ctx: &egui::Context) -> bool {
    let bundled: &[u8] = include_bytes!("../assets/Vazirmatn-Regular.ttf");
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert(
        "vazirmatn".to_owned(),
        std::sync::Arc::new(egui::FontData::from_static(bundled)),
    );
    for family in [FontFamily::Proportional, FontFamily::Monospace] {
        fonts
            .families
            .entry(family)
            .or_default()
            .push("vazirmatn".to_owned());
    }
    ctx.set_fonts(fonts);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn luminance(c: Color32) -> f32 {
        let f = |v: u8| {
            let s = v as f32 / 255.0;
            if s <= 0.03928 { s / 12.92 } else { ((s + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * f(c.r()) + 0.7152 * f(c.g()) + 0.0722 * f(c.b())
    }
    fn contrast(a: Color32, b: Color32) -> f32 {
        let (x, y) = (luminance(a), luminance(b));
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    }

    #[test]
    fn palettes_keep_text_contrast() {
        for theme in ["dark", "light"] {
            for accent in ["amber", "sky", "green", "violet", "rose"] {
                for hc in [false, true] {
                    let p = palette(theme, accent, hc);
                    assert_eq!(p.dark, theme == "dark");
                    // Body text on panel: WCAG AA 4.5:1.
                    assert!(
                        contrast(p.text, p.panel) >= 4.5,
                        "{theme}/{accent}/hc={hc} text contrast {}",
                        contrast(p.text, p.panel)
                    );
                    assert!(
                        contrast(p.muted, p.panel) >= 3.0,
                        "{theme}/{accent}/hc={hc} muted contrast {}",
                        contrast(p.muted, p.panel)
                    );
                    assert!(
                        contrast(p.accent, p.panel) >= 3.0,
                        "{theme}/{accent}/hc={hc} accent contrast {}",
                        contrast(p.accent, p.panel)
                    );
                }
            }
        }
    }

    #[test]
    fn current_palette_round_trips() {
        let p = palette("light", "violet", false);
        set_palette(p);
        assert_eq!(pal(), p);
        set_palette(palette("dark", "amber", false));
    }
}
