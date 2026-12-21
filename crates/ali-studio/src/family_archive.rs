//! Multi-round-19 Round BE: family archive, native Rust.
//! Caller photos/years/captions only. Photo restore is
//! classical (percentile fade fix + median scratch removal),
//! labelled — no AI model, no weights, faces never detected.

use crate::frameio::decode_rgba_image;
use crate::presentation::{draw_wrapped, pad_audio};
use crate::raster::{check_canvas, encode_rgba, Canvas};
use crate::render_util::{inp, probe_media, Result};
use crate::vector_motion::encode_png;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FamilyPhoto {
    pub path: String,
    /// Caller year (0 = unknown, grouped last).
    #[serde(default)]
    pub year: i32,
    #[serde(default)]
    pub caption: String,
    #[serde(default)]
    pub hold_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FamilyArchiveRequest {
    /// chapters | restore | slideshow | full
    pub action: String,
    #[serde(default)]
    pub output: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub photos: Vec<FamilyPhoto>,
    /// Restore action: single caller photo (else photos[0]).
    #[serde(default)]
    pub source_path: Option<String>,
    /// Apply classical restore inside slideshow/full.
    #[serde(default)]
    pub restore: bool,
    /// Median radius for scratch removal 1..=3 (restore).
    #[serde(default)]
    pub median_radius: u32,
    /// paper | cinema | minimal
    #[serde(default)]
    pub style: String,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    #[serde(default)]
    pub duration_ms: u64,
    #[serde(default)]
    pub fps: u32,
    #[serde(default)]
    pub fa_digits: bool,
}

impl Default for FamilyArchiveRequest {
    fn default() -> Self {
        Self {
            action: "full".into(), output: String::new(), title: String::new(),
            photos: Vec::new(), source_path: None, restore: false,
            median_radius: 0, style: String::new(), width: 0, height: 0,
            duration_ms: 0, fps: 0, fa_digits: false,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FamilyArchiveResult {
    pub action: String,
    pub output: String,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u64,
    pub frames: u32,
    pub photos: u32,
    pub chapters: Vec<String>,
    pub mean_before: f64,
    pub mean_after: f64,
    pub std_before: f64,
    pub std_after: f64,
    pub style: String,
    pub verified: bool,
    pub notes: Vec<String>,
}

/// Mean/std of RGB channels of an RGBA buffer.
pub fn channel_stats(rgba: &[u8]) -> (f64, f64) {
    let n = (rgba.len() / 4) as f64;
    if n == 0.0 { return (0.0, 0.0); }
    let mut sum = 0f64;
    for px in rgba.chunks_exact(4) {
        sum += (px[0] as f64 + px[1] as f64 + px[2] as f64) / 3.0;
    }
    let mean = sum / n;
    let mut var = 0f64;
    for px in rgba.chunks_exact(4) {
        let v = (px[0] as f64 + px[1] as f64 + px[2] as f64) / 3.0;
        var += (v - mean) * (v - mean);
    }
    (mean, (var / n).sqrt())
}

/// Classical fade fix: per-channel percentile stretch
/// (1%..99%) — lifts washed-out blacks, restores contrast.
pub fn fade_fix_rgba(rgba: &mut [u8]) {
    let n = rgba.len() / 4;
    if n == 0 { return; }
    for ch in 0..3 {
        let mut hist = [0u64; 256];
        for px in rgba.chunks_exact(4) {
            hist[px[ch] as usize] += 1;
        }
        let lo_target = (n as f64 * 0.01) as u64;
        let hi_target = (n as f64 * 0.99) as u64;
        let (mut acc, mut lo, mut hi) = (0u64, 0usize, 255usize);
        for (v, &c) in hist.iter().enumerate() {
            acc += c;
            if acc <= lo_target { lo = v; }
            if acc >= hi_target { hi = v; break; }
        }
        if hi <= lo + 8 { continue; }
        let scale = 255.0 / (hi - lo) as f64;
        for px in rgba.chunks_exact_mut(4) {
            px[ch] = (((px[ch] as f64 - lo as f64) * scale).clamp(0.0, 255.0)) as u8;
        }
    }
}

/// Classical scratch/dust removal: per-channel median filter.
pub fn median_rgba(rgba: &[u8], w: u32, h: u32, radius: u32) -> Vec<u8> {
    let r = radius.clamp(1, 3) as i32;
    let (w, h) = (w as i32, h as i32);
    let mut out = rgba.to_vec();
    let mut vals: Vec<u8> = Vec::with_capacity(((2 * r + 1) * (2 * r + 1)) as usize);
    for y in 0..h {
        for x in 0..w {
            for ch in 0..3 {
                vals.clear();
                for dy in -r..=r {
                    for dx in -r..=r {
                        let sx = (x + dx).clamp(0, w - 1);
                        let sy = (y + dy).clamp(0, h - 1);
                        vals.push(rgba[((sy * w + sx) * 4) as usize + ch]);
                    }
                }
                vals.sort_unstable();
                out[((y * w + x) * 4) as usize + ch] = vals[vals.len() / 2];
            }
        }
    }
    out
}

/// Sorted unique chapter labels from caller years.
pub fn chapter_labels(photos: &[FamilyPhoto]) -> Vec<String> {
    let mut years: Vec<i32> = photos.iter().map(|p| p.year).filter(|&y| y != 0).collect();
    years.sort_unstable();
    years.dedup();
    let mut out: Vec<String> = years.iter().map(|y| y.to_string()).collect();
    if photos.iter().any(|p| p.year == 0) {
        out.push("Undated".into());
    }
    out
}

struct Style { bg: [u8; 4], panel: [u8; 3], ink: [u8; 3], accent: [u8; 3], muted: [u8; 3] }

fn style_colors(style: &str) -> Result<Style> {
    Ok(match style {
        "" | "paper" => Style { bg: [250, 244, 232, 255], panel: [255, 252, 246], ink: [58, 44, 32], accent: [196, 110, 52], muted: [140, 120, 100] },
        "cinema" => Style { bg: [16, 14, 18, 255], panel: [30, 27, 34], ink: [248, 242, 234], accent: [230, 180, 90], muted: [170, 158, 144] },
        "minimal" => Style { bg: [242, 244, 248, 255], panel: [255, 255, 255], ink: [34, 40, 52], accent: [70, 130, 220], muted: [116, 126, 142] },
        other => return Err(inp(format!("unknown style {other:?} (paper|cinema|minimal)"))),
    })
}

pub fn run_family_archive(req: &FamilyArchiveRequest) -> Result<FamilyArchiveResult> {
    let action = req.action.as_str();
    if !matches!(action, "chapters" | "restore" | "slideshow" | "full") {
        return Err(inp(format!("unknown family-archive action {action:?} (chapters|restore|slideshow|full)")));
    }
    if req.output.trim().is_empty() {
        return Err(inp("family-archive needs output"));
    }
    if req.photos.len() > 200 {
        return Err(inp("family-archive caps: photos 200"));
    }
    let style_name = if req.style.is_empty() { "paper" } else { &req.style };
    let st = style_colors(style_name)?;
    let radius = if req.median_radius == 0 { 1 } else { req.median_radius.min(3) };

    // ---- restore: single still -> PNG ----
    if action == "restore" {
        let src = req.source_path.as_deref().filter(|s| !s.trim().is_empty())
            .map(|s| s.to_string())
            .or_else(|| req.photos.first().map(|p| p.path.clone()))
            .ok_or_else(|| inp("family-archive restore needs source_path or photos[0] (caller photo)"))?;
        let path = Path::new(&src);
        if !path.exists() {
            return Err(inp(format!("photo {src} not found")));
        }
        let info = probe_media(path)?;
        let (w, h) = (info.width.max(2) & !1, info.height.max(2) & !1);
        if w == 0 || h == 0 || w > 6000 || h > 6000 {
            return Err(inp(format!("photo size {w}x{h} unsupported")));
        }
        let mut rgba = decode_rgba_image(path, w, h)?;
        let (mean_before, std_before) = channel_stats(&rgba);
        rgba = median_rgba(&rgba, w, h, radius);
        fade_fix_rgba(&mut rgba);
        let (mean_after, std_after) = channel_stats(&rgba);
        let output = PathBuf::from(&req.output);
        if let Some(parent) = output.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)
                .map_err(|e| inp(format!("create output dir: {e}")))?;
        }
        std::fs::write(&output, encode_png(w, h, &rgba))
            .map_err(|e| inp(format!("write restored PNG: {e}")))?;
        let check = probe_media(&output)?;
        return Ok(FamilyArchiveResult {
            action: action.into(),
            output: output.display().to_string(),
            width: check.width,
            height: check.height,
            duration_ms: 0,
            frames: 1,
            photos: 1,
            chapters: Vec::new(),
            mean_before, mean_after, std_before, std_after,
            style: style_name.into(),
            verified: check.width == w && check.height == h,
            notes: vec![
                "classical restore: median scratch removal + percentile fade fix; no AI model".into(),
                "faces are never detected; whole frame is processed uniformly".into(),
            ],
        });
    }

    if req.photos.is_empty() {
        return Err(inp("family-archive chapters/slideshow/full needs photos[] (caller family photos)"));
    }
    for p in &req.photos {
        if !Path::new(&p.path).exists() {
            return Err(inp(format!("photo {} not found", p.path)));
        }
    }
    // Sort by caller year (undated last), stable within year.
    let mut photos = req.photos.clone();
    photos.sort_by_key(|p| if p.year == 0 { i32::MAX } else { p.year });
    let chapters = chapter_labels(&photos);

    // Segment plan: chapter card when year changes + photo holds.
    #[derive(Clone)]
    enum Seg { Chapter(String), Photo(usize) }
    let mut segs: Vec<(Seg, u64, u64)> = Vec::new();
    let mut t = 0u64;
    let mut last_year: Option<i32> = None;
    for (i, p) in photos.iter().enumerate() {
        if matches!(action, "chapters" | "full") && last_year != Some(p.year) {
            let label = if p.year == 0 { "Undated".to_string() } else { p.year.to_string() };
            segs.push((Seg::Chapter(label), t, t + 2200));
            t += 2200;
            last_year = Some(p.year);
        }
        if action != "chapters" {
            let hold = if p.hold_ms == 0 { 3500 } else { p.hold_ms.max(800) };
            segs.push((Seg::Photo(i), t, t + hold));
            t += hold;
        }
    }
    if action == "chapters" && segs.is_empty() {
        return Err(inp("family-archive chapters needs caller years on photos"));
    }
    let planned = if req.duration_ms > 0 { req.duration_ms } else { t.max(4000) };
    let (w, h, duration_ms, fps) = check_canvas(
        if req.width == 0 { 1280 } else { req.width },
        if req.height == 0 { 720 } else { req.height },
        planned.max(500),
        if req.fps == 0 { 30 } else { req.fps },
    )?;
    let frames = (duration_ms * fps as u64 / 1000).max(1) as u32;

    // Decode photos once at canvas size; optional restore.
    let mut imgs: Vec<Vec<u8>> = Vec::new();
    let (mut mb, mut ma, mut sb, mut sa) = (0.0, 0.0, 0.0, 0.0);
    for p in &photos {
        let mut rgba = decode_rgba_image(Path::new(&p.path), w, h)?;
        if req.restore || action == "full" {
            let (m0, s0) = channel_stats(&rgba);
            rgba = median_rgba(&rgba, w, h, radius);
            fade_fix_rgba(&mut rgba);
            let (m1, s1) = channel_stats(&rgba);
            mb += m0; ma += m1; sb += s0; sa += s1;
        }
        imgs.push(rgba);
    }
    let n = photos.len() as f64;
    let audio: Option<PathBuf> = req.source_path.as_deref()
        .filter(|s| !s.trim().is_empty() && Path::new(s).exists())
        .and_then(|s| pad_audio(Path::new(s), duration_ms, "famarch").ok());

    let title = req.title.clone();
    let fa = req.fa_digits;
    let output = PathBuf::from(&req.output);
    encode_rgba(&output, w, h, fps, frames, false, "", audio.as_deref(), |frame| {
        let ms = frame as u64 * 1000 / fps as u64;
        let mut cv = Canvas::new(w, h, st.bg);
        let (fw, fh) = (w as f32, h as f32);
        let seg = segs.iter().find(|&&(_, a, b)| ms >= a && ms < b)
            .or_else(|| segs.last());
        if let Some((kind, a, b)) = seg {
            let prog = (ms - a) as f32 / (b - a).max(1) as f32;
            match kind {
                Seg::Chapter(label) => {
                    cv.rounded_rect(fw * 0.18, fh * 0.20, fw * 0.82, fh * 0.80, 28.0, st.panel, 0.85);
                    let label = if fa { crate::dataviz::fa_digits(label) } else { label.clone() };
                    if !title.trim().is_empty() {
                        cv.text(&title, fw / 2.0, fh * 0.30, (fh * 0.05).clamp(22.0, 72.0), st.muted);
                    }
                    cv.line(fw * 0.30, fh * 0.44, fw * 0.70, fh * 0.44, 3.0, st.accent, 1.0);
                    cv.text(&label, fw / 2.0, fh * 0.56, (fh * 0.16).clamp(48.0, 180.0), st.ink);
                    cv.line(fw * 0.30, fh * 0.68, fw * 0.70, fh * 0.68, 3.0, st.accent, 1.0);
                }
                Seg::Photo(i) => {
                    let p = &photos[*i];
                    // Gentle Ken Burns zoom + crossfade edges.
                    let zoom = 1.0 + 0.08 * prog as f64;
                    let fade = (prog * 6.0).min(1.0).min(((1.0 - prog) * 6.0).min(1.0)).max(0.15);
                    cv.blit_rgba(&imgs[*i], w, h, 0.0, 0.0, fw, fh, "cover", zoom, 0.0, 0.0, fade);
                    if !p.caption.trim().is_empty() || p.year != 0 {
                        cv.rect(0.0, fh * 0.86, fw, fh, [0, 0, 0], 0.55);
                        let cap = if p.year != 0 && !p.caption.trim().is_empty() {
                            format!("{} · {}", p.year, p.caption)
                        } else if p.year != 0 {
                            p.year.to_string()
                        } else {
                            p.caption.clone()
                        };
                        let cap = if fa { crate::dataviz::fa_digits(&cap) } else { cap };
                        draw_wrapped(&mut cv, &cap, fw / 2.0, fh * 0.93, (fh * 0.045).clamp(20.0, 64.0), fw * 0.9, [255, 255, 255]);
                    }
                }
            }
        }
        cv.px
    })?;

    let info = probe_media(&output)?;
    Ok(FamilyArchiveResult {
        action: action.into(),
        output: output.display().to_string(),
        width: info.width,
        height: info.height,
        duration_ms: info.duration_ms,
        frames,
        photos: req.photos.len() as u32,
        chapters,
        mean_before: mb / n, mean_after: ma / n,
        std_before: sb / n, std_after: sa / n,
        style: style_name.into(),
        verified: info.width == w && info.height == h
            && (info.duration_ms as i64 - duration_ms as i64).abs() <= 700,
        notes: vec![
            "caller photos/years/captions only; years never guessed from content".into(),
            "restore is classical median + percentile stretch, labelled, no AI".into(),
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restore_math_chapters_and_refusals() {
        // Faded image: values squeezed into 90..=160.
        let (w, h) = (16u32, 16u32);
        let mut rgba = Vec::new();
        for i in 0..(w * h) {
            let v = 90 + (i % 71) as u8;
            rgba.extend_from_slice(&[v, v, v, 255]);
        }
        let (_, std0) = channel_stats(&rgba);
        fade_fix_rgba(&mut rgba);
        let (_, std1) = channel_stats(&rgba);
        assert!(std1 > std0 * 2.0, "fade fix widens contrast {std0} -> {std1}");
        // Median removes a single white scratch pixel.
        let mut img = vec![100u8; (8 * 8 * 4) as usize];
        for px in img.chunks_exact_mut(4) { px[3] = 255; }
        img[((4 * 8 + 4) * 4) as usize] = 255;
        let out = median_rgba(&img, 8, 8, 1);
        assert_eq!(out[((4 * 8 + 4) * 4) as usize], 100);
        let photos = vec![
            FamilyPhoto { path: "a.jpg".into(), year: 1998, ..Default::default() },
            FamilyPhoto { path: "b.jpg".into(), year: 1990, ..Default::default() },
            FamilyPhoto { path: "c.jpg".into(), year: 0, ..Default::default() },
        ];
        assert_eq!(chapter_labels(&photos), vec!["1990", "1998", "Undated"]);
        for req in [
            FamilyArchiveRequest { action: "slideshow".into(), output: "o.mp4".into(), ..Default::default() },
            FamilyArchiveRequest { action: "restore".into(), output: "o.png".into(), ..Default::default() },
            FamilyArchiveRequest { action: "bogus".into(), output: "o.mp4".into(), ..Default::default() },
        ] {
            assert!(run_family_archive(&req).is_err());
        }
    }
}
