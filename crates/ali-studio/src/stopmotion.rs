//! Multi-round-12 Round AH: stop-motion studio, native Rust.
//! Capture-sequence import (caller frames list or a directory
//! scanned for images, natural sort), onion-skin ghosts,
//! per-frame holds, camera pan/zoom keyframes. Frames are
//! caller media only; nothing is captured or detected here
//! (use the record tab to capture stills first).

use crate::driver_common::check_input_output;
use crate::frameio;
use crate::raster::{check_canvas, encode_rgba, smoothstep, Canvas};
use crate::render_util::{inp, probe_media, Result};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CameraKey {
    pub at_ms: u64,
    /// Zoom 1..4 (0 = 1).
    #[serde(default)]
    pub zoom: f64,
    /// Centre 0..1 (0.5 default when both 0).
    #[serde(default)]
    pub x: f64,
    #[serde(default)]
    pub y: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StopMotionRequest {
    /// import | onion | hold | camera | full
    pub action: String,
    /// Caller frame image paths, in order.
    #[serde(default)]
    pub frames: Vec<String>,
    /// Or a directory scanned for images (natural sort).
    #[serde(default)]
    pub source_dir: Option<String>,
    #[serde(default)]
    pub output: String,
    /// Optional caller audio carried/looped to duration.
    #[serde(default)]
    pub audio_path: Option<String>,
    /// Playback fps (0 = 12, classic stop-motion).
    #[serde(default)]
    pub fps: u32,
    /// Hold each capture for N output frames (0 = 1; 2 = shoot on twos).
    #[serde(default)]
    pub hold: u32,
    /// Per-capture holds overriding `hold` (same length as frames).
    #[serde(default)]
    pub holds: Vec<u32>,
    /// Onion ghosts each side (0 = action default: onion/full 1, else 0).
    #[serde(default)]
    pub onion: u32,
    #[serde(default)]
    pub onion_off: bool,
    /// Onion ghost opacity 0..0.8 (0 = 0.35).
    #[serde(default)]
    pub onion_opacity: f64,
    /// Tint ghosts: prev red / next green (animator convention).
    #[serde(default)]
    pub onion_tint: bool,
    #[serde(default)]
    pub camera: Vec<CameraKey>,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
}

impl Default for StopMotionRequest {
    fn default() -> Self {
        Self {
            action: "full".into(), frames: Vec::new(), source_dir: None,
            output: String::new(), audio_path: None, fps: 0, hold: 0,
            holds: Vec::new(), onion: 0, onion_off: false,
            onion_opacity: 0.0, onion_tint: false, camera: Vec::new(),
            width: 0, height: 0,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StopMotionResult {
    pub action: String,
    pub output: String,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u64,
    pub captures: u32,
    pub output_frames: u32,
    pub fps: u32,
    pub verified: bool,
    pub notes: Vec<String>,
}

/// Natural sort key: digit runs compare numerically so
/// frame2 < frame10. Pure.
pub fn natural_key(name: &str) -> Vec<(u8, u64, String)> {
    let mut out = Vec::new();
    let mut chars = name.chars().peekable();
    while let Some(c) = chars.next() {
        if c.is_ascii_digit() {
            let mut n = c.to_digit(10).unwrap() as u64;
            while let Some(d) = chars.peek().and_then(|c| c.to_digit(10)) {
                n = n.saturating_mul(10).saturating_add(d as u64);
                chars.next();
            }
            out.push((1, n, String::new()));
        } else {
            let mut s = c.to_lowercase().collect::<String>();
            while let Some(&c2) = chars.peek() {
                if c2.is_ascii_digit() { break; }
                s.extend(c2.to_lowercase());
                chars.next();
            }
            out.push((0, 0, s));
        }
    }
    out
}

pub fn is_image_name(name: &str) -> bool {
    let lower = name.to_lowercase();
    [".png", ".jpg", ".jpeg", ".webp", ".bmp", ".tif", ".tiff"]
        .iter().any(|e| lower.ends_with(e))
}

/// Resolve the capture list: explicit frames, else scan dir.
pub fn resolve_frames(req: &StopMotionRequest) -> Result<Vec<PathBuf>> {
    if !req.frames.is_empty() {
        let mut out = Vec::new();
        for f in &req.frames {
            let p = PathBuf::from(f);
            if !p.is_file() {
                return Err(inp(format!("capture frame not found: {f}")));
            }
            out.push(p);
        }
        return Ok(out);
    }
    let dir = req.source_dir.as_deref().filter(|s| !s.trim().is_empty())
        .ok_or_else(|| inp("stopmotion needs frames[] or source_dir (caller capture sequence)"))?;
    let d = PathBuf::from(dir);
    if !d.is_dir() {
        return Err(inp(format!("source_dir not a directory: {dir}")));
    }
    let mut names: Vec<PathBuf> = std::fs::read_dir(&d)
        .map_err(|e| inp(format!("read source_dir {dir}: {e}")))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_file() && p.file_name()
            .map(|n| is_image_name(&n.to_string_lossy())).unwrap_or(false))
        .collect();
    names.sort_by_key(|p| natural_key(&p.file_name().unwrap_or_default().to_string_lossy()));
    if names.is_empty() {
        return Err(inp(format!("no images (png/jpg/webp/bmp/tif) in source_dir {dir}")));
    }
    Ok(names)
}

/// Camera (zoom, cx, cy) at ms, smoothstep between keys. Pure.
pub fn camera_at(keys: &[CameraKey], ms: u64) -> (f64, f64, f64) {
    if keys.is_empty() {
        return (1.0, 0.5, 0.5);
    }
    let norm = |k: &CameraKey| {
        let z = if k.zoom == 0.0 { 1.0 } else { k.zoom.clamp(1.0, 4.0) };
        let (x, y) = if k.x == 0.0 && k.y == 0.0 { (0.5, 0.5) }
            else { (k.x.clamp(0.0, 1.0), k.y.clamp(0.0, 1.0)) };
        (z, x, y)
    };
    let mut sorted: Vec<&CameraKey> = keys.iter().collect();
    sorted.sort_by_key(|k| k.at_ms);
    if ms <= sorted[0].at_ms {
        return norm(sorted[0]);
    }
    for pair in sorted.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        if ms >= a.at_ms && ms <= b.at_ms {
            let t = smoothstep((ms - a.at_ms) as f64 / (b.at_ms - a.at_ms).max(1) as f64);
            let (za, xa, ya) = norm(a);
            let (zb, xb, yb) = norm(b);
            return (za + (zb - za) * t, xa + (xb - xa) * t, ya + (yb - ya) * t);
        }
    }
    norm(sorted[sorted.len() - 1])
}

/// Output-frame index -> capture index from holds. Pure.
pub fn capture_at(holds: &[u32], out_frame: u32) -> usize {
    let mut acc = 0u32;
    for (i, h) in holds.iter().enumerate() {
        acc += (*h).max(1);
        if out_frame < acc {
            return i;
        }
    }
    holds.len().saturating_sub(1)
}

pub fn run_stopmotion(req: &StopMotionRequest) -> Result<StopMotionResult> {
    let action = req.action.trim().to_lowercase();
    if !matches!(action.as_str(), "import" | "onion" | "hold" | "camera" | "full") {
        return Err(inp(format!(
            "unknown stopmotion action {action:?} (import|onion|hold|camera|full)")));
    }
    if req.output.trim().is_empty() {
        return Err(inp("stopmotion needs output"));
    }
    if action == "camera" && req.camera.is_empty() {
        return Err(inp("camera action needs camera[] keyframes (caller camera move)"));
    }
    let captures = resolve_frames(req)?;
    if captures.len() > 2000 {
        return Err(inp("stopmotion caps at 2000 captures"));
    }
    if !req.holds.is_empty() && req.holds.len() != captures.len() {
        return Err(inp(format!(
            "holds[] length {} != captures {}", req.holds.len(), captures.len())));
    }
    let output = PathBuf::from(&req.output);
    check_input_output(&captures[0], &output)?;
    let fps = if req.fps == 0 { 12 } else { req.fps.clamp(1, 60) };
    let hold = if req.hold == 0 {
        if action == "hold" { 2 } else { 1 }
    } else { req.hold.clamp(1, 48) };
    let holds: Vec<u32> = if req.holds.is_empty() {
        vec![hold; captures.len()]
    } else {
        req.holds.iter().map(|h| (*h).clamp(1, 48)).collect()
    };
    let out_frames: u32 = holds.iter().sum();
    if out_frames > 7200 {
        return Err(inp("stopmotion output caps at 7200 frames; lower holds/fps"));
    }
    let duration_ms = out_frames as u64 * 1000 / fps as u64;
    // Canvas: caller or first capture working size.
    let first = frameio::probe(&captures[0])?;
    let (dw, dh) = frameio::working_size(first.width.max(2), first.height.max(2), 1920, 1080);
    let (w, h, _, _) = check_canvas(
        if req.width == 0 { dw } else { req.width },
        if req.height == 0 { dh } else { req.height },
        duration_ms.max(500), fps)?;
    // Decode captures at canvas size (cover-crop via blit later:
    // decode exact canvas, aspect handled by scale in ffmpeg;
    // to avoid stretch decode at cover size).
    let mut imgs: Vec<Vec<u8>> = Vec::with_capacity(captures.len());
    for p in &captures {
        imgs.push(frameio::decode_rgba_image(p, w, h)?);
    }
    let onion = if req.onion_off {
        0
    } else if req.onion > 0 {
        req.onion.min(4)
    } else if matches!(action.as_str(), "onion" | "full") {
        1
    } else {
        0
    };
    let onion_alpha = (if req.onion_opacity == 0.0 { 0.35 }
        else { req.onion_opacity.clamp(0.05, 0.8) }) as f32;
    let tint = req.onion_tint;
    let camera = req.camera.clone();
    let audio = req.audio_path.clone()
        .filter(|s| !s.trim().is_empty()).map(PathBuf::from);
    if let Some(a) = &audio {
        if !a.is_file() {
            return Err(inp(format!("audio_path not found: {}", a.display())));
        }
    }
    encode_rgba(&output, w, h, fps, out_frames, false, "",
        audio.as_deref(), |frame| {
        let ci = capture_at(&holds, frame);
        let ms = frame as u64 * 1000 / fps as u64;
        let (zoom, cx, cy) = camera_at(&camera, ms);
        let pan = |c: f64| -> f64 {
            if zoom <= 1.001 { 0.0 } else {
                (2.0 * ((c - 0.5 / zoom) / (1.0 - 1.0 / zoom) - 0.5)).clamp(-1.0, 1.0)
            }
        };
        let mut cv = Canvas::new(w, h, [0, 0, 0, 255]);
        cv.blit_rgba(&imgs[ci], w, h, 0.0, 0.0, w as f32, h as f32,
            "cover", zoom, pan(cx), pan(cy), 1.0);
        // Onion ghosts over the current frame (preview-style:
        // ghosts visible where the subject moved).
        for d in 1..=onion as i32 {
            for (idx, is_prev) in [(ci as i32 - d, true), (ci as i32 + d, false)] {
                if idx < 0 || idx as usize >= imgs.len() {
                    continue;
                }
                let mut ghost = imgs[idx as usize].clone();
                if tint {
                    for px in ghost.chunks_exact_mut(4) {
                        if is_prev {
                            px[1] = (px[1] as f32 * 0.35) as u8;
                            px[2] = (px[2] as f32 * 0.35) as u8;
                        } else {
                            px[0] = (px[0] as f32 * 0.35) as u8;
                            px[2] = (px[2] as f32 * 0.35) as u8;
                        }
                    }
                }
                let a = onion_alpha / d as f32;
                cv.blit_rgba(&ghost, w, h, 0.0, 0.0, w as f32, h as f32,
                    "cover", zoom, pan(cx), pan(cy), a);
            }
        }
        cv.px
    })?;
    let info = probe_media(&output)?;
    Ok(StopMotionResult {
        action: action.clone(),
        output: output.display().to_string(),
        width: info.width,
        height: info.height,
        duration_ms: info.duration_ms,
        captures: captures.len() as u32,
        output_frames: out_frames,
        fps,
        verified: info.width == w && info.height == h
            && (info.duration_ms as i64 - duration_ms as i64).abs() <= 700,
        notes: vec![
            format!("{} captures, hold {} ({} output frames @ {} fps)",
                captures.len(), hold, out_frames, fps),
            if onion > 0 {
                format!("onion ghosts ±{onion} at opacity {onion_alpha:.2}{}",
                    if tint { ", prev red / next green" } else { "" })
            } else { "no onion ghosts".into() },
            if camera.is_empty() {
                "static camera".into()
            } else {
                format!("camera move over {} keyframes (smoothstep pan/zoom)", camera.len())
            },
            "caller capture sequence only; capture stills with the record tab".into(),
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn natural_sort_and_holds_and_camera() {
        let mut names = vec!["frame10.png", "frame2.png", "frame1.png", "notes.txt"];
        names.sort_by_key(|n| natural_key(n));
        assert_eq!(names[0], "frame1.png");
        assert_eq!(names[1], "frame2.png");
        assert_eq!(names[2], "frame10.png");
        assert!(is_image_name("A.JPG") && !is_image_name("a.txt"));
        let holds = vec![2, 1, 3];
        assert_eq!(capture_at(&holds, 0), 0);
        assert_eq!(capture_at(&holds, 1), 0);
        assert_eq!(capture_at(&holds, 2), 1);
        assert_eq!(capture_at(&holds, 5), 2);
        assert_eq!(capture_at(&holds, 99), 2);
        let keys = vec![
            CameraKey { at_ms: 0, zoom: 1.0, x: 0.5, y: 0.5 },
            CameraKey { at_ms: 2000, zoom: 2.0, x: 0.8, y: 0.4 },
        ];
        assert_eq!(camera_at(&keys, 0).0, 1.0);
        let (z, x, _) = camera_at(&keys, 2000);
        assert!((z - 2.0).abs() < 1e-9 && (x - 0.8).abs() < 1e-9);
        let mid = camera_at(&keys, 1000);
        assert!(mid.0 > 1.4 && mid.0 < 1.6);
        let bad = StopMotionRequest { action: "full".into(), output: "o.mp4".into(), ..Default::default() };
        assert!(run_stopmotion(&bad).is_err());
    }
}
