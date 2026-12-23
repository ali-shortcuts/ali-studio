//! Multi-round-6 shared native raster helpers (map route,
//! lyric video, sports telestration): RGBA canvas with alpha
//! blending, shapes, arrows, text (bundled Liberation Sans via
//! frameio), RGBA frame encode to MP4/MOV with optional audio
//! carry, mono PCM decode and a radix-2 FFT for the spectrum
//! visualizer. No browser, no tile download, no weights.

use crate::driver_common::DriverError;
use crate::frameio;
use crate::render_util::{inp, Result};
use std::io::{Read, Write};
use std::path::Path;

pub struct Canvas {
    pub w: u32,
    pub h: u32,
    pub px: Vec<u8>, // RGBA
}

impl Canvas {
    pub fn new(w: u32, h: u32, bg: [u8; 4]) -> Self {
        let mut px = vec![0u8; (w * h * 4) as usize];
        for p in px.chunks_exact_mut(4) {
            p.copy_from_slice(&bg);
        }
        Self { w, h, px }
    }
    pub fn from_rgb(w: u32, h: u32, rgb: &[u8]) -> Self {
        let mut px = vec![0u8; (w * h * 4) as usize];
        for (i, p) in rgb.chunks_exact(3).enumerate() {
            px[i * 4..i * 4 + 3].copy_from_slice(p);
            px[i * 4 + 3] = 255;
        }
        Self { w, h, px }
    }
    pub fn to_rgb(&self) -> Vec<u8> {
        let mut rgb = Vec::with_capacity((self.w * self.h * 3) as usize);
        for p in self.px.chunks_exact(4) {
            rgb.extend_from_slice(&p[..3]);
        }
        rgb
    }
    pub fn blend(&mut self, x: i32, y: i32, color: [u8; 3], a: f32) {
        if x < 0 || y < 0 || x >= self.w as i32 || y >= self.h as i32 || a <= 0.0 {
            return;
        }
        let a = a.clamp(0.0, 1.0);
        let i = ((y as u32 * self.w + x as u32) * 4) as usize;
        let dst_a = self.px[i + 3] as f32 / 255.0;
        let out_a = a + dst_a * (1.0 - a);
        if out_a <= 0.0 {
            return;
        }
        for c in 0..3 {
            let v = (color[c] as f32 * a + self.px[i + c] as f32 * dst_a * (1.0 - a)) / out_a;
            self.px[i + c] = v.round().clamp(0.0, 255.0) as u8;
        }
        self.px[i + 3] = (out_a * 255.0).round() as u8;
    }
    pub fn rect(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, color: [u8; 3], a: f32) {
        let (xa, xb) = (x0.min(x1), x0.max(x1));
        let (ya, yb) = (y0.min(y1), y0.max(y1));
        for y in ya.floor() as i32..yb.ceil() as i32 {
            for x in xa.floor() as i32..xb.ceil() as i32 {
                self.blend(x, y, color, a);
            }
        }
    }
    pub fn disc(&mut self, cx: f32, cy: f32, r: f32, color: [u8; 3], a: f32) {
        if r <= 0.0 {
            return;
        }
        for y in (cy - r).floor() as i32..=(cy + r).ceil() as i32 {
            for x in (cx - r).floor() as i32..=(cx + r).ceil() as i32 {
                let d = ((x as f32 - cx).powi(2) + (y as f32 - cy).powi(2)).sqrt();
                let cov = (r + 0.5 - d).clamp(0.0, 1.0);
                self.blend(x, y, color, a * cov);
            }
        }
    }
    pub fn ring(&mut self, cx: f32, cy: f32, r: f32, thick: f32, color: [u8; 3], a: f32) {
        if r <= 0.0 {
            return;
        }
        let outer = r + thick / 2.0;
        for y in (cy - outer).floor() as i32..=(cy + outer).ceil() as i32 {
            for x in (cx - outer).floor() as i32..=(cx + outer).ceil() as i32 {
                let d = ((x as f32 - cx).powi(2) + (y as f32 - cy).powi(2)).sqrt();
                let cov = (thick / 2.0 + 0.5 - (d - r).abs()).clamp(0.0, 1.0);
                self.blend(x, y, color, a * cov);
            }
        }
    }
    pub fn ellipse_ring(
        &mut self,
        cx: f32,
        cy: f32,
        rx: f32,
        ry: f32,
        thick: f32,
        color: [u8; 3],
        a: f32,
    ) {
        if rx <= 0.0 || ry <= 0.0 {
            return;
        }
        for y in (cy - ry - thick).floor() as i32..=(cy + ry + thick).ceil() as i32 {
            for x in (cx - rx - thick).floor() as i32..=(cx + rx + thick).ceil() as i32 {
                let dx = (x as f32 - cx) / rx;
                let dy = (y as f32 - cy) / ry;
                let d = (dx * dx + dy * dy).sqrt();
                // Approx distance in px along the minor axis.
                let dist_px = (d - 1.0).abs() * rx.min(ry);
                let cov = (thick / 2.0 + 0.5 - dist_px).clamp(0.0, 1.0);
                self.blend(x, y, color, a * cov);
            }
        }
    }
    pub fn line(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, thick: f32, color: [u8; 3], a: f32) {
        let steps = (((x1 - x0).abs().max((y1 - y0).abs())) * 2.0).ceil() as i32;
        for i in 0..=steps.max(1) {
            let f = i as f32 / steps.max(1) as f32;
            self.disc(x0 + (x1 - x0) * f, y0 + (y1 - y0) * f, thick / 2.0, color, a);
        }
    }
    pub fn polyline(&mut self, pts: &[(f32, f32)], thick: f32, color: [u8; 3], a: f32) {
        for w in pts.windows(2) {
            self.line(w[0].0, w[0].1, w[1].0, w[1].1, thick, color, a);
        }
    }
    /// Filled triangle (barycentric, AA edge approx).
    pub fn triangle(&mut self, p: [(f32, f32); 3], color: [u8; 3], a: f32) {
        let min_x = p.iter().map(|q| q.0).fold(f32::INFINITY, f32::min).floor() as i32;
        let max_x = p.iter().map(|q| q.0).fold(f32::NEG_INFINITY, f32::max).ceil() as i32;
        let min_y = p.iter().map(|q| q.1).fold(f32::INFINITY, f32::min).floor() as i32;
        let max_y = p.iter().map(|q| q.1).fold(f32::NEG_INFINITY, f32::max).ceil() as i32;
        let area = (p[1].0 - p[0].0) * (p[2].1 - p[0].1) - (p[2].0 - p[0].0) * (p[1].1 - p[0].1);
        if area.abs() < 0.001 {
            return;
        }
        for y in min_y..=max_y {
            for x in min_x..=max_x {
                let (fx, fy) = (x as f32, y as f32);
                let w0 = ((p[1].0 - fx) * (p[2].1 - fy) - (p[2].0 - fx) * (p[1].1 - fy)) / area;
                let w1 = ((p[2].0 - fx) * (p[0].1 - fy) - (p[0].0 - fx) * (p[2].1 - fy)) / area;
                let w2 = 1.0 - w0 - w1;
                if w0 >= -0.02 && w1 >= -0.02 && w2 >= -0.02 {
                    self.blend(x, y, color, a);
                }
            }
        }
    }
    /// Arrow from (x0,y0) to (x1,y1) with filled head.
    pub fn arrow(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, thick: f32, color: [u8; 3], a: f32) {
        let dx = x1 - x0;
        let dy = y1 - y0;
        let len = (dx * dx + dy * dy).sqrt();
        if len < 1.0 {
            return;
        }
        let (ux, uy) = (dx / len, dy / len);
        let head = (thick * 3.2).clamp(10.0, 64.0).min(len * 0.6);
        let bx = x1 - ux * head;
        let by = y1 - uy * head;
        self.line(x0, y0, bx, by, thick, color, a);
        let hw = head * 0.55;
        self.triangle(
            [
                (x1, y1),
                (bx - uy * hw, by + ux * hw),
                (bx + uy * hw, by - ux * hw),
            ],
            color,
            a,
        );
    }
    /// Dim everything outside an ellipse (spotlight).
    pub fn spotlight_dim(&mut self, cx: f32, cy: f32, rx: f32, ry: f32, dim: f32) {
        for y in 0..self.h as i32 {
            for x in 0..self.w as i32 {
                let dx = (x as f32 - cx) / rx.max(1.0);
                let dy = (y as f32 - cy) / ry.max(1.0);
                let d = (dx * dx + dy * dy).sqrt();
                // Soft edge between 0.92 and 1.08.
                let f = ((d - 0.92) / 0.16).clamp(0.0, 1.0);
                if f > 0.0 {
                    self.blend(x, y, [0, 0, 0], dim.clamp(0.0, 1.0) * f);
                }
            }
        }
    }
    /// Text centred at (cx,cy); returns drawn width. Text is
    /// opaque even on transparent canvas (labelled in callers).
    pub fn text(&mut self, text: &str, cx: f32, cy: f32, size: f32, color: [u8; 3]) -> f32 {
        // Region-based: extract only the text bounding box as
        // RGB, draw there, paste changed pixels back. Full-frame
        // copies per label were the sports-render hot spot.
        let approx_w = self.text_width(text, size);
        let half_w = approx_w / 2.0 + size * 0.6 + 4.0;
        let x0 = ((cx - half_w).floor() as i32).max(0);
        let x1 = ((cx + half_w).ceil() as i32).min(self.w as i32);
        let y0 = ((cy - size).floor() as i32).max(0);
        let y1 = ((cy + size).ceil() as i32).min(self.h as i32);
        if x1 <= x0 || y1 <= y0 {
            return approx_w;
        }
        let (rw, rh) = ((x1 - x0) as u32, (y1 - y0) as u32);
        let mut rgb = vec![0u8; (rw * rh * 3) as usize];
        for y in 0..rh {
            for x in 0..rw {
                let si = (((y0 as u32 + y) * self.w + (x0 as u32 + x)) * 4) as usize;
                let di = ((y * rw + x) * 3) as usize;
                rgb[di..di + 3].copy_from_slice(&self.px[si..si + 3]);
            }
        }
        let before = rgb.clone();
        let w = frameio::draw_text_rgb(
            &mut rgb,
            rw,
            rh,
            text,
            cx - x0 as f32,
            cy - y0 as f32,
            size,
            color,
        );
        for y in 0..rh {
            for x in 0..rw {
                let i = (y * rw + x) as usize;
                if rgb[i * 3..i * 3 + 3] != before[i * 3..i * 3 + 3] {
                    let di = (((y0 as u32 + y) * self.w + (x0 as u32 + x)) * 4) as usize;
                    self.px[di..di + 3].copy_from_slice(&rgb[i * 3..i * 3 + 3]);
                    self.px[di + 3] = 255;
                }
            }
        }
        w
    }
    /// Measure text width without drawing (draw on scratch).
    pub fn text_width(&self, text: &str, size: f32) -> f32 {
        let mut scratch = vec![0u8; 8 * 8 * 3];
        frameio::draw_text_rgb(&mut scratch, 8, 8, text, 4.0, 4.0, size, [255, 255, 255])
    }
    /// Rounded rectangle fill.
    pub fn rounded_rect(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, r: f32, color: [u8; 3], a: f32) {
        let r = r.min((x1 - x0).abs() / 2.0).min((y1 - y0).abs() / 2.0).max(0.0);
        for y in y0.floor() as i32..y1.ceil() as i32 {
            for x in x0.floor() as i32..x1.ceil() as i32 {
                let (fx, fy) = (x as f32, y as f32);
                let cx = fx.clamp(x0 + r, x1 - r);
                let cy = fy.clamp(y0 + r, y1 - r);
                let d = ((fx - cx).powi(2) + (fy - cy).powi(2)).sqrt();
                let cov = (r + 0.5 - d).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend(x, y, color, a * cov);
                }
            }
        }
    }
    /// Outlined centred text (meme/caption style).
    pub fn outlined_text(&mut self, text: &str, cx: f32, cy: f32, size: f32, color: [u8; 3], outline: [u8; 3]) -> f32 {
        let o = (size * 0.09).clamp(1.5, 6.0);
        for (dx, dy) in [(-o, 0.0), (o, 0.0), (0.0, -o), (0.0, o), (-o, -o), (o, -o), (-o, o), (o, o)] {
            self.text(text, cx + dx, cy + dy, size, outline);
        }
        self.text(text, cx, cy, size, color)
    }
    /// Blit RGBA image into rect. mode cover|contain|stretch;
    /// zoom>=1 crops centre (Ken Burns), pan -1..1 shifts crop.
    #[allow(clippy::too_many_arguments)]
    pub fn blit_rgba(&mut self, img: &[u8], iw: u32, ih: u32, x0: f32, y0: f32, x1: f32, y1: f32, mode: &str, zoom: f64, pan_x: f64, pan_y: f64, alpha: f32) {
        if iw == 0 || ih == 0 || img.len() < (iw * ih * 4) as usize {
            return;
        }
        let (dw, dh) = ((x1 - x0).max(1.0), (y1 - y0).max(1.0));
        let (mut sx0, mut sy0, mut sw, mut sh) = (0.0f64, 0.0f64, iw as f64, ih as f64);
        let (mut dx0, mut dy0, mut ddw, mut ddh) = (x0 as f64, y0 as f64, dw as f64, dh as f64);
        match mode {
            "contain" => {
                let s = (dw as f64 / iw as f64).min(dh as f64 / ih as f64);
                ddw = iw as f64 * s;
                ddh = ih as f64 * s;
                dx0 += (dw as f64 - ddw) / 2.0;
                dy0 += (dh as f64 - ddh) / 2.0;
            }
            "stretch" => {}
            _ => {
                // cover
                let target = dw as f64 / dh as f64;
                let src = iw as f64 / ih as f64;
                if src > target {
                    sw = ih as f64 * target;
                } else {
                    sh = iw as f64 / target;
                }
            }
        }
        let zoom = zoom.clamp(1.0, 4.0);
        let (cw, ch) = (sw / zoom, sh / zoom);
        sx0 += (sw - cw) * (0.5 + pan_x.clamp(-1.0, 1.0) * 0.5);
        sy0 += (sh - ch) * (0.5 + pan_y.clamp(-1.0, 1.0) * 0.5);
        for y in dy0.floor() as i32..(dy0 + ddh).ceil() as i32 {
            for x in dx0.floor() as i32..(dx0 + ddw).ceil() as i32 {
                let fx = (x as f64 - dx0) / ddw;
                let fy = (y as f64 - dy0) / ddh;
                if !(0.0..1.0).contains(&fx) || !(0.0..1.0).contains(&fy) {
                    continue;
                }
                let sx = ((sx0 + fx * cw) as i32).clamp(0, iw as i32 - 1) as u32;
                let sy = ((sy0 + fy * ch) as i32).clamp(0, ih as i32 - 1) as u32;
                let i = ((sy * iw + sx) * 4) as usize;
                if alpha >= 0.999 && img[i + 3] == 255 {
                    if x >= 0 && y >= 0 && x < self.w as i32 && y < self.h as i32 {
                        let di = ((y as u32 * self.w + x as u32) * 4) as usize;
                        self.px[di..di + 3].copy_from_slice(&img[i..i + 3]);
                        self.px[di + 3] = 255;
                    }
                } else {
                    let a = alpha * img[i + 3] as f32 / 255.0;
                    self.blend(x, y, [img[i], img[i + 1], img[i + 2]], a);
                }
            }
        }
    }
}

pub fn ease_out(t: f64) -> f64 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}
pub fn ease_in_out(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
    }
}
pub fn smoothstep(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Validate canvas/duration/fps shared by round-6 modules.
pub fn check_canvas(w: u32, h: u32, duration_ms: u64, fps: u32) -> Result<(u32, u32, u64, u32)> {
    let w = if w == 0 { 1280 } else { w } & !1;
    let h = if h == 0 { 720 } else { h } & !1;
    if w > 3840 || h > 2160 || w < 160 || h < 160 {
        return Err(inp(format!("canvas {w}x{h} outside 160..3840x2160")));
    }
    let duration_ms = if duration_ms == 0 { 6000 } else { duration_ms };
    if !(500..=300_000).contains(&duration_ms) {
        return Err(inp(format!(
            "duration_ms {duration_ms} outside 500..=300000"
        )));
    }
    let fps = if fps == 0 { 30 } else { fps };
    if !(1..=60).contains(&fps) {
        return Err(inp(format!("fps {fps} outside 1..=60")));
    }
    let frames = duration_ms * fps as u64 / 1000;
    if frames > 9000 {
        return Err(inp(format!(
            "{frames} frames exceeds cap 9000 (trim duration/fps)"
        )));
    }
    Ok((w, h, duration_ms, fps))
}

/// Encode RGBA frames (streamed from a closure, frame index ->
/// RGBA bytes) to mp4/mov/mkv/webm; transparent needs .mov and
/// alpha is re-probed by caller. Audio carried when given.
#[allow(clippy::too_many_arguments)]
pub fn encode_rgba<F: FnMut(u32) -> Vec<u8>>(
    output: &Path,
    w: u32,
    h: u32,
    fps: u32,
    frames: u32,
    transparent: bool,
    alpha_codec: &str,
    audio_source: Option<&Path>,
    mut frame_fn: F,
) -> Result<()> {
    let ext = output
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if transparent && ext != "mov" {
        return Err(DriverError::Unsupported(format!(
            "transparent output needs .mov (qtrle/prores alpha); .{ext} alpha is dropped by this ffmpeg (VP9/AV1 WebM measured) and is refused instead of faked"
        )));
    }
    if !transparent && !matches!(ext.as_str(), "mp4" | "mov" | "mkv" | "webm") {
        return Err(inp(format!(
            "output extension {ext:?} unsupported (mp4|mov|mkv|webm)"
        )));
    }
    if let Some(parent) = output.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .map_err(|e| inp(format!("create output dir {}: {e}", parent.display())))?;
    }
    let mut args: Vec<String> = vec![
        "-y".into(), "-v".into(), "error".into(),
        "-f".into(), "rawvideo".into(),
        "-pix_fmt".into(), "rgba".into(),
        "-s".into(), format!("{w}x{h}"),
        "-r".into(), fps.to_string(),
        "-i".into(), "-".into(),
    ];
    if let Some(src) = audio_source {
        args.extend([
            "-i".into(), src.to_string_lossy().into_owned(),
            "-map".into(), "0:v".into(),
            "-map".into(), "1:a?".into(),
            "-c:a".into(), "aac".into(), "-b:a".into(), "192k".into(),
            "-shortest".into(),
        ]);
    } else {
        args.push("-an".into());
    }
    if transparent {
        if alpha_codec == "prores" {
            args.extend([
                "-c:v".into(), "prores_ks".into(),
                "-profile:v".into(), "4444".into(),
                "-pix_fmt".into(), "yuva444p10le".into(),
            ]);
        } else {
            args.extend(["-c:v".into(), "qtrle".into(), "-pix_fmt".into(), "argb".into()]);
        }
    } else if ext == "webm" {
        args.extend([
            "-c:v".into(), "libvpx-vp9".into(),
            "-pix_fmt".into(), "yuv420p".into(),
            "-b:v".into(), "0".into(), "-crf".into(), "32".into(),
        ]);
    } else {
        args.extend([
            "-c:v".into(), "libx264".into(),
            "-preset".into(), "veryfast".into(),
            "-crf".into(), "18".into(),
            "-pix_fmt".into(), "yuv420p".into(),
        ]);
    }
    args.push(output.to_string_lossy().into_owned());
    let mut child = std::process::Command::new("ffmpeg")
        .args(&args)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| DriverError::MissingTool(format!("ffmpeg spawn: {e}")))?;
    {
        let stdin = child.stdin.as_mut().ok_or_else(|| inp("ffmpeg stdin"))?;
        for i in 0..frames {
            let frame = frame_fn(i);
            stdin
                .write_all(&frame)
                .map_err(|e| DriverError::FfmpegError(format!("ffmpeg pipe: {e}")))?;
        }
    }
    drop(child.stdin.take());
    let out = child
        .wait_with_output()
        .map_err(|e| inp(format!("ffmpeg encode: {e}")))?;
    if !out.status.success() {
        return Err(DriverError::FfmpegError(format!(
            "ffmpeg encode exit {}: {}",
            out.status.code().unwrap_or(-1),
            crate::render_util::tail(&String::from_utf8_lossy(&out.stderr), 600)
        )));
    }
    Ok(())
}

/// Decode mono PCM f32 at `rate` Hz (caller audio, never invented).
pub fn decode_pcm_mono(path: &Path, rate: u32) -> Result<Vec<f32>> {
    if !path.exists() {
        return Err(inp(format!("audio file {} not found", path.display())));
    }
    let args: Vec<String> = vec![
        "-v".into(), "error".into(),
        "-i".into(), path.to_string_lossy().into_owned(),
        "-vn".into(), "-ac".into(), "1".into(),
        "-ar".into(), rate.to_string(),
        "-f".into(), "f32le".into(), "pipe:1".into(),
    ];
    let mut child = std::process::Command::new("ffmpeg")
        .args(&args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| DriverError::MissingTool(format!("ffmpeg spawn: {e}")))?;
    let mut bytes = Vec::new();
    if let Some(stdout) = child.stdout.as_mut() {
        stdout
            .read_to_end(&mut bytes)
            .map_err(|e| inp(format!("pcm decode read: {e}")))?;
    }
    let out = child
        .wait_with_output()
        .map_err(|e| inp(format!("pcm decode: {e}")))?;
    if !out.status.success() || bytes.is_empty() {
        return Err(DriverError::NotMeasured(format!(
            "no audio decoded from {} (ffmpeg exit {})",
            path.display(),
            out.status.code().unwrap_or(-1)
        )));
    }
    Ok(bytes
        .chunks_exact(4)
        .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]).clamp(-1.0, 1.0))
        .collect())
}

/// Radix-2 FFT magnitudes (Hann window) for one frame of PCM.
/// `samples.len()` need not be a power of two; zero-padded to
/// the next power of two (min 256, max 8192).
pub fn fft_magnitudes(samples: &[f32]) -> Vec<f32> {
    let mut n = 256usize;
    while n < samples.len() && n < 8192 {
        n *= 2;
    }
    let mut re = vec![0f32; n];
    let mut im = vec![0f32; n];
    let m = samples.len().min(n);
    for i in 0..m {
        let win = 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / m.max(1) as f32).cos();
        re[i] = samples[i] * win;
    }
    // Bit reversal.
    let bits = n.trailing_zeros();
    for i in 0..n {
        let j = (i as u32).reverse_bits() >> (32 - bits);
        if (j as usize) > i {
            re.swap(i, j as usize);
            im.swap(i, j as usize);
        }
    }
    let mut len = 2usize;
    while len <= n {
        let ang = -2.0 * std::f32::consts::PI / len as f32;
        let (wr, wi) = (ang.cos(), ang.sin());
        for i in (0..n).step_by(len) {
            let (mut cwr, mut cwi) = (1.0f32, 0.0f32);
            for k in 0..len / 2 {
                let (ur, ui) = (re[i + k], im[i + k]);
                let (vr, vi) = (re[i + k + len / 2], im[i + k + len / 2]);
                let tr = vr * cwr - vi * cwi;
                let ti = vr * cwi + vi * cwr;
                re[i + k] = ur + tr;
                im[i + k] = ui + ti;
                re[i + k + len / 2] = ur - tr;
                im[i + k + len / 2] = ui - ti;
                let nwr = cwr * wr - cwi * wi;
                cwi = cwr * wi + cwi * wr;
                cwr = nwr;
            }
        }
        len *= 2;
    }
    (0..n / 2)
        .map(|i| (re[i] * re[i] + im[i] * im[i]).sqrt() / n as f32)
        .collect()
}

/// Log-spaced spectrum bars from FFT magnitudes.
pub fn spectrum_bars(mags: &[f32], bars: usize, rate: u32) -> Vec<f32> {
    if mags.is_empty() || bars == 0 {
        return vec![0.0; bars];
    }
    let nyq = rate as f32 / 2.0;
    let fmin = 40.0f32;
    let fmax = nyq.min(16_000.0);
    let bin_hz = nyq / mags.len() as f32;
    let mut out = Vec::with_capacity(bars);
    for b in 0..bars {
        let f0 = fmin * (fmax / fmin).powf(b as f32 / bars as f32);
        let f1 = fmin * (fmax / fmin).powf((b + 1) as f32 / bars as f32);
        let i0 = ((f0 / bin_hz) as usize).min(mags.len() - 1);
        let i1 = ((f1 / bin_hz).ceil() as usize).clamp(i0 + 1, mags.len());
        let peak = mags[i0..i1].iter().cloned().fold(0.0f32, f32::max);
        // dB-ish scaling: -60..0 dB -> 0..1.
        let db = 20.0 * (peak + 1e-9).log10();
        out.push(((db + 60.0) / 60.0).clamp(0.0, 1.0));
    }
    out
}

pub fn read_bounded_text(path: &Path, cap: u64) -> Result<String> {
    let meta = std::fs::metadata(path)
        .map_err(|e| inp(format!("file {}: {e}", path.display())))?;
    if meta.len() > cap {
        return Err(inp(format!(
            "file {} exceeds {} MiB cap",
            path.display(),
            cap / (1024 * 1024)
        )));
    }
    std::fs::read_to_string(path).map_err(|e| inp(format!("read {}: {e}", path.display())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canvas_shapes_and_arrow() {
        let mut cv = Canvas::new(100, 100, [0, 0, 0, 255]);
        cv.disc(50.0, 50.0, 10.0, [255, 0, 0], 1.0);
        let i = ((50 * 100 + 50) * 4) as usize;
        assert_eq!(cv.px[i], 255);
        cv.arrow(10.0, 10.0, 90.0, 10.0, 4.0, [0, 255, 0], 1.0);
        let j = ((10 * 100 + 85) * 4) as usize;
        assert_eq!(cv.px[j + 1], 255);
        cv.spotlight_dim(50.0, 50.0, 20.0, 20.0, 0.8);
        let corner = 0usize;
        assert!(cv.px[corner] < 10);
    }

    #[test]
    fn fft_finds_tone() {
        let rate = 22050u32;
        let samples: Vec<f32> = (0..2048)
            .map(|i| (2.0 * std::f32::consts::PI * 440.0 * i as f32 / rate as f32).sin() * 0.8)
            .collect();
        let mags = fft_magnitudes(&samples);
        let (peak_bin, _) = mags
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.partial_cmp(b.1).unwrap())
            .unwrap();
        let peak_hz = peak_bin as f32 * (rate as f32 / 2.0) / mags.len() as f32;
        assert!((peak_hz - 440.0).abs() < 30.0, "peak {peak_hz} Hz");
        let bars = spectrum_bars(&mags, 32, rate);
        assert_eq!(bars.len(), 32);
        assert!(bars.iter().cloned().fold(0.0f32, f32::max) > 0.3);
    }
}
