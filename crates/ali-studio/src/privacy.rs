//! Multi-round-11 Round AE: caller-box privacy / spotlight /
//! punch-in, native Rust. Boxes and markers are caller-supplied
//! (tracked keyframes as data) — nothing is detected, no face
//! recognition, no weights. Blur/pixelate/blackout hide caller
//! regions; spotlight dims outside a caller box; punch-in zooms
//! smoothly to caller markers and back.

use crate::driver_common::check_input_output;
use crate::frameio;
use crate::raster::{check_canvas, encode_rgba, smoothstep, Canvas};
use crate::render_util::{inp, probe_media, Result};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// One tracked caller box. Coordinates normalised 0..1.
/// Keyframes interpolate linearly; a single keyframe is static.
/// With no keyframes, x/y/w/h are the static box.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PrivacyBox {
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub start_ms: u64,
    /// 0 = until end of clip.
    #[serde(default)]
    pub end_ms: u64,
    #[serde(default)]
    pub x: f64,
    #[serde(default)]
    pub y: f64,
    #[serde(default)]
    pub w: f64,
    #[serde(default)]
    pub h: f64,
    #[serde(default)]
    pub keyframes: Vec<BoxKey>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BoxKey {
    pub at_ms: u64,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// Punch-in marker: zoom to (x,y) at at_ms, hold, return.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PunchMarker {
    pub at_ms: u64,
    pub x: f64,
    pub y: f64,
    /// Zoom factor 1..4 (0 = 1.8).
    #[serde(default)]
    pub zoom: f64,
    /// Hold at full zoom ms (0 = 900).
    #[serde(default)]
    pub hold_ms: u64,
    #[serde(default)]
    pub label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrivacyRequest {
    /// blur | pixelate | blackout | spotlight | punch-in | full
    pub action: String,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub output: String,
    #[serde(default)]
    pub boxes: Vec<PrivacyBox>,
    #[serde(default)]
    pub markers: Vec<PunchMarker>,
    /// Blur strength: downscale factor 2..32 (0 = 12).
    #[serde(default)]
    pub strength: u32,
    /// Pixelate block px at 720p, scaled (0 = 18).
    #[serde(default)]
    pub block_px: u32,
    /// Spotlight dim 0..1 (0 = 0.72).
    #[serde(default)]
    pub dim: f64,
    /// Feather px at 720p for box edges (0 = 6, -1 = none via feather_off).
    #[serde(default)]
    pub feather: u32,
    #[serde(default)]
    pub feather_off: bool,
    /// Draw caller labels above boxes.
    #[serde(default)]
    pub show_labels: bool,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    #[serde(default)]
    pub fps: u32,
}

impl Default for PrivacyRequest {
    fn default() -> Self {
        Self {
            action: "blur".into(), source: None, output: String::new(),
            boxes: Vec::new(), markers: Vec::new(), strength: 0,
            block_px: 0, dim: 0.0, feather: 0, feather_off: false,
            show_labels: false, width: 0, height: 0, fps: 0,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PrivacyResult {
    pub action: String,
    pub output: String,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u64,
    pub frames: u32,
    pub boxes: u32,
    pub markers: u32,
    pub verified: bool,
    pub notes: Vec<String>,
}

fn clamp_box(x: f64, y: f64, w: f64, h: f64) -> (f64, f64, f64, f64) {
    let w = w.clamp(0.01, 1.0);
    let h = h.clamp(0.01, 1.0);
    (x.clamp(0.0, 1.0 - w), y.clamp(0.0, 1.0 - h), w, h)
}

/// Interpolated normalised box at `ms`; None outside its range.
/// Pure.
pub fn box_at(b: &PrivacyBox, ms: u64, clip_ms: u64) -> Option<(f64, f64, f64, f64)> {
    let end = if b.end_ms == 0 { clip_ms } else { b.end_ms.min(clip_ms.max(b.end_ms)) };
    if ms < b.start_ms || ms > end {
        return None;
    }
    if b.keyframes.is_empty() {
        return Some(clamp_box(b.x, b.y, b.w, b.h));
    }
    let mut keys: Vec<&BoxKey> = b.keyframes.iter().collect();
    keys.sort_by_key(|k| k.at_ms);
    if ms <= keys[0].at_ms {
        let k = keys[0];
        return Some(clamp_box(k.x, k.y, k.w, k.h));
    }
    for pair in keys.windows(2) {
        let (a, c) = (pair[0], pair[1]);
        if ms >= a.at_ms && ms <= c.at_ms {
            let span = (c.at_ms - a.at_ms).max(1) as f64;
            let t = (ms - a.at_ms) as f64 / span;
            return Some(clamp_box(
                a.x + (c.x - a.x) * t,
                a.y + (c.y - a.y) * t,
                a.w + (c.w - a.w) * t,
                a.h + (c.h - a.h) * t,
            ));
        }
    }
    let k = keys[keys.len() - 1];
    Some(clamp_box(k.x, k.y, k.w, k.h))
}

/// Punch-in camera at `ms`: (zoom, centre_x, centre_y) in
/// normalised coords. Each marker: 350 ms ease in, hold,
/// 350 ms ease out; overlapping markers take the strongest.
/// Pure.
pub fn punch_at(markers: &[PunchMarker], ms: u64) -> (f64, f64, f64) {
    let mut best = (1.0f64, 0.5f64, 0.5f64);
    for m in markers {
        let zoom = if m.zoom == 0.0 { 1.8 } else { m.zoom.clamp(1.0, 4.0) };
        let hold = if m.hold_ms == 0 { 900 } else { m.hold_ms.min(30_000) };
        let ramp = 350u64;
        let t = if ms < m.at_ms || ms > m.at_ms + ramp + hold + ramp {
            continue;
        } else if ms < m.at_ms + ramp {
            smoothstep((ms - m.at_ms) as f64 / ramp as f64)
        } else if ms <= m.at_ms + ramp + hold {
            1.0
        } else {
            1.0 - smoothstep((ms - m.at_ms - ramp - hold) as f64 / ramp as f64)
        };
        let z = 1.0 + (zoom - 1.0) * t;
        if z > best.0 {
            best = (z, 0.5 + (m.x.clamp(0.0, 1.0) - 0.5) * t, 0.5 + (m.y.clamp(0.0, 1.0) - 0.5) * t);
        }
    }
    best
}

/// Box blur of a region by downscale-average + bilinear-ish
/// upscale (nearest on the small grid reads as mosaic at high
/// strength, so sample with smooth weights). Operates on RGBA.
fn blur_region(px: &mut [u8], w: u32, h: u32, rx: i32, ry: i32, rw: i32, rh: i32, factor: u32, feather: i32) {
    let factor = factor.max(2) as i32;
    let (x0, y0) = (rx.max(0), ry.max(0));
    let (x1, y1) = ((rx + rw).min(w as i32), (ry + rh).min(h as i32));
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    // Small averaged grid.
    let gw = ((x1 - x0) / factor).max(1);
    let gh = ((y1 - y0) / factor).max(1);
    let mut grid = vec![[0f32; 3]; (gw * gh) as usize];
    for gy in 0..gh {
        for gx in 0..gw {
            let (mut sum, mut n) = ([0f32; 3], 0f32);
            for y in (y0 + gy * factor)..(y0 + (gy + 1) * factor).min(y1) {
                for x in (x0 + gx * factor)..(x0 + (gx + 1) * factor).min(x1) {
                    let i = ((y as u32 * w + x as u32) * 4) as usize;
                    for c in 0..3 {
                        sum[c] += px[i + c] as f32;
                    }
                    n += 1.0;
                }
            }
            if n > 0.0 {
                grid[(gy * gw + gx) as usize] = [sum[0] / n, sum[1] / n, sum[2] / n];
            }
        }
    }
    let src = px.to_vec();
    for y in y0..y1 {
        for x in x0..x1 {
            // Bilinear sample of the grid.
            let fx = ((x - x0) as f32 / factor as f32 - 0.5).clamp(0.0, (gw - 1) as f32);
            let fy = ((y - y0) as f32 / factor as f32 - 0.5).clamp(0.0, (gh - 1) as f32);
            let (ix, iy) = (fx.floor() as i32, fy.floor() as i32);
            let (tx, ty) = (fx - ix as f32, fy - iy as f32);
            let sample = |gx: i32, gy: i32| grid[(gy.clamp(0, gh - 1) * gw + gx.clamp(0, gw - 1)) as usize];
            let mut col = [0f32; 3];
            for c in 0..3 {
                col[c] = sample(ix, iy)[c] * (1.0 - tx) * (1.0 - ty)
                    + sample(ix + 1, iy)[c] * tx * (1.0 - ty)
                    + sample(ix, iy + 1)[c] * (1.0 - tx) * ty
                    + sample(ix + 1, iy + 1)[c] * tx * ty;
            }
            let a = feather_alpha(x, y, rx, ry, rw, rh, feather);
            let i = ((y as u32 * w + x as u32) * 4) as usize;
            for c in 0..3 {
                px[i + c] = (col[c] * a + src[i + c] as f32 * (1.0 - a)).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    let _ = h;
}

fn feather_alpha(x: i32, y: i32, rx: i32, ry: i32, rw: i32, rh: i32, feather: i32) -> f32 {
    if feather <= 0 {
        return 1.0;
    }
    let d = (x - rx).min(rx + rw - 1 - x).min(y - ry).min(ry + rh - 1 - y);
    ((d as f32 + 0.5) / feather as f32).clamp(0.0, 1.0)
}

fn pixelate_region(px: &mut [u8], w: u32, rx: i32, ry: i32, rw: i32, rh: i32, block: i32, feather: i32) {
    let block = block.max(2);
    let (x0, y0) = (rx.max(0), ry.max(0));
    let (x1, y1) = ((rx + rw).min(w as i32), ry + rh);
    let src = px.to_vec();
    let mut by = y0;
    while by < y1 {
        let mut bx = x0;
        while bx < x1 {
            let (mut sum, mut n) = ([0f32; 3], 0f32);
            for y in by..(by + block).min(y1) {
                for x in bx..(bx + block).min(x1) {
                    let i = ((y as u32 * w + x as u32) * 4) as usize;
                    for c in 0..3 {
                        sum[c] += src[i + c] as f32;
                    }
                    n += 1.0;
                }
            }
            if n > 0.0 {
                for y in by..(by + block).min(y1) {
                    for x in bx..(bx + block).min(x1) {
                        let a = feather_alpha(x, y, rx, ry, rw, rh, feather);
                        let i = ((y as u32 * w + x as u32) * 4) as usize;
                        for c in 0..3 {
                            px[i + c] = ((sum[c] / n) * a + src[i + c] as f32 * (1.0 - a))
                                .round().clamp(0.0, 255.0) as u8;
                        }
                    }
                }
            }
            bx += block;
        }
        by += block;
    }
}

pub fn run_privacy(req: &PrivacyRequest) -> Result<PrivacyResult> {
    let action = req.action.as_str();
    if !matches!(action, "blur" | "pixelate" | "blackout" | "spotlight" | "punch-in" | "full") {
        return Err(inp(format!(
            "unknown privacy action {action:?} (blur|pixelate|blackout|spotlight|punch-in|full)"
        )));
    }
    if req.output.trim().is_empty() {
        return Err(inp("privacy needs output"));
    }
    let source = req.source.clone().filter(|s| !s.trim().is_empty())
        .ok_or_else(|| inp("privacy needs source clip (caller boxes are applied to caller media)"))?;
    let needs_boxes = matches!(action, "blur" | "pixelate" | "blackout" | "spotlight" | "full");
    if needs_boxes && req.boxes.is_empty() {
        return Err(inp("privacy needs boxes[] (caller-supplied tracked boxes; nothing is detected)"));
    }
    if matches!(action, "punch-in" | "full") && req.markers.is_empty() && action == "punch-in" {
        return Err(inp("punch-in needs markers[] (caller-supplied; nothing is detected)"));
    }
    if req.boxes.len() > 64 || req.markers.len() > 128 {
        return Err(inp("privacy caps: 64 boxes, 128 markers"));
    }
    for b in &req.boxes {
        if b.keyframes.len() > 512 {
            return Err(inp("box keyframes cap 512"));
        }
        let bad = |v: f64| !v.is_finite();
        if bad(b.x) || bad(b.y) || bad(b.w) || bad(b.h)
            || b.keyframes.iter().any(|k| bad(k.x) || bad(k.y) || bad(k.w) || bad(k.h))
        {
            return Err(inp("box coordinates must be finite numbers"));
        }
    }
    let output = PathBuf::from(&req.output);
    let sp = PathBuf::from(&source);
    check_input_output(&sp, &output)?;
    // Default canvas = source working size so normalised caller
    // boxes map 1:1 (no cover-crop offset).
    let probe = frameio::probe(&sp)?;
    let (dw, dh) = frameio::working_size(probe.width, probe.height, 1920, 1080);
    let (w, h, fps) = {
        let (w, h, _, fps) = check_canvas(
            if req.width == 0 { dw } else { req.width },
            if req.height == 0 { dh } else { req.height },
            4000,
            if req.fps == 0 { 30 } else { req.fps },
        )?;
        (w, h, fps)
    };
    let clip = frameio::decode_clip(&sp, w, h)?;
    let clip_ms = clip.duration_ms.max(500);
    let (_, _, duration_ms, _) = check_canvas(w, h, clip_ms, fps)?;
    let frames = (duration_ms * fps as u64 / 1000).max(1) as u32;
    let strength = if req.strength == 0 { 12 } else { req.strength.clamp(2, 32) };
    let block = ((if req.block_px == 0 { 18 } else { req.block_px.clamp(4, 96) }) as f32
        * h as f32 / 720.0).round().max(2.0) as i32;
    let dim = if req.dim == 0.0 { 0.72 } else { req.dim.clamp(0.0, 0.95) } as f32;
    let feather = if req.feather_off {
        0
    } else {
        ((if req.feather == 0 { 6 } else { req.feather.min(64) }) as f32 * h as f32 / 720.0)
            .round() as i32
    };
    let boxes = req.boxes.clone();
    let markers = req.markers.clone();
    let show_labels = req.show_labels;
    let action_owned = action.to_string();
    let src_fps = clip.fps;
    encode_rgba(&output, w, h, fps, frames, false, "", Some(&sp), |frame| {
        let ms = frame as u64 * 1000 / fps as u64;
        let fi = (((ms.min(clip_ms - 1)) as f64 / 1000.0) * src_fps) as usize;
        let fi = fi.min(clip.frames.len() - 1);
        let base = Canvas::from_rgb(clip.width, clip.height, &clip.frames[fi]);
        let mut cv = Canvas::new(w, h, [0, 0, 0, 255]);
        // Punch-in camera (full + punch-in): zoom crop around centre.
        let (zoom, cx, cy) = if matches!(action_owned.as_str(), "punch-in" | "full") {
            punch_at(&markers, ms)
        } else {
            (1.0, 0.5, 0.5)
        };
        // blit pan: crop centre = (1-1/z)*(0.5+pan/2)+1/(2z);
        // invert so the crop centres exactly on (cx, cy).
        let pan = |c: f64| -> f64 {
            if zoom <= 1.001 { 0.0 } else {
                (2.0 * ((c - 0.5 / zoom) / (1.0 - 1.0 / zoom) - 0.5)).clamp(-1.0, 1.0)
            }
        };
        cv.blit_rgba(&base.px, clip.width, clip.height, 0.0, 0.0, w as f32, h as f32,
            "cover", zoom, pan(cx), pan(cy), 1.0);
        // Map normalised box through the punch camera so privacy
        // boxes stay glued to the subject while zoomed.
        let map = |nx: f64, ny: f64| -> (f64, f64) {
            (0.5 + (nx - cx) * zoom, 0.5 + (ny - cy) * zoom)
        };
        let active: Vec<(&PrivacyBox, (f64, f64, f64, f64))> = boxes.iter()
            .filter_map(|b| box_at(b, ms, clip_ms).map(|r| (b, r)))
            .collect();
        if matches!(action_owned.as_str(), "spotlight" | "full") {
            for (_, (bx, by, bw, bh)) in &active {
                let (mx, my) = map(bx + bw / 2.0, by + bh / 2.0);
                cv.spotlight_dim(
                    (mx * w as f64) as f32, (my * h as f64) as f32,
                    (bw * zoom * w as f64 * 0.72) as f32,
                    (bh * zoom * h as f64 * 0.72) as f32,
                    dim,
                );
            }
        }
        if matches!(action_owned.as_str(), "blur" | "pixelate" | "blackout" | "full") {
            for (_, (bx, by, bw, bh)) in &active {
                let (mx0, my0) = map(*bx, *by);
                let rx = (mx0 * w as f64).round() as i32;
                let ry = (my0 * h as f64).round() as i32;
                let rw = (bw * zoom * w as f64).round() as i32;
                let rh = (bh * zoom * h as f64).round() as i32;
                match action_owned.as_str() {
                    "pixelate" => pixelate_region(&mut cv.px, w, rx, ry, rw, rh, block, feather),
                    "blackout" => {
                        for y in ry.max(0)..(ry + rh).min(h as i32) {
                            for x in rx.max(0)..(rx + rw).min(w as i32) {
                                let a = feather_alpha(x, y, rx, ry, rw, rh, feather);
                                let i = ((y as u32 * w + x as u32) * 4) as usize;
                                for c in 0..3 {
                                    cv.px[i + c] = (cv.px[i + c] as f32 * (1.0 - a)) as u8;
                                }
                            }
                        }
                    }
                    _ => blur_region(&mut cv.px, w, h, rx, ry, rw, rh, strength, feather),
                }
            }
        }
        if show_labels {
            for (b, (bx, by, bw, _)) in &active {
                if b.label.trim().is_empty() {
                    continue;
                }
                let (mx, my) = map(bx + bw / 2.0, *by);
                let size = (h as f32 * 0.032).clamp(14.0, 36.0);
                let tw = cv.text_width(&b.label, size);
                let (lx, ly) = ((mx * w as f64) as f32, (my * h as f64) as f32 - size * 0.9);
                cv.rounded_rect(lx - tw / 2.0 - 10.0, ly - size * 0.75, lx + tw / 2.0 + 10.0,
                    ly + size * 0.75, 6.0, [10, 10, 14], 0.82);
                cv.text(&b.label, lx, ly, size, [255, 220, 120]);
            }
        }
        cv.px
    })?;
    let info = probe_media(&output)?;
    Ok(PrivacyResult {
        action: action.into(),
        output: output.display().to_string(),
        width: info.width,
        height: info.height,
        duration_ms: info.duration_ms,
        frames,
        boxes: req.boxes.len() as u32,
        markers: req.markers.len() as u32,
        verified: info.width == w && info.height == h
            && (info.duration_ms as i64 - duration_ms as i64).abs() <= 700,
        notes: vec![
            "caller-supplied tracked boxes/markers only; no face/body detection".into(),
            match action {
                "blur" => format!("box blur downscale factor {strength}, feather {feather}px"),
                "pixelate" => format!("pixelate block {block}px, feather {feather}px"),
                "blackout" => "solid blackout with feathered edges".into(),
                "spotlight" => format!("spotlight dim {dim:.2} outside caller boxes"),
                "punch-in" => "smooth zoom to caller markers (350ms ramps)".into(),
                _ => "blur + spotlight + punch-in combined".into(),
            },
            "source audio carried when present".into(),
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn box_interp_and_punch() {
        let b = PrivacyBox {
            start_ms: 1000, end_ms: 3000,
            keyframes: vec![
                BoxKey { at_ms: 1000, x: 0.1, y: 0.2, w: 0.2, h: 0.2 },
                BoxKey { at_ms: 3000, x: 0.5, y: 0.2, w: 0.2, h: 0.2 },
            ],
            ..Default::default()
        };
        assert!(box_at(&b, 500, 4000).is_none());
        let mid = box_at(&b, 2000, 4000).unwrap();
        assert!((mid.0 - 0.3).abs() < 1e-9);
        let m = vec![PunchMarker { at_ms: 1000, x: 0.8, y: 0.3, zoom: 2.0, hold_ms: 900, label: String::new() }];
        assert_eq!(punch_at(&m, 0).0, 1.0);
        let (z, cx, _) = punch_at(&m, 1800);
        assert!((z - 2.0).abs() < 1e-9 && (cx - 0.8).abs() < 1e-9);
        assert_eq!(punch_at(&m, 9000).0, 1.0);
        let bad = PrivacyRequest { action: "blur".into(), output: "o.mp4".into(), ..Default::default() };
        assert!(run_privacy(&bad).is_err());
    }
}
