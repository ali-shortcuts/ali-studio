//! Templates gallery (wave 11, lane 2): metadata + preview API over
//! the studio templates, for the web UI and the agent.
//!
//! Native vs engine-driven: gallery metadata, search and the default
//! preview image (palette gradient + layout blocks + caption
//! safe-zone) are native Rust (`studio_native`). An optional
//! text-bearing preview uses ffmpeg drawtext as the raster engine.

use crate::studio_native::RgbImage;
use crate::studio_render::{
    all_templates, preset_by_id, template_by_id, StudioTemplate,
};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Command;

/// How a template preview should be drawn by the web UI (CSS) or by
/// the native preview renderer. Colours are `#rrggbb`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PreviewSpec {
    pub layout: String,
    pub background: String,
    pub accent: String,
    pub title: String,
    pub subtitle: String,
    pub aspect_ratio: f64,
    pub width: u32,
    pub height: u32,
    /// Fraction of frame height reserved at the bottom for captions.
    pub caption_safe_zone_fraction: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TemplateInfo {
    pub id: String,
    pub name: String,
    pub description: String,
    pub category: String,
    pub tags: Vec<String>,
    pub default_preset_id: String,
    pub palette: Vec<String>,
    pub intro_title: String,
    pub outro_title: String,
    pub scene_hints: Vec<String>,
    /// Suggested burned-caption style id (wave 12).
    pub caption_style_id: String,
    pub preview: PreviewSpec,
}

fn info(t: &StudioTemplate) -> TemplateInfo {
    let preset = preset_by_id(t.default_preset_id);
    let (width, height) = preset.as_ref().map(|p| (p.width, p.height)).unwrap_or((1280, 720));
    let layout = if height > width {
        "vertical"
    } else if width == height {
        "square"
    } else {
        "landscape"
    };
    TemplateInfo {
        id: t.id.to_string(),
        name: t.name.to_string(),
        description: t.description.to_string(),
        category: t.category.to_string(),
        tags: t.tags.iter().map(|s| s.to_string()).collect(),
        default_preset_id: t.default_preset_id.to_string(),
        palette: t.palette.iter().map(|h| format!("#{h}")).collect(),
        intro_title: t.intro_title.to_string(),
        outro_title: t.outro_title.to_string(),
        scene_hints: t.scene_hints.iter().map(|s| s.to_string()).collect(),
        caption_style_id: t.caption_style_id.to_string(),
        preview: PreviewSpec {
            layout: layout.to_string(),
            background: format!("#{}", t.palette.first().copied().unwrap_or("101828")),
            accent: format!("#{}", t.palette.last().copied().unwrap_or("2f3f7d")),
            title: t.intro_title.to_string(),
            subtitle: t.name.to_string(),
            aspect_ratio: width as f64 / height as f64,
            width,
            height,
            caption_safe_zone_fraction: crate::studio_subtitle::caption_style_by_id(
                t.caption_style_id,
            )
            .map(|s| s.position.safe_zone_fraction())
            .unwrap_or(0.18),
        },
    }
}

/// Every template in the gallery, with preview metadata.
pub fn gallery() -> Vec<TemplateInfo> {
    all_templates().iter().map(info).collect()
}

pub fn template_info_by_id(id: &str) -> Option<TemplateInfo> {
    template_by_id(id).map(|t| info(&t))
}

pub fn gallery_categories() -> Vec<String> {
    let mut cats: Vec<String> = gallery().into_iter().map(|t| t.category).collect();
    cats.sort();
    cats.dedup();
    cats
}

/// Case-insensitive search over id/name/description/tags, with an
/// optional exact category filter. Empty query matches everything.
pub fn search_gallery(query: &str, category: Option<&str>) -> Vec<TemplateInfo> {
    let q = query.trim().to_lowercase();
    gallery()
        .into_iter()
        .filter(|t| category.map(|c| t.category == c).unwrap_or(true))
        .filter(|t| {
            q.is_empty()
                || t.id.contains(&q)
                || t.name.to_lowercase().contains(&q)
                || t.description.to_lowercase().contains(&q)
                || t.tags.iter().any(|tag| tag.contains(&q))
                || t.category.contains(&q)
                || t.caption_style_id.contains(&q)
        })
        .collect()
}

/// Gallery as the JSON value the web UI consumes.
pub fn gallery_json(query: &str, category: Option<&str>) -> serde_json::Value {
    let templates = search_gallery(query, category);
    serde_json::json!({
        "version": 1,
        "count": templates.len(),
        "categories": gallery_categories(),
        "templates": templates,
    })
}

/// Native preview image: palette gradient, accent bar, title block
/// and a dashed-look caption safe-zone outline, written as PNG by the
/// native encoder. No text is rasterised natively (that is the
/// engine preview below); the layout blocks mark where title and
/// captions land. `max_width` scales the preset aspect down.
pub fn render_template_preview_native(
    template_id: &str,
    out_png: &Path,
    max_width: u32,
) -> Result<PathBuf, String> {
    let t = template_by_id(template_id)
        .ok_or_else(|| format!("unknown template: {template_id}"))?;
    let meta = info(&t);
    let width = max_width.clamp(120, 1080);
    let height = ((width as f64 / meta.preview.aspect_ratio).round() as u32).max(120);
    let mut img = RgbImage::gradient(width, height, t.palette);
    let accent = crate::studio_native::parse_hex_color(t.palette[t.palette.len() - 1])
        .unwrap_or((80, 100, 160));
    // Accent bar across the top.
    img.fill_rect(0, 0, width, (height / 40).max(4), accent);
    // Title block (centred, translucent-look dark panel + light bar).
    let block_w = width * 3 / 5;
    let block_h = height / 5;
    let block_x = (width - block_w) / 2;
    let block_y = (height - block_h) / 2;
    img.fill_rect(block_x, block_y, block_w, block_h, (10, 12, 18));
    img.fill_rect(
        block_x + block_w / 6,
        block_y + block_h / 3,
        block_w * 2 / 3,
        (block_h / 8).max(3),
        (235, 238, 245),
    );
    img.fill_rect(
        block_x + block_w / 4,
        block_y + block_h * 3 / 5,
        block_w / 2,
        (block_h / 10).max(2),
        (170, 180, 200),
    );
    // Caption safe-zone outline in the bottom band.
    let zone_h = (height as f64 * meta.preview.caption_safe_zone_fraction) as u32;
    let margin = width / 20;
    img.stroke_rect(
        margin,
        height - zone_h - margin / 2,
        width - margin * 2,
        zone_h,
        2,
        (240, 200, 80),
    );
    img.write_png(out_png).map_err(|e| e.to_string())?;
    Ok(out_png.to_path_buf())
}

/// Engine preview image with real title text (ffmpeg drawtext over
/// the palette colour). Falls back to an honest error when ffmpeg or
/// a font is missing; the native preview above always works.
pub fn render_template_preview_engine(
    template_id: &str,
    out_png: &Path,
    max_width: u32,
) -> Result<PathBuf, String> {
    let t = template_by_id(template_id)
        .ok_or_else(|| format!("unknown template: {template_id}"))?;
    let meta = info(&t);
    let font = crate::studio_render::find_font()
        .ok_or("no system font found for engine preview")?;
    let width = max_width.clamp(240, 1080);
    let width = width - (width % 2);
    let height = ((width as f64 / meta.preview.aspect_ratio).round() as u32).max(120);
    let height = height - (height % 2);
    if let Some(parent) = out_png.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
    }
    let title_file = out_png.with_extension("title.txt");
    std::fs::write(&title_file, t.intro_title).map_err(|e| e.to_string())?;
    let esc = |p: &Path| {
        p.to_string_lossy().replace('\\', "/").replace(':', "\\:").replace('\'', "\\'")
    };
    let font_size = (height / 10).max(20);
    let vf = format!(
        "drawtext=fontfile='{font}':textfile='{tf}':fontsize={font_size}:fontcolor=white:\
         x=(w-text_w)/2:y=(h-text_h)/2:box=1:boxcolor=black@0.45:boxborderw=16:expansion=none",
        font = esc(&font),
        tf = esc(&title_file),
    );
    let out = Command::new("ffmpeg")
        .args(["-y", "-v", "error", "-f", "lavfi", "-i"])
        .arg(format!(
            "color=c=0x{}:s={width}x{height}",
            t.palette.first().copied().unwrap_or("101828")
        ))
        .args(["-vf", &vf, "-frames:v", "1"])
        .arg(out_png)
        .output()
        .map_err(|e| format!("cannot run ffmpeg: {e}"))?;
    let _ = std::fs::remove_file(&title_file);
    if !out.status.success() {
        return Err(format!(
            "ffmpeg preview failed: {}",
            String::from_utf8_lossy(&out.stderr).lines().last().unwrap_or("")
        ));
    }
    Ok(out_png.to_path_buf())
}

/// Render native previews for the whole gallery into `dir`
/// (`<template-id>.png` each). Returns the written paths.
pub fn render_all_previews_native(dir: &Path, max_width: u32) -> Result<Vec<PathBuf>, String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let mut paths = Vec::new();
    for t in gallery() {
        paths.push(render_template_preview_native(
            &t.id,
            &dir.join(format!("{}.png", t.id)),
            max_width,
        )?);
    }
    Ok(paths)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio_render::apply_template_by_id;

    #[test]
    fn gallery_is_complete_and_consistent() {
        let g = gallery();
        assert_eq!(g.len(), 28);
        let mut ids: Vec<&str> = g.iter().map(|t| t.id.as_str()).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), g.len(), "template ids must be unique");
        for t in &g {
            assert!(preset_by_id(&t.default_preset_id).is_some(), "{}", t.id);
            assert!(!t.palette.is_empty() && t.palette.iter().all(|c| c.len() == 7));
            assert!(!t.tags.is_empty() && !t.scene_hints.is_empty());
            let preset = preset_by_id(&t.default_preset_id).unwrap();
            assert!((t.preview.aspect_ratio - preset.aspect()).abs() < 1e-9);
            assert_eq!((t.preview.width, t.preview.height), (preset.width, preset.height));
            // Every gallery template really builds a valid project.
            let p = apply_template_by_id(&t.id, "demo", "en", "First scene here.\n\nSecond scene follows.")
                .unwrap();
            assert!(p.validate().is_ok(), "{}: {:?}", t.id, p.validate());
        }
        assert!(gallery_categories().len() >= 8, "{:?}", gallery_categories());
        for t in &g {
            assert!(crate::studio_subtitle::caption_style_by_id(&t.caption_style_id).is_some());
        }
        assert!(search_gallery("cooking", None).iter().any(|t| t.id == "cooking-recipe"));
        assert!(search_gallery("music", None).iter().any(|t| t.id == "lyric-video"));
        assert!(template_info_by_id("nope").is_none());
        assert!(apply_template_by_id("nope", "x", "en", "hi").is_err());
    }

    #[test]
    fn gallery_search_and_json_shape() {
        assert_eq!(search_gallery("", None).len(), gallery().len());
        assert!(search_gallery("vertical", None).iter().any(|t| t.id == "promo"));
        assert!(search_gallery("", Some("education")).iter().all(|t| t.category == "education"));
        assert!(search_gallery("zzzz", None).is_empty());
        let json = gallery_json("", None);
        assert_eq!(json["version"], 1);
        assert_eq!(json["count"].as_u64().unwrap() as usize, gallery().len());
        assert!(json["templates"][0]["preview"]["caption_safe_zone_fraction"].is_number());
    }

    #[test]
    fn native_previews_render_for_every_template() {
        let dir = std::env::temp_dir().join(format!("studio-gallery-{}", std::process::id()));
        let paths = render_all_previews_native(&dir, 270).unwrap();
        assert_eq!(paths.len(), gallery().len());
        for path in &paths {
            let bytes = std::fs::read(path).unwrap();
            assert_eq!(&bytes[0..8], &[137, 80, 78, 71, 13, 10, 26, 10], "{path:?}");
            assert!(bytes.len() > 1000, "{path:?} too small");
        }
        assert!(render_template_preview_native("nope", &dir.join("x.png"), 270).is_err());
        std::fs::remove_dir_all(&dir).ok();
    }
}
