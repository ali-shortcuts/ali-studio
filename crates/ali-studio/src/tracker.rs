//! Multi-round-3 Round G: point tracker (native Rust).
//!
//! Normalised-cross-correlation template matching over gray
//! frames decoded at a capped working size: integral-image
//! window statistics, brute-force correlation numerator,
//! parabolic subpixel peak refinement, velocity prediction,
//! growing search radius while occluded, and a per-frame
//! confidence (peak NCC). A point whose peak falls below
//! `min_confidence` is reported occluded at its predicted
//! position — never silently snapped to a wrong match.
//!
//! Actions: `track` (measure only), `attach` (overlay image
//! and/or text label follows the first point, hidden while
//! occluded by default), `stabilise` (shift frames so the
//! point follows a smoothed trajectory, zoom-cropped).
//! `attach`/`stabilise` accept a caller `track` from a prior
//! `track` run instead of re-tracking.
//!
//! Honest limits: translation only (no scale/rotation
//! invariance), template is the first frame's patch (optional
//! slow update), fast motion beyond the search radius is
//! lost until re-acquired, and working-size downscale caps
//! precision on large sources.

use crate::driver_common::{check_input_output, DriverError};
use crate::frameio::{
    blend_rgba, decode_clip, decode_rgba_image, draw_box, draw_cross, draw_text_rgb,
    encode_clip, inp, parse_hex_color, probe, rgb_to_gray,
};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

type Result<T> = std::result::Result<T, DriverError>;

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct TrackPoint {
    /// Normalised 0..=1 in the source frame.
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct PointSample {
    pub x: f64,
    pub y: f64,
    pub confidence: f64,
    pub occluded: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FrameTrack {
    pub frame: usize,
    pub at_ms: u64,
    pub points: Vec<PointSample>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrackerRequest {
    /// track | attach | stabilise
    pub action: String,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub output: String,
    /// Initial points, normalised 0..=1 (1..=8).
    #[serde(default)]
    pub points: Vec<TrackPoint>,
    /// Template patch size px at working res (0 = 31, odd).
    #[serde(default)]
    pub patch: u32,
    /// Search radius px per frame (0 = 48).
    #[serde(default)]
    pub search_radius: u32,
    /// Occlusion threshold on peak NCC (0 = 0.55).
    #[serde(default)]
    pub min_confidence: f64,
    /// Slowly adapt the template on confident frames.
    #[serde(default)]
    pub update_template: bool,
    /// attach: overlay image path (RGBA honoured).
    #[serde(default)]
    pub overlay_path: Option<String>,
    /// attach: overlay width px at working res (0 = 160).
    #[serde(default)]
    pub overlay_width: u32,
    /// attach: text label drawn above the point.
    #[serde(default)]
    pub text: String,
    /// attach: text size px (0 = 36).
    #[serde(default)]
    pub text_size: f64,
    /// attach: label/overlay colour RRGGBB (default FFFFFF).
    #[serde(default)]
    pub color: String,
    /// attach: offset from the point, normalised.
    #[serde(default)]
    pub offset_x: f64,
    #[serde(default)]
    pub offset_y: f64,
    /// attach: draw marker box + cross at the point.
    #[serde(default)]
    pub marker: bool,
    /// attach: keep overlay visible while occluded.
    #[serde(default)]
    pub show_occluded: bool,
    /// stabilise: trajectory smoothing 0..=1 (0 = 0.8).
    #[serde(default)]
    pub smooth: f64,
    /// stabilise: zoom crop factor (0 = 1.15).
    #[serde(default)]
    pub zoom: f64,
    /// Working-size caps (0 = 960x540).
    #[serde(default)]
    pub max_width: u32,
    #[serde(default)]
    pub max_height: u32,
    /// Prior track samples (attach/stabilise without re-tracking).
    #[serde(default)]
    pub track: Vec<FrameTrack>,
}

impl Default for TrackerRequest {
    fn default() -> Self {
        Self {
            action: "track".into(),
            source: None,
            output: String::new(),
            points: Vec::new(),
            patch: 0,
            search_radius: 0,
            min_confidence: 0.0,
            update_template: false,
            overlay_path: None,
            overlay_width: 0,
            text: String::new(),
            text_size: 0.0,
            color: String::new(),
            offset_x: 0.0,
            offset_y: 0.0,
            marker: false,
            show_occluded: false,
            smooth: 0.0,
            zoom: 0.0,
            max_width: 0,
            max_height: 0,
            track: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TrackerResult {
    pub action: String,
    pub output: String,
    pub width: u32,
    pub height: u32,
    pub source_width: u32,
    pub source_height: u32,
    pub duration_ms: u64,
    pub frames: usize,
    pub verified: bool,
    pub mean_confidence: f64,
    pub occluded_frames: usize,
    pub samples: Vec<FrameTrack>,
    pub notes: Vec<String>,
}

// ------------------------------------------------------------- NCC core

struct Template {
    /// Mean-subtracted patch, patch*patch.
    data: Vec<f32>,
    size: usize,
    norm: f32,
}

fn extract_template(gray: &[u8], w: usize, h: usize, cx: i32, cy: i32, size: usize) -> Option<Template> {
    let half = (size / 2) as i32;
    if cx - half < 0 || cy - half < 0 || cx + half >= w as i32 || cy + half >= h as i32 {
        return None;
    }
    let mut data = Vec::with_capacity(size * size);
    let mut sum = 0f32;
    for y in cy - half..=cy + half {
        for x in cx - half..=cx + half {
            let v = gray[y as usize * w + x as usize] as f32;
            data.push(v);
            sum += v;
        }
    }
    let mean = sum / data.len() as f32;
    let mut norm = 0f32;
    for v in &mut data {
        *v -= mean;
        norm += *v * *v;
    }
    Some(Template { data, size, norm: norm.sqrt() })
}

/// Integral image (f64) of gray and gray^2 for window stats.
struct Integral {
    w: usize,
    sum: Vec<f64>,
    sumsq: Vec<f64>,
}

impl Integral {
    fn new(gray: &[u8], w: usize, h: usize) -> Integral {
        let iw = w + 1;
        let mut sum = vec![0f64; iw * (h + 1)];
        let mut sumsq = vec![0f64; iw * (h + 1)];
        for y in 0..h {
            let mut row = 0f64;
            let mut rowq = 0f64;
            for x in 0..w {
                let v = gray[y * w + x] as f64;
                row += v;
                rowq += v * v;
                sum[(y + 1) * iw + x + 1] = sum[y * iw + x + 1] + row;
                sumsq[(y + 1) * iw + x + 1] = sumsq[y * iw + x + 1] + rowq;
            }
        }
        Integral { w: iw, sum, sumsq }
    }
    fn rect(&self, table: &[f64], x0: usize, y0: usize, x1: usize, y1: usize) -> f64 {
        // [x0,x1) x [y0,y1)
        table[y1 * self.w + x1] - table[y0 * self.w + x1] - table[y1 * self.w + x0]
            + table[y0 * self.w + x0]
    }
}

/// NCC of the template centred at (cx, cy); None out of bounds.
fn ncc_at(gray: &[u8], w: usize, h: usize, int: &Integral, tpl: &Template, cx: i32, cy: i32) -> Option<f32> {
    let half = (tpl.size / 2) as i32;
    let (x0, y0) = (cx - half, cy - half);
    if x0 < 0 || y0 < 0 || cx + half >= w as i32 || cy + half >= h as i32 {
        return None;
    }
    let n = (tpl.size * tpl.size) as f64;
    let s = int.rect(&int.sum, x0 as usize, y0 as usize, (cx + half + 1) as usize, (cy + half + 1) as usize);
    let sq = int.rect(&int.sumsq, x0 as usize, y0 as usize, (cx + half + 1) as usize, (cy + half + 1) as usize);
    let var = sq - s * s / n;
    if var <= 1.0 || tpl.norm <= 0.0 {
        return Some(0.0);
    }
    // Numerator: sum((I - mean_I) * T) = sum(I*T) since sum(T)=0.
    let mut num = 0f32;
    let mut ti = 0usize;
    for y in y0..=cy + half {
        let row = y as usize * w;
        for x in x0..=cx + half {
            num += gray[row + x as usize] as f32 * tpl.data[ti];
            ti += 1;
        }
    }
    Some(num / (tpl.norm * var.sqrt() as f32))
}

fn parabola_offset(a: f32, b: f32, c: f32) -> f32 {
    let d = a - 2.0 * b + c;
    if d >= -1e-9 {
        0.0
    } else {
        (0.5 * (a - c) / d).clamp(-1.0, 1.0)
    }
}

pub struct TrackParams {
    pub patch: usize,
    pub radius: i32,
    pub min_confidence: f32,
    pub update_template: bool,
}

/// Track points (pixel coords in frame 0) through gray frames.
/// Returns per-frame (x, y, confidence, occluded) per point.
pub fn track_gray(
    frames: &[Vec<u8>],
    w: usize,
    h: usize,
    init: &[(f32, f32)],
    params: &TrackParams,
) -> Result<Vec<Vec<(f32, f32, f32, bool)>>> {
    if frames.is_empty() || init.is_empty() {
        return Err(inp("track: no frames or no points"));
    }
    let size = if params.patch % 2 == 0 { params.patch + 1 } else { params.patch }.clamp(7, 129);
    struct State {
        tpl: Template,
        x: f32,
        y: f32,
        vx: f32,
        vy: f32,
        radius: i32,
    }
    let mut states: Vec<State> = Vec::new();
    for &(ix, iy) in init {
        let tpl = extract_template(&frames[0], w, h, ix.round() as i32, iy.round() as i32, size)
            .ok_or_else(|| {
                inp(format!(
                    "track point ({ix:.0},{iy:.0}) too close to the frame edge for a {size}px patch"
                ))
            })?;
        if tpl.norm < 30.0 {
            return Err(inp(format!(
                "track point ({ix:.0},{iy:.0}) is featureless (flat patch, norm {:.1}); pick a textured point",
                tpl.norm
            )));
        }
        states.push(State { tpl, x: ix, y: iy, vx: 0.0, vy: 0.0, radius: params.radius });
    }
    let mut out: Vec<Vec<(f32, f32, f32, bool)>> = Vec::with_capacity(frames.len());
    out.push(states.iter().map(|s| (s.x, s.y, 1.0, false)).collect());
    for frame in frames.iter().skip(1) {
        let int = Integral::new(frame, w, h);
        let mut row = Vec::with_capacity(states.len());
        for st in &mut states {
            let px = st.x + st.vx;
            let py = st.y + st.vy;
            let (cx, cy) = (px.round() as i32, py.round() as i32);
            let mut best = (f32::MIN, cx, cy);
            for yy in cy - st.radius..=cy + st.radius {
                for xx in cx - st.radius..=cx + st.radius {
                    if let Some(score) = ncc_at(frame, w, h, &int, &st.tpl, xx, yy) {
                        if score > best.0 {
                            best = (score, xx, yy);
                        }
                    }
                }
            }
            let (score, bx, by) = best;
            if score == f32::MIN || score < params.min_confidence {
                // Occluded / lost: report prediction, grow search.
                st.x = px.clamp(0.0, (w - 1) as f32);
                st.y = py.clamp(0.0, (h - 1) as f32);
                st.vx *= 0.5;
                st.vy *= 0.5;
                st.radius = ((st.radius as f32 * 1.5) as i32).min(params.radius * 4).max(params.radius);
                row.push((st.x, st.y, score.max(0.0), true));
                continue;
            }
            // Subpixel parabolic refinement.
            let sxm = ncc_at(frame, w, h, &int, &st.tpl, bx - 1, by).unwrap_or(score);
            let sxp = ncc_at(frame, w, h, &int, &st.tpl, bx + 1, by).unwrap_or(score);
            let sym = ncc_at(frame, w, h, &int, &st.tpl, bx, by - 1).unwrap_or(score);
            let syp = ncc_at(frame, w, h, &int, &st.tpl, bx, by + 1).unwrap_or(score);
            let nx = bx as f32 + parabola_offset(sxm, score, sxp);
            let ny = by as f32 + parabola_offset(sym, score, syp);
            st.vx = 0.6 * (nx - st.x) + 0.4 * st.vx;
            st.vy = 0.6 * (ny - st.y) + 0.4 * st.vy;
            st.x = nx;
            st.y = ny;
            st.radius = params.radius;
            if params.update_template && score > 0.85 {
                if let Some(new_tpl) = extract_template(frame, w, h, bx, by, size) {
                    if new_tpl.norm > 30.0 {
                        for (a, b) in st.tpl.data.iter_mut().zip(new_tpl.data.iter()) {
                            *a = *a * 0.9 + *b * 0.1;
                        }
                        st.tpl.norm = st.tpl.data.iter().map(|v| v * v).sum::<f32>().sqrt();
                    }
                }
            }
            row.push((st.x, st.y, score, false));
        }
        out.push(row);
    }
    Ok(out)
}

// ------------------------------------------------------------- actions

fn validate(req: &TrackerRequest) -> Result<()> {
    if req.points.len() > 8 {
        return Err(inp(format!("{} points (max 8)", req.points.len())));
    }
    for p in &req.points {
        if !(0.0..=1.0).contains(&p.x) || !(0.0..=1.0).contains(&p.y) {
            return Err(inp(format!("point ({}, {}) outside 0..=1", p.x, p.y)));
        }
    }
    if req.patch > 129 {
        return Err(inp(format!("patch {} too large (max 129)", req.patch)));
    }
    if req.search_radius > 256 {
        return Err(inp(format!("search_radius {} too large (max 256)", req.search_radius)));
    }
    if req.min_confidence != 0.0 && !(0.05..=0.99).contains(&req.min_confidence) {
        return Err(inp(format!("min_confidence {} outside 0.05..=0.99", req.min_confidence)));
    }
    if !(0.0..=1.0).contains(&req.smooth) {
        return Err(inp(format!("smooth {} outside 0..=1", req.smooth)));
    }
    if req.zoom != 0.0 && !(1.0..=3.0).contains(&req.zoom) {
        return Err(inp(format!("zoom {} outside 1..=3", req.zoom)));
    }
    if req.max_width > 3840 || req.max_height > 2160 {
        return Err(inp("max_width/max_height too large (max 3840x2160)"));
    }
    if req.track.len() > crate::frameio::MAX_FRAMES {
        return Err(inp(format!("track {} frames (max {})", req.track.len(), crate::frameio::MAX_FRAMES)));
    }
    Ok(())
}

struct Loaded {
    clip: crate::frameio::ClipFrames,
    samples: Vec<FrameTrack>,
    tracked_here: bool,
}

fn load_and_track(req: &TrackerRequest, source: &PathBuf) -> Result<Loaded> {
    let max_w = if req.max_width == 0 { 960 } else { req.max_width };
    let max_h = if req.max_height == 0 { 540 } else { req.max_height };
    let clip = decode_clip(source, max_w, max_h)?;
    if !req.track.is_empty() {
        if req.track.len() != clip.frames.len() {
            return Err(inp(format!(
                "caller track has {} frames but clip decodes to {} frames",
                req.track.len(),
                clip.frames.len()
            )));
        }
        return Ok(Loaded { clip, samples: req.track.clone(), tracked_here: false });
    }
    if req.points.is_empty() {
        return Err(inp("tracker needs points [{x,y}] normalised, or a caller track"));
    }
    let (w, h) = (clip.width as usize, clip.height as usize);
    let gray: Vec<Vec<u8>> = clip.frames.iter().map(|f| rgb_to_gray(f)).collect();
    let init: Vec<(f32, f32)> = req
        .points
        .iter()
        .map(|p| (p.x as f32 * (w - 1) as f32, p.y as f32 * (h - 1) as f32))
        .collect();
    let params = TrackParams {
        patch: if req.patch == 0 { 31 } else { req.patch as usize },
        radius: if req.search_radius == 0 { 48 } else { req.search_radius as i32 },
        min_confidence: if req.min_confidence == 0.0 { 0.55 } else { req.min_confidence as f32 },
        update_template: req.update_template,
    };
    let tracked = track_gray(&gray, w, h, &init, &params)?;
    let fps = clip.fps;
    let samples = tracked
        .iter()
        .enumerate()
        .map(|(i, row)| FrameTrack {
            frame: i,
            at_ms: (i as f64 * 1000.0 / fps).round() as u64,
            points: row
                .iter()
                .map(|&(x, y, conf, occ)| PointSample {
                    x: x as f64 / (w - 1) as f64,
                    y: y as f64 / (h - 1) as f64,
                    confidence: conf as f64,
                    occluded: occ,
                })
                .collect(),
        })
        .collect();
    Ok(Loaded { clip, samples, tracked_here: true })
}

fn summarise(samples: &[FrameTrack]) -> (f64, usize) {
    let mut sum = 0f64;
    let mut n = 0usize;
    let mut occ = 0usize;
    for f in samples {
        for p in &f.points {
            sum += p.confidence;
            n += 1;
            if p.occluded {
                occ += 1;
            }
        }
    }
    (if n > 0 { sum / n as f64 } else { 0.0 }, occ)
}

fn base_result(req: &TrackerRequest, loaded: &Loaded) -> TrackerResult {
    let (mean_conf, occ) = summarise(&loaded.samples);
    let mut notes = vec![
        "NCC template matching, translation only (no scale/rotation invariance)".into(),
        format!(
            "working size {}x{} (source {}x{})",
            loaded.clip.width, loaded.clip.height, loaded.clip.source_width, loaded.clip.source_height
        ),
    ];
    if !loaded.tracked_here {
        notes.push("caller track used (not re-tracked)".into());
    }
    if occ > 0 {
        notes.push(format!(
            "{occ} point-frames occluded (peak NCC below threshold; position is velocity prediction)"
        ));
    }
    TrackerResult {
        action: req.action.clone(),
        width: loaded.clip.width,
        height: loaded.clip.height,
        source_width: loaded.clip.source_width,
        source_height: loaded.clip.source_height,
        duration_ms: loaded.clip.duration_ms,
        frames: loaded.clip.frames.len(),
        mean_confidence: mean_conf,
        occluded_frames: occ,
        samples: loaded.samples.clone(),
        notes,
        ..Default::default()
    }
}

fn bilinear_rgb(frame: &[u8], w: usize, h: usize, x: f32, y: f32) -> [u8; 3] {
    let x = x.clamp(0.0, (w - 1) as f32);
    let y = y.clamp(0.0, (h - 1) as f32);
    let (x0, y0) = (x.floor() as usize, y.floor() as usize);
    let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
    let (fx, fy) = (x - x0 as f32, y - y0 as f32);
    let mut out = [0u8; 3];
    for c in 0..3 {
        let v = frame[(y0 * w + x0) * 3 + c] as f32 * (1.0 - fx) * (1.0 - fy)
            + frame[(y0 * w + x1) * 3 + c] as f32 * fx * (1.0 - fy)
            + frame[(y1 * w + x0) * 3 + c] as f32 * (1.0 - fx) * fy
            + frame[(y1 * w + x1) * 3 + c] as f32 * fx * fy;
        out[c] = v.round() as u8;
    }
    out
}

pub fn run_tracker(req: &TrackerRequest) -> Result<TrackerResult> {
    validate(req)?;
    let source = req
        .source
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| inp(format!("tracker action {:?} needs source", req.action)))?;
    if !source.is_file() {
        return Err(inp(format!("source not found: {}", source.display())));
    }
    match req.action.as_str() {
        "track" => {
            let loaded = load_and_track(req, &source)?;
            let mut r = base_result(req, &loaded);
            r.verified = r.frames > 0;
            Ok(r)
        }
        "attach" => {
            if req.output.trim().is_empty() {
                return Err(inp("tracker attach needs output"));
            }
            let output = PathBuf::from(&req.output);
            check_input_output(&source, &output)?;
            if req.overlay_path.is_none() && req.text.trim().is_empty() && !req.marker {
                return Err(inp("attach needs overlay_path, text, or marker=true"));
            }
            let mut loaded = load_and_track(req, &source)?;
            let (w, h) = (loaded.clip.width, loaded.clip.height);
            let color = if req.color.trim().is_empty() {
                [255, 255, 255]
            } else {
                parse_hex_color(&req.color)
                    .ok_or_else(|| inp(format!("color {:?} is not RRGGBB hex", req.color)))?
            };
            let overlay = match &req.overlay_path {
                Some(p) => {
                    let path = PathBuf::from(p);
                    if !path.is_file() {
                        return Err(inp(format!("overlay not found: {p}")));
                    }
                    let ow = if req.overlay_width == 0 { 160 } else { req.overlay_width }.clamp(8, 1920);
                    let pr = probe(&path)?;
                    let oh = if pr.width > 0 {
                        ((ow as f64 * pr.height as f64 / pr.width as f64).round() as u32).clamp(8, 1920)
                    } else {
                        ow
                    };
                    Some((decode_rgba_image(&path, ow, oh)?, ow, oh))
                }
                None => None,
            };
            let text_size = if req.text_size == 0.0 { 36.0 } else { req.text_size }.clamp(8.0, 200.0) as f32;
            for (i, frame) in loaded.clip.frames.iter_mut().enumerate() {
                let Some(sample) = loaded.samples.get(i).and_then(|f| f.points.first()) else {
                    continue;
                };
                if sample.occluded && !req.show_occluded {
                    continue;
                }
                let cx = sample.x as f32 * (w - 1) as f32 + req.offset_x as f32 * w as f32;
                let cy = sample.y as f32 * (h - 1) as f32 + req.offset_y as f32 * h as f32;
                if let Some((rgba, ow, oh)) = &overlay {
                    blend_rgba(
                        frame, w, h, rgba, *ow, *oh,
                        (cx - *ow as f32 / 2.0).round() as i32,
                        (cy - *oh as f32 / 2.0).round() as i32,
                        1.0,
                    );
                }
                if !req.text.trim().is_empty() {
                    let ty = cy - overlay.as_ref().map(|(_, _, oh)| *oh as f32 / 2.0 + text_size * 0.7).unwrap_or(text_size * 0.9);
                    draw_text_rgb(frame, w, h, &req.text, cx, ty, text_size, color);
                }
                if req.marker {
                    let half = 18i32;
                    draw_box(frame, w, h, cx.round() as i32 - half, cy.round() as i32 - half, half * 2, half * 2, color, 2);
                    draw_cross(frame, w, h, cx.round() as i32, cy.round() as i32, 8, color);
                }
            }
            let audio = if loaded.clip.has_audio { Some(source.as_path()) } else { None };
            encode_clip(&loaded.clip.frames, w, h, loaded.clip.fps, &output, audio)?;
            let mut r = base_result(req, &loaded);
            r.output = output.display().to_string();
            let out_probe = probe(&output)?;
            r.verified = out_probe.width == w
                && (out_probe.duration_ms as i64 - loaded.clip.duration_ms as i64).abs() <= 400;
            r.notes.push("overlay/text follows point 0; hidden while occluded unless show_occluded".into());
            Ok(r)
        }
        "stabilise" | "stabilize" => {
            if req.output.trim().is_empty() {
                return Err(inp("tracker stabilise needs output"));
            }
            let output = PathBuf::from(&req.output);
            check_input_output(&source, &output)?;
            let loaded = load_and_track(req, &source)?;
            let (w, h) = (loaded.clip.width as usize, loaded.clip.height as usize);
            let zoom = if req.zoom == 0.0 { 1.15 } else { req.zoom } as f32;
            let smooth = if req.smooth == 0.0 { 0.8 } else { req.smooth };
            // Smoothed trajectory: moving average, window from smooth.
            let pts: Vec<(f32, f32)> = loaded
                .samples
                .iter()
                .map(|f| {
                    let p = f.points.first().copied().unwrap_or_default();
                    (p.x as f32 * (w - 1) as f32, p.y as f32 * (h - 1) as f32)
                })
                .collect();
            if pts.is_empty() {
                return Err(DriverError::NotMeasured("no track samples".into()));
            }
            let win = (1.0 + smooth * 60.0).round() as usize;
            let half_win = win / 2;
            let smoothed: Vec<(f32, f32)> = (0..pts.len())
                .map(|i| {
                    let lo = i.saturating_sub(half_win);
                    let hi = (i + half_win + 1).min(pts.len());
                    let (mut sx, mut sy) = (0f32, 0f32);
                    for p in &pts[lo..hi] {
                        sx += p.0;
                        sy += p.1;
                    }
                    let n = (hi - lo) as f32;
                    (sx / n, sy / n)
                })
                .collect();
            // Shift = smoothed - actual, clamped to zoom headroom.
            let max_shift_x = w as f32 * (1.0 - 1.0 / zoom) / 2.0;
            let max_shift_y = h as f32 * (1.0 - 1.0 / zoom) / 2.0;
            let mut clamped = 0usize;
            let mut out_frames: Vec<Vec<u8>> = Vec::with_capacity(loaded.clip.frames.len());
            for (i, frame) in loaded.clip.frames.iter().enumerate() {
                let mut shift_x = smoothed[i].0 - pts[i].0;
                let mut shift_y = smoothed[i].1 - pts[i].1;
                if shift_x.abs() > max_shift_x || shift_y.abs() > max_shift_y {
                    clamped += 1;
                }
                shift_x = shift_x.clamp(-max_shift_x, max_shift_x);
                shift_y = shift_y.clamp(-max_shift_y, max_shift_y);
                let mut out = vec![0u8; w * h * 3];
                for y in 0..h {
                    for x in 0..w {
                        // Output pixel -> source pixel in zoom crop,
                        // translated so the point moves by +shift.
                        let sx = w as f32 / 2.0 + (x as f32 - w as f32 / 2.0) / zoom - shift_x / zoom;
                        let sy = h as f32 / 2.0 + (y as f32 - h as f32 / 2.0) / zoom - shift_y / zoom;
                        let px = bilinear_rgb(frame, w, h, sx, sy);
                        let di = (y * w + x) * 3;
                        out[di..di + 3].copy_from_slice(&px);
                    }
                }
                out_frames.push(out);
            }
            let audio = if loaded.clip.has_audio { Some(source.as_path()) } else { None };
            encode_clip(&out_frames, w as u32, h as u32, loaded.clip.fps, &output, audio)?;
            let mut r = base_result(req, &loaded);
            r.output = output.display().to_string();
            let out_probe = probe(&output)?;
            r.verified = out_probe.width as usize == w
                && (out_probe.duration_ms as i64 - loaded.clip.duration_ms as i64).abs() <= 400;
            r.notes.push(format!(
                "stabilised to smoothed trajectory (window {win} frames), zoom {zoom:.2} crop; {clamped} frames shift-clamped to zoom headroom"
            ));
            Ok(r)
        }
        other => Err(inp(format!(
            "unknown tracker action {other:?} (track|attach|stabilise)"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Textured square moving right 3px/frame, down 1px/frame.
    fn moving_square(frames: usize, occlude: Option<(usize, usize)>) -> (Vec<Vec<u8>>, usize, usize) {
        let (w, h) = (160usize, 120usize);
        let mut out = Vec::new();
        for f in 0..frames {
            let mut img = vec![40u8; w * h];
            let (sx, sy) = (20 + f * 3, 30 + f);
            for y in sy..sy + 24 {
                for x in sx..sx + 24 {
                    // Deterministic pseudo-random texture fixed
                    // to the square (moves with it).
                    let (lx, ly) = ((x - sx) as u32, (y - sy) as u32);
                    let mut v = lx.wrapping_mul(2654435761) ^ ly.wrapping_mul(40503);
                    v ^= v >> 13;
                    img[y * w + x] = 100 + (v % 140) as u8;
                }
            }
            if let Some((a, b)) = occlude {
                if f >= a && f < b {
                    for v in img.iter_mut() {
                        *v = 40;
                    }
                }
            }
            out.push(img);
        }
        (out, w, h)
    }

    #[test]
    fn tracks_moving_square() {
        let (frames, w, h) = moving_square(20, None);
        let params = TrackParams { patch: 25, radius: 16, min_confidence: 0.55, update_template: false };
        let tracked = track_gray(&frames, w, h, &[(32.0, 42.0)], &params).unwrap();
        let last = tracked[19][0];
        // Square centre at frame 19: (20+57+12, 30+19+12) = (89, 61).
        assert!((last.0 - 89.0).abs() < 1.5, "x {}", last.0);
        assert!((last.1 - 61.0).abs() < 1.5, "y {}", last.1);
        assert!(last.2 > 0.9, "conf {}", last.2);
        assert!(!last.3);
    }

    #[test]
    fn occlusion_reported_and_reacquired() {
        let (frames, w, h) = moving_square(24, Some((8, 13)));
        let params = TrackParams { patch: 25, radius: 16, min_confidence: 0.55, update_template: false };
        let tracked = track_gray(&frames, w, h, &[(32.0, 42.0)], &params).unwrap();
        assert!(tracked[10][0].3, "frame 10 should be occluded");
        let last = tracked[23][0];
        assert!(!last.3, "should re-acquire after occlusion");
        assert!((last.0 - 101.0).abs() < 2.5, "x {}", last.0);
    }

    #[test]
    fn featureless_point_refused() {
        let frames = vec![vec![128u8; 100 * 100]; 3];
        let params = TrackParams { patch: 21, radius: 8, min_confidence: 0.55, update_template: false };
        let err = track_gray(&frames, 100, 100, &[(50.0, 50.0)], &params).unwrap_err();
        assert_eq!(err.mcp_kind(), "input");
    }

    #[test]
    fn validation_refusals() {
        let mut r = TrackerRequest::default();
        r.action = "bogus".into();
        r.source = Some("/nonexistent.mp4".into());
        assert!(run_tracker(&r).is_err());
        let mut r = TrackerRequest::default();
        r.points = vec![TrackPoint { x: 2.0, y: 0.5 }];
        assert_eq!(run_tracker(&r).unwrap_err().mcp_kind(), "input");
    }
}
