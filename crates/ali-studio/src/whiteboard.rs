//! Multi-round-7 Round S: whiteboard animation, native Rust.
//!
//! Caller scenes (SVG strokes / PNG line art / text) revealed
//! progressively like a hand drawing on a board: SVG paths by
//! arc length, PNG ink pixels in reading order, text by
//! character. Optional drawn hand+marker follows the reveal
//! frontier (a simple drawn hand, labelled — not a photo).
//! Scenes sequence with hold times; keep_previous lays scenes
//! into a grid that accumulates, otherwise each scene fills
//! the board. Caller audio carried. No weights, no tracing
//! model: PNG reveal is ink-pixel order, labelled as such.

use crate::driver_common::check_input_output;
use crate::frameio;
use crate::raster::{check_canvas, ease_in_out, encode_rgba, read_bounded_text, Canvas};
use crate::render_util::{inp, Result};
use crate::vector_motion::parse_path;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WhiteboardScene {
    /// Caller SVG file (path strokes revealed by arc length).
    #[serde(default)]
    pub svg_path: Option<String>,
    /// Caller PNG/image line art (ink pixels revealed).
    #[serde(default)]
    pub image_path: Option<String>,
    /// Caller text written character by character.
    #[serde(default)]
    pub text: String,
    /// Caption shown under the scene while it draws.
    #[serde(default)]
    pub caption: String,
    #[serde(default)]
    pub draw_ms: u64,
    #[serde(default)]
    pub hold_ms: u64,
    #[serde(default)]
    pub color: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WhiteboardRequest {
    /// render | scenes | text
    pub action: String,
    #[serde(default)]
    pub output: String,
    #[serde(default)]
    pub scenes: Vec<WhiteboardScene>,
    /// Convenience single-scene inputs (CLI flags).
    #[serde(default)]
    pub svg_path: Option<String>,
    #[serde(default)]
    pub image_path: Option<String>,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub title: String,
    /// white | chalk | paper | dark
    #[serde(default)]
    pub board: String,
    #[serde(default = "default_true")]
    pub hand: bool,
    #[serde(default)]
    pub keep_previous: bool,
    #[serde(default)]
    pub audio_path: Option<String>,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    #[serde(default)]
    pub fps: u32,
    #[serde(default)]
    pub draw_ms: u64,
    #[serde(default)]
    pub hold_ms: u64,
}

impl Default for WhiteboardRequest {
    fn default() -> Self {
        Self {
            action: "render".into(),
            output: String::new(),
            scenes: Vec::new(),
            svg_path: None,
            image_path: None,
            text: String::new(),
            title: String::new(),
            board: String::new(),
            hand: true,
            keep_previous: false,
            audio_path: None,
            width: 0,
            height: 0,
            fps: 0,
            draw_ms: 0,
            hold_ms: 0,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WhiteboardResult {
    pub action: String,
    pub output: String,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u64,
    pub frames: u32,
    pub scenes: u32,
    pub board: String,
    pub hand: bool,
    pub verified: bool,
    pub notes: Vec<String>,
}

fn default_true() -> bool {
    true
}

fn board_colors(board: &str) -> Result<([u8; 4], [u8; 3], [u8; 3])> {
    // (background, ink, accent)
    Ok(match board {
        "" | "white" => ([250, 250, 247, 255], [35, 38, 48], [220, 60, 60]),
        "chalk" => ([38, 62, 52, 255], [245, 248, 240], [255, 214, 90]),
        "paper" => ([246, 238, 220, 255], [60, 48, 38], [180, 70, 40]),
        "dark" => ([24, 26, 34, 255], [240, 242, 248], [255, 180, 60]),
        other => {
            return Err(inp(format!(
                "unknown board {other:?} (white|chalk|paper|dark)"
            )))
        }
    })
}

/// Extract `d="..."` path data + viewBox from caller SVG.
/// Bounded, DOCTYPE/ENTITY refused (no entity expansion).
pub fn extract_svg_paths(svg: &str) -> Result<(Vec<String>, [f64; 4])> {
    let upper = svg.to_ascii_uppercase();
    if upper.contains("<!DOCTYPE") || upper.contains("<!ENTITY") {
        return Err(inp("SVG with DOCTYPE/ENTITY refused"));
    }
    let mut view = [0.0, 0.0, 640.0, 480.0];
    if let Some(i) = svg.find("viewBox") {
        if let Some(q) = svg[i..].find(['"', '\'']) {
            let rest = &svg[i + q + 1..];
            if let Some(end) = rest.find(['"', '\'']) {
                let nums: Vec<f64> = rest[..end]
                    .split(|c: char| c.is_whitespace() || c == ',')
                    .filter_map(|s| s.parse().ok())
                    .collect();
                if nums.len() >= 4 && nums[2] > 0.0 && nums[3] > 0.0 {
                    view = [nums[0], nums[1], nums[2], nums[3]];
                }
            }
        }
    }
    let mut paths = Vec::new();
    let bytes = svg.as_bytes();
    let mut i = 0usize;
    while i + 3 < bytes.len() {
        // ` d="` or ` d='` attribute start (not e.g. id=).
        if (bytes[i] == b' ' || bytes[i] == b'\n' || bytes[i] == b'\t')
            && bytes[i + 1] == b'd'
            && bytes[i + 2] == b'='
            && (bytes[i + 3] == b'"' || bytes[i + 3] == b'\'')
        {
            let quote = bytes[i + 3] as char;
            let start = i + 4;
            if let Some(end) = svg[start..].find(quote) {
                let d = &svg[start..start + end];
                if !d.trim().is_empty() {
                    paths.push(d.to_string());
                }
                i = start + end;
                continue;
            }
        }
        i += 1;
    }
    if paths.is_empty() {
        return Err(inp(
            "SVG has no path d= strokes (whiteboard reveals strokes; shapes/text in SVG unsupported here)",
        ));
    }
    if paths.len() > 2000 {
        return Err(inp("SVG path count over cap 2000"));
    }
    Ok((paths, view))
}

/// Flatten SVG paths to polylines in viewBox coords with
/// cumulative arc length. Returns (points, total_len).
pub fn svg_polylines(svg: &str) -> Result<(Vec<Vec<(f64, f64)>>, [f64; 4], Vec<String>)> {
    let (ds, view) = extract_svg_paths(svg)?;
    let mut unsupported = BTreeSet::new();
    let mut lines = Vec::new();
    for d in &ds {
        for sp in parse_path(d, &mut unsupported) {
            let mut pts: Vec<(f64, f64)> =
                sp.pts.iter().map(|p| (p.x as f64, p.y as f64)).collect();
            if sp.closed {
                if let Some(first) = pts.first().copied() {
                    pts.push(first);
                }
            }
            if pts.len() >= 2 {
                lines.push(pts);
            }
        }
    }
    if lines.is_empty() {
        return Err(inp("SVG paths produced no drawable strokes"));
    }
    Ok((lines, view, unsupported.into_iter().collect()))
}

fn polyline_len(pts: &[(f64, f64)]) -> f64 {
    pts.windows(2)
        .map(|w| (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1))
        .sum()
}

/// Point at arc-length fraction of concatenated polylines,
/// plus the sub-polylines revealed up to it.
pub fn reveal_at(lines: &[Vec<(f64, f64)>], frac: f64) -> (Vec<Vec<(f64, f64)>>, Option<(f64, f64)>) {
    let total: f64 = lines.iter().map(|l| polyline_len(l)).sum();
    let mut budget = total * frac.clamp(0.0, 1.0);
    let mut out = Vec::new();
    let mut tip = None;
    for line in lines {
        if budget <= 0.0 {
            break;
        }
        let len = polyline_len(line);
        if len <= budget {
            out.push(line.clone());
            tip = line.last().copied();
            budget -= len;
        } else {
            let mut part = vec![line[0]];
            let mut left = budget;
            for w in line.windows(2) {
                let seg = (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1);
                if seg <= left {
                    part.push(w[1]);
                    left -= seg;
                } else if seg > 0.0 {
                    let f = left / seg;
                    let p = (w[0].0 + (w[1].0 - w[0].0) * f, w[0].1 + (w[1].1 - w[0].1) * f);
                    part.push(p);
                    tip = Some(p);
                    break;
                }
            }
            if part.len() >= 2 {
                out.push(part);
            }
            budget = 0.0;
        }
    }
    (out, tip)
}

enum SceneArt {
    Svg {
        lines: Vec<Vec<(f64, f64)>>,
        view: [f64; 4],
    },
    Image {
        rgba: Vec<u8>,
        w: u32,
        h: u32,
        /// Ink pixel indices in reveal order.
        ink: Vec<u32>,
    },
    Text(String),
}

struct PreparedScene {
    art: SceneArt,
    caption: String,
    draw_ms: u64,
    hold_ms: u64,
    color: Option<[u8; 3]>,
}

fn prepare_scene(s: &WhiteboardScene, def_draw: u64, def_hold: u64) -> Result<PreparedScene> {
    let art = if let Some(p) = &s.svg_path {
        let text = read_bounded_text(Path::new(p), 16 * 1024 * 1024)?;
        let (lines, view, _u) = svg_polylines(&text)?;
        SceneArt::Svg { lines, view }
    } else if let Some(p) = &s.image_path {
        let path = Path::new(p);
        if !path.exists() {
            return Err(inp(format!("image {} not found", path.display())));
        }
        let probe = frameio::probe(path)?;
        let (iw, ih) = frameio::working_size(probe.width.max(2), probe.height.max(2), 960, 720);
        let rgba = frameio::decode_rgba_image(path, iw, ih)?;
        // Ink = opaque and not near-white (line art on white),
        // or strongly saturated. Reveal in reading order:
        // row bands of 24px, left-to-right inside a band.
        let mut ink: Vec<u32> = Vec::new();
        for i in 0..(iw * ih) {
            let o = (i * 4) as usize;
            let (r, g, b, a) = (rgba[o], rgba[o + 1], rgba[o + 2], rgba[o + 3]);
            let lum = (r as u32 * 299 + g as u32 * 587 + b as u32 * 114) / 1000;
            let sat = r.max(g).max(b) as i32 - r.min(g).min(b) as i32;
            if a > 128 && (lum < 200 || sat > 60) {
                ink.push(i);
            }
        }
        if ink.is_empty() {
            return Err(inp(format!(
                "image {} has no ink pixels (whiteboard needs line art on light/transparent ground)",
                path.display()
            )));
        }
        ink.sort_by_key(|&i| {
            let (x, y) = (i % iw, i / iw);
            (y / 24, x, y)
        });
        SceneArt::Image { rgba, w: iw, h: ih, ink }
    } else if !s.text.trim().is_empty() {
        SceneArt::Text(s.text.clone())
    } else {
        return Err(inp(
            "whiteboard scene needs svg_path, image_path or text (caller content, never invented)",
        ));
    };
    Ok(PreparedScene {
        art,
        caption: s.caption.clone(),
        draw_ms: if s.draw_ms == 0 { def_draw } else { s.draw_ms },
        hold_ms: if s.hold_ms == 0 { def_hold } else { s.hold_ms },
        color: if s.color.is_empty() {
            None
        } else {
            Some(
                frameio::parse_hex_color(&s.color)
                    .ok_or_else(|| inp(format!("bad scene color {:?}", s.color)))?,
            )
        },
    })
}

/// Simple drawn hand holding a marker, tip at (x,y).
fn draw_hand(cv: &mut Canvas, x: f32, y: f32, scale: f32, accent: [u8; 3]) {
    let skin = [238, 195, 160];
    let skin_dark = [214, 164, 128];
    // Marker body angled up-right from the tip.
    cv.line(x, y, x + 34.0 * scale, y - 52.0 * scale, 9.0 * scale, accent, 1.0);
    cv.line(x, y, x + 10.0 * scale, y - 16.0 * scale, 5.0 * scale, [40, 40, 48], 1.0);
    // Palm + fingers gripping.
    cv.disc(x + 44.0 * scale, y - 44.0 * scale, 30.0 * scale, skin, 1.0);
    for i in 0..4 {
        let fx = x + (18.0 + i as f32 * 13.0) * scale;
        let fy = y - (30.0 + (i % 2) as f32 * 6.0) * scale;
        cv.line(fx, fy, fx - 6.0 * scale, fy + 26.0 * scale, 11.0 * scale, skin, 1.0);
        cv.disc(fx - 6.0 * scale, fy + 28.0 * scale, 6.0 * scale, skin_dark, 1.0);
    }
    // Thumb + cuff.
    cv.line(
        x + 58.0 * scale,
        y - 22.0 * scale,
        x + 30.0 * scale,
        y - 8.0 * scale,
        12.0 * scale,
        skin,
        1.0,
    );
    cv.rect(
        x + 58.0 * scale,
        y - 78.0 * scale,
        x + 96.0 * scale,
        y - 34.0 * scale,
        [70, 90, 160],
        1.0,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_scene(
    cv: &mut Canvas,
    scene: &PreparedScene,
    frac: f64,
    rect: (f32, f32, f32, f32),
    ink: [u8; 3],
    accent: [u8; 3],
    hand: bool,
    board_bg: [u8; 4],
) {
    let (x0, y0, x1, y1) = rect;
    let (rw, rh) = (x1 - x0, y1 - y0);
    let color = scene.color.unwrap_or(ink);
    let mut tip: Option<(f32, f32)> = None;
    match &scene.art {
        SceneArt::Svg { lines, view } => {
            let pad = 0.08;
            let scale = ((rw as f64 * (1.0 - 2.0 * pad)) / view[2])
                .min((rh as f64 * (1.0 - 2.0 * pad)) / view[3]);
            let ox = x0 as f64 + (rw as f64 - view[2] * scale) / 2.0 - view[0] * scale;
            let oy = y0 as f64 + (rh as f64 - view[3] * scale) / 2.0 - view[1] * scale;
            let (revealed, t) = reveal_at(lines, frac);
            let thick = (rh * 0.008).clamp(2.0, 7.0);
            for line in &revealed {
                let pts: Vec<(f32, f32)> = line
                    .iter()
                    .map(|p| ((ox + p.0 * scale) as f32, (oy + p.1 * scale) as f32))
                    .collect();
                cv.polyline(&pts, thick, color, 1.0);
            }
            tip = t.map(|p| ((ox + p.0 * scale) as f32, (oy + p.1 * scale) as f32));
        }
        SceneArt::Image { rgba, w, h, ink: ink_px } => {
            // Fit image into rect (contain).
            let s = (rw / *w as f32).min(rh / *h as f32);
            let (dw, dh) = (*w as f32 * s, *h as f32 * s);
            let (dx, dy) = (x0 + (rw - dw) / 2.0, y0 + (rh - dh) / 2.0);
            let count = (ink_px.len() as f64 * frac.clamp(0.0, 1.0)) as usize;
            let cell = s.ceil().max(1.0);
            for &i in &ink_px[..count.min(ink_px.len())] {
                let (px, py) = (i % w, i / w);
                let o = (i * 4) as usize;
                let c = [rgba[o], rgba[o + 1], rgba[o + 2]];
                cv.rect(
                    dx + px as f32 * s,
                    dy + py as f32 * s,
                    dx + px as f32 * s + cell,
                    dy + py as f32 * s + cell,
                    c,
                    1.0,
                );
            }
            if count > 0 && count <= ink_px.len() {
                let i = ink_px[count - 1];
                tip = Some((dx + (i % w) as f32 * s, dy + (i / w) as f32 * s));
            }
            let _ = board_bg;
        }
        SceneArt::Text(text) => {
            let chars: Vec<char> = text.chars().collect();
            let shown = (chars.len() as f64 * frac.clamp(0.0, 1.0)).ceil() as usize;
            let partial: String = chars.iter().take(shown.min(chars.len())).collect();
            // Wrap by words into lines fitting rect.
            let size = (rh * 0.11).clamp(20.0, 72.0);
            let mut lines: Vec<String> = Vec::new();
            let mut cur = String::new();
            for word in partial.split_whitespace() {
                let trial = if cur.is_empty() {
                    word.to_string()
                } else {
                    format!("{cur} {word}")
                };
                if cv.text_width(&trial, size) > rw * 0.86 && !cur.is_empty() {
                    lines.push(cur);
                    cur = word.to_string();
                } else {
                    cur = trial;
                }
            }
            if !cur.is_empty() || lines.is_empty() {
                lines.push(cur);
            }
            let total_h = lines.len() as f32 * size * 1.35;
            let mut ly = y0 + (rh - total_h) / 2.0 + size * 0.5;
            let mut last_w = 0.0;
            for line in &lines {
                last_w = cv.text(line, x0 + rw / 2.0, ly, size, color);
                ly += size * 1.35;
            }
            tip = Some((x0 + rw / 2.0 + last_w / 2.0, ly - size * 1.35));
        }
    }
    if hand && frac > 0.0 && frac < 1.0 {
        if let Some((tx, ty)) = tip {
            draw_hand(cv, tx, ty, (rh / 720.0).clamp(0.5, 1.6), accent);
        }
    }
    if !scene.caption.trim().is_empty() {
        let size = (rh * 0.045).clamp(15.0, 36.0);
        let w = cv.text_width(&scene.caption, size);
        cv.rounded_rect(
            x0 + rw / 2.0 - w / 2.0 - 16.0,
            y1 - size * 1.9,
            x0 + rw / 2.0 + w / 2.0 + 16.0,
            y1 - size * 0.35,
            size * 0.4,
            accent,
            0.92,
        );
        cv.text(&scene.caption, x0 + rw / 2.0, y1 - size * 1.12, size, [255, 255, 255]);
    }
}

pub fn run_whiteboard(req: &WhiteboardRequest) -> Result<WhiteboardResult> {
    match req.action.as_str() {
        "render" | "scenes" | "text" => {}
        other => {
            return Err(inp(format!(
                "unknown whiteboard action {other:?} (render|scenes|text)"
            )))
        }
    }
    if req.output.trim().is_empty() {
        return Err(inp("whiteboard needs output"));
    }
    let mut scene_specs = req.scenes.clone();
    if scene_specs.is_empty() {
        scene_specs.push(WhiteboardScene {
            svg_path: req.svg_path.clone(),
            image_path: req.image_path.clone(),
            text: req.text.clone(),
            ..Default::default()
        });
    }
    if scene_specs.len() > 64 {
        return Err(inp("whiteboard scenes cap 64"));
    }
    let def_draw = if req.draw_ms == 0 { 3000 } else { req.draw_ms };
    let def_hold = if req.hold_ms == 0 { 800 } else { req.hold_ms };
    let mut scenes = Vec::new();
    for s in &scene_specs {
        if let Some(p) = s.svg_path.as_ref().or(s.image_path.as_ref()) {
            check_input_output(Path::new(p), Path::new(&req.output))?;
        }
        scenes.push(prepare_scene(s, def_draw, def_hold)?);
    }
    let total_ms: u64 = scenes.iter().map(|s| s.draw_ms + s.hold_ms).sum();
    let (w, h, duration_ms, fps) = check_canvas(
        if req.width == 0 { 1280 } else { req.width },
        if req.height == 0 { 720 } else { req.height },
        total_ms,
        if req.fps == 0 { 30 } else { req.fps },
    )?;
    let board = if req.board.is_empty() { "white" } else { &req.board };
    let (bg, ink, accent) = board_colors(board)?;
    let frames = (duration_ms * fps as u64 / 1000).max(1) as u32;
    // Scene timeline.
    let mut starts = Vec::new();
    let mut acc = 0u64;
    for s in &scenes {
        starts.push(acc);
        acc += s.draw_ms + s.hold_ms;
    }
    let n = scenes.len();
    let cols = (n as f64).sqrt().ceil() as usize;
    let rows = n.div_ceil(cols.max(1));
    let title = req.title.clone();
    let hand = req.hand;
    let keep = req.keep_previous;
    let output = PathBuf::from(&req.output);
    let audio = req
        .audio_path
        .as_ref()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from);
    if let Some(a) = &audio {
        if !a.exists() {
            return Err(inp(format!("audio {} not found", a.display())));
        }
    }
    encode_rgba(
        &output,
        w,
        h,
        fps,
        frames,
        false,
        "",
        audio.as_deref(),
        |frame| {
            let ms = frame as u64 * 1000 / fps as u64;
            let mut cv = Canvas::new(w, h, bg);
            // Board frame + title.
            cv.rect(0.0, 0.0, w as f32, 6.0, accent, 1.0);
            let top = if title.trim().is_empty() {
                h as f32 * 0.04
            } else {
                let size = (h as f32 * 0.055).clamp(20.0, 48.0);
                cv.text(&title, w as f32 / 2.0, h as f32 * 0.07, size, ink);
                cv.line(
                    w as f32 * 0.38,
                    h as f32 * 0.115,
                    w as f32 * 0.62,
                    h as f32 * 0.115,
                    4.0,
                    accent,
                    1.0,
                );
                h as f32 * 0.14
            };
            let area = (w as f32 * 0.03, top, w as f32 * 0.97, h as f32 * 0.97);
            // Current scene index.
            let mut cur = n - 1;
            for i in 0..n {
                if ms < starts[i] + scenes[i].draw_ms + scenes[i].hold_ms {
                    cur = i;
                    break;
                }
            }
            let scene_frac = |i: usize| -> f64 {
                if ms < starts[i] {
                    0.0
                } else if scenes[i].draw_ms == 0 {
                    1.0
                } else {
                    ease_in_out((ms - starts[i]) as f64 / scenes[i].draw_ms as f64)
                }
            };
            if keep && n > 1 {
                let cw = (area.2 - area.0) / cols as f32;
                let ch = (area.3 - area.1) / rows as f32;
                for i in 0..=cur {
                    let (cx, cy) = (i % cols, i / cols);
                    let rect = (
                        area.0 + cx as f32 * cw + 8.0,
                        area.1 + cy as f32 * ch + 8.0,
                        area.0 + (cx + 1) as f32 * cw - 8.0,
                        area.1 + (cy + 1) as f32 * ch - 8.0,
                    );
                    draw_scene(&mut cv, &scenes[i], scene_frac(i), rect, ink, accent, hand && i == cur, bg);
                }
            } else {
                draw_scene(&mut cv, &scenes[cur], scene_frac(cur), area, ink, accent, hand, bg);
            }
            cv.px
        },
    )?;
    let info = crate::render_util::probe_media(&output)?;
    Ok(WhiteboardResult {
        action: req.action.clone(),
        output: output.display().to_string(),
        width: info.width,
        height: info.height,
        duration_ms: info.duration_ms,
        frames,
        scenes: n as u32,
        board: board.to_string(),
        hand,
        verified: info.width == w
            && info.height == h
            && (info.duration_ms as i64 - duration_ms as i64).abs() <= 600,
        notes: vec![
            "SVG strokes revealed by arc length; PNG ink pixels in reading order (not a tracing model); text by character".into(),
            if hand {
                "drawn hand+marker follows reveal frontier (simple drawn hand, not a photo)".into()
            } else {
                "hand disabled".into()
            },
            if keep {
                "keep_previous: scenes accumulate in a grid".into()
            } else {
                "each scene fills the board in sequence".into()
            },
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn svg_extract_and_reveal() {
        let svg = r#"<svg viewBox="0 0 100 100"><path d="M0 0 L100 0"/><path d='M0 50 H100'/></svg>"#;
        let (lines, view, _u) = svg_polylines(svg).unwrap();
        assert_eq!(view, [0.0, 0.0, 100.0, 100.0]);
        assert_eq!(lines.len(), 2);
        let (half, tip) = reveal_at(&lines, 0.5);
        assert_eq!(half.len(), 1);
        assert_eq!(tip, Some((100.0, 0.0)));
        let (quarter, tip) = reveal_at(&lines, 0.25);
        assert_eq!(quarter.len(), 1);
        assert_eq!(tip, Some((50.0, 0.0)));
        assert!(extract_svg_paths("<svg><rect width='9'/></svg>").is_err());
        assert!(extract_svg_paths("<!DOCTYPE svg><svg><path d='M0 0L1 1'/></svg>").is_err());
    }

    #[test]
    fn board_and_refusals() {
        assert!(board_colors("chalk").is_ok());
        assert!(board_colors("neon").is_err());
        let req = WhiteboardRequest {
            action: "bogus".into(),
            output: "x.mp4".into(),
            ..Default::default()
        };
        assert!(run_whiteboard(&req).is_err());
        let req = WhiteboardRequest {
            output: "x.mp4".into(),
            ..Default::default()
        };
        assert!(run_whiteboard(&req).is_err()); // no scene content
    }
}
