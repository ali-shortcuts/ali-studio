//! Native decoded-frame operations (wave 17): the counterparts
//! of FFmpeg's trim/concat/xfade/thumbnail/fps/setpts and
//! `minterpolate`, plus native transcode targets that need no
//! compressed codec (PNG/PPM sequence, raw RGB24, YUV420P,
//! uncompressed AVI, PCM WAV via `wav.rs`) and subtitle burn-in
//! with an own 3x5 bitmap font.
//!
//! Frames are decoded RGB images ([`crate::image::Image`]) with
//! presentation timestamps. Getting frames *out of* a compressed
//! codec (H.264/VP9/...) and back *into* one stays labelled
//! engine work; everything between those two points — filtering,
//! retiming, interpolation, compositing, captioning, raw/sequence
//! transcode — is native here.
//!
//! Frame interpolation is an own implementation: `Blend` is a
//! cross-dissolve; `Motion` does block-matching motion estimation
//! (SAD over luma, search window) and motion-compensated
//! synthesis from both neighbours with a blend fallback where
//! the match is poor (occlusion). It is the equivalent
//! *operation* to `minterpolate`, not FFmpeg's algorithm and not
//! a quality-parity claim.

use crate::image::{self, Image, ResizeMode};
use crate::native_media::err;
use crate::subtitles::Cue;
use crate::wav::Wav;
use crate::EResult;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq)]
pub struct Frame {
    pub image: Image,
    pub pts_s: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct VideoClip {
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub frames: Vec<Frame>,
}

impl VideoClip {
    pub fn new(fps: f64, frames: Vec<Frame>) -> EResult<Self> {
        if !(0.1..=240.0).contains(&fps) {
            return Err(err("clip fps must be in 0.1..=240"));
        }
        let first = frames.first().ok_or_else(|| err("clip needs at least one frame"))?;
        let (width, height) = (first.image.width, first.image.height);
        if frames.iter().any(|f| f.image.width != width || f.image.height != height) {
            return Err(err("all frames in a clip must share dimensions"));
        }
        Ok(VideoClip { width, height, fps, frames })
    }
    pub fn duration_s(&self) -> f64 {
        self.frames.len() as f64 / self.fps
    }
    fn rebuild(&self, fps: f64, frames: Vec<Frame>) -> EResult<Self> {
        VideoClip::new(fps, frames)
    }
}

// ------------------------------------------------------------- image ops

pub fn invert(image: &Image) -> Image {
    let mut out = image.clone();
    for p in &mut out.pixels {
        *p = [255 - p[0], 255 - p[1], 255 - p[2]];
    }
    out
}

/// `eq=saturation=` equivalent (0 = grayscale, 1 = unchanged).
pub fn saturation(image: &Image, factor: f64) -> Image {
    let mut out = image.clone();
    for p in &mut out.pixels {
        let luma = 0.299 * p[0] as f64 + 0.587 * p[1] as f64 + 0.114 * p[2] as f64;
        for c in 0..3 {
            p[c] = (luma + (p[c] as f64 - luma) * factor).round().clamp(0.0, 255.0) as u8;
        }
    }
    out
}

/// `hue=h=<degrees>` equivalent via YIQ rotation.
pub fn hue_rotate(image: &Image, degrees: f64) -> Image {
    let theta = degrees.to_radians();
    let (cos, sin) = (theta.cos(), theta.sin());
    let mut out = image.clone();
    for p in &mut out.pixels {
        let (r, g, b) = (p[0] as f64, p[1] as f64, p[2] as f64);
        let y = 0.299 * r + 0.587 * g + 0.114 * b;
        let i = 0.596 * r - 0.274 * g - 0.322 * b;
        let q = 0.211 * r - 0.523 * g + 0.312 * b;
        let i2 = i * cos - q * sin;
        let q2 = i * sin + q * cos;
        p[0] = (y + 0.956 * i2 + 0.619 * q2).round().clamp(0.0, 255.0) as u8;
        p[1] = (y - 0.272 * i2 - 0.647 * q2).round().clamp(0.0, 255.0) as u8;
        p[2] = (y - 1.106 * i2 + 1.703 * q2).round().clamp(0.0, 255.0) as u8;
    }
    out
}

/// Box blur (`boxblur`/`gblur` approximation), separable.
pub fn box_blur(image: &Image, radius: u32) -> Image {
    if radius == 0 {
        return image.clone();
    }
    let (w, h) = (image.width as i32, image.height as i32);
    let r = radius as i32;
    let mut tmp = image.clone();
    let mut out = image.clone();
    for y in 0..h {
        for x in 0..w {
            let mut sum = [0u32; 3];
            let mut n = 0u32;
            for dx in -r..=r {
                let sx = (x + dx).clamp(0, w - 1);
                let p = image.pixels[(y * w + sx) as usize];
                for c in 0..3 {
                    sum[c] += p[c] as u32;
                }
                n += 1;
            }
            tmp.pixels[(y * w + x) as usize] =
                [(sum[0] / n) as u8, (sum[1] / n) as u8, (sum[2] / n) as u8];
        }
    }
    for y in 0..h {
        for x in 0..w {
            let mut sum = [0u32; 3];
            let mut n = 0u32;
            for dy in -r..=r {
                let sy = (y + dy).clamp(0, h - 1);
                let p = tmp.pixels[(sy * w + x) as usize];
                for c in 0..3 {
                    sum[c] += p[c] as u32;
                }
                n += 1;
            }
            out.pixels[(y * w + x) as usize] =
                [(sum[0] / n) as u8, (sum[1] / n) as u8, (sum[2] / n) as u8];
        }
    }
    out
}

/// 3x3 sharpen (`unsharp` approximation).
pub fn sharpen(image: &Image, amount: f64) -> Image {
    let blurred = box_blur(image, 1);
    let mut out = image.clone();
    for (p, b) in out.pixels.iter_mut().zip(blurred.pixels.iter()) {
        for c in 0..3 {
            p[c] = (p[c] as f64 + amount * (p[c] as f64 - b[c] as f64))
                .round()
                .clamp(0.0, 255.0) as u8;
        }
    }
    out
}

/// `pad` equivalent: place image on a coloured canvas.
pub fn pad(image: &Image, width: u32, height: u32, x: u32, y: u32, color: [u8; 3]) -> EResult<Image> {
    if x + image.width > width || y + image.height > height {
        return Err(err("pad canvas must contain the image at the given offset"));
    }
    let mut out = Image::new(width, height, color)?;
    for row in 0..image.height {
        for col in 0..image.width {
            out.pixels[((y + row) * width + (x + col)) as usize] =
                image.pixels[(row * image.width + col) as usize];
        }
    }
    Ok(out)
}

/// `drawbox` equivalent (filled or outline rectangle).
pub fn draw_box(
    image: &Image,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    color: [u8; 3],
    thickness: u32,
) -> Image {
    let mut out = image.clone();
    for row in y..(y + height).min(image.height) {
        for col in x..(x + width).min(image.width) {
            let edge = thickness == 0
                || row < y + thickness
                || row >= y + height - thickness.min(height)
                || col < x + thickness
                || col >= x + width - thickness.min(width);
            if edge {
                out.pixels[(row * image.width + col) as usize] = color;
            }
        }
    }
    out
}

/// `overlay` equivalent with constant alpha (0..=1).
pub fn overlay(base: &Image, top: &Image, x: i32, y: i32, alpha: f64) -> Image {
    let mut out = base.clone();
    let alpha = alpha.clamp(0.0, 1.0);
    for row in 0..top.height as i32 {
        for col in 0..top.width as i32 {
            let (bx, by) = (x + col, y + row);
            if bx < 0 || by < 0 || bx >= base.width as i32 || by >= base.height as i32 {
                continue;
            }
            let src = top.pixels[(row as u32 * top.width + col as u32) as usize];
            let dst = &mut out.pixels[(by as u32 * base.width + bx as u32) as usize];
            for c in 0..3 {
                dst[c] = (src[c] as f64 * alpha + dst[c] as f64 * (1.0 - alpha))
                    .round()
                    .clamp(0.0, 255.0) as u8;
            }
        }
    }
    out
}

/// `vignette` approximation: radial darkening.
pub fn vignette(image: &Image, strength: f64) -> Image {
    let mut out = image.clone();
    let (cx, cy) = (image.width as f64 / 2.0, image.height as f64 / 2.0);
    let max_dist = (cx * cx + cy * cy).sqrt().max(1.0);
    for y in 0..image.height {
        for x in 0..image.width {
            let dist = ((x as f64 - cx).powi(2) + (y as f64 - cy).powi(2)).sqrt() / max_dist;
            let factor = (1.0 - strength.clamp(0.0, 1.0) * dist * dist).clamp(0.0, 1.0);
            let p = &mut out.pixels[(y * image.width + x) as usize];
            for c in 0..3 {
                p[c] = (p[c] as f64 * factor).round() as u8;
            }
        }
    }
    out
}

/// Scale frame toward/away from black (`fade` factor).
pub fn fade_factor(image: &Image, factor: f64) -> Image {
    let mut out = image.clone();
    let f = factor.clamp(0.0, 1.0);
    for p in &mut out.pixels {
        for c in 0..3 {
            p[c] = (p[c] as f64 * f).round() as u8;
        }
    }
    out
}

/// Cross-dissolve two same-size images (`blend`/`xfade` core).
pub fn blend_images(a: &Image, b: &Image, t: f64) -> EResult<Image> {
    if a.width != b.width || a.height != b.height {
        return Err(err("blend needs matching dimensions"));
    }
    let t = t.clamp(0.0, 1.0);
    let mut out = a.clone();
    for (p, (pa, pb)) in out.pixels.iter_mut().zip(a.pixels.iter().zip(b.pixels.iter())) {
        for c in 0..3 {
            p[c] = (pa[c] as f64 * (1.0 - t) + pb[c] as f64 * t).round() as u8;
        }
    }
    Ok(out)
}

// ------------------------------------------------------------ clip edits

/// Frame-accurate native trim of a decoded clip.
pub fn trim_clip(clip: &VideoClip, start_s: f64, end_s: f64) -> EResult<VideoClip> {
    if start_s < 0.0 || end_s <= start_s {
        return Err(err("trim needs 0 <= start < end"));
    }
    let frames: Vec<Frame> = clip
        .frames
        .iter()
        .filter(|f| f.pts_s >= start_s - 1e-9 && f.pts_s < end_s)
        .cloned()
        .enumerate()
        .map(|(i, mut f)| {
            f.pts_s = i as f64 / clip.fps;
            f
        })
        .collect();
    if frames.is_empty() {
        return Err(err("trim range contains no frames"));
    }
    clip.rebuild(clip.fps, frames)
}

/// Native concat of decoded clips (matching size/fps required).
pub fn concat_clips(clips: &[VideoClip]) -> EResult<VideoClip> {
    let first = clips.first().ok_or_else(|| err("concat needs at least one clip"))?;
    let mut frames = Vec::new();
    for clip in clips {
        if clip.width != first.width || clip.height != first.height || (clip.fps - first.fps).abs() > 0.01 {
            return Err(err(format!(
                "concat mismatch ({}x{}@{:.3} vs {}x{}@{:.3}); scale/fps-convert first",
                clip.width, clip.height, clip.fps, first.width, first.height, first.fps
            )));
        }
        for frame in &clip.frames {
            frames.push(Frame {
                image: frame.image.clone(),
                pts_s: frames.len() as f64 / first.fps,
            });
        }
    }
    first.rebuild(first.fps, frames)
}

/// `xfade` equivalent: cross-dissolve the tail of `a` into the
/// head of `b` over `fade_s`.
pub fn xfade_clips(a: &VideoClip, b: &VideoClip, fade_s: f64) -> EResult<VideoClip> {
    if a.width != b.width || a.height != b.height || (a.fps - b.fps).abs() > 0.01 {
        return Err(err("xfade needs matching dimensions and fps"));
    }
    let fade_frames = (fade_s * a.fps).round() as usize;
    if fade_frames == 0 || fade_frames > a.frames.len() || fade_frames > b.frames.len() {
        return Err(err("xfade duration must fit inside both clips"));
    }
    let mut frames: Vec<Frame> = Vec::new();
    let a_keep = a.frames.len() - fade_frames;
    for frame in &a.frames[..a_keep] {
        frames.push(Frame { image: frame.image.clone(), pts_s: frames.len() as f64 / a.fps });
    }
    for i in 0..fade_frames {
        let t = (i + 1) as f64 / (fade_frames + 1) as f64;
        let image = blend_images(&a.frames[a_keep + i].image, &b.frames[i].image, t)?;
        frames.push(Frame { image, pts_s: frames.len() as f64 / a.fps });
    }
    for frame in &b.frames[fade_frames..] {
        frames.push(Frame { image: frame.image.clone(), pts_s: frames.len() as f64 / a.fps });
    }
    a.rebuild(a.fps, frames)
}

/// `hstack` / `vstack` equivalents.
pub fn hstack(a: &VideoClip, b: &VideoClip) -> EResult<VideoClip> {
    if a.height != b.height {
        return Err(err("hstack needs matching heights"));
    }
    let n = a.frames.len().min(b.frames.len());
    let mut frames = Vec::new();
    for i in 0..n {
        let image = pad(&a.frames[i].image, a.width + b.width, a.height, 0, 0, [0, 0, 0])?;
        let image = overlay(&image, &b.frames[i].image, a.width as i32, 0, 1.0);
        frames.push(Frame { image, pts_s: i as f64 / a.fps });
    }
    VideoClip::new(a.fps, frames)
}
pub fn vstack(a: &VideoClip, b: &VideoClip) -> EResult<VideoClip> {
    if a.width != b.width {
        return Err(err("vstack needs matching widths"));
    }
    let n = a.frames.len().min(b.frames.len());
    let mut frames = Vec::new();
    for i in 0..n {
        let image = pad(&a.frames[i].image, a.width, a.height + b.height, 0, 0, [0, 0, 0])?;
        let image = overlay(&image, &b.frames[i].image, 0, a.height as i32, 1.0);
        frames.push(Frame { image, pts_s: i as f64 / a.fps });
    }
    VideoClip::new(a.fps, frames)
}

/// Overlay clip `top` onto `base` for its duration.
pub fn overlay_clips(base: &VideoClip, top: &VideoClip, x: i32, y: i32, alpha: f64) -> EResult<VideoClip> {
    let frames = base
        .frames
        .iter()
        .enumerate()
        .map(|(i, frame)| {
            let image = match top.frames.get(i) {
                Some(t) => overlay(&frame.image, &t.image, x, y, alpha),
                None => frame.image.clone(),
            };
            Frame { image, pts_s: frame.pts_s }
        })
        .collect();
    base.rebuild(base.fps, frames)
}

/// `setpts` retime: factor < 1 speeds up (shorter), > 1 slows
/// down. Frame count is preserved; fps scales inversely — pair
/// with [`interpolate_clip`] for smooth slow motion.
pub fn retime_clip(clip: &VideoClip, factor: f64) -> EResult<VideoClip> {
    if !(0.05..=20.0).contains(&factor) {
        return Err(err("retime factor must be in 0.05..=20"));
    }
    let fps = (clip.fps / factor).clamp(0.1, 240.0);
    let frames = clip
        .frames
        .iter()
        .enumerate()
        .map(|(i, f)| Frame { image: f.image.clone(), pts_s: i as f64 / fps })
        .collect();
    clip.rebuild(fps, frames)
}

/// `fps` conversion by nearest-frame drop/duplicate.
pub fn fps_convert(clip: &VideoClip, dst_fps: f64) -> EResult<VideoClip> {
    if !(0.1..=240.0).contains(&dst_fps) {
        return Err(err("target fps must be in 0.1..=240"));
    }
    let out_count = ((clip.duration_s() * dst_fps).round() as usize).max(1);
    let frames = (0..out_count)
        .map(|i| {
            let src = ((i as f64 / dst_fps) * clip.fps).round() as usize;
            let src = src.min(clip.frames.len() - 1);
            Frame { image: clip.frames[src].image.clone(), pts_s: i as f64 / dst_fps }
        })
        .collect();
    clip.rebuild(dst_fps, frames)
}

pub fn reverse_clip(clip: &VideoClip) -> EResult<VideoClip> {
    let frames = clip
        .frames
        .iter()
        .rev()
        .enumerate()
        .map(|(i, f)| Frame { image: f.image.clone(), pts_s: i as f64 / clip.fps })
        .collect();
    clip.rebuild(clip.fps, frames)
}

/// Apply a per-frame image operation to a whole clip.
pub fn map_frames(clip: &VideoClip, f: &dyn Fn(&Image) -> EResult<Image>) -> EResult<VideoClip> {
    let mut frames = Vec::with_capacity(clip.frames.len());
    for frame in &clip.frames {
        frames.push(Frame { image: f(&frame.image)?, pts_s: frame.pts_s });
    }
    VideoClip::new(clip.fps, frames)
}

/// Thumbnail: frame nearest `at_s`, optionally fitted in a box.
pub fn thumbnail_at(clip: &VideoClip, at_s: f64, max_width: Option<u32>) -> EResult<Image> {
    let frame = clip
        .frames
        .iter()
        .min_by(|a, b| {
            (a.pts_s - at_s)
                .abs()
                .partial_cmp(&(b.pts_s - at_s).abs())
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .ok_or_else(|| err("thumbnail of empty clip"))?;
    match max_width {
        Some(w) if w > 0 && w < clip.width => {
            let h = ((clip.height as f64 * w as f64 / clip.width as f64).round() as u32).max(1);
            image::thumbnail(&frame.image, w, h)
        }
        _ => Ok(frame.image.clone()),
    }
}

/// Sharpness score (Laplacian variance on luma) for thumbnail
/// selection — the native counterpart of picking a representative
/// frame instead of a blurry/black one.
pub fn sharpness(image: &Image) -> f64 {
    let (w, h) = (image.width as usize, image.height as usize);
    if w < 3 || h < 3 {
        return 0.0;
    }
    let luma = |x: usize, y: usize| {
        let p = image.pixels[y * w + x];
        0.299 * p[0] as f64 + 0.587 * p[1] as f64 + 0.114 * p[2] as f64
    };
    let mut values = Vec::new();
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            values.push(
                4.0 * luma(x, y) - luma(x - 1, y) - luma(x + 1, y) - luma(x, y - 1)
                    - luma(x, y + 1),
            );
        }
    }
    let mean = values.iter().sum::<f64>() / values.len() as f64;
    values.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / values.len() as f64
}

/// Best (sharpest, non-black) thumbnail among frames in a window.
pub fn best_thumbnail(clip: &VideoClip, start_s: f64, end_s: f64) -> EResult<(Image, f64)> {
    let candidates: Vec<&Frame> = clip
        .frames
        .iter()
        .filter(|f| f.pts_s >= start_s && f.pts_s < end_s)
        .collect();
    let pool: Vec<&Frame> = if candidates.is_empty() {
        clip.frames.iter().collect()
    } else {
        candidates
    };
    pool.iter()
        .max_by(|a, b| {
            sharpness(&a.image)
                .partial_cmp(&sharpness(&b.image))
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .map(|f| (f.image.clone(), f.pts_s))
        .ok_or_else(|| err("thumbnail of empty clip"))
}

/// Scene-cut detection over decoded frames (mean absolute luma
/// difference), the native counterpart of `select='gt(scene,..)'`.
pub fn scene_cuts(clip: &VideoClip, threshold: f64) -> Vec<f64> {
    let mut cuts = Vec::new();
    for pair in clip.frames.windows(2) {
        let (a, b) = (&pair[0].image, &pair[1].image);
        let mut sum = 0f64;
        for (pa, pb) in a.pixels.iter().zip(b.pixels.iter()) {
            sum += (pa[0] as f64 - pb[0] as f64).abs()
                + (pa[1] as f64 - pb[1] as f64).abs()
                + (pa[2] as f64 - pb[2] as f64).abs();
        }
        let mean = sum / (a.pixels.len() as f64 * 3.0 * 255.0);
        if mean > threshold {
            cuts.push(pair[1].pts_s);
        }
    }
    cuts
}

// -------------------------------------------------------- interpolation

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InterpolateMode {
    /// Cross-dissolve (FFmpeg `blend` equivalent).
    Blend,
    /// Block-matching motion-compensated (minterpolate-equivalent
    /// operation, own algorithm).
    Motion,
    /// Nearest frame (`fps` duplication).
    Duplicate,
}

fn luma_at(image: &Image, x: i32, y: i32) -> f64 {
    let x = x.clamp(0, image.width as i32 - 1) as u32;
    let y = y.clamp(0, image.height as i32 - 1) as u32;
    let p = image.pixels[(y * image.width + x) as usize];
    0.299 * p[0] as f64 + 0.587 * p[1] as f64 + 0.114 * p[2] as f64
}
fn sample_at(image: &Image, x: f64, y: f64) -> [f64; 3] {
    let x = x.clamp(0.0, image.width as f64 - 1.0);
    let y = y.clamp(0.0, image.height as f64 - 1.0);
    let (x0, y0) = (x.floor() as u32, y.floor() as u32);
    let (x1, y1) = ((x0 + 1).min(image.width - 1), (y0 + 1).min(image.height - 1));
    let (tx, ty) = (x - x0 as f64, y - y0 as f64);
    let at = |xx: u32, yy: u32| image.pixels[(yy * image.width + xx) as usize];
    let mut out = [0f64; 3];
    for c in 0..3 {
        let top = at(x0, y0)[c] as f64 * (1.0 - tx) + at(x1, y0)[c] as f64 * tx;
        let bottom = at(x0, y1)[c] as f64 * (1.0 - tx) + at(x1, y1)[c] as f64 * tx;
        out[c] = top * (1.0 - ty) + bottom * ty;
    }
    out
}

/// Interpolate one intermediate frame at `t` in [0,1] between
/// `a` and `b`. Motion mode: per-block search for the
/// displacement vector minimising luma SAD between the block
/// sampled from `a` at `p - v*t` and from `b` at `p + v*(1-t)`,
/// then motion-compensated blending; poor matches (occlusion /
/// scene change) fall back to plain blend for that block.
pub fn interpolate_pair(a: &Image, b: &Image, t: f64, mode: InterpolateMode) -> EResult<Image> {
    if a.width != b.width || a.height != b.height {
        return Err(err("interpolate needs matching dimensions"));
    }
    let t = t.clamp(0.0, 1.0);
    match mode {
        InterpolateMode::Duplicate => Ok(if t < 0.5 { a.clone() } else { b.clone() }),
        InterpolateMode::Blend => blend_images(a, b, t),
        InterpolateMode::Motion => {
            if t == 0.0 {
                return Ok(a.clone());
            }
            if t == 1.0 {
                return Ok(b.clone());
            }
            let (w, h) = (a.width as i32, a.height as i32);
            let block: i32 = if w >= 128 && h >= 128 { 16 } else { 8 };
            let search: i32 = 12;
            let mut out = Image::new(a.width, a.height, [0, 0, 0])?;
            let mut by = 0;
            while by < h {
                let mut bx = 0;
                while bx < w {
                    let bw = block.min(w - bx);
                    let bh = block.min(h - by);
                    // Search displacement v (a -> b).
                    let mut best = (0i32, 0i32);
                    let mut best_sad = f64::INFINITY;
                    let mut vy = -search;
                    while vy <= search {
                        let mut vx = -search;
                        while vx <= search {
                            let mut sad = 0f64;
                            // Sample the block on a stride for speed.
                            let mut yy = 0;
                            while yy < bh {
                                let mut xx = 0;
                                while xx < bw {
                                    let px = bx + xx;
                                    let py = by + yy;
                                    let ax = px as f64 - vx as f64 * t;
                                    let ay = py as f64 - vy as f64 * t;
                                    let bx2 = px as f64 + vx as f64 * (1.0 - t);
                                    let by2 = py as f64 + vy as f64 * (1.0 - t);
                                    sad += (luma_at(a, ax.round() as i32, ay.round() as i32)
                                        - luma_at(b, bx2.round() as i32, by2.round() as i32))
                                    .abs();
                                    xx += 2;
                                }
                                yy += 2;
                            }
                            // Small penalty prefers smaller vectors
                            // (smoother field, fewer artefacts).
                            let score = sad + 0.5 * (vx.abs() + vy.abs()) as f64;
                            if score < best_sad {
                                best_sad = score;
                                best = (vx, vy);
                            }
                            vx += 1;
                        }
                        vy += 1;
                    }
                    let samples = ((bw + 1) / 2 * ((bh + 1) / 2)).max(1) as f64;
                    let mean_sad = best_sad / samples;
                    for yy in 0..bh {
                        for xx in 0..bw {
                            let (px, py) = (bx + xx, by + yy);
                            let pixel = if mean_sad > 42.0 {
                                // Occlusion / unmatched: blend.
                                let pa = sample_at(a, px as f64, py as f64);
                                let pb = sample_at(b, px as f64, py as f64);
                                [
                                    pa[0] * (1.0 - t) + pb[0] * t,
                                    pa[1] * (1.0 - t) + pb[1] * t,
                                    pa[2] * (1.0 - t) + pb[2] * t,
                                ]
                            } else {
                                let pa = sample_at(
                                    a,
                                    px as f64 - best.0 as f64 * t,
                                    py as f64 - best.1 as f64 * t,
                                );
                                let pb = sample_at(
                                    b,
                                    px as f64 + best.0 as f64 * (1.0 - t),
                                    py as f64 + best.1 as f64 * (1.0 - t),
                                );
                                [
                                    pa[0] * (1.0 - t) + pb[0] * t,
                                    pa[1] * (1.0 - t) + pb[1] * t,
                                    pa[2] * (1.0 - t) + pb[2] * t,
                                ]
                            };
                            out.pixels[(py as u32 * a.width + px as u32) as usize] = [
                                pixel[0].round().clamp(0.0, 255.0) as u8,
                                pixel[1].round().clamp(0.0, 255.0) as u8,
                                pixel[2].round().clamp(0.0, 255.0) as u8,
                            ];
                        }
                    }
                    bx += block;
                }
                by += block;
            }
            Ok(out)
        }
    }
}

/// `minterpolate=fps=<dst>` equivalent: resample a clip to
/// `dst_fps`, synthesising intermediate frames.
pub fn interpolate_clip(clip: &VideoClip, dst_fps: f64, mode: InterpolateMode) -> EResult<VideoClip> {
    if !(0.1..=240.0).contains(&dst_fps) {
        return Err(err("target fps must be in 0.1..=240"));
    }
    if clip.frames.len() < 2 {
        return Err(err("interpolation needs at least two frames"));
    }
    let duration = (clip.frames.len() - 1) as f64 / clip.fps;
    let out_count = ((duration * dst_fps).round() as usize + 1).max(2);
    let mut frames = Vec::with_capacity(out_count);
    for i in 0..out_count {
        let time = i as f64 / dst_fps;
        let src_pos = (time * clip.fps).min((clip.frames.len() - 1) as f64);
        let lo = src_pos.floor() as usize;
        let hi = (lo + 1).min(clip.frames.len() - 1);
        let frac = src_pos - lo as f64;
        let image = if frac < 1e-9 || lo == hi {
            clip.frames[lo].image.clone()
        } else {
            interpolate_pair(&clip.frames[lo].image, &clip.frames[hi].image, frac, mode)?
        };
        frames.push(Frame { image, pts_s: time });
    }
    clip.rebuild(dst_fps, frames)
}

// ------------------------------------------------------- subtitle burn-in

/// Own 3x5 bitmap font (rows of 3 bits). Uppercase + digits +
/// basic punctuation; lowercase is uppercased. This is a legible
/// caption font for burn-in, not a typesetting engine — styled
/// ASS remains libass/engine work and is labelled so.
fn glyph(c: char) -> [&'static str; 5] {
    match c.to_ascii_uppercase() {
        'A' => [".#.", "#.#", "###", "#.#", "#.#"],
        'B' => ["##.", "#.#", "##.", "#.#", "##."],
        'C' => [".##", "#..", "#..", "#..", ".##"],
        'D' => ["##.", "#.#", "#.#", "#.#", "##."],
        'E' => ["###", "#..", "##.", "#..", "###"],
        'F' => ["###", "#..", "##.", "#..", "#.."],
        'G' => [".##", "#..", "#.#", "#.#", ".#."],
        'H' => ["#.#", "#.#", "###", "#.#", "#.#"],
        'I' => ["###", ".#.", ".#.", ".#.", "###"],
        'J' => ["..#", "..#", "..#", "#.#", ".#."],
        'K' => ["#.#", "#.#", "##.", "#.#", "#.#"],
        'L' => ["#..", "#..", "#..", "#..", "###"],
        'M' => ["#.#", "###", "###", "#.#", "#.#"],
        'N' => ["#.#", "###", "###", "###", "#.#"],
        'O' => [".#.", "#.#", "#.#", "#.#", ".#."],
        'P' => ["##.", "#.#", "##.", "#..", "#.."],
        'Q' => [".#.", "#.#", "#.#", "##.", ".##"],
        'R' => ["##.", "#.#", "##.", "#.#", "#.#"],
        'S' => [".##", "#..", ".#.", "..#", "##."],
        'T' => ["###", ".#.", ".#.", ".#.", ".#."],
        'U' => ["#.#", "#.#", "#.#", "#.#", "###"],
        'V' => ["#.#", "#.#", "#.#", "#.#", ".#."],
        'W' => ["#.#", "#.#", "###", "###", "#.#"],
        'X' => ["#.#", "#.#", ".#.", "#.#", "#.#"],
        'Y' => ["#.#", "#.#", ".#.", ".#.", ".#."],
        'Z' => ["###", "..#", ".#.", "#..", "###"],
        '0' => ["###", "#.#", "#.#", "#.#", "###"],
        '1' => [".#.", "##.", ".#.", ".#.", "###"],
        '2' => ["##.", "..#", ".#.", "#..", "###"],
        '3' => ["##.", "..#", ".#.", "..#", "##."],
        '4' => ["#.#", "#.#", "###", "..#", "..#"],
        '5' => ["###", "#..", "##.", "..#", "##."],
        '6' => [".##", "#..", "##.", "#.#", ".#."],
        '7' => ["###", "..#", ".#.", ".#.", ".#."],
        '8' => [".#.", "#.#", ".#.", "#.#", ".#."],
        '9' => [".#.", "#.#", ".##", "..#", "##."],
        '.' => ["...", "...", "...", "...", ".#."],
        ',' => ["...", "...", "...", ".#.", "#.."],
        '!' => [".#.", ".#.", ".#.", "...", ".#."],
        '?' => ["##.", "..#", ".#.", "...", ".#."],
        ':' => ["...", ".#.", "...", ".#.", "..."],
        ';' => ["...", ".#.", "...", ".#.", "#.."],
        '-' => ["...", "...", "###", "...", "..."],
        '\'' => [".#.", ".#.", "...", "...", "..."],
        '"' => ["#.#", "#.#", "...", "...", "..."],
        '(' => ["..#", ".#.", ".#.", ".#.", "..#"],
        ')' => ["#..", ".#.", ".#.", ".#.", "#.."],
        '/' => ["..#", "..#", ".#.", "#..", "#.."],
        '+' => ["...", ".#.", "###", ".#.", "..."],
        '=' => ["...", "###", "...", "###", "..."],
        '%' => ["#.#", "..#", ".#.", "#..", "#.#"],
        '&' => [".#.", "#.#", ".#.", "#.#", ".##"],
        '*' => ["...", "#.#", ".#.", "#.#", "..."],
        _ => ["...", "...", "...", "...", "..."],
    }
}

pub fn text_width_px(text: &str, scale: u32) -> u32 {
    text.chars().count() as u32 * 4 * scale
}

/// Draw text with the native bitmap font (top-left at x,y).
pub fn draw_text(image: &Image, text: &str, x: u32, y: u32, scale: u32, color: [u8; 3]) -> Image {
    let mut out = image.clone();
    let scale = scale.max(1);
    let mut cx = x;
    for c in text.chars() {
        let rows = glyph(c);
        for (ry, row) in rows.iter().enumerate() {
            for (rx, bit) in row.chars().enumerate() {
                if bit == '#' {
                    for dy in 0..scale {
                        for dx in 0..scale {
                            let px = cx + rx as u32 * scale + dx;
                            let py = y + ry as u32 * scale + dy;
                            if px < out.width && py < out.height {
                                out.pixels[(py * out.width + px) as usize] = color;
                            }
                        }
                    }
                }
            }
        }
        cx += 4 * scale;
    }
    out
}

/// Burn one cue's text into a frame: wrapped, centred, on a
/// translucent black box near the bottom (subtitle style).
pub fn burn_cue(image: &Image, text: &str) -> Image {
    let scale = ((image.width / 160).max(1)).min(6);
    let char_w = 4 * scale;
    let max_chars = ((image.width.saturating_sub(16)) / char_w).max(4) as usize;
    // Strip simple markup tags.
    let clean: String = {
        let mut s = String::new();
        let mut in_tag = false;
        for c in text.chars() {
            match c {
                '<' => in_tag = true,
                '>' => in_tag = false,
                _ if !in_tag => s.push(c),
                _ => {}
            }
        }
        s.replace('\n', " ")
    };
    let mut lines: Vec<String> = Vec::new();
    let mut line = String::new();
    for word in clean.split_whitespace() {
        if line.len() + word.len() + 1 > max_chars && !line.is_empty() {
            lines.push(line.clone());
            line.clear();
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    if !line.is_empty() {
        lines.push(line);
    }
    if lines.is_empty() {
        return image.clone();
    }
    let line_h = 7 * scale;
    let box_h = line_h * lines.len() as u32 + 4 * scale;
    let box_w = lines.iter().map(|l| text_width_px(l, scale)).max().unwrap_or(0) + 8 * scale;
    let box_x = image.width.saturating_sub(box_w) / 2;
    let box_y = image.height.saturating_sub(box_h + 4 * scale);
    let mut out = overlay(
        image,
        &Image::new(box_w.min(image.width), box_h.min(image.height), [0, 0, 0])
            .unwrap_or_else(|_| image.clone()),
        box_x as i32,
        box_y as i32,
        0.65,
    );
    for (i, line) in lines.iter().enumerate() {
        let tx = image.width.saturating_sub(text_width_px(line, scale)) / 2;
        let ty = box_y + 2 * scale + i as u32 * line_h;
        out = draw_text(&out, line, tx, ty, scale, [255, 255, 255]);
    }
    out
}

/// Burn SRT/WebVTT cues into every frame they cover (native
/// counterpart of the `subtitles` filter for plain cues).
pub fn burn_subtitles(clip: &VideoClip, cues: &[Cue]) -> EResult<VideoClip> {
    let frames = clip
        .frames
        .iter()
        .map(|frame| {
            let t_ms = (frame.pts_s * 1000.0) as u64;
            let active: Vec<&Cue> =
                cues.iter().filter(|c| t_ms >= c.start_ms && t_ms < c.end_ms).collect();
            let image = if active.is_empty() {
                frame.image.clone()
            } else {
                let text = active.iter().map(|c| c.text.as_str()).collect::<Vec<_>>().join(" ");
                burn_cue(&frame.image, &text)
            };
            Frame { image, pts_s: frame.pts_s }
        })
        .collect();
    clip.rebuild(clip.fps, frames)
}

// ---------------------------------------------------- native transcode

/// PNG sequence: (file name, bytes) per frame.
pub fn encode_png_sequence(clip: &VideoClip) -> EResult<Vec<(String, Vec<u8>)>> {
    clip.frames
        .iter()
        .enumerate()
        .map(|(i, f)| Ok((format!("frame_{:05}.png", i + 1), image::encode_png(&f.image)?)))
        .collect()
}
pub fn decode_png_sequence(files: &[&[u8]], fps: f64) -> EResult<VideoClip> {
    let frames = files
        .iter()
        .enumerate()
        .map(|(i, bytes)| {
            Ok(Frame { image: image::parse_png(bytes)?, pts_s: i as f64 / fps })
        })
        .collect::<EResult<Vec<_>>>()?;
    VideoClip::new(fps, frames)
}
pub fn encode_ppm_sequence(clip: &VideoClip) -> Vec<(String, Vec<u8>)> {
    clip.frames
        .iter()
        .enumerate()
        .map(|(i, f)| (format!("frame_{:05}.ppm", i + 1), image::encode_ppm(&f.image)))
        .collect()
}

/// Raw RGB24 (`-f rawvideo -pix_fmt rgb24`) encode/decode.
pub fn encode_raw_rgb24(clip: &VideoClip) -> Vec<u8> {
    let mut out = Vec::with_capacity(clip.frames.len() * (clip.width * clip.height * 3) as usize);
    for frame in &clip.frames {
        for p in &frame.image.pixels {
            out.extend_from_slice(p);
        }
    }
    out
}
pub fn decode_raw_rgb24(data: &[u8], width: u32, height: u32, fps: f64) -> EResult<VideoClip> {
    let frame_size = (width * height * 3) as usize;
    if frame_size == 0 || data.len() % frame_size != 0 || data.is_empty() {
        return Err(err("raw rgb24 data is not a whole number of frames"));
    }
    let frames = data
        .chunks_exact(frame_size)
        .enumerate()
        .map(|(i, chunk)| Frame {
            image: Image {
                width,
                height,
                pixels: chunk.chunks_exact(3).map(|p| [p[0], p[1], p[2]]).collect(),
            },
            pts_s: i as f64 / fps,
        })
        .collect();
    VideoClip::new(fps, frames)
}

/// YUV420P (BT.601 limited range) encode/decode — the pixel
/// format most codecs consume, converted natively.
pub fn encode_yuv420p(clip: &VideoClip) -> EResult<Vec<u8>> {
    if clip.width % 2 != 0 || clip.height % 2 != 0 {
        return Err(err("yuv420p needs even dimensions"));
    }
    let (w, h) = (clip.width as usize, clip.height as usize);
    let mut out = Vec::new();
    for frame in &clip.frames {
        let mut y_plane = vec![0u8; w * h];
        let mut u_plane = vec![0u8; (w / 2) * (h / 2)];
        let mut v_plane = vec![0u8; (w / 2) * (h / 2)];
        for yy in 0..h {
            for xx in 0..w {
                let p = frame.image.pixels[yy * w + xx];
                let (r, g, b) = (p[0] as f64, p[1] as f64, p[2] as f64);
                y_plane[yy * w + xx] =
                    (16.0 + 0.257 * r + 0.504 * g + 0.098 * b).round().clamp(16.0, 235.0) as u8;
                if xx % 2 == 0 && yy % 2 == 0 {
                    let idx = (yy / 2) * (w / 2) + xx / 2;
                    u_plane[idx] = (128.0 - 0.148 * r - 0.291 * g + 0.439 * b)
                        .round()
                        .clamp(16.0, 240.0) as u8;
                    v_plane[idx] = (128.0 + 0.439 * r - 0.368 * g - 0.071 * b)
                        .round()
                        .clamp(16.0, 240.0) as u8;
                }
            }
        }
        out.extend_from_slice(&y_plane);
        out.extend_from_slice(&u_plane);
        out.extend_from_slice(&v_plane);
    }
    Ok(out)
}
pub fn decode_yuv420p(data: &[u8], width: u32, height: u32, fps: f64) -> EResult<VideoClip> {
    if width % 2 != 0 || height % 2 != 0 {
        return Err(err("yuv420p needs even dimensions"));
    }
    let (w, h) = (width as usize, height as usize);
    let frame_size = w * h * 3 / 2;
    if frame_size == 0 || data.len() % frame_size != 0 || data.is_empty() {
        return Err(err("yuv420p data is not a whole number of frames"));
    }
    let mut frames = Vec::new();
    for (i, chunk) in data.chunks_exact(frame_size).enumerate() {
        let (y_plane, rest) = chunk.split_at(w * h);
        let (u_plane, v_plane) = rest.split_at((w / 2) * (h / 2));
        let mut pixels = vec![[0u8; 3]; w * h];
        for yy in 0..h {
            for xx in 0..w {
                let yv = y_plane[yy * w + xx] as f64;
                let uv = u_plane[(yy / 2) * (w / 2) + xx / 2] as f64;
                let vv = v_plane[(yy / 2) * (w / 2) + xx / 2] as f64;
                let r = 1.164 * (yv - 16.0) + 1.596 * (vv - 128.0);
                let g = 1.164 * (yv - 16.0) - 0.813 * (vv - 128.0) - 0.391 * (uv - 128.0);
                let b = 1.164 * (yv - 16.0) + 2.018 * (uv - 128.0);
                pixels[yy * w + xx] = [
                    r.round().clamp(0.0, 255.0) as u8,
                    g.round().clamp(0.0, 255.0) as u8,
                    b.round().clamp(0.0, 255.0) as u8,
                ];
            }
        }
        frames.push(Frame { image: Image { width, height, pixels }, pts_s: i as f64 / fps });
    }
    VideoClip::new(fps, frames)
}

/// Uncompressed AVI mux (DIB/BGR24 video + optional PCM audio),
/// RIFF layout from the public AVI specification. ffprobe and
/// players read it; it is the native "transcode to a playable
/// file" target that needs no codec.
pub fn mux_avi(clip: &VideoClip, audio: Option<&Wav>) -> EResult<Vec<u8>> {
    let (w, h) = (clip.width, clip.height);
    let row_bytes = ((w * 3 + 3) / 4) * 4; // DWORD-aligned rows
    let frame_bytes = (row_bytes * h) as usize;
    let fps = clip.fps;
    let usec_per_frame = (1_000_000.0 / fps).round() as u32;

    fn chunk(id: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(id);
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(payload);
        if payload.len() % 2 == 1 {
            out.push(0);
        }
        out
    }
    fn list(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut payload = kind.to_vec();
        payload.extend_from_slice(body);
        chunk(b"LIST", &payload)
    }
    let u32le = |v: u32| v.to_le_bytes().to_vec();
    let u16le = |v: u16| v.to_le_bytes().to_vec();

    // avih (56 bytes)
    let mut avih = Vec::new();
    avih.extend(u32le(usec_per_frame));
    avih.extend(u32le((frame_bytes as f64 * fps) as u32)); // max bytes/sec
    avih.extend(u32le(0)); // padding granularity
    avih.extend(u32le(0x10)); // AVIF_HASINDEX
    avih.extend(u32le(clip.frames.len() as u32));
    avih.extend(u32le(0)); // initial frames
    avih.extend(u32le(if audio.is_some() { 2 } else { 1 }));
    avih.extend(u32le(frame_bytes as u32)); // suggested buffer
    avih.extend(u32le(w));
    avih.extend(u32le(h));
    avih.extend(vec![0u8; 16]); // reserved
    // video strh (64 bytes) + strf BITMAPINFOHEADER (40)
    let mut vstrh = Vec::new();
    vstrh.extend_from_slice(b"vids");
    vstrh.extend_from_slice(b"DIB ");
    vstrh.extend(u32le(0)); // flags
    vstrh.extend(u16le(0)); // priority
    vstrh.extend(u16le(0)); // language
    vstrh.extend(u32le(0)); // initial frames
    vstrh.extend(u32le(1000)); // scale
    vstrh.extend(u32le((fps * 1000.0).round() as u32)); // rate
    vstrh.extend(u32le(0)); // start
    vstrh.extend(u32le(clip.frames.len() as u32)); // length
    vstrh.extend(u32le(frame_bytes as u32));
    vstrh.extend(u32le(0xFFFF_FFFF)); // quality
    vstrh.extend(u32le(0)); // sample size
    vstrh.extend(u16le(0));
    vstrh.extend(u16le(0));
    vstrh.extend(u16le(w as u16));
    vstrh.extend(u16le(h as u16));
    let mut vstrf = Vec::new();
    vstrf.extend(u32le(40));
    vstrf.extend(u32le(w));
    vstrf.extend(u32le(h)); // positive height = bottom-up
    vstrf.extend(u16le(1)); // planes
    vstrf.extend(u16le(24)); // bit count
    vstrf.extend(u32le(0)); // BI_RGB
    vstrf.extend(u32le(frame_bytes as u32));
    vstrf.extend(u32le(0));
    vstrf.extend(u32le(0));
    vstrf.extend(u32le(0));
    vstrf.extend(u32le(0));
    let mut strl_video = chunk(b"strh", &vstrh);
    strl_video.extend(chunk(b"strf", &vstrf));

    let mut hdrl_body = chunk(b"avih", &avih);
    hdrl_body.extend(list(b"strl", &strl_video));
    if let Some(wav) = audio {
        let block_align = wav.channels * 2;
        let mut astrh = Vec::new();
        astrh.extend_from_slice(b"auds");
        astrh.extend(u32le(1)); // handler: PCM
        astrh.extend(u32le(0));
        astrh.extend(u16le(0));
        astrh.extend(u16le(0));
        astrh.extend(u32le(0));
        astrh.extend(u32le(block_align as u32)); // scale
        astrh.extend(u32le(wav.sample_rate * block_align as u32)); // rate
        astrh.extend(u32le(0));
        astrh.extend(u32le(wav.frames() as u32));
        astrh.extend(u32le(0));
        astrh.extend(u32le(0xFFFF_FFFF));
        astrh.extend(u32le(block_align as u32));
        astrh.extend(vec![0u8; 8]); // rcFrame
        let mut astrf = Vec::new();
        astrf.extend(u16le(1)); // WAVE_FORMAT_PCM
        astrf.extend(u16le(wav.channels));
        astrf.extend(u32le(wav.sample_rate));
        astrf.extend(u32le(wav.sample_rate * block_align as u32));
        astrf.extend(u16le(block_align));
        astrf.extend(u16le(16));
        astrf.extend(u16le(0)); // cbSize
        let mut strl_audio = chunk(b"strh", &astrh);
        strl_audio.extend(chunk(b"strf", &astrf));
        hdrl_body.extend(list(b"strl", &strl_audio));
    }
    let hdrl = list(b"hdrl", &hdrl_body);

    // movi: interleaved 00db video chunks + 01wb audio chunks.
    let mut movi_body = Vec::new();
    let mut index: Vec<( [u8; 4], u32, u32, u32)> = Vec::new(); // id, flags, offset, size
    let audio_pcm: Vec<u8> = match audio {
        Some(wav) => {
            let mut pcm = Vec::with_capacity(wav.samples.len() * 2);
            for s in &wav.samples {
                let v = (s.clamp(-1.0, 1.0) * 32767.0).round() as i16;
                pcm.extend_from_slice(&v.to_le_bytes());
            }
            pcm
        }
        None => vec![],
    };
    let audio_per_frame = if clip.frames.is_empty() {
        0
    } else {
        audio_pcm.len() / clip.frames.len()
    };
    for (i, frame) in clip.frames.iter().enumerate() {
        // Audio slice for this frame first (interleave).
        if audio.is_some() && audio_per_frame > 0 {
            let start = i * audio_per_frame;
            let end = if i + 1 == clip.frames.len() {
                audio_pcm.len()
            } else {
                start + audio_per_frame
            };
            if end > start {
                let offset = movi_body.len() as u32 + 4; // relative to movi data start
                index.push((*b"01wb", 0, offset, (end - start) as u32));
                movi_body.extend(chunk(b"01wb", &audio_pcm[start..end]));
            }
        }
        let mut dib = Vec::with_capacity(frame_bytes);
        for row in (0..h).rev() {
            // bottom-up BGR
            let mut row_data = Vec::with_capacity(row_bytes as usize);
            for col in 0..w {
                let p = frame.image.pixels[(row * w + col) as usize];
                row_data.extend_from_slice(&[p[2], p[1], p[0]]);
            }
            row_data.resize(row_bytes as usize, 0);
            dib.extend_from_slice(&row_data);
        }
        let offset = movi_body.len() as u32 + 4;
        index.push((*b"00db", 0x10, offset, dib.len() as u32)); // AVIIF_KEYFRAME
        movi_body.extend(chunk(b"00db", &dib));
    }
    let movi = list(b"movi", &movi_body);
    // idx1
    let mut idx_body = Vec::new();
    for (id, flags, offset, size) in &index {
        idx_body.extend_from_slice(id);
        idx_body.extend(u32le(*flags));
        idx_body.extend(u32le(*offset));
        idx_body.extend(u32le(*size));
    }
    let idx1 = chunk(b"idx1", &idx_body);

    let mut body = Vec::new();
    body.extend_from_slice(b"AVI ");
    body.extend(hdrl);
    body.extend(movi);
    body.extend(idx1);
    let mut out = Vec::new();
    out.extend_from_slice(b"RIFF");
    out.extend(u32le(body.len() as u32));
    out.extend(body);
    Ok(out)
}

// ------------------------------------------------- wave 18 native filters
// Counterparts of FFmpeg filters that were engine-only in wave 17.
// Each is an own implementation of the equivalent operation, not
// FFmpeg's code and not a quality-parity claim; the graph registry
// labels the approximation where one exists.

/// `curves` equivalent: per-channel tone curve from control points
/// `(x, y)` in 0..=1, linearly interpolated (FFmpeg uses a spline;
/// the operation and endpoints match, mid-tones differ slightly).
/// Presets: `lighter`, `darker`, `increase_contrast`,
/// `decrease_contrast`, `negative`, `color_negative`, `cross_process`,
/// `vintage`, `linear_contrast`, `medium_contrast`, `strong_contrast`.
pub fn curves_preset(name: &str) -> Option<Vec<(f64, f64)>> {
    let pts: &[(f64, f64)] = match name {
        "lighter" => &[(0.0, 0.0), (0.5, 0.62), (1.0, 1.0)],
        "darker" => &[(0.0, 0.0), (0.5, 0.38), (1.0, 1.0)],
        "increase_contrast" | "medium_contrast" => {
            &[(0.0, 0.0), (0.25, 0.18), (0.75, 0.82), (1.0, 1.0)]
        }
        "strong_contrast" => &[(0.0, 0.0), (0.25, 0.10), (0.75, 0.90), (1.0, 1.0)],
        "decrease_contrast" => &[(0.0, 0.08), (0.5, 0.5), (1.0, 0.92)],
        "linear_contrast" => &[(0.0, 0.0), (1.0, 1.0)],
        "negative" | "color_negative" => &[(0.0, 1.0), (1.0, 0.0)],
        "cross_process" => &[(0.0, 0.05), (0.3, 0.25), (0.7, 0.85), (1.0, 0.95)],
        "vintage" => &[(0.0, 0.10), (0.5, 0.52), (1.0, 0.90)],
        _ => return None,
    };
    Some(pts.to_vec())
}

fn curve_lut(points: &[(f64, f64)]) -> EResult<[u8; 256]> {
    if points.len() < 2 {
        return Err(err("curves needs at least two control points"));
    }
    let mut pts = points.to_vec();
    pts.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    let mut lut = [0u8; 256];
    for (i, out) in lut.iter_mut().enumerate() {
        let x = i as f64 / 255.0;
        let y = if x <= pts[0].0 {
            pts[0].1
        } else if x >= pts[pts.len() - 1].0 {
            pts[pts.len() - 1].1
        } else {
            let seg = pts.windows(2).find(|w| x >= w[0].0 && x <= w[1].0).unwrap();
            let t = if seg[1].0 > seg[0].0 { (x - seg[0].0) / (seg[1].0 - seg[0].0) } else { 0.0 };
            seg[0].1 + t * (seg[1].1 - seg[0].1)
        };
        *out = (y.clamp(0.0, 1.0) * 255.0).round() as u8;
    }
    Ok(lut)
}

/// Apply master + optional per-channel curves (`curves` filter).
pub fn curves(
    image: &Image,
    master: &[(f64, f64)],
    red: Option<&[(f64, f64)]>,
    green: Option<&[(f64, f64)]>,
    blue: Option<&[(f64, f64)]>,
) -> EResult<Image> {
    let luts = [
        curve_lut(red.unwrap_or(master))?,
        curve_lut(green.unwrap_or(master))?,
        curve_lut(blue.unwrap_or(master))?,
    ];
    // Master applies after the channel curve when both are given.
    let master_lut = curve_lut(master)?;
    let mut out = image.clone();
    for p in &mut out.pixels {
        for c in 0..3 {
            let v = if [red, green, blue][c].is_some() {
                master_lut[luts[c][p[c] as usize] as usize]
            } else {
                luts[c][p[c] as usize]
            };
            p[c] = v;
        }
    }
    Ok(out)
}

/// `chromakey` equivalent alpha mask: 0 where the pixel matches
/// `key` within `similarity` (normalised RGB distance), 255 where
/// it is beyond `similarity + blend`, ramped between. Frames here
/// are RGB, so keying composites over a replacement colour (or a
/// background image via [`chromakey_over`]); the mask itself is the
/// exact alpha a caller can mux elsewhere.
pub fn chromakey_alpha(image: &Image, key: [u8; 3], similarity: f64, blend: f64) -> Vec<u8> {
    let sim = similarity.clamp(0.0, 1.0);
    let blend = blend.clamp(0.0, 1.0).max(1e-6);
    image
        .pixels
        .iter()
        .map(|p| {
            let d = (0..3)
                .map(|c| {
                    let diff = (p[c] as f64 - key[c] as f64) / 255.0;
                    diff * diff
                })
                .sum::<f64>()
                .sqrt()
                / 3f64.sqrt();
            if d <= sim {
                0
            } else if d >= sim + blend {
                255
            } else {
                (((d - sim) / blend) * 255.0).round() as u8
            }
        })
        .collect()
}

/// Key `image` over `background` (same size) or a solid colour.
pub fn chromakey_over(
    image: &Image,
    background: Option<&Image>,
    solid: [u8; 3],
    key: [u8; 3],
    similarity: f64,
    blend: f64,
) -> EResult<Image> {
    if let Some(bg) = background {
        if bg.width != image.width || bg.height != image.height {
            return Err(err("chromakey background must match frame size"));
        }
    }
    let alpha = chromakey_alpha(image, key, similarity, blend);
    let mut out = image.clone();
    for (i, p) in out.pixels.iter_mut().enumerate() {
        let a = alpha[i] as f64 / 255.0;
        let bg = background.map(|b| b.pixels[i]).unwrap_or(solid);
        for c in 0..3 {
            p[c] = (p[c] as f64 * a + bg[c] as f64 * (1.0 - a)).round() as u8;
        }
    }
    Ok(out)
}

/// A parsed `.cube` 3D LUT (`lut3d` filter input).
#[derive(Debug, Clone, PartialEq)]
pub struct CubeLut {
    pub size: usize,
    /// RGB triples, red varying fastest (the .cube order).
    pub entries: Vec<[f64; 3]>,
}

pub fn parse_cube_lut(text: &str) -> EResult<CubeLut> {
    let mut size = 0usize;
    let mut entries: Vec<[f64; 3]> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        match parts.next().unwrap_or("") {
            "LUT_3D_SIZE" => {
                size = parts
                    .next()
                    .and_then(|v| v.parse().ok())
                    .ok_or_else(|| err("lut3d: bad LUT_3D_SIZE"))?;
            }
            "TITLE" | "LUT_1D_SIZE" | "DOMAIN_MIN" | "DOMAIN_MAX" => continue,
            first => {
                let r: f64 = first
                    .parse()
                    .map_err(|_| err(format!("lut3d: unrecognised .cube line '{line}'")))?;
                let g: f64 = parts.next().and_then(|v| v.parse().ok()).ok_or_else(|| err("lut3d: truncated entry"))?;
                let b: f64 = parts.next().and_then(|v| v.parse().ok()).ok_or_else(|| err("lut3d: truncated entry"))?;
                entries.push([r, g, b]);
            }
        }
    }
    if size < 2 || entries.len() != size * size * size {
        return Err(err(format!(
            "lut3d: LUT_3D_SIZE {size} needs {} entries, got {}",
            size * size * size,
            entries.len()
        )));
    }
    Ok(CubeLut { size, entries })
}

/// Apply a 3D LUT with trilinear interpolation (`lut3d` equivalent;
/// FFmpeg's default interpolation is tetrahedral — same operation,
/// marginally different values between lattice points).
pub fn apply_lut3d(image: &Image, lut: &CubeLut) -> Image {
    let n = lut.size;
    let at = |r: usize, g: usize, b: usize| lut.entries[(b * n + g) * n + r];
    let mut out = image.clone();
    for p in &mut out.pixels {
        let mut lo = [0usize; 3];
        let mut frac = [0f64; 3];
        for c in 0..3 {
            let x = p[c] as f64 / 255.0 * (n - 1) as f64;
            lo[c] = (x.floor() as usize).min(n - 2);
            frac[c] = x - lo[c] as f64;
        }
        for c in 0..3 {
            let mut v = 0.0;
            for dr in 0..2 {
                for dg in 0..2 {
                    for db in 0..2 {
                        let w = [dr, dg, db]
                            .iter()
                            .enumerate()
                            .map(|(i, &d)| if d == 1 { frac[i] } else { 1.0 - frac[i] })
                            .product::<f64>();
                        v += w * at(lo[0] + dr, lo[1] + dg, lo[2] + db)[c];
                    }
                }
            }
            p[c] = (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        }
    }
    out
}

/// `hqdn3d` equivalent: edge-preserving spatial smoothing plus
/// temporal blending against the previous frame. `strength` 0..=1
/// scales both; a pixel far from its neighbourhood mean (an edge)
/// is kept, flat noisy areas are averaged.
pub fn hqdn3d_clip(clip: &VideoClip, strength: f64) -> EResult<VideoClip> {
    let s = strength.clamp(0.0, 1.0);
    let mut prev: Option<Image> = None;
    let mut frames = Vec::with_capacity(clip.frames.len());
    for frame in &clip.frames {
        let blurred = box_blur(&frame.image, 1);
        let mut img = frame.image.clone();
        for (i, p) in img.pixels.iter_mut().enumerate() {
            for c in 0..3 {
                let orig = frame.image.pixels[i][c] as f64;
                let mean = blurred.pixels[i][c] as f64;
                let edge = ((orig - mean).abs() / 64.0).min(1.0);
                let spatial = orig + (mean - orig) * s * (1.0 - edge);
                let temporal = prev
                    .as_ref()
                    .map(|pr| pr.pixels[i][c] as f64)
                    .unwrap_or(spatial);
                let v = spatial + (temporal - spatial) * 0.5 * s * (1.0 - edge);
                p[c] = v.round().clamp(0.0, 255.0) as u8;
            }
        }
        prev = Some(img.clone());
        frames.push(Frame { image: img, pts_s: frame.pts_s });
    }
    VideoClip::new(clip.fps, frames)
}

/// `nlmeans` equivalent (small-image non-local means): each pixel
/// is a weighted average of neighbours whose 3x3 patch resembles
/// its own. O(w*h*search^2*patch) — intended for stills/short
/// clips at moderate sizes, refused above 512x512 to stay bounded.
pub fn nlmeans(image: &Image, strength: f64, search_radius: u32) -> EResult<Image> {
    if image.width > 512 || image.height > 512 {
        return Err(err("nlmeans native equivalent is bounded to 512x512; downscale first or route to ffmpeg (labelled engine-driven)"));
    }
    let (w, h) = (image.width as i32, image.height as i32);
    let r = search_radius.clamp(1, 5) as i32;
    let h2 = (strength.clamp(0.1, 50.0) * 4.0).powi(2);
    let px = |x: i32, y: i32| image.pixels[(y.clamp(0, h - 1) * w + x.clamp(0, w - 1)) as usize];
    let mut out = image.clone();
    for y in 0..h {
        for x in 0..w {
            let mut sum = [0f64; 3];
            let mut wsum = 0f64;
            for dy in -r..=r {
                for dx in -r..=r {
                    let mut dist = 0f64;
                    for py in -1..=1 {
                        for pxx in -1..=1 {
                            let a = px(x + pxx, y + py);
                            let b = px(x + dx + pxx, y + dy + py);
                            for c in 0..3 {
                                let d = a[c] as f64 - b[c] as f64;
                                dist += d * d;
                            }
                        }
                    }
                    let weight = (-dist / (27.0 * h2)).exp();
                    let q = px(x + dx, y + dy);
                    for c in 0..3 {
                        sum[c] += weight * q[c] as f64;
                    }
                    wsum += weight;
                }
            }
            let p = &mut out.pixels[(y * w + x) as usize];
            for c in 0..3 {
                p[c] = (sum[c] / wsum).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    Ok(out)
}

/// `deshake` equivalent: estimate each frame's integer translation
/// against its predecessor by exhaustive SAD search, smooth the
/// trajectory (moving average), then shift frames back by the
/// shake component and crop the `margin` border. Translation-only;
/// rotation/rolling-shutter correction stays engine work.
pub fn deshake_clip(clip: &VideoClip, margin: u32, search: i32) -> EResult<VideoClip> {
    let (w, h) = (clip.width as i32, clip.height as i32);
    if margin * 2 >= clip.width || margin * 2 >= clip.height {
        return Err(err("deshake margin must leave a positive frame"));
    }
    let luma = |img: &Image, x: i32, y: i32| -> i32 {
        let p = img.pixels[(y.clamp(0, h - 1) * w + x.clamp(0, w - 1)) as usize];
        (p[0] as i32 + p[1] as i32 + p[2] as i32) / 3
    };
    // Cumulative position of each frame relative to the first.
    let mut pos: Vec<(i32, i32)> = vec![(0, 0)];
    for i in 1..clip.frames.len() {
        let (a, b) = (&clip.frames[i - 1].image, &clip.frames[i].image);
        let mut best = (i64::MAX, 0i32, 0i32);
        for dy in -search..=search {
            for dx in -search..=search {
                let mut sad = 0i64;
                let mut y = margin as i32 + search;
                while y < h - margin as i32 - search {
                    let mut x = margin as i32 + search;
                    while x < w - margin as i32 - search {
                        sad += (luma(a, x, y) - luma(b, x + dx, y + dy)).abs() as i64;
                        x += 4;
                    }
                    y += 4;
                }
                if sad < best.0 {
                    best = (sad, dx, dy);
                }
            }
        }
        let prev = pos[i - 1];
        pos.push((prev.0 + best.1, prev.1 + best.2));
    }
    // Smoothed trajectory (window 5); correction = smoothed - actual.
    let smoothed: Vec<(f64, f64)> = (0..pos.len())
        .map(|i| {
            let lo = i.saturating_sub(2);
            let hi = (i + 3).min(pos.len());
            let n = (hi - lo) as f64;
            (
                pos[lo..hi].iter().map(|p| p.0 as f64).sum::<f64>() / n,
                pos[lo..hi].iter().map(|p| p.1 as f64).sum::<f64>() / n,
            )
        })
        .collect();
    let (ow, oh) = (clip.width - margin * 2, clip.height - margin * 2);
    let frames = clip
        .frames
        .iter()
        .enumerate()
        .map(|(i, frame)| {
            let cx = (smoothed[i].0 - pos[i].0 as f64).round() as i32;
            let cy = (smoothed[i].1 - pos[i].1 as f64).round() as i32;
            let mut img = Image::new(ow, oh, [0, 0, 0]).unwrap();
            for y in 0..oh as i32 {
                for x in 0..ow as i32 {
                    let sx = (x + margin as i32 + cx).clamp(0, w - 1);
                    let sy = (y + margin as i32 + cy).clamp(0, h - 1);
                    img.pixels[(y * ow as i32 + x) as usize] =
                        frame.image.pixels[(sy * w + sx) as usize];
                }
            }
            Frame { image: img, pts_s: frame.pts_s }
        })
        .collect();
    VideoClip::new(clip.fps, frames)
}

/// `zscale` equivalent subset: resize plus Reinhard tonemap with
/// exposure (the common HDR->SDR use). True zimg primaries/matrix
/// conversion stays engine work and is labelled as such.
pub fn zscale_tonemap_clip(
    clip: &VideoClip,
    width: u32,
    height: u32,
    exposure: f64,
) -> EResult<VideoClip> {
    let scaled = scale_clip(clip, width, height)?;
    map_frames(&scaled, &|img| {
        let mut out = img.clone();
        for p in &mut out.pixels {
            for c in 0..3 {
                let v = p[c] as f64 / 255.0 * exposure.max(0.01);
                p[c] = ((v / (1.0 + v)).powf(1.0 / 2.2) * 255.0).round().clamp(0.0, 255.0) as u8;
            }
        }
        Ok(out)
    })
}

/// Scale a clip (`scale` filter core).
pub fn scale_clip(clip: &VideoClip, width: u32, height: u32) -> EResult<VideoClip> {
    map_frames(clip, &|img| image::resize(img, width, height, ResizeMode::Bilinear))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn moving_square_clip() -> VideoClip {
        // 64x48, white 10x10 square moving right 4 px/frame.
        let frames = (0..5)
            .map(|i| {
                let mut img = Image::new(64, 48, [0, 0, 0]).unwrap();
                for y in 19..29 {
                    for x in (4 + i * 4)..(14 + i * 4) {
                        img.pixels[y * 64 + x] = [255, 255, 255];
                    }
                }
                Frame { image: img, pts_s: i as f64 / 10.0 }
            })
            .collect();
        VideoClip::new(10.0, frames).unwrap()
    }

    fn white_centroid_x(image: &Image) -> f64 {
        let mut sum = 0f64;
        let mut n = 0f64;
        for y in 0..image.height {
            for x in 0..image.width {
                if image.pixels[(y * image.width + x) as usize][0] > 128 {
                    sum += x as f64;
                    n += 1.0;
                }
            }
        }
        if n == 0.0 { -1.0 } else { sum / n }
    }

    #[test]
    fn motion_interpolation_moves_the_square() {
        let clip = moving_square_clip();
        let a = &clip.frames[0].image;
        let b = &clip.frames[1].image;
        let mid = interpolate_pair(a, b, 0.5, InterpolateMode::Motion).unwrap();
        let (ca, cm, cb) = (white_centroid_x(a), white_centroid_x(&mid), white_centroid_x(b));
        assert!(cm > ca + 0.5 && cm < cb - 0.5, "centroids {ca} {cm} {cb}");
        let up = interpolate_clip(&clip, 20.0, InterpolateMode::Motion).unwrap();
        assert_eq!(up.frames.len(), 9);
        let blend = interpolate_clip(&clip, 20.0, InterpolateMode::Blend).unwrap();
        assert_eq!(blend.frames.len(), 9);
    }

    #[test]
    fn clip_edits_and_transcode_roundtrips() {
        let clip = moving_square_clip();
        assert_eq!(trim_clip(&clip, 0.1, 0.4).unwrap().frames.len(), 3);
        assert_eq!(concat_clips(&[clip.clone(), clip.clone()]).unwrap().frames.len(), 10);
        assert_eq!(xfade_clips(&clip, &clip, 0.2).unwrap().frames.len(), 8);
        assert_eq!(fps_convert(&clip, 20.0).unwrap().frames.len(), 10);
        assert!((retime_clip(&clip, 2.0).unwrap().fps - 5.0).abs() < 0.01);
        let thumb = thumbnail_at(&clip, 0.2, Some(32)).unwrap();
        assert_eq!(thumb.width, 32);
        // PNG sequence roundtrip.
        let pngs = encode_png_sequence(&clip).unwrap();
        let refs: Vec<&[u8]> = pngs.iter().map(|(_, b)| b.as_slice()).collect();
        assert_eq!(decode_png_sequence(&refs, 10.0).unwrap().frames.len(), 5);
        // Raw + YUV roundtrips.
        let raw = encode_raw_rgb24(&clip);
        assert_eq!(decode_raw_rgb24(&raw, 64, 48, 10.0).unwrap().frames.len(), 5);
        let yuv = encode_yuv420p(&clip).unwrap();
        let back = decode_yuv420p(&yuv, 64, 48, 10.0).unwrap();
        assert!(white_centroid_x(&back.frames[0].image) > 0.0);
        // AVI mux + native probe.
        let avi = mux_avi(&clip, None).unwrap();
        let probe = crate::native_media::probe_media(&avi).unwrap();
        assert_eq!(probe.format, "avi");
        assert_eq!(probe.streams[0].width, Some(64));
        // Subtitle burn changes pixels in the caption area.
        let cues = vec![Cue { start_ms: 0, end_ms: 500, text: "HELLO WORLD".into() }];
        let burned = burn_subtitles(&clip, &cues).unwrap();
        assert_ne!(burned.frames[0].image.pixels, clip.frames[0].image.pixels);
        assert!(scene_cuts(&clip, 0.9).is_empty());
    }
}
