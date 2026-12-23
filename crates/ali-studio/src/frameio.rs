//! Shared frame IO for the multi-round-3 modules (tracker,
//! inpaint, greenscreen): decode a clip to RGB24 frames in
//! memory at a capped working size, encode RGB24 frames back
//! to MP4 (source audio carried), decode one RGBA image, and
//! small raster helpers (alpha blend, box, text label with
//! the bundled Liberation Sans + Persian shaping).
//!
//! Honest limits: whole clip is held in RAM, so frame count
//! and total bytes are capped and refused by name past the
//! cap (trim the clip first); working size downscales large
//! sources (scale recorded by callers), so pixel work happens
//! at working resolution, not source resolution.

use crate::driver_common::DriverError;
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};

type Result<T> = std::result::Result<T, DriverError>;

pub fn inp(m: impl Into<String>) -> DriverError {
    DriverError::Input(m.into())
}

pub const MAX_FRAMES: usize = 3600;
pub const MAX_FRAME_BYTES: usize = 768 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct Probe {
    pub width: u32,
    pub height: u32,
    pub duration_ms: u64,
    pub fps: f64,
    pub has_audio: bool,
}

pub fn probe(path: &Path) -> Result<Probe> {
    let r = crate::probe_sync(&path.to_path_buf())
        .map_err(|e| DriverError::FfmpegError(format!("probe {}: {e}", path.display())))?;
    Ok(Probe {
        width: r.width.unwrap_or(0),
        height: r.height.unwrap_or(0),
        duration_ms: (r.duration_s * 1000.0).round() as u64,
        fps: r.fps.unwrap_or(30.0),
        has_audio: r.audio_codec.is_some(),
    })
}

pub struct ClipFrames {
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub duration_ms: u64,
    pub has_audio: bool,
    pub source_width: u32,
    pub source_height: u32,
    /// RGB24 frames, width*height*3 bytes each.
    pub frames: Vec<Vec<u8>>,
}

impl ClipFrames {
    pub fn gray(&self, idx: usize) -> Vec<u8> {
        rgb_to_gray(&self.frames[idx])
    }
}

pub fn rgb_to_gray(rgb: &[u8]) -> Vec<u8> {
    rgb.chunks_exact(3)
        .map(|p| ((p[0] as u32 * 299 + p[1] as u32 * 587 + p[2] as u32 * 114) / 1000) as u8)
        .collect()
}

/// Working size: fit inside max_w x max_h, never upscale,
/// even dimensions for yuv420p encode.
pub fn working_size(sw: u32, sh: u32, max_w: u32, max_h: u32) -> (u32, u32) {
    if sw == 0 || sh == 0 {
        return (0, 0);
    }
    let scale = (max_w as f64 / sw as f64)
        .min(max_h as f64 / sh as f64)
        .min(1.0);
    let w = ((sw as f64 * scale).round() as u32).max(2) & !1;
    let h = ((sh as f64 * scale).round() as u32).max(2) & !1;
    (w, h)
}

fn spawn_ffmpeg(args: &[String]) -> Result<Child> {
    Command::new("ffmpeg")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                DriverError::MissingTool(format!("ffmpeg: {e}"))
            } else {
                inp(format!("ffmpeg spawn: {e}"))
            }
        })
}

fn finish_child(child: Child, what: &str) -> Result<()> {
    let out = child
        .wait_with_output()
        .map_err(|e| inp(format!("ffmpeg {what}: {e}")))?;
    if out.status.success() {
        Ok(())
    } else {
        let err = String::from_utf8_lossy(&out.stderr);
        let tail: String = err.chars().rev().take(700).collect::<String>().chars().rev().collect();
        Err(DriverError::FfmpegError(format!(
            "ffmpeg {what} exit {}: {tail}",
            out.status.code().unwrap_or(-1)
        )))
    }
}

/// Decode the whole clip to RGB24 at working size.
pub fn decode_clip(source: &Path, max_w: u32, max_h: u32) -> Result<ClipFrames> {
    let p = probe(source)?;
    if p.width == 0 || p.height == 0 {
        return Err(DriverError::Unsupported(format!(
            "no video stream in {}",
            source.display()
        )));
    }
    let fps = if p.fps > 0.0 && p.fps <= 120.0 { p.fps } else { 30.0 };
    let est_frames = ((p.duration_ms as f64 / 1000.0) * fps).ceil() as usize;
    if est_frames > MAX_FRAMES {
        return Err(inp(format!(
            "clip is ~{est_frames} frames (cap {MAX_FRAMES}); trim it first — whole clip is processed in RAM"
        )));
    }
    let (w, h) = working_size(p.width, p.height, max_w, max_h);
    let frame_bytes = (w * h * 3) as usize;
    if est_frames.saturating_mul(frame_bytes) > MAX_FRAME_BYTES {
        return Err(inp(format!(
            "clip needs ~{} MiB of frame RAM (cap {} MiB); trim it or lower the working size",
            est_frames * frame_bytes / (1024 * 1024),
            MAX_FRAME_BYTES / (1024 * 1024)
        )));
    }
    let args: Vec<String> = vec![
        "-v".into(), "error".into(),
        "-i".into(), source.to_string_lossy().into_owned(),
        "-vf".into(), format!("scale={w}:{h}"),
        "-f".into(), "rawvideo".into(),
        "-pix_fmt".into(), "rgb24".into(),
        "pipe:1".into(),
    ];
    let mut child = spawn_ffmpeg(&args)?;
    let mut frames: Vec<Vec<u8>> = Vec::new();
    {
        let stdout = child.stdout.as_mut().ok_or_else(|| inp("ffmpeg stdout"))?;
        loop {
            let mut buf = vec![0u8; frame_bytes];
            match stdout.read_exact(&mut buf) {
                Ok(()) => {
                    frames.push(buf);
                    if frames.len() > MAX_FRAMES {
                        let _ = child.kill();
                        return Err(inp(format!("clip over {MAX_FRAMES} frames; trim it first")));
                    }
                }
                Err(_) => break,
            }
        }
    }
    drop(child.stdin.take());
    finish_child(child, "decode")?;
    if frames.is_empty() {
        return Err(DriverError::NotMeasured(format!(
            "no frames decoded from {}",
            source.display()
        )));
    }
    Ok(ClipFrames {
        width: w,
        height: h,
        fps,
        duration_ms: p.duration_ms,
        has_audio: p.has_audio,
        source_width: p.width,
        source_height: p.height,
        frames,
    })
}

/// Encode RGB24 frames to MP4; audio carried from `audio_source`
/// when given (re-encoded AAC, trimmed to the video).
pub fn encode_clip(
    frames: &[Vec<u8>],
    w: u32,
    h: u32,
    fps: f64,
    output: &Path,
    audio_source: Option<&Path>,
) -> Result<()> {
    if frames.is_empty() {
        return Err(inp("no frames to encode"));
    }
    let fps_s = format!("{fps:.3}");
    let mut args: Vec<String> = vec![
        "-y".into(), "-v".into(), "error".into(),
        "-f".into(), "rawvideo".into(),
        "-pix_fmt".into(), "rgb24".into(),
        "-s".into(), format!("{w}x{h}"),
        "-r".into(), fps_s.clone(),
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
    args.extend([
        "-c:v".into(), "libx264".into(),
        "-preset".into(), "veryfast".into(),
        "-crf".into(), "18".into(),
        "-pix_fmt".into(), "yuv420p".into(),
        "-r".into(), fps_s,
        output.to_string_lossy().into_owned(),
    ]);
    let mut child = spawn_ffmpeg(&args)?;
    {
        let stdin = child.stdin.as_mut().ok_or_else(|| inp("ffmpeg stdin"))?;
        for f in frames {
            stdin
                .write_all(f)
                .map_err(|e| DriverError::FfmpegError(format!("ffmpeg encode pipe: {e}")))?;
        }
    }
    drop(child.stdin.take());
    finish_child(child, "encode")
}

/// Decode one image (any ffmpeg-readable still) to RGBA at w x h.
pub fn decode_rgba_image(path: &Path, w: u32, h: u32) -> Result<Vec<u8>> {
    let args: Vec<String> = vec![
        "-v".into(), "error".into(),
        "-i".into(), path.to_string_lossy().into_owned(),
        "-frames:v".into(), "1".into(),
        "-vf".into(), format!("scale={w}:{h}"),
        "-f".into(), "rawvideo".into(),
        "-pix_fmt".into(), "rgba".into(),
        "pipe:1".into(),
    ];
    let mut child = spawn_ffmpeg(&args)?;
    let mut buf = Vec::new();
    {
        let stdout = child.stdout.as_mut().ok_or_else(|| inp("ffmpeg stdout"))?;
        stdout
            .read_to_end(&mut buf)
            .map_err(|e| inp(format!("ffmpeg image pipe: {e}")))?;
    }
    drop(child.stdin.take());
    finish_child(child, "decode image")?;
    let want = (w * h * 4) as usize;
    if buf.len() < want {
        return Err(DriverError::NotMeasured(format!(
            "image {} decoded {} bytes, want {want}",
            path.display(),
            buf.len()
        )));
    }
    buf.truncate(want);
    Ok(buf)
}

/// Alpha-blend an RGBA sprite onto an RGB24 frame at (x, y)
/// (top-left, may be negative / partially off-frame).
#[allow(clippy::too_many_arguments)]
pub fn blend_rgba(
    dst: &mut [u8],
    dw: u32,
    dh: u32,
    src: &[u8],
    sw: u32,
    sh: u32,
    x: i32,
    y: i32,
    opacity: f32,
) {
    let opacity = opacity.clamp(0.0, 1.0);
    for sy in 0..sh as i32 {
        let dy = y + sy;
        if dy < 0 || dy >= dh as i32 {
            continue;
        }
        for sx in 0..sw as i32 {
            let dx = x + sx;
            if dx < 0 || dx >= dw as i32 {
                continue;
            }
            let si = ((sy as u32 * sw + sx as u32) * 4) as usize;
            let a = src[si + 3] as f32 / 255.0 * opacity;
            if a <= 0.0 {
                continue;
            }
            let di = ((dy as u32 * dw + dx as u32) * 3) as usize;
            for c in 0..3 {
                dst[di + c] =
                    (src[si + c] as f32 * a + dst[di + c] as f32 * (1.0 - a)).round() as u8;
            }
        }
    }
}

pub fn draw_box(dst: &mut [u8], dw: u32, dh: u32, x: i32, y: i32, w: i32, h: i32, color: [u8; 3], thick: i32) {
    let mut put = |px: i32, py: i32| {
        if px >= 0 && py >= 0 && px < dw as i32 && py < dh as i32 {
            let i = ((py as u32 * dw + px as u32) * 3) as usize;
            dst[i..i + 3].copy_from_slice(&color);
        }
    };
    for t in 0..thick.max(1) {
        for px in x..x + w {
            put(px, y + t);
            put(px, y + h - 1 - t);
        }
        for py in y..y + h {
            put(x + t, py);
            put(x + w - 1 - t, py);
        }
    }
}

pub fn draw_cross(dst: &mut [u8], dw: u32, dh: u32, cx: i32, cy: i32, arm: i32, color: [u8; 3]) {
    for d in -arm..=arm {
        for (px, py) in [(cx + d, cy), (cx, cy + d)] {
            if px >= 0 && py >= 0 && px < dw as i32 && py < dh as i32 {
                let i = ((py as u32 * dw + px as u32) * 3) as usize;
                dst[i..i + 3].copy_from_slice(&color);
            }
        }
    }
}

const BUNDLED_FONT: &[u8] = include_bytes!("../assets/LiberationSans-Regular.ttf");

/// Draw one text line centred at (cx, cy) on an RGB24 frame
/// (bundled Liberation Sans Latin, fa/ps shaping, dark shadow). Returns
/// drawn width in px.
pub fn draw_text_rgb(
    dst: &mut [u8],
    dw: u32,
    dh: u32,
    text: &str,
    cx: f32,
    cy: f32,
    size: f32,
    color: [u8; 3],
) -> f32 {
    use ab_glyph::{Font, ScaleFont};
    let Ok(font) = ab_glyph::FontRef::try_from_slice(BUNDLED_FONT) else {
        return 0.0;
    };
    let scale = ab_glyph::PxScale::from(size.max(6.0));
    let scaled = font.as_scaled(scale);
    let shaped = crate::vector_motion::shape_display(text);
    let chars: Vec<char> = shaped.chars().collect();
    let mut widths = Vec::with_capacity(chars.len());
    let mut total = 0f32;
    let mut prev: Option<ab_glyph::GlyphId> = None;
    for ch in &chars {
        let id = font.glyph_id(*ch);
        let mut adv = scaled.h_advance(id);
        if let Some(p) = prev {
            adv += scaled.kern(p, id);
        }
        widths.push(adv);
        total += adv;
        prev = Some(id);
    }
    for pass in 0..2 {
        let (col, ox, oy) = if pass == 0 {
            ([0u8, 0, 0], 1.5f32, 1.5f32)
        } else {
            (color, 0.0, 0.0)
        };
        let mut pen_x = cx - total / 2.0 + ox;
        let baseline = cy + scaled.ascent() / 2.0 + oy;
        for (i, ch) in chars.iter().enumerate() {
            if !ch.is_whitespace() {
                let glyph = font
                    .glyph_id(*ch)
                    .with_scale_and_position(scale, ab_glyph::point(pen_x, baseline));
                if let Some(outlined) = font.outline_glyph(glyph) {
                    let bounds = outlined.px_bounds();
                    outlined.draw(|gx, gy, cov| {
                        let x = bounds.min.x as i32 + gx as i32;
                        let y = bounds.min.y as i32 + gy as i32;
                        if x >= 0 && y >= 0 && x < dw as i32 && y < dh as i32 && cov > 0.0 {
                            let di = ((y as u32 * dw + x as u32) * 3) as usize;
                            for c in 0..3 {
                                dst[di + c] = (col[c] as f32 * cov
                                    + dst[di + c] as f32 * (1.0 - cov))
                                    .round() as u8;
                            }
                        }
                    });
                }
            }
            pen_x += widths[i];
        }
    }
    total
}

/// Parse "RRGGBB" / "#RRGGBB" hex colour.
pub fn parse_hex_color(s: &str) -> Option<[u8; 3]> {
    let t = s.trim().trim_start_matches('#');
    if t.len() != 6 || !t.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    Some([
        u8::from_str_radix(&t[0..2], 16).ok()?,
        u8::from_str_radix(&t[2..4], 16).ok()?,
        u8::from_str_radix(&t[4..6], 16).ok()?,
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn working_size_caps_and_even() {
        assert_eq!(working_size(1920, 1080, 960, 540), (960, 540));
        assert_eq!(working_size(640, 360, 960, 540), (640, 360));
        assert_eq!(working_size(641, 361, 960, 540), (640, 360));
        assert_eq!(working_size(0, 10, 960, 540), (0, 0));
    }

    #[test]
    fn blend_and_box_and_text() {
        let mut dst = vec![0u8; 40 * 40 * 3];
        let src = vec![255u8, 0, 0, 128];
        blend_rgba(&mut dst, 40, 40, &src, 1, 1, 5, 5, 1.0);
        let i = ((5 * 40 + 5) * 3) as usize;
        assert_eq!(dst[i], 128);
        draw_box(&mut dst, 40, 40, 2, 2, 10, 10, [0, 255, 0], 1);
        let i = ((2 * 40 + 5) * 3) as usize;
        assert_eq!(dst[i + 1], 255);
        let w = draw_text_rgb(&mut dst, 40, 40, "\u{639}\u{644}\u{6cc}", 20.0, 20.0, 16.0, [255, 255, 255]);
        assert!(w > 0.0);
        assert_eq!(parse_hex_color("#00ff00"), Some([0, 255, 0]));
        assert_eq!(parse_hex_color("green"), None);
    }
}
