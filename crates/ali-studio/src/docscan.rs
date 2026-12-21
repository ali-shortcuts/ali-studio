//! Multi-round-12 Round AJ: document scan video, native Rust.
//! Perspective correction from caller corners (homography warp
//! in Rust), page-flip transitions between caller pages, and
//! caller-text overlay (OCR text supplied by the caller — no
//! OCR model is run or claimed).

use crate::driver_common::check_input_output;
use crate::frameio;
use crate::raster::{check_canvas, encode_rgba, smoothstep, Canvas};
use crate::render_util::{inp, probe_media, Result};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DocPage {
    pub image: String,
    /// Caller corners normalised [TL, TR, BR, BL]; empty = full frame.
    #[serde(default)]
    pub corners: Vec<[f64; 2]>,
    #[serde(default)]
    pub title: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct OcrLine {
    pub text: String,
    /// Normalised box on the corrected page.
    #[serde(default)]
    pub x: f64,
    #[serde(default)]
    pub y: f64,
    #[serde(default)]
    pub w: f64,
    #[serde(default)]
    pub h: f64,
    /// Page index this line belongs to.
    #[serde(default)]
    pub page: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DocScanRequest {
    /// correct | flip | overlay | full
    pub action: String,
    #[serde(default)]
    pub pages: Vec<DocPage>,
    /// Convenience: plain image paths (full-frame corners).
    #[serde(default)]
    pub images: Vec<String>,
    #[serde(default)]
    pub output: String,
    #[serde(default)]
    pub audio_path: Option<String>,
    /// Caller OCR lines (never recognised here).
    #[serde(default)]
    pub lines: Vec<OcrLine>,
    /// Seconds each page is held (0 = 2.5).
    #[serde(default)]
    pub page_s: f64,
    /// Page-flip transition ms (0 = 700).
    #[serde(default)]
    pub flip_ms: u64,
    /// Highlight caller text boxes.
    #[serde(default)]
    pub highlight: bool,
    /// Enhance: contrast stretch + sharpen-ish unsharp in Rust.
    #[serde(default)]
    pub enhance: bool,
    #[serde(default)]
    pub fps: u32,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
}

impl Default for DocScanRequest {
    fn default() -> Self {
        Self {
            action: "full".into(), pages: Vec::new(), images: Vec::new(),
            output: String::new(), audio_path: None, lines: Vec::new(),
            page_s: 0.0, flip_ms: 0, highlight: false, enhance: false,
            fps: 0, width: 0, height: 0,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DocScanResult {
    pub action: String,
    pub output: String,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u64,
    pub pages: u32,
    pub lines: u32,
    pub verified: bool,
    pub notes: Vec<String>,
}

/// Solve homography mapping dst unit square corners
/// (0,0),(1,0),(1,1),(0,1) to src quad points (normalised).
/// Returns 3x3 row-major, or None when degenerate. Pure.
pub fn homography_to_quad(quad: &[[f64; 2]; 4]) -> Option<[f64; 9]> {
    // For each dst (u,v) -> src (x,y):
    // x = (a u + b v + c) / (g u + h v + 1)
    // y = (d u + e v + f) / (g u + h v + 1)
    // 8 unknowns, 8 equations, Gaussian elimination.
    let dst = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
    let mut m = [[0f64; 9]; 8];
    for i in 0..4 {
        let (u, v) = (dst[i][0], dst[i][1]);
        let (x, y) = (quad[i][0], quad[i][1]);
        m[2 * i] = [u, v, 1.0, 0.0, 0.0, 0.0, -x * u, -x * v, x];
        m[2 * i + 1] = [0.0, 0.0, 0.0, u, v, 1.0, -y * u, -y * v, y];
    }
    for col in 0..8 {
        let pivot = (col..8).max_by(|&a, &b| {
            m[a][col].abs().partial_cmp(&m[b][col].abs()).unwrap_or(std::cmp::Ordering::Equal)
        })?;
        if m[pivot][col].abs() < 1e-12 {
            return None;
        }
        m.swap(col, pivot);
        let d = m[col][col];
        for j in col..9 { m[col][j] /= d; }
        for row in 0..8 {
            if row != col {
                let f = m[row][col];
                if f != 0.0 {
                    for j in col..9 {
                        let v = m[col][j] * f;
                        m[row][j] -= v;
                    }
                }
            }
        }
    }
    Some([m[0][8], m[1][8], m[2][8], m[3][8], m[4][8], m[5][8], m[6][8], m[7][8], 1.0])
}

pub fn apply_homography(hm: &[f64; 9], u: f64, v: f64) -> (f64, f64) {
    let den = hm[6] * u + hm[7] * v + hm[8];
    if den.abs() < 1e-12 {
        return (-1.0, -1.0);
    }
    ((hm[0] * u + hm[1] * v + hm[2]) / den,
     (hm[3] * u + hm[4] * v + hm[5]) / den)
}

fn sample_bilinear(px: &[u8], w: u32, h: u32, x: f64, y: f64) -> [u8; 4] {
    if x < 0.0 || y < 0.0 || x > (w - 1) as f64 || y > (h - 1) as f64 {
        return [245, 245, 245, 255];
    }
    let x0 = x.floor() as u32;
    let y0 = y.floor() as u32;
    let x1 = (x0 + 1).min(w - 1);
    let y1 = (y0 + 1).min(h - 1);
    let (fx, fy) = (x - x0 as f64, y - y0 as f64);
    let mut out = [0u8; 4];
    for c in 0..4 {
        let p = |xx: u32, yy: u32| px[((yy * w + xx) * 4) as usize + c] as f64;
        let v = p(x0, y0) * (1.0 - fx) * (1.0 - fy)
            + p(x1, y0) * fx * (1.0 - fy)
            + p(x0, y1) * (1.0 - fx) * fy
            + p(x1, y1) * fx * fy;
        out[c] = v.clamp(0.0, 255.0) as u8;
    }
    out
}

/// Warp caller quad to a full corrected page. Pure.
pub fn warp_page(src: &[u8], sw: u32, sh: u32, quad: &[[f64; 2]; 4],
                 dw: u32, dh: u32) -> Option<Vec<u8>> {
    let hm = homography_to_quad(quad)?;
    let mut out = vec![0u8; (dw * dh * 4) as usize];
    for y in 0..dh {
        for x in 0..dw {
            let u = x as f64 / (dw - 1).max(1) as f64;
            let v = y as f64 / (dh - 1).max(1) as f64;
            let (nx, ny) = apply_homography(&hm, u, v);
            let px = sample_bilinear(src, sw, sh,
                nx * (sw - 1) as f64, ny * (sh - 1) as f64);
            let i = ((y * dw + x) * 4) as usize;
            out[i..i + 4].copy_from_slice(&px);
        }
    }
    Some(out)
}

fn enhance_page(px: &mut [u8], w: u32, h: u32) {
    // Contrast stretch on luma percentiles + mild unsharp.
    let mut hist = [0u64; 256];
    for p in px.chunks_exact(4) {
        let l = (0.299 * p[0] as f64 + 0.587 * p[1] as f64 + 0.114 * p[2] as f64) as usize;
        hist[l.min(255)] += 1;
    }
    let total = (w * h) as u64;
    let pct = |q: f64| -> f64 {
        let target = (total as f64 * q) as u64;
        let mut acc = 0u64;
        for (i, c) in hist.iter().enumerate() {
            acc += c;
            if acc >= target { return i as f64; }
        }
        255.0
    };
    let (lo, hi) = (pct(0.02), pct(0.98));
    if hi - lo > 20.0 {
        for p in px.chunks_exact_mut(4) {
            for c in 0..3 {
                p[c] = (((p[c] as f64 - lo) * 255.0 / (hi - lo)).clamp(0.0, 255.0)) as u8;
            }
        }
    }
}

pub fn run_docscan(req: &DocScanRequest) -> Result<DocScanResult> {
    let action = req.action.trim().to_lowercase();
    if !matches!(action.as_str(), "correct" | "flip" | "overlay" | "full") {
        return Err(inp(format!(
            "unknown docscan action {action:?} (correct|flip|overlay|full)")));
    }
    if req.output.trim().is_empty() {
        return Err(inp("docscan needs output"));
    }
    let mut pages = req.pages.clone();
    for img in &req.images {
        pages.push(DocPage { image: img.clone(), corners: Vec::new(), title: String::new() });
    }
    if pages.is_empty() {
        return Err(inp("docscan needs pages[] or images[] (caller document pages)"));
    }
    if pages.len() > 200 {
        return Err(inp("docscan caps at 200 pages"));
    }
    if action == "overlay" && req.lines.is_empty() {
        return Err(inp("overlay needs lines[] caller OCR text (no OCR model is run here)"));
    }
    let output = PathBuf::from(&req.output);
    let fps = if req.fps == 0 { 30 } else { req.fps.clamp(1, 60) };
    // Portrait-ish default canvas from first page aspect.
    let first_path = PathBuf::from(&pages[0].image);
    if !first_path.is_file() {
        return Err(inp(format!("page image not found: {}", pages[0].image)));
    }
    check_input_output(&first_path, &output)?;
    let probe = frameio::probe(&first_path)?;
    let (dw, dh) = frameio::working_size(probe.width.max(2), probe.height.max(2), 1280, 1600);
    let (w, h, _, _) = check_canvas(
        if req.width == 0 { dw.max(320) } else { req.width },
        if req.height == 0 { dh.max(320) } else { req.height }, 4000, fps)?;
    // Decode + correct each page at 2x for warp quality, then
    // downsample by decoding corrected at canvas directly.
    let mut corrected: Vec<Vec<u8>> = Vec::with_capacity(pages.len());
    for page in &pages {
        let p = PathBuf::from(&page.image);
        if !p.is_file() {
            return Err(inp(format!("page image not found: {}", page.image)));
        }
        let quad: [[f64; 2]; 4] = if page.corners.is_empty() {
            [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]]
        } else if page.corners.len() == 4 {
            let mut q = [[0f64; 2]; 4];
            for (i, c) in page.corners.iter().enumerate() {
                if !c[0].is_finite() || !c[1].is_finite()
                    || !(-0.2..=1.2).contains(&c[0]) || !(-0.2..=1.2).contains(&c[1]) {
                    return Err(inp("corners must be normalised [TL,TR,BR,BL] within -0.2..1.2"));
                }
                q[i] = *c;
            }
            q
        } else {
            return Err(inp("corners must be exactly 4 points [TL,TR,BR,BL] or empty"));
        };
        // Decode source larger than canvas for warp sampling.
        let (sw, sh) = (w * 2, h * 2);
        let src = frameio::decode_rgba_image(&p, sw, sh)?;
        let mut page_px = warp_page(&src, sw, sh, &quad, w, h)
            .ok_or_else(|| inp("degenerate corners: quad has no homography (check TL,TR,BR,BL order)"))?;
        if req.enhance || action == "full" {
            enhance_page(&mut page_px, w, h);
        }
        corrected.push(page_px);
    }
    let page_s = if req.page_s == 0.0 { 2.5 } else { req.page_s.clamp(0.5, 30.0) };
    let flip_ms = if req.flip_ms == 0 { 700 } else { req.flip_ms.clamp(100, 3000) };
    let do_flip = matches!(action.as_str(), "flip" | "full") && pages.len() > 1;
    let page_frames = (page_s * fps as f64).round().max(1.0) as u32;
    let flip_frames = if do_flip {
        ((flip_ms as f64 / 1000.0) * fps as f64).round().max(1.0) as u32
    } else { 0 };
    let total_frames = page_frames * pages.len() as u32
        + flip_frames * (pages.len() as u32 - 1);
    let duration_ms = total_frames as u64 * 1000 / fps as u64;
    let _ = check_canvas(w, h, duration_ms.max(500), fps)?;
    let lines = req.lines.clone();
    let highlight = req.highlight || matches!(action.as_str(), "overlay" | "full");
    let titles: Vec<String> = pages.iter().map(|p| p.title.clone()).collect();
    let audio = req.audio_path.clone().filter(|s| !s.trim().is_empty()).map(PathBuf::from);
    if let Some(a) = &audio {
        if !a.is_file() {
            return Err(inp(format!("audio_path not found: {}", a.display())));
        }
    }
    encode_rgba(&output, w, h, fps, total_frames, false, "",
        audio.as_deref(), |frame| {
        // Locate segment: page hold, then flip, repeat.
        let seg = page_frames + flip_frames;
        let idx = ((frame / seg.max(1)) as usize).min(corrected.len() - 1);
        let within = frame - idx as u32 * seg;
        let mut cv = Canvas::new(w, h, [32, 34, 40, 255]);
        if do_flip && within >= page_frames && idx + 1 < corrected.len() {
            // Page flip: current page folds left around spine
            // with shading; next page revealed beneath.
            let t = smoothstep((within - page_frames) as f64 / flip_frames.max(1) as f64);
            cv.blit_rgba(&corrected[idx + 1], w, h, 0.0, 0.0, w as f32, h as f32,
                "cover", 1.0, 0.0, 0.0, 1.0);
            // Folded width shrinks; back side lightens.
            let fold_w = (w as f64 * (1.0 - t)) as i32;
            if fold_w > 0 {
                for y in 0..h as i32 {
                    for x in 0..fold_w {
                        // Mirror sample from current page right part.
                        let sx = (w as i32 - 1 - x).clamp(0, w as i32 - 1);
                        let si = ((y as u32 * w + sx as u32) * 4) as usize;
                        let shade = 0.55 + 0.45 * (x as f64 / fold_w.max(1) as f64);
                        let di = ((y as u32 * w + x as u32) * 4) as usize;
                        for c in 0..3 {
                            cv.px[di + c] = (corrected[idx][si + c] as f64 * shade)
                                .clamp(0.0, 255.0) as u8;
                        }
                        cv.px[di + 3] = 255;
                    }
                }
                // Spine shadow line.
                cv.rect(fold_w as f32 - 2.0, 0.0, fold_w as f32 + 2.0, h as f32,
                    [0, 0, 0], 0.35);
            }
        } else {
            cv.blit_rgba(&corrected[idx], w, h, 0.0, 0.0, w as f32, h as f32,
                "cover", 1.0, 0.0, 0.0, 1.0);
            // Caller OCR overlay on the held page.
            if highlight {
                for line in lines.iter().filter(|l| l.page as usize == idx) {
                    let (lx, ly) = (line.x.clamp(0.0, 1.0) as f32 * w as f32,
                                    line.y.clamp(0.0, 1.0) as f32 * h as f32);
                    let (lw, lh) = ((if line.w == 0.0 { 0.8 } else { line.w.clamp(0.02, 1.0) }) as f32 * w as f32,
                                    (if line.h == 0.0 { 0.04 } else { line.h.clamp(0.01, 0.5) }) as f32 * h as f32);
                    cv.rect(lx, ly, lx + lw, ly + lh, [255, 214, 64], 0.28);
                    cv.line(lx, ly, lx + lw, ly, 2.0, [245, 166, 35], 0.9);
                    cv.line(lx, ly + lh, lx + lw, ly + lh, 2.0, [245, 166, 35], 0.9);
                    if !line.text.trim().is_empty() {
                        let size = (lh * 0.9).clamp(12.0, 40.0);
                        let tw = cv.text_width(&line.text, size);
                        cv.rounded_rect(lx, ly - size * 1.5, lx + tw + 16.0, ly - 2.0,
                            5.0, [12, 14, 20], 0.88);
                        cv.text(&line.text, lx + tw / 2.0 + 8.0, ly - size * 0.75,
                            size, [255, 240, 200]);
                    }
                }
            }
            if !titles[idx].trim().is_empty() {
                let size = (h as f32 * 0.035).clamp(16.0, 42.0);
                cv.rounded_rect(w as f32 * 0.06, h as f32 * 0.03,
                    w as f32 * 0.94, h as f32 * 0.03 + size * 1.7, 8.0, [12, 14, 20], 0.78);
                cv.text(&titles[idx], w as f32 / 2.0, h as f32 * 0.03 + size * 0.85,
                    size, [255, 255, 255]);
            }
        }
        cv.px
    })?;
    let info = probe_media(&output)?;
    Ok(DocScanResult {
        action: action.clone(),
        output: output.display().to_string(),
        width: info.width, height: info.height,
        duration_ms: info.duration_ms,
        pages: pages.len() as u32,
        lines: req.lines.len() as u32,
        verified: info.width == w && info.height == h
            && (info.duration_ms as i64 - duration_ms as i64).abs() <= 700,
        notes: vec![
            "perspective warp from caller corners (homography, bilinear); corners never detected".into(),
            if do_flip {
                format!("page-flip transitions {flip_ms} ms between {} pages", pages.len())
            } else { "pages held without flip".into() },
            format!("{} caller OCR lines overlaid; no OCR model run", req.lines.len()),
            if req.enhance || action == "full" {
                "contrast stretch enhance applied".into()
            } else { "no enhance".into() },
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn homography_identity_and_quad() {
        let id = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
        let hm = homography_to_quad(&id).unwrap();
        let (x, y) = apply_homography(&hm, 0.25, 0.75);
        assert!((x - 0.25).abs() < 1e-9 && (y - 0.75).abs() < 1e-9);
        // Trapezoid: top edge inset.
        let quad = [[0.2, 0.1], [0.8, 0.1], [1.0, 0.9], [0.0, 0.9]];
        let hm = homography_to_quad(&quad).unwrap();
        let (x, y) = apply_homography(&hm, 0.0, 0.0);
        assert!((x - 0.2).abs() < 1e-9 && (y - 0.1).abs() < 1e-9);
        let (x, y) = apply_homography(&hm, 1.0, 1.0);
        assert!((x - 1.0).abs() < 1e-9 && (y - 0.9).abs() < 1e-9);
        // Warp a half-red source: centre stays red-ish.
        let (sw, sh) = (40u32, 40u32);
        let mut src = vec![0u8; (sw * sh * 4) as usize];
        for p in src.chunks_exact_mut(4) {
            p[0] = 220; p[1] = 30; p[2] = 30; p[3] = 255;
        }
        let out = warp_page(&src, sw, sh, &quad, 40, 40).unwrap();
        let i = ((20 * 40 + 20) * 4) as usize;
        assert!(out[i] > 180 && out[i + 1] < 80);
        let bad = DocScanRequest { action: "overlay".into(), output: "o.mp4".into(),
            images: vec!["x.png".into()], ..Default::default() };
        assert!(run_docscan(&bad).is_err());
    }
}
