//! Multi-round-3 Round H: object removal (native Rust,
//! classical inpaint — no model, no weights).
//!
//! Caller supplies a mask (rect / ellipse / mask image),
//! optionally moving with a tracked point (Round G tracker or
//! a caller track). Fill is classical and labelled:
//! 1. temporal fill — a masked pixel copies the same pixel
//!    from the nearest frames where it is unmasked (works
//!    when the object/mask moves and background is revealed);
//! 2. diffusion fill (fast-marching boundary-inward average,
//!    Telea-style approximation) for whatever temporal fill
//!    cannot see — smooths over texture, does not invent it.
//! Feather blends the filled region back into the original
//! at the mask edge.
//!
//! Actions: `remove` (mask + temporal/patch), `delogo`
//! (ffmpeg delogo interpolation for a static box, or
//! removelogo with a caller mask image), `wire` (thin
//! rect/line mask, patch fill — wire/logo scratch removal).
//!
//! Honest limits: large masks over detailed texture smear;
//! a static object that never reveals its background gets
//! diffusion fill only; moving-camera parallax breaks the
//! same-pixel temporal assumption (labelled in notes).

use crate::driver_common::{check_input_output, run_with_timeout, DriverError};
use crate::frameio::{decode_clip, encode_clip, inp, probe};
use crate::tracker::{track_gray, FrameTrack, TrackParams, TrackPoint};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::BinaryHeap;
use std::path::PathBuf;

type Result<T> = std::result::Result<T, DriverError>;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InpaintRequest {
    /// remove | delogo | wire
    pub action: String,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub output: String,
    /// rect | ellipse | image
    #[serde(default)]
    pub mask_kind: String,
    /// Mask box, normalised 0..=1 (x, y = top-left).
    #[serde(default)]
    pub mask_x: f64,
    #[serde(default)]
    pub mask_y: f64,
    #[serde(default)]
    pub mask_w: f64,
    #[serde(default)]
    pub mask_h: f64,
    /// Mask image (white = remove) for mask_kind=image / delogo.
    #[serde(default)]
    pub mask_path: Option<String>,
    /// temporal | patch | auto (default auto = temporal then patch)
    #[serde(default)]
    pub method: String,
    /// Edge feather px at working res (0 = 4).
    #[serde(default)]
    pub feather: u32,
    /// Track this point and move the mask centre with it.
    #[serde(default)]
    pub point: Option<TrackPoint>,
    /// Caller track (mask centre = point 0) instead of tracking.
    #[serde(default)]
    pub track: Vec<FrameTrack>,
    /// Working-size caps (0 = 960x540).
    #[serde(default)]
    pub max_width: u32,
    #[serde(default)]
    pub max_height: u32,
}

impl Default for InpaintRequest {
    fn default() -> Self {
        Self {
            action: "remove".into(),
            source: None,
            output: String::new(),
            mask_kind: String::new(),
            mask_x: 0.0,
            mask_y: 0.0,
            mask_w: 0.0,
            mask_h: 0.0,
            mask_path: None,
            method: String::new(),
            feather: 0,
            point: None,
            track: Vec::new(),
            max_width: 0,
            max_height: 0,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct InpaintResult {
    pub action: String,
    pub output: String,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u64,
    pub frames: usize,
    pub verified: bool,
    /// Mean masked pixels per frame.
    pub masked_pixels: usize,
    /// % of masked pixels filled temporally (rest diffusion).
    pub temporal_percent: f64,
    pub method: String,
    pub notes: Vec<String>,
}

// ------------------------------------------------------------- fill core

/// Diffusion (fast-marching) fill of masked pixels in one RGB
/// frame, in place. Boundary pixels fill first from known
/// neighbours, so structure propagates inward.
pub fn diffusion_fill(frame: &mut [u8], w: usize, h: usize, mask: &[bool]) {
    #[derive(PartialEq)]
    struct Item {
        dist: f32,
        idx: usize,
    }
    impl Eq for Item {}
    impl PartialOrd for Item {
        fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
            Some(self.cmp(other))
        }
    }
    impl Ord for Item {
        fn cmp(&self, other: &Self) -> Ordering {
            // Min-heap by distance.
            other.dist.partial_cmp(&self.dist).unwrap_or(Ordering::Equal)
        }
    }
    let n = w * h;
    let mut dist = vec![f32::INFINITY; n];
    let mut known: Vec<bool> = mask.iter().map(|m| !m).collect();
    for i in 0..n {
        if known[i] {
            dist[i] = 0.0;
        }
    }
    let mut heap = BinaryHeap::new();
    for i in 0..n {
        if mask[i] {
            let (x, y) = (i % w, i / w);
            let border = (x > 0 && !mask[i - 1])
                || (x + 1 < w && !mask[i + 1])
                || (y > 0 && !mask[i - w])
                || (y + 1 < h && !mask[i + w]);
            if border {
                dist[i] = 1.0;
                heap.push(Item { dist: 1.0, idx: i });
            }
        }
    }
    while let Some(Item { dist: d, idx: i }) = heap.pop() {
        if known[i] || d > dist[i] + 0.001 {
            continue;
        }
        let (x, y) = (i % w, i / w);
        // Fill from known neighbours (weighted by 1/dist).
        let mut acc = [0f32; 3];
        let mut wsum = 0f32;
        for (nx, ny) in [
            (x.wrapping_sub(1), y),
            (x + 1, y),
            (x, y.wrapping_sub(1)),
            (x, y + 1),
        ] {
            if nx < w && ny < h {
                let ni = ny * w + nx;
                if known[ni] {
                    let weight = 1.0 / (1.0 + dist[ni]);
                    for c in 0..3 {
                        acc[c] += frame[ni * 3 + c] as f32 * weight;
                    }
                    wsum += weight;
                }
            }
        }
        if wsum > 0.0 {
            for c in 0..3 {
                frame[i * 3 + c] = (acc[c] / wsum).round() as u8;
            }
        }
        known[i] = true;
        for (nx, ny) in [
            (x.wrapping_sub(1), y),
            (x + 1, y),
            (x, y.wrapping_sub(1)),
            (x, y + 1),
        ] {
            if nx < w && ny < h {
                let ni = ny * w + nx;
                if !known[ni] && dist[ni] > d + 1.0 {
                    dist[ni] = d + 1.0;
                    heap.push(Item { dist: d + 1.0, idx: ni });
                }
            }
        }
    }
}

/// Box-blur a mask into feather alpha 0..=1 (radius px).
fn feather_alpha(mask: &[bool], w: usize, h: usize, radius: usize) -> Vec<f32> {
    let mut cur: Vec<f32> = mask.iter().map(|m| if *m { 1.0 } else { 0.0 }).collect();
    if radius == 0 {
        return cur;
    }
    let r = radius as i32;
    // Two separable box passes (horizontal then vertical).
    for _ in 0..2 {
        let mut next = vec![0f32; w * h];
        for y in 0..h {
            for x in 0..w {
                let mut acc = 0f32;
                let mut count = 0f32;
                for dx in -r..=r {
                    let sx = x as i32 + dx;
                    if sx >= 0 && sx < w as i32 {
                        acc += cur[y * w + sx as usize];
                        count += 1.0;
                    }
                }
                next[y * w + x] = acc / count;
            }
        }
        cur = next;
        let mut next = vec![0f32; w * h];
        for y in 0..h {
            for x in 0..w {
                let mut acc = 0f32;
                let mut count = 0f32;
                for dy in -r..=r {
                    let sy = y as i32 + dy;
                    if sy >= 0 && sy < h as i32 {
                        acc += cur[sy as usize * w + x];
                        count += 1.0;
                    }
                }
                next[y * w + x] = acc / count;
            }
        }
        cur = next;
    }
    cur
}

fn build_mask(
    req: &InpaintRequest,
    w: usize,
    h: usize,
    centre: Option<(f32, f32)>,
    image_mask: Option<&[bool]>,
    base_centre: Option<(f32, f32)>,
) -> Vec<bool> {
    let mut mask = vec![false; w * h];
    match req.mask_kind.trim().to_ascii_lowercase().as_str() {
        "image" => {
            if let Some(img) = image_mask {
                // Shift by track delta from the base centre.
                let (dx, dy) = match (centre, base_centre) {
                    (Some(c), Some(b)) => ((c.0 - b.0).round() as i32, (c.1 - b.1).round() as i32),
                    _ => (0, 0),
                };
                for y in 0..h as i32 {
                    for x in 0..w as i32 {
                        let (sx, sy) = (x - dx, y - dy);
                        if sx >= 0 && sy >= 0 && sx < w as i32 && sy < h as i32 {
                            mask[y as usize * w + x as usize] =
                                img[sy as usize * w + sx as usize];
                        }
                    }
                }
            }
        }
        kind => {
            let mw = (req.mask_w * w as f64) as f32;
            let mh = (req.mask_h * h as f64) as f32;
            let (cx, cy) = centre.unwrap_or((
                (req.mask_x + req.mask_w / 2.0) as f32 * w as f32,
                (req.mask_y + req.mask_h / 2.0) as f32 * h as f32,
            ));
            let (x0, y0) = (cx - mw / 2.0, cy - mh / 2.0);
            for y in 0..h {
                for x in 0..w {
                    let inside = if kind == "ellipse" {
                        let dx = (x as f32 - cx) / (mw / 2.0).max(1.0);
                        let dy = (y as f32 - cy) / (mh / 2.0).max(1.0);
                        dx * dx + dy * dy <= 1.0
                    } else {
                        (x as f32) >= x0 && (x as f32) < x0 + mw && (y as f32) >= y0 && (y as f32) < y0 + mh
                    };
                    mask[y * w + x] = inside;
                }
            }
        }
    }
    mask
}

fn decode_mask_image(path: &PathBuf, w: u32, h: u32) -> Result<Vec<bool>> {
    use std::io::Read;
    use std::process::{Command, Stdio};
    let mut child = Command::new("ffmpeg")
        .args([
            "-v", "error", "-i",
        ])
        .arg(path)
        .args([
            "-frames:v", "1",
            "-vf", &format!("scale={w}:{h},format=gray"),
            "-f", "rawvideo", "-pix_fmt", "gray", "pipe:1",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| DriverError::MissingTool(format!("ffmpeg: {e}")))?;
    let mut buf = Vec::new();
    if let Some(stdout) = child.stdout.as_mut() {
        let _ = stdout.read_to_end(&mut buf);
    }
    let status = child.wait().map_err(|e| inp(format!("ffmpeg mask: {e}")))?;
    if !status.success() || buf.len() < (w * h) as usize {
        return Err(DriverError::FfmpegError(format!(
            "mask image {} did not decode to {w}x{h} gray",
            path.display()
        )));
    }
    Ok(buf[..(w * h) as usize].iter().map(|v| *v > 127).collect())
}

fn validate(req: &InpaintRequest) -> Result<()> {
    for (n, v) in [
        ("mask_x", req.mask_x),
        ("mask_y", req.mask_y),
        ("mask_w", req.mask_w),
        ("mask_h", req.mask_h),
    ] {
        if !(0.0..=1.0).contains(&v) {
            return Err(inp(format!("{n} {v} outside 0..=1")));
        }
    }
    if req.feather > 64 {
        return Err(inp(format!("feather {} too large (max 64)", req.feather)));
    }
    if let Some(p) = &req.point {
        if !(0.0..=1.0).contains(&p.x) || !(0.0..=1.0).contains(&p.y) {
            return Err(inp("point outside 0..=1"));
        }
    }
    Ok(())
}

pub fn run_inpaint(req: &InpaintRequest) -> Result<InpaintResult> {
    validate(req)?;
    let source = req
        .source
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| inp(format!("inpaint action {:?} needs source", req.action)))?;
    if !source.is_file() {
        return Err(inp(format!("source not found: {}", source.display())));
    }
    if req.output.trim().is_empty() {
        return Err(inp(format!("inpaint action {:?} needs output", req.action)));
    }
    let output = PathBuf::from(&req.output);
    check_input_output(&source, &output)?;
    let action = req.action.trim().to_ascii_lowercase();

    if action == "delogo" {
        return run_delogo(req, &source, &output);
    }
    if action != "remove" && action != "wire" {
        return Err(inp(format!(
            "unknown inpaint action {:?} (remove|delogo|wire)",
            req.action
        )));
    }
    let mask_kind = if req.mask_kind.trim().is_empty() {
        if req.mask_path.is_some() { "image" } else { "rect" }.to_string()
    } else {
        req.mask_kind.trim().to_ascii_lowercase()
    };
    if !["rect", "ellipse", "image"].contains(&mask_kind.as_str()) {
        return Err(inp(format!("unknown mask_kind {:?} (rect|ellipse|image)", req.mask_kind)));
    }
    if mask_kind != "image" && (req.mask_w <= 0.0 || req.mask_h <= 0.0) {
        return Err(inp("mask_w/mask_h must be > 0 (normalised) for rect/ellipse masks"));
    }
    let method = match req.method.trim().to_ascii_lowercase().as_str() {
        "" | "auto" => "auto",
        "temporal" => "temporal",
        "patch" | "diffusion" => "patch",
        other => return Err(inp(format!("unknown method {other:?} (auto|temporal|patch)"))),
    };

    let max_w = if req.max_width == 0 { 960 } else { req.max_width };
    let max_h = if req.max_height == 0 { 540 } else { req.max_height };
    let mut clip = decode_clip(&source, max_w, max_h)?;
    let (w, h) = (clip.width as usize, clip.height as usize);
    let n_frames = clip.frames.len();

    let image_mask = if mask_kind == "image" {
        let p = req
            .mask_path
            .as_deref()
            .map(PathBuf::from)
            .ok_or_else(|| inp("mask_kind=image needs mask_path"))?;
        if !p.is_file() {
            return Err(inp(format!("mask not found: {}", p.display())));
        }
        Some(decode_mask_image(&p, clip.width, clip.height)?)
    } else {
        None
    };

    // Mask centres per frame (tracked / caller / static).
    let mut centres: Vec<Option<(f32, f32)>> = vec![None; n_frames];
    let mut tracked_note = String::new();
    if !req.track.is_empty() {
        if req.track.len() != n_frames {
            return Err(inp(format!(
                "caller track {} frames vs clip {} frames",
                req.track.len(),
                n_frames
            )));
        }
        for (i, f) in req.track.iter().enumerate() {
            if let Some(p) = f.points.first() {
                centres[i] = Some((p.x as f32 * (w - 1) as f32, p.y as f32 * (h - 1) as f32));
            }
        }
        tracked_note = "mask follows caller track".into();
    } else if let Some(point) = &req.point {
        let gray: Vec<Vec<u8>> = clip.frames.iter().map(|f| crate::frameio::rgb_to_gray(f)).collect();
        let init = [(point.x as f32 * (w - 1) as f32, point.y as f32 * (h - 1) as f32)];
        let params = TrackParams { patch: 31, radius: 48, min_confidence: 0.55, update_template: false };
        let tracked = track_gray(&gray, w, h, &init, &params)?;
        for (i, row) in tracked.iter().enumerate() {
            centres[i] = Some((row[0].0, row[0].1));
        }
        tracked_note = "mask follows NCC-tracked point".into();
    }
    let base_centre = centres.first().copied().flatten();

    let mut req2 = req.clone();
    req2.mask_kind = mask_kind.clone();
    let masks: Vec<Vec<bool>> = (0..n_frames)
        .map(|i| build_mask(&req2, w, h, centres[i], image_mask.as_deref(), base_centre))
        .collect();
    let masked_total: usize = masks.iter().map(|m| m.iter().filter(|b| **b).count()).sum();
    if masked_total == 0 {
        return Err(inp("mask covers no pixels at working size"));
    }

    let original = clip.frames.clone();
    let feather = if req.feather == 0 { 4 } else { req.feather } as usize;
    let mut temporal_filled = 0usize;
    for i in 0..n_frames {
        let mask = &masks[i];
        let mut filled = original[i].clone();
        let mut remaining = mask.clone();
        if method != "patch" {
            // Temporal: nearest unmasked same pixel in time.
            for px in 0..w * h {
                if !mask[px] {
                    continue;
                }
                let mut found: Option<(usize, usize)> = None; // (dist, frame)
                for d in 1..n_frames {
                    if i >= d && !masks[i - d][px] {
                        found = Some((d, i - d));
                        break;
                    }
                    if i + d < n_frames && !masks[i + d][px] {
                        found = Some((d, i + d));
                        break;
                    }
                }
                if let Some((_, src)) = found {
                    filled[px * 3..px * 3 + 3]
                        .copy_from_slice(&original[src][px * 3..px * 3 + 3]);
                    remaining[px] = false;
                    temporal_filled += 1;
                }
            }
        }
        if remaining.iter().any(|b| *b) {
            diffusion_fill(&mut filled, w, h, &remaining);
        }
        // Feather composite over the original.
        let alpha = feather_alpha(mask, w, h, feather);
        let frame = &mut clip.frames[i];
        for px in 0..w * h {
            let a = alpha[px];
            if a > 0.0 {
                for c in 0..3 {
                    frame[px * 3 + c] = (filled[px * 3 + c] as f32 * a
                        + original[i][px * 3 + c] as f32 * (1.0 - a))
                        .round() as u8;
                }
            }
        }
    }

    let audio = if clip.has_audio { Some(source.as_path()) } else { None };
    encode_clip(&clip.frames, clip.width, clip.height, clip.fps, &output, audio)?;
    let out_probe = probe(&output)?;
    let temporal_percent = if masked_total > 0 {
        temporal_filled as f64 * 100.0 / masked_total as f64
    } else {
        0.0
    };
    let mut notes = vec![
        "classical inpaint (temporal same-pixel fill + diffusion), no model — detailed texture under large masks smears".into(),
        format!("working size {}x{} (source {}x{})", clip.width, clip.height, clip.source_width, clip.source_height),
    ];
    if !tracked_note.is_empty() {
        notes.push(tracked_note);
    }
    if action == "wire" {
        notes.push("wire mode: thin mask, patch/temporal fill".into());
    }
    Ok(InpaintResult {
        action: req.action.clone(),
        output: output.display().to_string(),
        width: clip.width,
        height: clip.height,
        duration_ms: clip.duration_ms,
        frames: n_frames,
        verified: out_probe.width == clip.width
            && (out_probe.duration_ms as i64 - clip.duration_ms as i64).abs() <= 400,
        masked_pixels: masked_total / n_frames.max(1),
        temporal_percent,
        method: method.into(),
        notes,
    })
}

fn run_delogo(req: &InpaintRequest, source: &PathBuf, output: &PathBuf) -> Result<InpaintResult> {
    let p = probe(source)?;
    if p.width == 0 {
        return Err(DriverError::Unsupported(format!("no video stream in {}", source.display())));
    }
    let filter = if let Some(mask) = &req.mask_path {
        let mp = PathBuf::from(mask);
        if !mp.is_file() {
            return Err(inp(format!("mask not found: {mask}")));
        }
        // removelogo takes the mask as a filter option file.
        let esc = mask
            .replace('\\', "\\\\\\\\")
            .replace(':', "\\\\:")
            .replace('\'', "\\\\'")
            .replace(',', "\\\\,")
            .replace(';', "\\\\;")
            .replace('[', "\\\\[")
            .replace(']', "\\\\]");
        format!("removelogo=f={esc}")
    } else {
        if req.mask_w <= 0.0 || req.mask_h <= 0.0 {
            return Err(inp("delogo needs mask_x/mask_y/mask_w/mask_h (normalised) or mask_path"));
        }
        let x = (req.mask_x * p.width as f64).round() as u32;
        let y = (req.mask_y * p.height as f64).round() as u32;
        let w = ((req.mask_w * p.width as f64).round() as u32).max(1);
        let h = ((req.mask_h * p.height as f64).round() as u32).max(1);
        if x + w >= p.width || y + h >= p.height {
            return Err(inp(format!(
                "delogo box {x},{y} {w}x{h} must sit inside the {}x{} frame with a border",
                p.width, p.height
            )));
        }
        format!("delogo=x={x}:y={y}:w={w}:h={h}")
    };
    let mut args: Vec<String> = vec![
        "-y".into(), "-v".into(), "error".into(),
        "-i".into(), source.to_string_lossy().into_owned(),
        "-vf".into(), filter.clone(),
        "-c:v".into(), "libx264".into(), "-preset".into(), "veryfast".into(),
        "-crf".into(), "18".into(), "-pix_fmt".into(), "yuv420p".into(),
    ];
    if p.has_audio {
        args.extend(["-c:a".into(), "aac".into(), "-b:a".into(), "192k".into()]);
    } else {
        args.push("-an".into());
    }
    args.push(output.to_string_lossy().into_owned());
    let (code, _out, err) = run_with_timeout("ffmpeg", &args, None, 1800, None)?;
    if code != 0 {
        let tail: String = err.chars().rev().take(700).collect::<String>().chars().rev().collect();
        return Err(DriverError::FfmpegError(format!("ffmpeg delogo exit {code}: {tail}")));
    }
    let out_probe = probe(output)?;
    Ok(InpaintResult {
        action: req.action.clone(),
        output: output.display().to_string(),
        width: out_probe.width,
        height: out_probe.height,
        duration_ms: out_probe.duration_ms,
        frames: 0,
        verified: out_probe.width == p.width
            && (out_probe.duration_ms as i64 - p.duration_ms as i64).abs() <= 400,
        masked_pixels: ((req.mask_w * p.width as f64) * (req.mask_h * p.height as f64)) as usize,
        temporal_percent: 0.0,
        method: filter,
        notes: vec![
            "ffmpeg delogo/removelogo interpolation at full source resolution (static logo only)".into(),
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diffusion_fills_from_boundary() {
        // Left half red, right half blue, mask the middle column
        // band; fill should be a red->blue ramp, not black.
        let (w, h) = (40usize, 10usize);
        let mut frame = vec![0u8; w * h * 3];
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) * 3;
                if x < 20 {
                    frame[i] = 255;
                } else {
                    frame[i + 2] = 255;
                }
            }
        }
        let mut mask = vec![false; w * h];
        for y in 0..h {
            for x in 15..25 {
                mask[y * w + x] = true;
                let i = (y * w + x) * 3;
                frame[i..i + 3].copy_from_slice(&[0, 255, 0]); // green object
            }
        }
        diffusion_fill(&mut frame, w, h, &mask);
        let mid = (5 * w + 19) * 3;
        assert!(frame[mid] > 80, "red ramp {}", frame[mid]);
        assert_eq!(frame[mid + 1], 0, "green gone");
        let mid2 = (5 * w + 21) * 3;
        assert!(frame[mid2 + 2] > 80, "blue ramp {}", frame[mid2 + 2]);
    }

    #[test]
    fn feather_alpha_ramps() {
        let (w, h) = (40usize, 5usize);
        let mut mask = vec![false; w * h];
        for y in 0..h {
            for x in 10..30 {
                mask[y * w + x] = true;
            }
        }
        let a = feather_alpha(&mask, w, h, 3);
        assert!(a[2 * w + 20] > 0.95, "centre {}", a[2 * w + 20]);
        assert!(a[2 * w + 9] > 0.05 && a[2 * w + 9] < 0.95, "edge {}", a[2 * w + 9]);
        assert!(a[2 * w] < 0.05);
    }

    #[test]
    fn validation_refusals() {
        let mut r = InpaintRequest::default();
        r.action = "bogus".into();
        r.source = Some("/nonexistent.mp4".into());
        r.output = "/tmp/x.mp4".into();
        assert!(run_inpaint(&r).is_err());
        let mut r = InpaintRequest::default();
        r.mask_w = 2.0;
        assert_eq!(run_inpaint(&r).unwrap_err().mcp_kind(), "input");
    }
}
