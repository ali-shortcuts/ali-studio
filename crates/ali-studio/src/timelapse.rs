//! Multi-round-12 Round AI: timelapse deflicker, day-night
//! exposure ramp, astro stacking — native Rust, caller frames
//! or clip only, no weights. Deflicker smooths measured mean
//! luminance with a moving-average gain (classic, labelled);
//! astro stacking averages caller frames (optional caller
//! shifts, or brightest-centroid alignment) or lighten-blends
//! for star trails.

use crate::driver_common::check_input_output;
use crate::frameio;
use crate::raster::{check_canvas, encode_rgba, smoothstep};
use crate::render_util::{inp, probe_media, Result};
use crate::stopmotion::{is_image_name, natural_key};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TimelapseRequest {
    /// deflicker | day-night | astro | trails | full
    pub action: String,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub frames: Vec<String>,
    #[serde(default)]
    pub source_dir: Option<String>,
    #[serde(default)]
    pub output: String,
    #[serde(default)]
    pub audio_path: Option<String>,
    #[serde(default)]
    pub fps: u32,
    /// Deflicker smoothing window frames (0 = 15, odd).
    #[serde(default)]
    pub window: u32,
    /// Deflicker strength 0..1 (0 = 0.85).
    #[serde(default)]
    pub strength: f64,
    /// Day-night: start/end exposure gain (0 = 1.0 -> 0.45).
    #[serde(default)]
    pub start_gain: f64,
    #[serde(default)]
    pub end_gain: f64,
    /// Warmth shift -1..1 applied across the ramp (0 = +0.35
    /// warm sunset for day-night, -0.35 for full reverse via
    /// negative gains order).
    #[serde(default)]
    pub warmth: f64,
    /// Astro per-frame caller shifts [dx,dy] px at canvas size.
    #[serde(default)]
    pub shifts: Vec<[i32; 2]>,
    /// Astro auto-align by brightest-region centroid.
    #[serde(default)]
    pub align: bool,
    /// Astro output hold seconds for MP4 (0 = 3); PNG = still.
    #[serde(default)]
    pub hold_s: f64,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
}

impl Default for TimelapseRequest {
    fn default() -> Self {
        Self {
            action: "full".into(), source: None, frames: Vec::new(),
            source_dir: None, output: String::new(), audio_path: None,
            fps: 0, window: 0, strength: 0.0, start_gain: 0.0,
            end_gain: 0.0, warmth: 0.0, shifts: Vec::new(),
            align: false, hold_s: 0.0, width: 0, height: 0,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TimelapseResult {
    pub action: String,
    pub output: String,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u64,
    pub frames: u32,
    pub luma_std_before: f64,
    pub luma_std_after: f64,
    pub verified: bool,
    pub notes: Vec<String>,
}

/// Mean luma 0..255 of an RGBA frame. Pure.
pub fn mean_luma(px: &[u8]) -> f64 {
    if px.is_empty() { return 0.0; }
    let mut sum = 0f64;
    let mut n = 0u64;
    for p in px.chunks_exact(4) {
        sum += 0.299 * p[0] as f64 + 0.587 * p[1] as f64 + 0.114 * p[2] as f64;
        n += 1;
    }
    if n == 0 { 0.0 } else { sum / n as f64 }
}

pub fn std_dev(values: &[f64]) -> f64 {
    if values.len() < 2 { return 0.0; }
    let mean = values.iter().sum::<f64>() / values.len() as f64;
    (values.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / values.len() as f64).sqrt()
}

/// Deflicker gains: moving-average target luma / frame luma,
/// blended by strength, clamped. Pure.
pub fn deflicker_gains(lumas: &[f64], window: usize, strength: f64) -> Vec<f64> {
    let n = lumas.len();
    let half = (window.max(1) / 2) as i32;
    (0..n).map(|i| {
        let lo = (i as i32 - half).max(0) as usize;
        let hi = ((i as i32 + half + 1) as usize).min(n);
        let target = lumas[lo..hi].iter().sum::<f64>() / (hi - lo) as f64;
        let raw = if lumas[i] > 1.0 { target / lumas[i] } else { 1.0 };
        (1.0 + (raw.clamp(0.5, 2.0) - 1.0) * strength.clamp(0.0, 1.0)).clamp(0.4, 2.5)
    }).collect()
}

/// Brightest-region centroid (pixels above 85% of max luma),
/// normalised. None when frame is flat/black. Pure.
pub fn bright_centroid(px: &[u8], w: u32, h: u32) -> Option<(f64, f64)> {
    let mut max = 0f64;
    for p in px.chunks_exact(4) {
        max = max.max(0.299 * p[0] as f64 + 0.587 * p[1] as f64 + 0.114 * p[2] as f64);
    }
    if max < 20.0 { return None; }
    let thresh = max * 0.85;
    let (mut sx, mut sy, mut n) = (0f64, 0f64, 0u64);
    for y in 0..h {
        for x in 0..w {
            let i = ((y * w + x) * 4) as usize;
            let l = 0.299 * px[i] as f64 + 0.587 * px[i + 1] as f64 + 0.114 * px[i + 2] as f64;
            if l >= thresh {
                sx += x as f64; sy += y as f64; n += 1;
            }
        }
    }
    if n == 0 { None } else {
        Some((sx / n as f64 / w.max(1) as f64, sy / n as f64 / h.max(1) as f64))
    }
}

fn resolve_frame_paths(req: &TimelapseRequest) -> Result<Vec<PathBuf>> {
    if !req.frames.is_empty() {
        let mut out = Vec::new();
        for f in &req.frames {
            let p = PathBuf::from(f);
            if !p.is_file() {
                return Err(inp(format!("frame not found: {f}")));
            }
            out.push(p);
        }
        return Ok(out);
    }
    if let Some(dir) = req.source_dir.as_deref().filter(|s| !s.trim().is_empty()) {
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
            return Err(inp(format!("no images in source_dir {dir}")));
        }
        return Ok(names);
    }
    Err(inp("timelapse needs source clip, frames[] or source_dir (caller media)"))
}

fn apply_gain_warmth(px: &mut [u8], gain: f64, warmth: f64) {
    let (rg, bg) = (1.0 + warmth * 0.18, 1.0 - warmth * 0.18);
    for p in px.chunks_exact_mut(4) {
        p[0] = (p[0] as f64 * gain * rg).clamp(0.0, 255.0) as u8;
        p[1] = (p[1] as f64 * gain).clamp(0.0, 255.0) as u8;
        p[2] = (p[2] as f64 * gain * bg).clamp(0.0, 255.0) as u8;
    }
}

pub fn run_timelapse(req: &TimelapseRequest) -> Result<TimelapseResult> {
    let action = req.action.trim().to_lowercase();
    if !matches!(action.as_str(), "deflicker" | "day-night" | "astro" | "trails" | "full") {
        return Err(inp(format!(
            "unknown timelapse action {action:?} (deflicker|day-night|astro|trails|full)")));
    }
    if req.output.trim().is_empty() {
        return Err(inp("timelapse needs output"));
    }
    let output = PathBuf::from(&req.output);
    let fps = if req.fps == 0 { 24 } else { req.fps.clamp(1, 60) };
    // Load frames RGBA at canvas size.
    let (mut imgs, src_audio): (Vec<Vec<u8>>, Option<PathBuf>) =
        if let Some(src) = req.source.as_deref().filter(|s| !s.trim().is_empty()) {
            let sp = PathBuf::from(src);
            if !sp.is_file() {
                return Err(inp(format!("source not found: {src}")));
            }
            check_input_output(&sp, &output)?;
            let clip = frameio::decode_clip(&sp,
                if req.width == 0 { 1280 } else { req.width },
                if req.height == 0 { 720 } else { req.height })?;
            let rgba = clip.frames.iter().map(|f| {
                let mut out = Vec::with_capacity(clip.width as usize * clip.height as usize * 4);
                for p in f.chunks_exact(3) {
                    out.extend_from_slice(&[p[0], p[1], p[2], 255]);
                }
                out
            }).collect();
            // Stash dims via first frame length below.
            let _ = (clip.width, clip.height);
            (rgba, Some(sp))
        } else {
            let paths = resolve_frame_paths(req)?;
            if paths.len() > 2000 {
                return Err(inp("timelapse caps at 2000 frames"));
            }
            check_input_output(&paths[0], &output)?;
            (Vec::new(), None)
        };
    // Canvas + image decode path.
    let (w, h) = if imgs.is_empty() {
        let paths = resolve_frame_paths(req)?;
        let first = frameio::probe(&paths[0])?;
        let (dw, dh) = frameio::working_size(first.width.max(2), first.height.max(2), 1920, 1080);
        let (w, h, _, _) = check_canvas(
            if req.width == 0 { dw } else { req.width },
            if req.height == 0 { dh } else { req.height }, 4000, fps)?;
        for p in &paths {
            imgs.push(frameio::decode_rgba_image(p, w, h)?);
        }
        (w, h)
    } else {
        // Infer dims from byte length + requested/default aspect:
        // decode_clip used working size; recover via probe.
        let sp = src_audio.clone().unwrap();
        let probe = frameio::probe(&sp)?;
        frameio::working_size(probe.width, probe.height,
            if req.width == 0 { 1280 } else { req.width },
            if req.height == 0 { 720 } else { req.height })
    };
    if imgs.len() < 2 && matches!(action.as_str(), "astro" | "trails") {
        return Err(inp("astro/trails needs at least 2 caller frames to stack"));
    }
    if !req.shifts.is_empty() && req.shifts.len() != imgs.len() {
        return Err(inp(format!(
            "shifts[] length {} != frames {}", req.shifts.len(), imgs.len())));
    }
    let lumas_before: Vec<f64> = imgs.iter().map(|f| mean_luma(f)).collect();
    let std_before = std_dev(&lumas_before);
    let audio = req.audio_path.clone().filter(|s| !s.trim().is_empty())
        .map(PathBuf::from).or(src_audio);
    let mut notes: Vec<String> = Vec::new();

    if matches!(action.as_str(), "astro" | "trails") {
        // Shifts: caller, else centroid align to first frame.
        let mut shifts: Vec<[i32; 2]> = if !req.shifts.is_empty() {
            req.shifts.clone()
        } else if req.align {
            let base = bright_centroid(&imgs[0], w, h)
                .ok_or_else(|| inp("align: first frame has no bright region (flat/black); supply shifts[] instead"))?;
            let mut out = Vec::new();
            for f in &imgs {
                match bright_centroid(f, w, h) {
                    Some(c) => out.push([
                        ((base.0 - c.0) * w as f64).round() as i32,
                        ((base.1 - c.1) * h as f64).round() as i32,
                    ]),
                    None => out.push([0, 0]),
                }
            }
            notes.push("auto-align by brightest-region centroid (classic, no star catalogue)".into());
            out
        } else {
            vec![[0, 0]; imgs.len()]
        };
        for s in &mut shifts {
            s[0] = s[0].clamp(-(w as i32) / 2, w as i32 / 2);
            s[1] = s[1].clamp(-(h as i32) / 2, h as i32 / 2);
        }
        // Stack: mean (astro) or lighten/max (trails).
        let npix = (w * h) as usize;
        let mut acc = vec![0f64; npix * 3];
        let mut cnt = vec![0u32; npix];
        for (fi, img) in imgs.iter().enumerate() {
            let (dx, dy) = (shifts[fi][0], shifts[fi][1]);
            for y in 0..h as i32 {
                let sy = y - dy;
                if sy < 0 || sy >= h as i32 { continue; }
                for x in 0..w as i32 {
                    let sx = x - dx;
                    if sx < 0 || sx >= w as i32 { continue; }
                    let si = ((sy as u32 * w + sx as u32) * 4) as usize;
                    let di = (y as u32 * w + x as u32) as usize;
                    if action == "trails" {
                        for c in 0..3 {
                            acc[di * 3 + c] = acc[di * 3 + c].max(img[si + c] as f64);
                        }
                    } else {
                        for c in 0..3 {
                            acc[di * 3 + c] += img[si + c] as f64;
                        }
                    }
                    cnt[di] += 1;
                }
            }
        }
        let mut stacked = vec![0u8; npix * 4];
        for i in 0..npix {
            for c in 0..3 {
                let v = if action == "trails" {
                    acc[i * 3 + c]
                } else if cnt[i] > 0 {
                    acc[i * 3 + c] / cnt[i] as f64
                } else { 0.0 };
                stacked[i * 4 + c] = v.clamp(0.0, 255.0) as u8;
            }
            stacked[i * 4 + 3] = 255;
        }
        let ext = output.extension().and_then(|e| e.to_str())
            .unwrap_or_default().to_lowercase();
        let (duration_ms, out_frames) = if ext == "png" || ext == "jpg" || ext == "jpeg" {
            // Still via single-frame encode through ffmpeg image2.
            let tmp_frames = vec![stacked.clone()];
            let _ = tmp_frames;
            crate::raster::encode_rgba(&output.with_extension("mp4"), w, h, fps, 1,
                false, "", None, |_| stacked.clone())?;
            // Convert first frame to the requested still, remove mp4.
            let mp4 = output.with_extension("mp4");
            crate::render_util::run_ffmpeg(&[
                "-y".into(), "-v".into(), "error".into(),
                "-i".into(), mp4.to_string_lossy().into_owned(),
                "-frames:v".into(), "1".into(),
                output.to_string_lossy().into_owned(),
            ], "astro still")?;
            let _ = std::fs::remove_file(&mp4);
            (0, 1)
        } else {
            let hold = if req.hold_s == 0.0 { 3.0 } else { req.hold_s.clamp(0.5, 30.0) };
            let frames = (hold * fps as f64).round().max(1.0) as u32;
            encode_rgba(&output, w, h, fps, frames, false, "",
                audio.as_deref(), |_| stacked.clone())?;
            (frames as u64 * 1000 / fps as u64, frames)
        };
        let info = probe_media(&output)?;
        notes.push(format!("stacked {} frames ({})",
            imgs.len(),
            if action == "trails" { "lighten/max star trails" } else { "mean average, noise reduces ~sqrt(N)" }));
        return Ok(TimelapseResult {
            action: action.clone(),
            output: output.display().to_string(),
            width: info.width, height: info.height,
            duration_ms: info.duration_ms,
            frames: out_frames,
            luma_std_before: std_before,
            luma_std_after: std_dev(&[mean_luma(&stacked)]),
            verified: info.width == w && info.height == h
                && (duration_ms == 0
                    || (info.duration_ms as i64 - duration_ms as i64).abs() <= 700),
            notes,
        });
    }

    // deflicker / day-night / full over the frame sequence.
    let window = if req.window == 0 { 15 } else { req.window.clamp(3, 121) } as usize;
    let strength = if req.strength == 0.0 { 0.85 } else { req.strength.clamp(0.0, 1.0) };
    let gains = if matches!(action.as_str(), "deflicker" | "full") {
        deflicker_gains(&lumas_before, window, strength)
    } else {
        vec![1.0; imgs.len()]
    };
    let start_gain = if req.start_gain == 0.0 { 1.0 } else { req.start_gain.clamp(0.1, 3.0) };
    let end_gain = if req.end_gain == 0.0 { 0.45 } else { req.end_gain.clamp(0.1, 3.0) };
    let warmth = if req.warmth == 0.0 { 0.35 } else { req.warmth.clamp(-1.0, 1.0) };
    let n = imgs.len();
    let mut processed: Vec<Vec<u8>> = Vec::with_capacity(n);
    for (i, img) in imgs.iter().enumerate() {
        let mut px = img.clone();
        let t = if n > 1 { smoothstep(i as f64 / (n - 1) as f64) } else { 0.0 };
        let (ramp_gain, ramp_warm) = if matches!(action.as_str(), "day-night" | "full") {
            (start_gain + (end_gain - start_gain) * t, warmth * t)
        } else {
            (1.0, 0.0)
        };
        apply_gain_warmth(&mut px, gains[i] * ramp_gain, ramp_warm);
        processed.push(px);
    }
    let lumas_after: Vec<f64> = processed.iter().map(|f| mean_luma(f)).collect();
    let std_after = std_dev(&lumas_after);
    let out_frames = n as u32;
    let duration_ms = out_frames as u64 * 1000 / fps as u64;
    let _ = check_canvas(w, h, duration_ms.max(500), fps)?;
    encode_rgba(&output, w, h, fps, out_frames, false, "",
        audio.as_deref(), |frame| {
            processed[(frame as usize).min(n - 1)].clone()
        })?;
    let info = probe_media(&output)?;
    if matches!(action.as_str(), "deflicker" | "full") {
        notes.push(format!(
            "deflicker moving-average window {window} strength {strength:.2}; luma std {std_before:.2} -> {std_after:.2} (day-night ramp included in after for full)"));
    }
    if matches!(action.as_str(), "day-night" | "full") {
        notes.push(format!(
            "day-night exposure ramp {start_gain:.2} -> {end_gain:.2}, warmth {warmth:+.2} (reverse the gains for night-day)"));
    }
    notes.push("classic luminance smoothing, no AI/model".into());
    Ok(TimelapseResult {
        action: action.clone(),
        output: output.display().to_string(),
        width: info.width, height: info.height,
        duration_ms: info.duration_ms,
        frames: out_frames,
        luma_std_before: std_before,
        luma_std_after: std_after,
        verified: info.width == w && info.height == h
            && (info.duration_ms as i64 - duration_ms as i64).abs() <= 700,
        notes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deflicker_reduces_variance() {
        // Alternating bright/dark flicker around 100.
        let lumas: Vec<f64> = (0..40).map(|i| if i % 2 == 0 { 130.0 } else { 70.0 }).collect();
        let gains = deflicker_gains(&lumas, 15, 0.85);
        let after: Vec<f64> = lumas.iter().zip(&gains).map(|(l, g)| l * g).collect();
        assert!(std_dev(&after) < std_dev(&lumas) * 0.4,
            "before {} after {}", std_dev(&lumas), std_dev(&after));
        // Flat sequence: gains ~1.
        let flat = deflicker_gains(&[100.0; 10], 5, 0.85);
        assert!(flat.iter().all(|g| (g - 1.0).abs() < 1e-9));
        // Centroid finds a bright blob.
        let (w, h) = (20u32, 20u32);
        let mut px = vec![0u8; (w * h * 4) as usize];
        for y in 4..7 {
            for x in 14..17 {
                let i = ((y * w + x) * 4) as usize;
                px[i] = 255; px[i + 1] = 255; px[i + 2] = 255; px[i + 3] = 255;
            }
        }
        let c = bright_centroid(&px, w, h).unwrap();
        assert!(c.0 > 0.7 && c.1 < 0.35);
        assert!(bright_centroid(&vec![0u8; (w * h * 4) as usize], w, h).is_none());
        let bad = TimelapseRequest { action: "astro".into(), output: "o.mp4".into(), ..Default::default() };
        assert!(run_timelapse(&bad).is_err());
    }
}
