//! Multi-round-16 Round AV: ad / product video, native Rust.
//! 15 s / 30 s variants and platform crops from caller product
//! scenes, price/CTA end card and logo. Prices, claims and
//! product art are caller-supplied, never invented. No weights.

use crate::frameio::{decode_clip, decode_rgba_image, ClipFrames};
use crate::presentation::{draw_wrapped, pad_audio};
use crate::raster::{check_canvas, ease_out, encode_rgba, Canvas};
use crate::render_util::{inp, probe_media, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AdScene {
    /// Caller product clip or image; empty = drawn card.
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub headline: String,
    #[serde(default)]
    pub subtext: String,
    /// Relative weight in the variant timeline (0 = 1).
    #[serde(default)]
    pub weight: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdProductRequest {
    /// variants | price-cta | logo | crops | full
    pub action: String,
    /// Base output path; variants/crops add suffixes.
    #[serde(default)]
    pub output: String,
    #[serde(default)]
    pub product: String,
    #[serde(default)]
    pub tagline: String,
    /// Caller price text, e.g. "۹۹۹٬۰۰۰ تومان" or "$49".
    #[serde(default)]
    pub price: String,
    #[serde(default)]
    pub old_price: String,
    /// Caller call-to-action, e.g. "همین حالا سفارش بده".
    #[serde(default)]
    pub cta: String,
    #[serde(default)]
    pub logo_path: Option<String>,
    #[serde(default)]
    pub scenes: Vec<AdScene>,
    /// Variant lengths in seconds (default [15, 30]).
    #[serde(default)]
    pub durations_s: Vec<u64>,
    /// reels|shorts|tiktok|youtube|square|x|portrait
    #[serde(default)]
    pub platforms: Vec<String>,
    /// bold | minimal | luxury
    #[serde(default)]
    pub style: String,
    #[serde(default)]
    pub fps: u32,
    #[serde(default)]
    pub music_path: Option<String>,
    #[serde(default)]
    pub fa_digits: bool,
}

impl Default for AdProductRequest {
    fn default() -> Self {
        Self {
            action: "full".into(), output: String::new(), product: String::new(),
            tagline: String::new(), price: String::new(), old_price: String::new(),
            cta: String::new(), logo_path: None, scenes: Vec::new(),
            durations_s: Vec::new(), platforms: Vec::new(), style: String::new(),
            fps: 0, music_path: None, fa_digits: false,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AdVariant {
    pub platform: String,
    pub duration_s: u64,
    pub output: String,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u64,
    pub verified: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AdProductResult {
    pub action: String,
    pub output: String,
    pub variants: Vec<AdVariant>,
    pub scenes: u32,
    pub placeholder_scenes: u32,
    pub style: String,
    pub verified: bool,
    pub notes: Vec<String>,
}

struct Style { bg: [u8; 4], panel: [u8; 3], ink: [u8; 3], accent: [u8; 3], cta_bg: [u8; 3] }

fn style_colors(style: &str) -> Result<Style> {
    Ok(match style {
        "" | "bold" => Style { bg: [18, 18, 28, 255], panel: [32, 32, 48], ink: [255, 255, 255], accent: [255, 190, 40], cta_bg: [235, 70, 60] },
        "minimal" => Style { bg: [248, 248, 250, 255], panel: [255, 255, 255], ink: [24, 26, 34], accent: [30, 110, 220], cta_bg: [30, 110, 220] },
        "luxury" => Style { bg: [14, 12, 10, 255], panel: [30, 26, 20], ink: [246, 238, 220], accent: [205, 170, 90], cta_bg: [150, 120, 60] },
        other => return Err(inp(format!("unknown style {other:?} (bold|minimal|luxury)"))),
    })
}

/// Platform canvas sizes (even dimensions).
pub fn platform_size(platform: &str) -> Result<(u32, u32)> {
    Ok(match platform {
        "reels" | "shorts" | "tiktok" => (720, 1280),
        "youtube" => (1280, 720),
        "square" => (1080, 1080),
        "x" => (1280, 720),
        "portrait" => (1080, 1350),
        other => {
            return Err(inp(format!(
                "unknown platform {other:?} (reels|shorts|tiktok|youtube|square|x|portrait)"
            )))
        }
    })
}

/// Timeline split for a variant: hook 15%, scenes share 65% by
/// weight, price/CTA end card 20%.
pub fn variant_spans(scenes: &[AdScene], total_ms: u64) -> (u64, Vec<(u64, u64)>, u64) {
    let hook = total_ms * 15 / 100;
    let end_start = total_ms * 80 / 100;
    let scene_span = end_start.saturating_sub(hook);
    let weights: Vec<f64> = scenes
        .iter()
        .map(|s| if s.weight > 0.0 { s.weight } else { 1.0 })
        .collect();
    let wsum: f64 = weights.iter().sum::<f64>().max(0.001);
    let mut spans = Vec::new();
    let mut t = hook;
    for (i, wgt) in weights.iter().enumerate() {
        let end = if i + 1 == weights.len() {
            end_start
        } else {
            t + (scene_span as f64 * wgt / wsum) as u64
        };
        spans.push((t, end.max(t + 200)));
        t = end;
    }
    (hook, spans, end_start)
}

enum SceneMedia {
    Clip(ClipFrames),
    Image(Vec<u8>, u32, u32),
    None,
}

fn load_scene(scene: &AdScene, idx: usize) -> Result<SceneMedia> {
    let src = scene.source.trim();
    if src.is_empty() {
        return Ok(SceneMedia::None);
    }
    let path = Path::new(src);
    if !path.exists() {
        return Err(inp(format!("scene {} source {} not found", idx + 1, src)));
    }
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase();
    if matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp" | "bmp") {
        // Decode at a bounded size; blit cover-fits per canvas.
        let img = decode_rgba_image(path, 960, 960)?;
        Ok(SceneMedia::Image(img, 960, 960))
    } else {
        Ok(SceneMedia::Clip(decode_clip(path, 960, 960)?))
    }
}

fn variant_output(base: &Path, platform: &str, duration_s: u64, single: bool) -> PathBuf {
    if single {
        return base.to_path_buf();
    }
    let stem = base.file_stem().and_then(|s| s.to_str()).unwrap_or("ad");
    let ext = base.extension().and_then(|e| e.to_str()).unwrap_or("mp4");
    base.with_file_name(format!("{stem}-{platform}-{duration_s}s.{ext}"))
}

#[allow(clippy::too_many_arguments)]
fn render_variant(
    req: &AdProductRequest,
    st: &Style,
    media: &[SceneMedia],
    logo: &Option<Vec<u8>>,
    platform: &str,
    duration_s: u64,
    out: &Path,
    fps: u32,
) -> Result<AdVariant> {
    let (pw, ph) = platform_size(platform)?;
    let total_ms = duration_s * 1000;
    let (w, h, duration_ms, fps) = check_canvas(pw, ph, total_ms, fps)?;
    let frames = (duration_ms * fps as u64 / 1000).max(1) as u32;
    let (hook_end, spans, end_start) = variant_spans(&req.scenes, duration_ms);
    let audio = match req.music_path.clone().filter(|s| !s.trim().is_empty()) {
        Some(m) => {
            let p = PathBuf::from(&m);
            if !p.exists() {
                return Err(inp(format!("music {m} not found")));
            }
            Some(pad_audio(&p, duration_ms, "ad")?)
        }
        None => None,
    };
    let product = req.product.clone();
    let tagline = req.tagline.clone();
    let price = req.price.clone();
    let old_price = req.old_price.clone();
    let cta = req.cta.clone();
    let scenes = req.scenes.clone();
    let vertical = h > w;
    encode_rgba(out, w, h, fps, frames, false, "", audio.as_deref(), |frame| {
        let ms = frame as u64 * 1000 / fps as u64;
        let mut cv = Canvas::new(w, h, st.bg);
        let (fw, fh) = (w as f32, h as f32);
        let draw_scene = |cv: &mut Canvas, idx: usize, local: u64, span: u64| {
            match &media[idx] {
                SceneMedia::Clip(clip) => {
                    let src_fps = if clip.fps > 0.0 { clip.fps } else { 30.0 };
                    let fi = (((local as f64 / 1000.0) * src_fps) as usize) % clip.frames.len().max(1);
                    let base = Canvas::from_rgb(clip.width, clip.height, &clip.frames[fi.min(clip.frames.len() - 1)]);
                    cv.blit_rgba(&base.px, clip.width, clip.height, 0.0, 0.0, fw, fh, "cover", 1.0, 0.0, 0.0, 1.0);
                }
                SceneMedia::Image(img, iw, ih) => {
                    let zoom = 1.0 + 0.08 * (local as f64 / span.max(1) as f64);
                    cv.blit_rgba(img, *iw, *ih, 0.0, 0.0, fw, fh, "cover", zoom, 0.0, 0.0, 1.0);
                }
                SceneMedia::None => {
                    for k in 0..8 {
                        let x = k as f32 * fw / 8.0 + (ms as f32 / 30.0) % (fw / 8.0);
                        cv.rect(x, 0.0, x + fw / 24.0, fh, st.accent, 0.07);
                    }
                    let ps = (fh * 0.09).clamp(30.0, 110.0);
                    draw_wrapped(cv, &product, fw / 2.0, fh * 0.42, ps, fw * 0.86, st.ink);
                }
            }
            // Headline band (safe-zone aware on vertical).
            let scene = &scenes[idx];
            let band_y = if vertical { fh * 0.68 } else { fh * 0.70 };
            if !scene.headline.trim().is_empty() || !scene.subtext.trim().is_empty() {
                let appear = ease_out((local as f64 / 450.0).min(1.0)) as f32;
                cv.rounded_rect(fw * 0.06, band_y, fw * 0.94, band_y + fh * 0.20, 20.0, [0, 0, 0], 0.55 * appear);
                if !scene.headline.trim().is_empty() {
                    let hs = (fh * 0.055).clamp(22.0, 68.0);
                    draw_wrapped(cv, &scene.headline, fw / 2.0, band_y + fh * 0.065, hs, fw * 0.82, [255, 255, 255]);
                }
                if !scene.subtext.trim().is_empty() {
                    let ss = (fh * 0.038).clamp(16.0, 46.0);
                    draw_wrapped(cv, &scene.subtext, fw / 2.0, band_y + fh * 0.145, ss, fw * 0.82, st.accent);
                }
            }
        };
        if ms < hook_end {
            // Hook: first scene under a big product title.
            if !scenes.is_empty() {
                draw_scene(&mut cv, 0, ms, hook_end);
                cv.rect(0.0, 0.0, fw, fh, [0, 0, 0], 0.35);
            }
            let p = ease_out((ms as f64 / 600.0).min(1.0)) as f32;
            let ts = (fh * 0.10).clamp(34.0, 120.0) * (0.85 + 0.15 * p);
            draw_wrapped(&mut cv, &product, fw / 2.0, fh * 0.40, ts, fw * 0.88, [255, 255, 255]);
            if !tagline.trim().is_empty() {
                let ss = (fh * 0.045).clamp(18.0, 54.0);
                draw_wrapped(&mut cv, &tagline, fw / 2.0, fh * 0.40 + ts * 1.15, ss, fw * 0.84, st.accent);
            }
        } else if ms < end_start {
            let idx = spans.iter().position(|&(a, b)| ms >= a && ms < b)
                .unwrap_or(spans.len().saturating_sub(1));
            if scenes.is_empty() {
                let ts = (fh * 0.09).clamp(30.0, 110.0);
                draw_wrapped(&mut cv, &product, fw / 2.0, fh * 0.46, ts, fw * 0.88, st.ink);
            } else {
                draw_scene(&mut cv, idx, ms - spans[idx].0, spans[idx].1 - spans[idx].0);
            }
        } else {
            // Price / CTA end card.
            let local = ms - end_start;
            let p = ease_out((local as f64 / 500.0).min(1.0)) as f32;
            cv.rounded_rect(fw * 0.08, fh * 0.14, fw * 0.92, fh * 0.88, 28.0, st.panel, 1.0);
            cv.rect(fw * 0.08, fh * 0.14, fw * 0.92, fh * 0.14 + 10.0, st.accent, 1.0);
            let ts = (fh * 0.07).clamp(26.0, 84.0);
            draw_wrapped(&mut cv, &product, fw / 2.0, fh * (0.30 - 0.02 * (1.0 - p)), ts, fw * 0.78, st.ink);
            if !old_price.trim().is_empty() {
                let os = (fh * 0.045).clamp(18.0, 54.0);
                let tw = cv.text_width(&old_price, os);
                cv.text(&old_price, fw / 2.0, fh * 0.44, os, st.ink);
                cv.line(fw / 2.0 - tw / 2.0, fh * 0.44, fw / 2.0 + tw / 2.0, fh * 0.44 - os * 0.25, 4.0, [235, 70, 60], 1.0);
            }
            if !price.trim().is_empty() {
                let ps = (fh * 0.085).clamp(32.0, 104.0) * (0.9 + 0.1 * p);
                draw_wrapped(&mut cv, &price, fw / 2.0, fh * 0.56, ps, fw * 0.80, st.accent);
            }
            if !cta.trim().is_empty() {
                let pulse = 1.0 + 0.03 * (local as f32 / 220.0).sin();
                let bw = fw * 0.62 * pulse;
                let bh = fh * 0.085;
                cv.rounded_rect(fw / 2.0 - bw / 2.0, fh * 0.68, fw / 2.0 + bw / 2.0, fh * 0.68 + bh, bh / 2.0, st.cta_bg, 1.0);
                let cs = (fh * 0.045).clamp(18.0, 54.0);
                cv.text(&cta, fw / 2.0, fh * 0.68 + bh / 2.0, cs, [255, 255, 255]);
            }
        }
        // Logo corner (all segments).
        if let Some(img) = logo {
            let ls = fw.min(fh) * 0.16;
            let lx = fw - ls - fw * 0.04;
            let ly = fh * 0.04;
            cv.rounded_rect(lx - 8.0, ly - 8.0, lx + ls + 8.0, ly + ls + 8.0, 14.0, [255, 255, 255], 0.85);
            cv.blit_rgba(img, 512, 512, lx, ly, lx + ls, ly + ls, "contain", 1.0, 0.0, 0.0, 1.0);
        }
        // Progress bar.
        let prog = ms as f32 / duration_ms.max(1) as f32;
        cv.rect(0.0, fh - 6.0, fw * prog, fh, st.accent, 1.0);
        cv.px
    })?;
    let info = probe_media(out)?;
    Ok(AdVariant {
        platform: platform.into(),
        duration_s,
        output: out.display().to_string(),
        width: info.width,
        height: info.height,
        duration_ms: info.duration_ms,
        verified: info.width == w && info.height == h
            && (info.duration_ms as i64 - duration_ms as i64).abs() <= 700,
    })
}

pub fn run_ad_product(req: &AdProductRequest) -> Result<AdProductResult> {
    let action = req.action.as_str();
    if !matches!(action, "variants" | "price-cta" | "logo" | "crops" | "full") {
        return Err(inp(format!(
            "unknown ad-product action {action:?} (variants|price-cta|logo|crops|full)"
        )));
    }
    if req.output.trim().is_empty() {
        return Err(inp("ad-product needs output"));
    }
    if req.product.trim().is_empty() {
        return Err(inp("ad-product needs product name (caller)"));
    }
    if req.scenes.len() > 12 {
        return Err(inp("ad-product caps: scenes 12"));
    }
    let style_name = if req.style.is_empty() { "bold" } else { &req.style };
    let st = style_colors(style_name)?;
    if action == "price-cta" && req.price.trim().is_empty() && req.cta.trim().is_empty() {
        return Err(inp("ad-product price-cta needs price and/or cta (caller)"));
    }
    if action == "logo" && req.logo_path.as_deref().map(|s| s.trim().is_empty()).unwrap_or(true) {
        return Err(inp("ad-product logo needs logo_path (caller image)"));
    }
    let durations: Vec<u64> = if req.durations_s.is_empty() {
        match action {
            "variants" | "full" => vec![15, 30],
            _ => vec![15],
        }
    } else {
        req.durations_s.clone()
    };
    for d in &durations {
        if !(3..=120).contains(d) {
            return Err(inp(format!("ad duration {d}s outside 3..=120")));
        }
    }
    let platforms: Vec<String> = if req.platforms.is_empty() {
        match action {
            "crops" => vec!["reels".into(), "youtube".into(), "square".into()],
            "full" => vec!["reels".into(), "youtube".into()],
            _ => vec!["reels".into()],
        }
    } else {
        req.platforms.iter().map(|p| p.trim().to_ascii_lowercase()).collect()
    };
    if platforms.len() > 6 || durations.len() > 4 || platforms.len() * durations.len() > 12 {
        return Err(inp("ad-product caps: platforms 6, durations 4, variants 12"));
    }
    for p in &platforms {
        platform_size(p)?;
    }
    let mut media = Vec::new();
    let mut placeholders = 0u32;
    for (i, s) in req.scenes.iter().enumerate() {
        let m = load_scene(s, i)?;
        if matches!(m, SceneMedia::None) { placeholders += 1; }
        media.push(m);
    }
    let logo: Option<Vec<u8>> = match req.logo_path.clone().filter(|s| !s.trim().is_empty()) {
        Some(p) => {
            let path = Path::new(&p);
            if !path.exists() {
                return Err(inp(format!("logo {p} not found")));
            }
            Some(decode_rgba_image(path, 512, 512)?)
        }
        None => None,
    };
    let fps = if req.fps == 0 { 30 } else { req.fps };
    let base = PathBuf::from(&req.output);
    let single = platforms.len() * durations.len() == 1;
    let mut variants = Vec::new();
    for platform in &platforms {
        for &d in &durations {
            let out = variant_output(&base, platform, d, single);
            variants.push(render_variant(req, &st, &media, &logo, platform, d, &out, fps)?);
        }
    }
    let verified = variants.iter().all(|v| v.verified);
    let mut notes = vec![
        "caller product/price/CTA/scenes only, never invented".into(),
        "timeline hook 15% + scenes 65% + price/CTA end card 20%".into(),
    ];
    if placeholders > 0 {
        notes.push(format!("{placeholders} scene(s) had no source — drawn product card"));
    }
    if req.scenes.is_empty() {
        notes.push("no scenes supplied — drawn product cards throughout".into());
    }
    Ok(AdProductResult {
        action: action.into(),
        output: variants.first().map(|v| v.output.clone()).unwrap_or_default(),
        variants,
        scenes: req.scenes.len() as u32,
        placeholder_scenes: placeholders,
        style: style_name.into(),
        verified,
        notes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn platforms_spans_and_refusals() {
        assert_eq!(platform_size("reels").unwrap(), (720, 1280));
        assert_eq!(platform_size("square").unwrap(), (1080, 1080));
        assert!(platform_size("tv").is_err());
        let scenes = vec![
            AdScene { weight: 1.0, ..Default::default() },
            AdScene { weight: 3.0, ..Default::default() },
        ];
        let (hook, spans, end) = variant_spans(&scenes, 20_000);
        assert_eq!(hook, 3000);
        assert_eq!(end, 16_000);
        assert_eq!(spans[0], (3000, 6250));
        assert_eq!(spans[1].1, 16_000);
        let bad = AdProductRequest { action: "price-cta".into(), output: "o.mp4".into(), product: "X".into(), ..Default::default() };
        assert!(run_ad_product(&bad).is_err());
        let bad = AdProductRequest { action: "logo".into(), output: "o.mp4".into(), product: "X".into(), ..Default::default() };
        assert!(run_ad_product(&bad).is_err());
        let bad = AdProductRequest { action: "full".into(), output: "o.mp4".into(), ..Default::default() };
        assert!(run_ad_product(&bad).is_err());
    }
}
