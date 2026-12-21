//! Multi-round-18 Round BB: security camera review, native
//! Rust. Motion events are deterministic frame differencing
//! (changed-pixel fraction + bounding box) — no object/person
//! detection, no recognition, no weights. Privacy blur hides
//! caller boxes or the measured motion box.

use crate::frameio;
use crate::privacy::PrivacyBox;
use crate::raster::Canvas;
use crate::render_util::{inp, probe_media, Result};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MotionEvent {
    pub start_ms: u64,
    pub end_ms: u64,
    pub peak_score: f64,
    /// Normalised motion bounding box at the peak frame.
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SecurityCamRequest {
    /// events | timelapse | privacy | full
    pub action: String,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub output: String,
    #[serde(default)]
    pub title: String,
    /// Per-pixel gray difference threshold 1..=255 (0 = 25).
    #[serde(default)]
    pub pixel_threshold: u32,
    /// Changed-pixel fraction that counts as motion (0 = 0.002).
    #[serde(default)]
    pub motion_threshold: f64,
    /// Merge events separated by less than this (0 = 1000 ms).
    #[serde(default)]
    pub merge_gap_ms: u64,
    /// Drop events shorter than this (0 = 300 ms).
    #[serde(default)]
    pub min_event_ms: u64,
    /// Timelapse: keep 1 frame per N (0 = 10).
    #[serde(default)]
    pub timelapse_step: u32,
    /// Timelapse only motion frames.
    #[serde(default)]
    pub motion_only: bool,
    /// Caller privacy boxes (normalised); empty + privacy action
    /// blurs the measured motion box instead, labelled.
    #[serde(default)]
    pub boxes: Vec<PrivacyBox>,
    /// Pixelate block px at working size (0 = 16).
    #[serde(default)]
    pub block_px: u32,
    #[serde(default)]
    pub fa_digits: bool,
}

impl Default for SecurityCamRequest {
    fn default() -> Self {
        Self {
            action: "full".into(), source: None, output: String::new(),
            title: String::new(), pixel_threshold: 0, motion_threshold: 0.0,
            merge_gap_ms: 0, min_event_ms: 0, timelapse_step: 0,
            motion_only: false, boxes: Vec::new(), block_px: 0, fa_digits: false,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SecurityCamResult {
    pub action: String,
    pub output: String,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u64,
    pub frames: u32,
    pub source_frames: u32,
    pub events: Vec<MotionEvent>,
    pub motion_frames: u32,
    pub peak_score: f64,
    pub privacy_boxes: u32,
    pub verified: bool,
    pub notes: Vec<String>,
}

/// Changed-pixel fraction and normalised bbox between two gray
/// frames. Pure and unit-tested.
pub fn frame_diff(a: &[u8], b: &[u8], w: u32, h: u32, pixel_threshold: u8) -> (f64, Option<(f64, f64, f64, f64)>) {
    let n = a.len().min(b.len());
    if n == 0 || w == 0 || h == 0 {
        return (0.0, None);
    }
    let mut changed = 0usize;
    let (mut min_x, mut min_y) = (w, h);
    let (mut max_x, mut max_y) = (0u32, 0u32);
    for i in 0..n {
        if a[i].abs_diff(b[i]) > pixel_threshold {
            changed += 1;
            let x = (i as u32) % w;
            let y = (i as u32) / w;
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_x = max_x.max(x);
            max_y = max_y.max(y);
        }
    }
    if changed == 0 {
        return (0.0, None);
    }
    (
        changed as f64 / n as f64,
        Some((
            min_x as f64 / w as f64,
            min_y as f64 / h as f64,
            (max_x + 1 - min_x) as f64 / w as f64,
            (max_y + 1 - min_y) as f64 / h as f64,
        )),
    )
}

/// 3x3 box blur (edge-clamped). Prep-lane measurement: raw
/// frame diff false-triggers on sensor noise (static + noise20
/// = 7.6% pixels over threshold); blurred diff stays at 0
/// while real motion still registers.
pub fn blur_gray(gray: &[u8], w: u32, h: u32) -> Vec<u8> {
    let (w, h) = (w as usize, h as usize);
    if w == 0 || h == 0 || gray.len() < w * h {
        return gray.to_vec();
    }
    let mut out = vec![0u8; w * h];
    for y in 0..h {
        for x in 0..w {
            let mut sum = 0u32;
            for dy in -1i32..=1 {
                for dx in -1i32..=1 {
                    let xx = (x as i32 + dx).clamp(0, w as i32 - 1) as usize;
                    let yy = (y as i32 + dy).clamp(0, h as i32 - 1) as usize;
                    sum += gray[yy * w + xx] as u32;
                }
            }
            out[y * w + x] = (sum / 9) as u8;
        }
    }
    out
}

/// Group per-frame scores into events. Pure and unit-tested.
/// `scores[i]` is the diff of frame i vs i-1 (scores[0] = 0).
pub fn group_events(
    scores: &[f64],
    boxes: &[Option<(f64, f64, f64, f64)>],
    fps: f64,
    motion_threshold: f64,
    merge_gap_ms: u64,
    min_event_ms: u64,
) -> Vec<MotionEvent> {
    let frame_ms = if fps > 0.0 { 1000.0 / fps } else { 33.333 };
    let mut events: Vec<MotionEvent> = Vec::new();
    for (i, &score) in scores.iter().enumerate() {
        if score < motion_threshold {
            continue;
        }
        let start = (i as f64 * frame_ms) as u64;
        let end = ((i + 1) as f64 * frame_ms) as u64;
        if let Some(last) = events.last_mut() {
            if start.saturating_sub(last.end_ms) <= merge_gap_ms {
                last.end_ms = end;
                if score > last.peak_score {
                    last.peak_score = score;
                    if let Some(Some((x, y, w, h))) = boxes.get(i) {
                        last.x = *x;
                        last.y = *y;
                        last.w = *w;
                        last.h = *h;
                    }
                }
                continue;
            }
        }
        let (x, y, w, h) = boxes.get(i).copied().flatten().unwrap_or((0.0, 0.0, 1.0, 1.0));
        events.push(MotionEvent { start_ms: start, end_ms: end, peak_score: score, x, y, w, h });
    }
    events.retain(|e| e.end_ms.saturating_sub(e.start_ms) >= min_event_ms || e.peak_score >= motion_threshold * 4.0);
    events
}

fn pixelate_region(rgb: &mut [u8], w: u32, h: u32, bx: f64, by: f64, bw: f64, bh: f64, block: u32) {
    let x0 = (bx.clamp(0.0, 1.0) * w as f64) as u32;
    let y0 = (by.clamp(0.0, 1.0) * h as f64) as u32;
    let x1 = (((bx + bw).clamp(0.0, 1.0)) * w as f64) as u32;
    let y1 = (((by + bh).clamp(0.0, 1.0)) * h as f64) as u32;
    let block = block.max(2);
    let mut yy = y0;
    while yy < y1 {
        let mut xx = x0;
        while xx < x1 {
            let xe = (xx + block).min(x1);
            let ye = (yy + block).min(y1);
            let (mut r, mut g, mut b, mut n) = (0u64, 0u64, 0u64, 0u64);
            for y in yy..ye {
                for x in xx..xe {
                    let i = ((y * w + x) * 3) as usize;
                    if i + 2 < rgb.len() {
                        r += rgb[i] as u64;
                        g += rgb[i + 1] as u64;
                        b += rgb[i + 2] as u64;
                        n += 1;
                    }
                }
            }
            if n > 0 {
                let (r, g, b) = ((r / n) as u8, (g / n) as u8, (b / n) as u8);
                for y in yy..ye {
                    for x in xx..xe {
                        let i = ((y * w + x) * 3) as usize;
                        if i + 2 < rgb.len() {
                            rgb[i] = r;
                            rgb[i + 1] = g;
                            rgb[i + 2] = b;
                        }
                    }
                }
            }
            xx = xe;
        }
        yy = (yy + block).min(y1.max(yy + 1));
        if yy >= y1 {
            break;
        }
    }
}

fn box_at(b: &PrivacyBox, ms: u64) -> Option<(f64, f64, f64, f64)> {
    if ms < b.start_ms || (b.end_ms > 0 && ms > b.end_ms) {
        return None;
    }
    if b.keyframes.is_empty() {
        if b.w > 0.0 && b.h > 0.0 {
            return Some((b.x, b.y, b.w, b.h));
        }
        return None;
    }
    let mut keys = b.keyframes.clone();
    keys.sort_by_key(|k| k.at_ms);
    if ms <= keys[0].at_ms {
        let k = &keys[0];
        return Some((k.x, k.y, k.w, k.h));
    }
    for pair in keys.windows(2) {
        let (a, c) = (&pair[0], &pair[1]);
        if ms >= a.at_ms && ms <= c.at_ms {
            let t = (ms - a.at_ms) as f64 / (c.at_ms - a.at_ms).max(1) as f64;
            return Some((
                a.x + (c.x - a.x) * t,
                a.y + (c.y - a.y) * t,
                a.w + (c.w - a.w) * t,
                a.h + (c.h - a.h) * t,
            ));
        }
    }
    let k = keys.last().unwrap();
    Some((k.x, k.y, k.w, k.h))
}

pub fn run_security_cam(req: &SecurityCamRequest) -> Result<SecurityCamResult> {
    let action = req.action.as_str();
    if !matches!(action, "events" | "timelapse" | "privacy" | "full") {
        return Err(inp(format!(
            "unknown security-cam action {action:?} (events|timelapse|privacy|full)"
        )));
    }
    if req.output.trim().is_empty() {
        return Err(inp("security-cam needs output"));
    }
    let source = req.source.as_deref().filter(|s| !s.trim().is_empty())
        .ok_or_else(|| inp("security-cam needs source (caller camera clip)"))?;
    let source = PathBuf::from(source);
    if !source.exists() {
        return Err(inp(format!("source {} not found", source.display())));
    }
    if req.boxes.len() > 32 {
        return Err(inp("security-cam caps: boxes 32"));
    }
    let pixel_threshold = if req.pixel_threshold == 0 { 25 } else { req.pixel_threshold };
    if pixel_threshold > 255 {
        return Err(inp("pixel_threshold outside 1..=255"));
    }
    let motion_threshold = if req.motion_threshold == 0.0 { 0.002 } else { req.motion_threshold };
    if !(0.0..1.0).contains(&motion_threshold) {
        return Err(inp("motion_threshold outside 0..1"));
    }
    let merge_gap_ms = if req.merge_gap_ms == 0 { 1000 } else { req.merge_gap_ms };
    let min_event_ms = if req.min_event_ms == 0 { 300 } else { req.min_event_ms };
    let step = if req.timelapse_step == 0 { 10 } else { req.timelapse_step }.max(1);
    let block = if req.block_px == 0 { 16 } else { req.block_px };

    let clip = frameio::decode_clip(&source, 960, 540)?;
    let (w, h, fps) = (clip.width, clip.height, clip.fps);
    let source_frames = clip.frames.len() as u32;

    // Deterministic frame differencing.
    let mut scores: Vec<f64> = vec![0.0; clip.frames.len()];
    let mut boxes: Vec<Option<(f64, f64, f64, f64)>> = vec![None; clip.frames.len()];
    let mut prev_gray = blur_gray(&clip.gray(0), w, h);
    let mut global_frames = 0u32;
    for i in 1..clip.frames.len() {
        let gray = blur_gray(&clip.gray(i), w, h);
        let (score, bbox) = frame_diff(&prev_gray, &gray, w, h, pixel_threshold as u8);
        // >65% changing at once = global illumination/camera
        // change (prep-lane flicker/pan), not localised motion.
        if score > 0.65 {
            global_frames += 1;
        } else {
            scores[i] = score;
            boxes[i] = bbox;
        }
        prev_gray = gray;
    }
    let events = group_events(&scores, &boxes, fps, motion_threshold, merge_gap_ms, min_event_ms);
    let motion_frames = scores.iter().filter(|&&s| s >= motion_threshold).count() as u32;
    let peak_score = scores.iter().copied().fold(0.0, f64::max);
    if action == "privacy" && req.boxes.is_empty() && events.is_empty() {
        return Err(crate::driver_common::DriverError::NotMeasured(
            "security-cam privacy: no caller boxes and no motion measured to blur; refusing to guess a region".into(),
        ));
    }

    // Choose output frames.
    let frame_ms = 1000.0 / fps.max(1.0);
    let indices: Vec<usize> = match action {
        "timelapse" => {
            let mut idx: Vec<usize> = (0..clip.frames.len())
                .filter(|i| {
                    i % step as usize == 0
                        && (!req.motion_only || scores[*i] >= motion_threshold || *i == 0)
                })
                .collect();
            if idx.is_empty() {
                idx.push(0);
            }
            idx
        }
        "events" | "full" => {
            // Motion segments with 0.5 s handles; no events = whole
            // clip annotated (labelled), never an empty file.
            if events.is_empty() {
                (0..clip.frames.len()).collect()
            } else {
                let handle = (500.0 / frame_ms) as usize;
                let mut keep = vec![false; clip.frames.len()];
                for e in &events {
                    let a = ((e.start_ms as f64 / frame_ms) as usize).saturating_sub(handle);
                    let b = (((e.end_ms as f64 / frame_ms) as usize) + handle).min(clip.frames.len());
                    for k in keep.iter_mut().take(b).skip(a) {
                        *k = true;
                    }
                }
                (0..clip.frames.len()).filter(|i| keep[*i]).collect()
            }
        }
        _ => (0..clip.frames.len()).collect(),
    };

    let title = if req.title.trim().is_empty() { "CAM 01".to_string() } else { req.title.clone() };
    let mut out_frames: Vec<Vec<u8>> = Vec::with_capacity(indices.len());
    for &i in &indices {
        let ms = (i as f64 * frame_ms) as u64;
        let mut rgb = clip.frames[i].clone();
        if matches!(action, "privacy" | "full") {
            if req.boxes.is_empty() {
                if let Some(Some((x, y, bw, bh))) = boxes.get(i) {
                    if scores[i] >= motion_threshold {
                        pixelate_region(&mut rgb, w, h, *x, *y, *bw, *bh, block);
                    }
                }
            } else {
                for b in &req.boxes {
                    if let Some((x, y, bw, bh)) = box_at(b, ms) {
                        pixelate_region(&mut rgb, w, h, x, y, bw, bh, block);
                    }
                }
            }
        }
        let mut cv = Canvas::from_rgb(w, h, &rgb);
        let (fw, fh) = (w as f32, h as f32);
        // Timestamp + camera label.
        let s = ms / 1000;
        let stamp = format!("{}  {:02}:{:02}:{:02}", title, s / 3600, (s % 3600) / 60, s % 60);
        let stamp = if req.fa_digits { crate::dataviz::fa_digits(&stamp) } else { stamp };
        cv.rect(0.0, 0.0, fw, fh * 0.09, [0, 0, 0], 0.55);
        cv.text(&stamp, fw * 0.30, fh * 0.045, (fh * 0.045).clamp(14.0, 40.0), [255, 255, 255]);
        let in_event = events.iter().any(|e| ms >= e.start_ms && ms <= e.end_ms);
        if in_event {
            cv.disc(fw * 0.95, fh * 0.045, fh * 0.022, [255, 60, 60], 1.0);
            cv.text("MOTION", fw * 0.86, fh * 0.045, (fh * 0.04).clamp(12.0, 36.0), [255, 120, 120]);
        }
        if matches!(action, "events" | "full") && scores[i] >= motion_threshold {
            if let Some(Some((x, y, bw, bh))) = boxes.get(i) {
                let (x0, y0) = (*x as f32 * fw, *y as f32 * fh);
                let (x1, y1) = ((*x + *bw) as f32 * fw, (*y + *bh) as f32 * fh);
                let c = [80, 255, 140];
                cv.line(x0, y0, x1, y0, 3.0, c, 1.0);
                cv.line(x1, y0, x1, y1, 3.0, c, 1.0);
                cv.line(x1, y1, x0, y1, 3.0, c, 1.0);
                cv.line(x0, y1, x0, y0, 3.0, c, 1.0);
            }
        }
        out_frames.push(cv.to_rgb());
    }

    let output = PathBuf::from(&req.output);
    if let Some(parent) = output.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .map_err(|e| inp(format!("create output dir {}: {e}", parent.display())))?;
    }
    let audio_src = if clip.has_audio && action == "privacy" { Some(source.as_path()) } else { None };
    frameio::encode_clip(&out_frames, w, h, fps, &output, audio_src)?;
    let info = probe_media(&output)?;
    let expected_ms = (out_frames.len() as f64 * frame_ms) as u64;
    Ok(SecurityCamResult {
        action: action.into(),
        output: output.display().to_string(),
        width: info.width,
        height: info.height,
        duration_ms: info.duration_ms,
        frames: out_frames.len() as u32,
        source_frames,
        events,
        motion_frames,
        peak_score,
        privacy_boxes: req.boxes.len() as u32,
        verified: info.width == w && info.height == h
            && (info.duration_ms as i64 - expected_ms as i64).abs() <= 900,
        notes: vec![
            "motion = deterministic frame differencing (3x3-blurred gray; global-change frames excluded); no person/object detection or recognition".into(),
            format!("{global_frames} global-change frame(s) excluded from motion"),
            "privacy blurs caller boxes, or the measured motion box when no boxes are given".into(),
            "events/full output keeps motion segments with 0.5s handles; audio only on privacy".into(),
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diff_events_and_refusals() {
        let (w, h) = (10u32, 10u32);
        let a = vec![0u8; 100];
        let mut b = a.clone();
        for y in 2..5 {
            for x in 3..6 {
                b[(y * w + x) as usize] = 200;
            }
        }
        let (score, bbox) = frame_diff(&a, &b, w, h, 25);
        assert!((score - 0.09).abs() < 1e-9);
        let (x, y, bw, bh) = bbox.unwrap();
        assert!((x - 0.3).abs() < 1e-9 && (y - 0.2).abs() < 1e-9);
        assert!((bw - 0.3).abs() < 1e-9 && (bh - 0.3).abs() < 1e-9);
        assert_eq!(frame_diff(&a, &a, w, h, 25).0, 0.0);

        // Scores at 10 fps: motion frames 10..20 and 25..30 merge
        // with 1000 ms gap; lone frame 80 dropped by min_event.
        let mut scores = vec![0.0; 100];
        let boxes = vec![Some((0.1, 0.1, 0.2, 0.2)); 100];
        for s in scores.iter_mut().take(20).skip(10) { *s = 0.01; }
        for s in scores.iter_mut().take(30).skip(25) { *s = 0.02; }
        scores[80] = 0.003;
        let events = group_events(&scores, &boxes, 10.0, 0.002, 1000, 300);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].start_ms, 1000);
        assert_eq!(events[0].end_ms, 3000);
        assert!((events[0].peak_score - 0.02).abs() < 1e-9);

        for req in [
            SecurityCamRequest { action: "events".into(), output: "o.mp4".into(), ..Default::default() },
            SecurityCamRequest { action: "bogus".into(), output: "o.mp4".into(), source: Some("x.mp4".into()), ..Default::default() },
        ] {
            assert!(run_security_cam(&req).is_err());
        }
    }
}
