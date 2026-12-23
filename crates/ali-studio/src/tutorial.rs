//! Multi-round-5 Round N: tutorial / screencast annotation.
//!
//! Caller-supplied events only (cursor moves, clicks,
//! keystrokes, zoom regions, blur regions with optional track
//! points) rendered natively in Rust over decoded frames:
//! cursor highlight ring, expanding click pulse, smooth
//! zoom-to-region (crop + bilinear rescale, smoothstep in/out),
//! keystroke label (Liberation Sans, Persian shaped), and tracked
//! sensitive-region blur (box blur, region follows caller
//! track points). Actions select which layers are drawn;
//! `full` draws all of them.
//!
//! Honest limits: events are never detected/invented — no
//! cursor/keystroke data means those layers refuse or stay
//! empty by name. Frames are held in RAM at a capped working
//! size (frameio caps); zoom resampling is bilinear, so deep
//! zooms soften (labelled in notes).

use crate::driver_common::{check_input_output, DriverError};
use crate::frameio;
use crate::render_util::{inp, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TutorialEvent {
    pub at_ms: u64,
    /// move | click | key
    pub kind: String,
    /// Normalised cursor position 0..=1 (move/click).
    #[serde(default)]
    pub x: f64,
    #[serde(default)]
    pub y: f64,
    /// Keystroke label (key), e.g. "Ctrl+S" or Persian text.
    #[serde(default)]
    pub text: String,
    /// How long a key label stays (0 = 1200 ms).
    #[serde(default)]
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ZoomRegion {
    pub start_ms: u64,
    pub end_ms: u64,
    /// Normalised centre of the region.
    pub x: f64,
    pub y: f64,
    /// Zoom factor 1..=6.
    #[serde(default)]
    pub zoom: f64,
    /// Ease in/out duration (0 = 400 ms).
    #[serde(default)]
    pub ease_ms: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BlurPoint {
    pub at_ms: u64,
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BlurRegion {
    pub start_ms: u64,
    pub end_ms: u64,
    /// Normalised centre + size.
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    /// Blur radius px at working size (0 = 12).
    #[serde(default)]
    pub radius: u32,
    /// Optional track: centre follows these points (lerped).
    #[serde(default)]
    pub track: Vec<BlurPoint>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TutorialRequest {
    /// cursor | zoom | keys | blur | full
    pub action: String,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub output: String,
    #[serde(default)]
    pub events: Vec<TutorialEvent>,
    #[serde(default)]
    pub zooms: Vec<ZoomRegion>,
    #[serde(default)]
    pub blurs: Vec<BlurRegion>,
    /// Cursor highlight radius px (0 = 26).
    #[serde(default)]
    pub cursor_radius: u32,
    /// Highlight colour RRGGBB (default F5A623 amber).
    #[serde(default)]
    pub color: String,
    /// Click pulse duration (0 = 600 ms).
    #[serde(default)]
    pub click_ms: u64,
    /// Working size cap (0 = 1280x720).
    #[serde(default)]
    pub max_width: u32,
    #[serde(default)]
    pub max_height: u32,
}

impl Default for TutorialRequest {
    fn default() -> Self {
        Self {
            action: "full".into(),
            source: None,
            output: String::new(),
            events: Vec::new(),
            zooms: Vec::new(),
            blurs: Vec::new(),
            cursor_radius: 0,
            color: String::new(),
            click_ms: 0,
            max_width: 0,
            max_height: 0,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TutorialResult {
    pub action: String,
    pub output: String,
    pub width: u32,
    pub height: u32,
    pub source_width: u32,
    pub source_height: u32,
    pub duration_ms: u64,
    pub frames: u32,
    pub moves: u32,
    pub clicks: u32,
    pub keys: u32,
    pub zooms: u32,
    pub blurs: u32,
    pub verified: bool,
    pub notes: Vec<String>,
}

fn norm(v: f64, what: &str) -> Result<f64> {
    if (0.0..=1.0).contains(&v) {
        Ok(v)
    } else {
        Err(inp(format!("{what} {v} outside normalised 0..=1")))
    }
}

fn validate(req: &TutorialRequest) -> Result<()> {
    match req.action.as_str() {
        "cursor" | "zoom" | "keys" | "blur" | "full" => {}
        other => {
            return Err(inp(format!(
                "unknown tutorial action {other:?} (cursor|zoom|keys|blur|full)"
            )))
        }
    }
    for e in &req.events {
        match e.kind.as_str() {
            "move" | "click" => {
                norm(e.x, "event x")?;
                norm(e.y, "event y")?;
            }
            "key" => {
                if e.text.trim().is_empty() {
                    return Err(inp("key event needs text"));
                }
            }
            other => return Err(inp(format!("unknown event kind {other:?} (move|click|key)"))),
        }
    }
    for z in &req.zooms {
        norm(z.x, "zoom x")?;
        norm(z.y, "zoom y")?;
        if z.end_ms <= z.start_ms {
            return Err(inp("zoom region end_ms must exceed start_ms"));
        }
        let zoom = if z.zoom == 0.0 { 2.0 } else { z.zoom };
        if !(1.0..=6.0).contains(&zoom) {
            return Err(inp(format!("zoom factor {zoom} outside 1..=6")));
        }
    }
    for b in &req.blurs {
        norm(b.x, "blur x")?;
        norm(b.y, "blur y")?;
        if !(0.0..=1.0).contains(&b.w) || !(0.0..=1.0).contains(&b.h) || b.w == 0.0 || b.h == 0.0 {
            return Err(inp("blur w/h must be normalised (0,1]"));
        }
        if b.end_ms <= b.start_ms {
            return Err(inp("blur region end_ms must exceed start_ms"));
        }
        for p in &b.track {
            norm(p.x, "blur track x")?;
            norm(p.y, "blur track y")?;
        }
    }
    // Layer data requirements are named, never invented.
    let has_cursor = req.events.iter().any(|e| e.kind == "move" || e.kind == "click");
    let has_keys = req.events.iter().any(|e| e.kind == "key");
    match req.action.as_str() {
        "cursor" if !has_cursor => {
            return Err(DriverError::Unsupported(
                "cursor action needs caller move/click events (cursor is never detected)".into(),
            ))
        }
        "keys" if !has_keys => {
            return Err(DriverError::Unsupported(
                "keys action needs caller key events (keystrokes are never detected)".into(),
            ))
        }
        "zoom" if req.zooms.is_empty() => {
            return Err(inp("zoom action needs zooms[] regions"))
        }
        "blur" if req.blurs.is_empty() => {
            return Err(inp("blur action needs blurs[] regions"))
        }
        "full"
            if !has_cursor && !has_keys && req.zooms.is_empty() && req.blurs.is_empty() =>
        {
            return Err(inp(
                "full needs at least one of events[]/zooms[]/blurs[]",
            ))
        }
        _ => {}
    }
    Ok(())
}

pub fn smoothstep(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Cursor position at t: lerp between move/click events,
/// hold before first / after last. None when no events.
pub fn cursor_at(events: &[TutorialEvent], t_ms: u64) -> Option<(f64, f64)> {
    let pts: Vec<&TutorialEvent> = events
        .iter()
        .filter(|e| e.kind == "move" || e.kind == "click")
        .collect();
    if pts.is_empty() {
        return None;
    }
    if t_ms <= pts[0].at_ms {
        return Some((pts[0].x, pts[0].y));
    }
    for pair in pts.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        if t_ms >= a.at_ms && t_ms <= b.at_ms {
            let span = (b.at_ms - a.at_ms).max(1) as f64;
            let f = smoothstep((t_ms - a.at_ms) as f64 / span);
            return Some((a.x + (b.x - a.x) * f, a.y + (b.y - a.y) * f));
        }
    }
    let last = pts[pts.len() - 1];
    Some((last.x, last.y))
}

/// Active zoom at t: (centre_x, centre_y, factor) with
/// smoothstep ease in/out. Overlapping regions: last wins.
pub fn zoom_at(zooms: &[ZoomRegion], t_ms: u64) -> Option<(f64, f64, f64)> {
    let mut active = None;
    for z in zooms {
        if t_ms < z.start_ms || t_ms > z.end_ms {
            continue;
        }
        let target = if z.zoom == 0.0 { 2.0 } else { z.zoom };
        let ease = if z.ease_ms == 0 { 400 } else { z.ease_ms };
        let in_f = smoothstep((t_ms - z.start_ms) as f64 / ease as f64);
        let out_f = smoothstep((z.end_ms - t_ms) as f64 / ease as f64);
        let f = in_f.min(out_f);
        active = Some((z.x, z.y, 1.0 + (target - 1.0) * f));
    }
    active.filter(|(_, _, f)| *f > 1.001)
}

/// Blur centre at t (track lerp or static centre).
pub fn blur_centre_at(b: &BlurRegion, t_ms: u64) -> (f64, f64) {
    if b.track.is_empty() {
        return (b.x, b.y);
    }
    let mut pts = b.track.clone();
    pts.sort_by_key(|p| p.at_ms);
    if t_ms <= pts[0].at_ms {
        return (pts[0].x, pts[0].y);
    }
    for pair in pts.windows(2) {
        let (a, c) = (pair[0].clone(), pair[1].clone());
        if t_ms >= a.at_ms && t_ms <= c.at_ms {
            let span = (c.at_ms - a.at_ms).max(1) as f64;
            let f = (t_ms - a.at_ms) as f64 / span;
            return (a.x + (c.x - a.x) * f, a.y + (c.y - a.y) * f);
        }
    }
    let last = &pts[pts.len() - 1];
    (last.x, last.y)
}

/// Bilinear crop+rescale of an RGB24 frame (zoom view).
pub fn crop_scale_rgb(
    src: &[u8],
    sw: u32,
    sh: u32,
    cx: f64,
    cy: f64,
    factor: f64,
) -> Vec<u8> {
    let vw = sw as f64 / factor;
    let vh = sh as f64 / factor;
    let x0 = (cx * sw as f64 - vw / 2.0).clamp(0.0, (sw as f64 - vw).max(0.0));
    let y0 = (cy * sh as f64 - vh / 2.0).clamp(0.0, (sh as f64 - vh).max(0.0));
    let mut out = vec![0u8; (sw * sh * 3) as usize];
    for y in 0..sh {
        let sy = y0 + (y as f64 + 0.5) * vh / sh as f64 - 0.5;
        let y_lo = sy.floor().clamp(0.0, (sh - 1) as f64) as u32;
        let y_hi = (y_lo + 1).min(sh - 1);
        let fy = (sy - y_lo as f64).clamp(0.0, 1.0);
        for x in 0..sw {
            let sx = x0 + (x as f64 + 0.5) * vw / sw as f64 - 0.5;
            let x_lo = sx.floor().clamp(0.0, (sw - 1) as f64) as u32;
            let x_hi = (x_lo + 1).min(sw - 1);
            let fx = (sx - x_lo as f64).clamp(0.0, 1.0);
            let di = ((y * sw + x) * 3) as usize;
            for c in 0..3 {
                let p = |px: u32, py: u32| src[((py * sw + px) * 3) as usize + c] as f64;
                let v = p(x_lo, y_lo) * (1.0 - fx) * (1.0 - fy)
                    + p(x_hi, y_lo) * fx * (1.0 - fy)
                    + p(x_lo, y_hi) * (1.0 - fx) * fy
                    + p(x_hi, y_hi) * fx * fy;
                out[di + c] = v.round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    out
}

/// Box-blur a rectangle of an RGB24 frame in place (two passes).
pub fn blur_rect_rgb(
    frame: &mut [u8],
    w: u32,
    h: u32,
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    radius: u32,
) {
    let (x0, y0) = (x0.clamp(0, w as i32), y0.clamp(0, h as i32));
    let (x1, y1) = (x1.clamp(0, w as i32), y1.clamp(0, h as i32));
    if x1 <= x0 || y1 <= y0 || radius == 0 {
        return;
    }
    let r = radius as i32;
    for _ in 0..2 {
        let src = frame.to_vec();
        // Horizontal pass.
        let mut tmp = src.clone();
        for y in y0..y1 {
            for x in x0..x1 {
                let mut sum = [0u32; 3];
                let mut n = 0u32;
                for dx in -r..=r {
                    let px = (x + dx).clamp(x0, x1 - 1);
                    let i = ((y as u32 * w + px as u32) * 3) as usize;
                    for c in 0..3 {
                        sum[c] += src[i + c] as u32;
                    }
                    n += 1;
                }
                let di = ((y as u32 * w + x as u32) * 3) as usize;
                for c in 0..3 {
                    tmp[di + c] = (sum[c] / n) as u8;
                }
            }
        }
        // Vertical pass.
        for y in y0..y1 {
            for x in x0..x1 {
                let mut sum = [0u32; 3];
                let mut n = 0u32;
                for dy in -r..=r {
                    let py = (y + dy).clamp(y0, y1 - 1);
                    let i = ((py as u32 * w + x as u32) * 3) as usize;
                    for c in 0..3 {
                        sum[c] += tmp[i + c] as u32;
                    }
                    n += 1;
                }
                let di = ((y as u32 * w + x as u32) * 3) as usize;
                for c in 0..3 {
                    frame[di + c] = (sum[c] / n) as u8;
                }
            }
        }
    }
}

fn blend_px(frame: &mut [u8], w: u32, h: u32, x: i32, y: i32, color: [u8; 3], a: f32) {
    if x < 0 || y < 0 || x >= w as i32 || y >= h as i32 || a <= 0.0 {
        return;
    }
    let i = ((y as u32 * w + x as u32) * 3) as usize;
    for c in 0..3 {
        frame[i + c] =
            (color[c] as f32 * a + frame[i + c] as f32 * (1.0 - a)).round() as u8;
    }
}

/// Highlight ring + centre dot at (cx, cy).
pub fn draw_ring(
    frame: &mut [u8],
    w: u32,
    h: u32,
    cx: f32,
    cy: f32,
    radius: f32,
    color: [u8; 3],
    alpha: f32,
) {
    let r_out = radius.ceil() as i32 + 2;
    for y in (cy as i32 - r_out)..=(cy as i32 + r_out) {
        for x in (cx as i32 - r_out)..=(cx as i32 + r_out) {
            let d = ((x as f32 - cx).powi(2) + (y as f32 - cy).powi(2)).sqrt();
            let ring = (1.0 - (d - radius).abs() / 2.5).clamp(0.0, 1.0);
            let dot = if d <= 3.0 { 1.0 } else { 0.0 };
            let halo = if d < radius { 0.10 } else { 0.0 };
            let a = (ring.max(dot).max(halo)) * alpha;
            blend_px(frame, w, h, x, y, color, a);
        }
    }
}

pub fn run_tutorial(req: &TutorialRequest) -> Result<TutorialResult> {
    validate(req)?;
    let source_s = req
        .source
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| inp(format!("action {:?} needs source", req.action)))?;
    let source = Path::new(source_s);
    if !source.is_file() {
        return Err(inp(format!("source not found: {}", source.display())));
    }
    if req.output.trim().is_empty() {
        return Err(inp(format!("action {:?} needs output", req.action)));
    }
    let output = PathBuf::from(&req.output);
    check_input_output(source, &output)?;
    if let Some(parent) = output.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .map_err(|e| inp(format!("create output dir {}: {e}", parent.display())))?;
    }
    let color = frameio::parse_hex_color(if req.color.is_empty() { "F5A623" } else { &req.color })
        .ok_or_else(|| inp(format!("color {:?} is not RRGGBB hex", req.color)))?;
    let max_w = if req.max_width == 0 { 1280 } else { req.max_width };
    let max_h = if req.max_height == 0 { 720 } else { req.max_height };
    let mut clip = frameio::decode_clip(source, max_w, max_h)?;
    if clip.width == 0 || clip.frames.is_empty() {
        return Err(DriverError::Unsupported(format!(
            "no video frames in {}",
            source.display()
        )));
    }
    let (w, h, fps) = (clip.width, clip.height, clip.fps.max(1.0));
    let radius = if req.cursor_radius == 0 { 26 } else { req.cursor_radius } as f32;
    let click_ms = if req.click_ms == 0 { 600 } else { req.click_ms };
    let mut events = req.events.clone();
    events.sort_by_key(|e| e.at_ms);
    let draw_cursor = matches!(req.action.as_str(), "cursor" | "full");
    let draw_keys = matches!(req.action.as_str(), "keys" | "full");
    let draw_zoom = matches!(req.action.as_str(), "zoom" | "full");
    let draw_blur = matches!(req.action.as_str(), "blur" | "full");

    for (i, frame) in clip.frames.iter_mut().enumerate() {
        let t_ms = (i as f64 * 1000.0 / fps).round() as u64;
        // Zoom first (view transform), then blur/cursor in view
        // space: blur regions and cursor are mapped through the
        // same crop so annotations stay glued to content.
        let zoom = if draw_zoom { zoom_at(&req.zooms, t_ms) } else { None };
        if let Some((zx, zy, factor)) = zoom {
            *frame = crop_scale_rgb(frame, w, h, zx, zy, factor);
        }
        let map_pt = |nx: f64, ny: f64| -> (f32, f32) {
            match zoom {
                Some((zx, zy, factor)) => {
                    let vw = 1.0 / factor;
                    let vh = 1.0 / factor;
                    let x0 = (zx - vw / 2.0).clamp(0.0, 1.0 - vw);
                    let y0 = (zy - vh / 2.0).clamp(0.0, 1.0 - vh);
                    (
                        ((nx - x0) / vw * w as f64) as f32,
                        ((ny - y0) / vh * h as f64) as f32,
                    )
                }
                None => (nx as f32 * w as f32, ny as f32 * h as f32),
            }
        };
        if draw_blur {
            for b in &req.blurs {
                if t_ms < b.start_ms || t_ms > b.end_ms {
                    continue;
                }
                let (bcx, bcy) = blur_centre_at(b, t_ms);
                let (px, py) = map_pt(bcx, bcy);
                let scale = zoom.map(|(_, _, f)| f).unwrap_or(1.0);
                let bw = (b.w * w as f64 * scale) as i32;
                let bh = (b.h * h as f64 * scale) as i32;
                let r = if b.radius == 0 { 12 } else { b.radius };
                blur_rect_rgb(
                    frame, w, h,
                    px as i32 - bw / 2, py as i32 - bh / 2,
                    px as i32 + bw / 2, py as i32 + bh / 2,
                    r,
                );
            }
        }
        if draw_cursor {
            if let Some((nx, ny)) = cursor_at(&events, t_ms) {
                let (px, py) = map_pt(nx, ny);
                draw_ring(frame, w, h, px, py, radius, color, 0.95);
            }
            for e in events.iter().filter(|e| e.kind == "click") {
                if t_ms >= e.at_ms && t_ms <= e.at_ms + click_ms {
                    let f = (t_ms - e.at_ms) as f64 / click_ms as f64;
                    let (px, py) = map_pt(e.x, e.y);
                    let r = radius * (0.4 + 1.6 * f as f32);
                    draw_ring(frame, w, h, px, py, r, color, (1.0 - f) as f32 * 0.9);
                }
            }
        }
        if draw_keys {
            for e in events.iter().filter(|e| e.kind == "key") {
                let dur = if e.duration_ms == 0 { 1200 } else { e.duration_ms };
                if t_ms >= e.at_ms && t_ms <= e.at_ms + dur {
                    let size = (h as f32 / 16.0).clamp(20.0, 56.0);
                    // Label backdrop bar.
                    let bar_h = (size * 1.7) as i32;
                    let y0 = h as i32 - bar_h - 18;
                    for y in y0..(y0 + bar_h).min(h as i32) {
                        for x in 0..w as i32 {
                            blend_px(frame, w, h, x, y, [10, 10, 14], 0.72);
                        }
                    }
                    frameio::draw_text_rgb(
                        frame, w, h, &e.text,
                        w as f32 / 2.0, y0 as f32 + bar_h as f32 / 2.0,
                        size, [255, 255, 255],
                    );
                }
            }
        }
    }
    let frames = clip.frames.len() as u32;
    frameio::encode_clip(
        &clip.frames, w, h, fps, &output,
        if clip.has_audio { Some(source) } else { None },
    )?;
    let info = crate::render_util::probe_media(&output)?;
    let count = |kind: &str| events.iter().filter(|e| e.kind == kind).count() as u32;
    let mut notes = vec![
        "caller events only (cursor/keys never detected); native Rust raster over decoded frames".into(),
    ];
    if clip.source_width != w || clip.source_height != h {
        notes.push(format!(
            "working size {}x{} (source {}x{} downscaled to cap)",
            w, h, clip.source_width, clip.source_height
        ));
    }
    if draw_zoom && !req.zooms.is_empty() {
        notes.push("zoom is crop + bilinear rescale (deep zooms soften)".into());
    }
    Ok(TutorialResult {
        action: req.action.clone(),
        output: output.display().to_string(),
        width: info.width,
        height: info.height,
        source_width: clip.source_width,
        source_height: clip.source_height,
        duration_ms: info.duration_ms,
        frames,
        moves: count("move"),
        clicks: count("click"),
        keys: count("key"),
        zooms: req.zooms.len() as u32,
        blurs: req.blurs.len() as u32,
        verified: info.width == w
            && info.height == h
            && (info.duration_ms as i64 - clip.duration_ms as i64).abs() <= 600,
        notes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(at: u64, kind: &str, x: f64, y: f64) -> TutorialEvent {
        TutorialEvent { at_ms: at, kind: kind.into(), x, y, ..Default::default() }
    }

    #[test]
    fn cursor_lerp_and_hold() {
        let events = vec![ev(0, "move", 0.0, 0.0), ev(1000, "move", 1.0, 0.5)];
        assert_eq!(cursor_at(&events, 0), Some((0.0, 0.0)));
        let (x, y) = cursor_at(&events, 500).unwrap();
        assert!((x - 0.5).abs() < 0.01 && (y - 0.25).abs() < 0.01);
        assert_eq!(cursor_at(&events, 5000), Some((1.0, 0.5)));
        assert!(cursor_at(&[], 0).is_none());
    }

    #[test]
    fn zoom_ease_in_out() {
        let zooms = vec![ZoomRegion {
            start_ms: 1000, end_ms: 3000, x: 0.5, y: 0.5, zoom: 3.0, ease_ms: 500,
        }];
        assert!(zoom_at(&zooms, 500).is_none());
        let (_, _, mid) = zoom_at(&zooms, 2000).unwrap();
        assert!((mid - 3.0).abs() < 0.01);
        let (_, _, early) = zoom_at(&zooms, 1250).unwrap();
        assert!(early > 1.0 && early < 3.0);
    }

    #[test]
    fn blur_reduces_variance_and_crop_zooms() {
        // Checkerboard 64x64.
        let mut frame = vec![0u8; 64 * 64 * 3];
        for y in 0..64 {
            for x in 0..64 {
                let v = if (x / 4 + y / 4) % 2 == 0 { 255 } else { 0 };
                let i = ((y * 64 + x) * 3) as usize;
                frame[i] = v;
                frame[i + 1] = v;
                frame[i + 2] = v;
            }
        }
        let before: Vec<u8> = frame.iter().step_by(3).cloned().collect();
        blur_rect_rgb(&mut frame, 64, 64, 8, 8, 56, 56, 6);
        let centre = frame[((32 * 64 + 32) * 3) as usize];
        assert!((centre as i32 - 128).abs() < 40, "centre {centre}");
        assert_eq!(before[0], 255);
        // Zoom 2x on left-red/right-blue: centre column turns red.
        let mut halves = vec![0u8; 64 * 64 * 3];
        for y in 0..64 {
            for x in 0..64 {
                let i = ((y * 64 + x) * 3) as usize;
                if x < 32 { halves[i] = 255; } else { halves[i + 2] = 255; }
            }
        }
        let zoomed = crop_scale_rgb(&halves, 64, 64, 0.25, 0.5, 2.0);
        let c = ((32 * 64 + 32) * 3) as usize;
        assert!(zoomed[c] > 200 && zoomed[c + 2] < 60);
    }

    #[test]
    fn validate_named_refusals() {
        let mut r = TutorialRequest::default();
        r.action = "cursor".into();
        assert_eq!(validate(&r).unwrap_err().mcp_kind(), "unsupported");
        r.action = "bogus".into();
        assert_eq!(validate(&r).unwrap_err().mcp_kind(), "input");
    }
}
