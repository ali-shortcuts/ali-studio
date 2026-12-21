//! Multi-round-14 Round AO: comic/manga video, native Rust.
//!
//! Caller pages with panel rectangles and speech bubbles:
//! sequential panel reveal (highlight + gentle zoom), drawn
//! speech/thought/shout bubbles with tails, and a page-turn
//! transition between pages. Panel art is caller images; a
//! page without an image gets labelled drawn placeholder
//! panels — art is never invented or fetched.

use crate::driver_common::check_input_output;
use crate::frameio;
use crate::meme::wrap_text;
use crate::raster::{check_canvas, ease_in_out, ease_out, encode_rgba, Canvas};
use crate::render_util::{inp, probe_media, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ComicPanel {
    /// Normalised page coordinates 0..1.
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    #[serde(default)]
    pub label: String,
    /// Optional caller panel image (overrides page image crop).
    #[serde(default)]
    pub image: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SpeechBubble {
    /// Bubble centre, normalised page coordinates.
    pub x: f64,
    pub y: f64,
    pub text: String,
    /// speech | thought | shout | caption
    #[serde(default)]
    pub kind: String,
    /// Tail target (speaker), normalised; -1 = no tail.
    #[serde(default = "minus_one")]
    pub tail_x: f64,
    #[serde(default = "minus_one")]
    pub tail_y: f64,
    /// Panel index this bubble belongs to (-1 = whole page).
    #[serde(default = "minus_one_i")]
    pub panel: i64,
}

fn minus_one() -> f64 { -1.0 }
fn minus_one_i() -> i64 { -1 }

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ComicPage {
    #[serde(default)]
    pub image: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub panels: Vec<ComicPanel>,
    #[serde(default)]
    pub bubbles: Vec<SpeechBubble>,
    /// Hold time for this page (0 = share duration evenly).
    #[serde(default)]
    pub hold_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ComicRequest {
    /// panels | bubbles | page-turn | full
    pub action: String,
    #[serde(default)]
    pub output: String,
    #[serde(default)]
    pub audio_path: Option<String>,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub pages: Vec<ComicPage>,
    /// manga (right-to-left panel order) | comic (left-to-right)
    #[serde(default)]
    pub reading: String,
    /// ink | colour | sepia
    #[serde(default)]
    pub style: String,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    #[serde(default)]
    pub duration_ms: u64,
    #[serde(default)]
    pub fps: u32,
    #[serde(default)]
    pub fa_digits: bool,
}

impl Default for ComicRequest {
    fn default() -> Self {
        Self {
            action: "full".into(), output: String::new(), audio_path: None,
            title: String::new(), pages: Vec::new(), reading: String::new(),
            style: String::new(), width: 0, height: 0, duration_ms: 0,
            fps: 0, fa_digits: false,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ComicResult {
    pub action: String,
    pub output: String,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u64,
    pub frames: u32,
    pub pages: u32,
    pub panels: u32,
    pub bubbles: u32,
    pub reading: String,
    pub style: String,
    pub placeholder_pages: u32,
    pub verified: bool,
    pub notes: Vec<String>,
}

struct Palette { bg: [u8; 3], page: [u8; 3], ink: [u8; 3], muted: [u8; 3], a: [u8; 3], b: [u8; 3], bubble: [u8; 3] }

fn palette(style: &str) -> Result<Palette> {
    Ok(match style {
        "" | "ink" => Palette { bg: [24, 24, 30], page: [250, 248, 242], ink: [22, 22, 28], muted: [120, 118, 112], a: [220, 60, 60], b: [40, 40, 48], bubble: [255, 255, 255] },
        "colour" => Palette { bg: [26, 30, 52], page: [255, 251, 240], ink: [30, 32, 48], muted: [130, 132, 150], a: [255, 140, 40], b: [60, 160, 255], bubble: [255, 255, 255] },
        "sepia" => Palette { bg: [44, 34, 26], page: [244, 232, 206], ink: [52, 40, 28], muted: [150, 132, 104], a: [176, 92, 44], b: [110, 84, 54], bubble: [252, 246, 228] },
        other => return Err(inp(format!("unknown style {other:?} (ink|colour|sepia)"))),
    })
}

/// Pure reading order: panel indices sorted row by row;
/// manga reads right-to-left within a row, comic left-to-right.
pub fn reading_order(panels: &[ComicPanel], manga: bool) -> Vec<usize> {
    let mut idx: Vec<usize> = (0..panels.len()).collect();
    idx.sort_by(|&a, &b| {
        let (pa, pb) = (&panels[a], &panels[b]);
        // Same row when vertical centres are within half the
        // smaller panel height.
        let ca = pa.y + pa.h / 2.0;
        let cb = pb.y + pb.h / 2.0;
        if (ca - cb).abs() < pa.h.min(pb.h) * 0.5 {
            if manga {
                pb.x.partial_cmp(&pa.x).unwrap_or(std::cmp::Ordering::Equal)
            } else {
                pa.x.partial_cmp(&pb.x).unwrap_or(std::cmp::Ordering::Equal)
            }
        } else {
            ca.partial_cmp(&cb).unwrap_or(std::cmp::Ordering::Equal)
        }
    });
    idx
}

/// Pure page-turn geometry: for progress 0..1 returns
/// (outgoing scale-x, incoming scale-x, fold x fraction).
/// The turning leaf compresses to the spine at 0.5.
pub fn page_turn(progress: f64) -> (f64, f64, f64) {
    let p = progress.clamp(0.0, 1.0);
    let fold = (p * std::f64::consts::PI).cos();
    if p < 0.5 {
        (fold, 0.0, 0.5 + 0.5 * fold)
    } else {
        (0.0, -fold, 0.5 + 0.5 * fold)
    }
}

fn draw_bubble(
    cv: &mut Canvas,
    page_rect: (f32, f32, f32, f32),
    bubble: &SpeechBubble,
    pal: &Palette,
    pop: f64,
) {
    let (px0, py0, px1, py1) = page_rect;
    let pw = px1 - px0;
    let ph = py1 - py0;
    let cx = px0 + bubble.x as f32 * pw;
    let cy = py0 + bubble.y as f32 * ph;
    let size = (ph * 0.040).clamp(16.0, 44.0);
    let lines = wrap_text(cv, &bubble.text, size, pw * 0.34);
    let text_w = lines.iter().map(|l| cv.text_width(l, size)).fold(0.0f32, f32::max);
    let scale = 0.6 + 0.4 * ease_out(pop) as f32;
    let bw = (text_w + size * 1.5) * scale;
    let bh = (size * 1.28 * lines.len().max(1) as f32 + size * 0.9) * scale;
    let kind = if bubble.kind.is_empty() { "speech" } else { bubble.kind.as_str() };
    // Tail first (under bubble body).
    if bubble.tail_x >= 0.0 && bubble.tail_y >= 0.0 && kind != "caption" {
        let tx = px0 + bubble.tail_x as f32 * pw;
        let ty = py0 + bubble.tail_y as f32 * ph;
        if kind == "thought" {
            for i in 1..=3 {
                let f = i as f32 / 4.0;
                let r = (bh * 0.16) * (1.0 - f * 0.55);
                cv.disc(cx + (tx - cx) * f, cy + (ty - cy) * f, r.max(3.0), pal.bubble, 1.0);
                cv.ring(cx + (tx - cx) * f, cy + (ty - cy) * f, r.max(3.0), 2.0, pal.ink, 0.9);
            }
        } else {
            let dx = tx - cx;
            let dy = ty - cy;
            let len = (dx * dx + dy * dy).sqrt().max(1.0);
            let (nx, ny) = (-dy / len, dx / len);
            let base = bw.min(bh) * 0.16;
            cv.triangle([
                (cx + nx * base, cy + ny * base),
                (cx - nx * base, cy - ny * base),
                (tx, ty),
            ], pal.bubble, 1.0);
            cv.line(cx + nx * base, cy + ny * base, tx, ty, 2.5, pal.ink, 0.9);
            cv.line(cx - nx * base, cy - ny * base, tx, ty, 2.5, pal.ink, 0.9);
        }
    }
    match kind {
        "shout" => {
            // Starburst.
            let spikes = 14;
            let mut pts = Vec::new();
            for i in 0..spikes * 2 {
                let ang = i as f32 / (spikes * 2) as f32 * std::f32::consts::TAU;
                let rr = if i % 2 == 0 { 1.0 } else { 0.78 };
                pts.push((cx + ang.cos() * bw * 0.58 * rr, cy + ang.sin() * bh * 0.72 * rr));
            }
            for i in 0..pts.len() {
                cv.triangle([(cx, cy), pts[i], pts[(i + 1) % pts.len()]], pal.bubble, 1.0);
            }
            for i in 0..pts.len() {
                let a = pts[i];
                let b = pts[(i + 1) % pts.len()];
                cv.line(a.0, a.1, b.0, b.1, 3.0, pal.ink, 1.0);
            }
        }
        "caption" => {
            cv.rounded_rect(cx - bw / 2.0, cy - bh / 2.0, cx + bw / 2.0, cy + bh / 2.0,
                6.0, [255, 240, 170], 1.0);
            cv.rounded_rect(cx - bw / 2.0, cy - bh / 2.0, cx + bw / 2.0, cy - bh / 2.0 + 3.0,
                2.0, pal.ink, 1.0);
        }
        "thought" => {
            // Cloud of overlapping discs.
            for i in 0..10 {
                let ang = i as f32 / 10.0 * std::f32::consts::TAU;
                cv.disc(cx + ang.cos() * bw * 0.38, cy + ang.sin() * bh * 0.34,
                    bh * 0.30, pal.bubble, 1.0);
            }
            cv.rounded_rect(cx - bw / 2.0, cy - bh / 2.0, cx + bw / 2.0, cy + bh / 2.0,
                bh * 0.42, pal.bubble, 1.0);
            cv.ellipse_ring(cx, cy, bw * 0.52, bh * 0.56, 2.5, pal.ink, 0.85);
        }
        _ => { // speech ellipse
            for y in (cy - bh / 2.0) as i32..=(cy + bh / 2.0) as i32 {
                let f = (y as f32 - cy) / (bh / 2.0);
                if f.abs() < 1.0 {
                    let half = bw / 2.0 * (1.0 - f * f).sqrt();
                    cv.rect(cx - half, y as f32, cx + half, y as f32 + 1.0, pal.bubble, 1.0);
                }
            }
            cv.ellipse_ring(cx, cy, bw / 2.0, bh / 2.0, 3.0, pal.ink, 1.0);
        }
    }
    let lh = size * 1.28;
    let start = cy - lh * lines.len().saturating_sub(1) as f32 / 2.0;
    for (i, line) in lines.iter().enumerate() {
        cv.text(line, cx, start + i as f32 * lh, size * scale, pal.ink);
    }
}

pub fn run_comic(req: &ComicRequest) -> Result<ComicResult> {
    let action = req.action.as_str();
    if !matches!(action, "panels" | "bubbles" | "page-turn" | "full") {
        return Err(inp(format!(
            "unknown comic action {action:?} (panels|bubbles|page-turn|full)"
        )));
    }
    if req.output.trim().is_empty() {
        return Err(inp("comic needs output"));
    }
    if req.pages.is_empty() {
        return Err(inp("comic needs caller pages[] (art is never invented or fetched)"));
    }
    if req.pages.len() > 60 {
        return Err(inp("comic pages cap 60"));
    }
    if action == "page-turn" && req.pages.len() < 2 {
        return Err(inp("comic page-turn needs at least 2 caller pages"));
    }
    let reading = if req.reading.is_empty() { "comic" } else { req.reading.as_str() };
    if !matches!(reading, "comic" | "manga") {
        return Err(inp(format!("unknown reading {reading:?} (comic|manga)")));
    }
    let manga = reading == "manga";
    let style_name = if req.style.is_empty() { "ink" } else { &req.style };
    let pal = palette(style_name)?;
    let output = PathBuf::from(&req.output);

    let mut total_panels = 0u32;
    let mut total_bubbles = 0u32;
    for (pi, page) in req.pages.iter().enumerate() {
        if page.panels.len() > 40 || page.bubbles.len() > 80 {
            return Err(inp("comic panels/bubbles caps 40/80 per page"));
        }
        total_panels += page.panels.len() as u32;
        total_bubbles += page.bubbles.len() as u32;
        for panel in &page.panels {
            if !(0.0..=1.0).contains(&panel.x) || !(0.0..=1.0).contains(&panel.y)
                || panel.w <= 0.0 || panel.h <= 0.0
                || panel.x + panel.w > 1.001 || panel.y + panel.h > 1.001
            {
                return Err(inp(format!(
                    "comic page {} panel rect outside page (normalised 0..1)", pi + 1
                )));
            }
        }
        for bubble in &page.bubbles {
            if bubble.text.trim().is_empty() {
                return Err(inp(format!("comic page {} bubble needs caller text", pi + 1)));
            }
            if !matches!(bubble.kind.as_str(), "" | "speech" | "thought" | "shout" | "caption") {
                return Err(inp(format!("unknown bubble kind {:?} (speech|thought|shout|caption)", bubble.kind)));
            }
            if !(0.0..=1.0).contains(&bubble.x) || !(0.0..=1.0).contains(&bubble.y) {
                return Err(inp("comic bubble centre outside page (normalised 0..1)"));
            }
        }
    }
    if action == "bubbles" && total_bubbles == 0 {
        return Err(inp("comic bubbles needs caller bubbles[] text"));
    }

    let (w, h, fps) = {
        let (w, h, _, fps) = check_canvas(
            if req.width == 0 { 1280 } else { req.width },
            if req.height == 0 { 720 } else { req.height },
            4000,
            if req.fps == 0 { 30 } else { req.fps },
        )?;
        (w, h, fps)
    };
    // Page rect: centred, comic-page aspect inside canvas.
    let page_h = h as f32 * 0.86;
    let page_w = (page_h * 0.72).min(w as f32 * 0.62);
    let page_rect = (
        (w as f32 - page_w) / 2.0,
        (h as f32 - page_h) / 2.0,
        (w as f32 + page_w) / 2.0,
        (h as f32 + page_h) / 2.0,
    );
    let (pw_px, ph_px) = (page_w.round() as u32, page_h.round() as u32);

    // Decode page + panel images at page resolution.
    let mut page_imgs: Vec<Option<Vec<u8>>> = Vec::new();
    let mut panel_imgs: Vec<Vec<Option<Vec<u8>>>> = Vec::new();
    let mut placeholder_pages = 0u32;
    for page in &req.pages {
        if page.image.trim().is_empty() {
            page_imgs.push(None);
            placeholder_pages += 1;
        } else {
            let p = PathBuf::from(&page.image);
            if !p.is_file() {
                return Err(inp(format!("page image {} not found", p.display())));
            }
            check_input_output(&p, &output)?;
            page_imgs.push(Some(frameio::decode_rgba_image(&p, pw_px, ph_px)?));
        }
        let mut imgs = Vec::new();
        for panel in &page.panels {
            if panel.image.trim().is_empty() {
                imgs.push(None);
            } else {
                let p = PathBuf::from(&panel.image);
                if !p.is_file() {
                    return Err(inp(format!("panel image {} not found", p.display())));
                }
                check_input_output(&p, &output)?;
                let iw = ((panel.w * pw_px as f64) as u32).max(8);
                let ih = ((panel.h * ph_px as f64) as u32).max(8);
                imgs.push(Some(frameio::decode_rgba_image(&p, iw, ih)?));
            }
        }
        panel_imgs.push(imgs);
    }

    let turn_ms = 900u64;
    let default_ms = req.pages.iter().map(|p| if p.hold_ms == 0 { 5000 } else { p.hold_ms })
        .sum::<u64>() + turn_ms * (req.pages.len() as u64 - 1);
    let want_ms = if req.duration_ms > 0 { req.duration_ms } else { default_ms };
    let (_, _, duration_ms, _) = check_canvas(w, h, want_ms.clamp(500, 300_000), fps)?;
    let frames = ((duration_ms as f64 * fps as f64) / 1000.0).round().max(1.0) as u32;

    // Page timeline: holds scaled to fit duration, turns between.
    let holds: Vec<u64> = req.pages.iter()
        .map(|p| if p.hold_ms == 0 { 5000 } else { p.hold_ms }).collect();
    let total_hold: u64 = holds.iter().sum();
    let turn_total = if matches!(action, "page-turn" | "full") {
        turn_ms * (req.pages.len() as u64 - 1)
    } else {
        0
    };
    let hold_budget = duration_ms.saturating_sub(turn_total).max(req.pages.len() as u64 * 400);
    let page_spans: Vec<(u64, u64)> = {
        let mut spans = Vec::new();
        let mut cursor = 0u64;
        for (i, hold) in holds.iter().enumerate() {
            let scaled = (*hold as f64 / total_hold.max(1) as f64 * hold_budget as f64) as u64;
            let end = if i + 1 == holds.len() { duration_ms } else { cursor + scaled.max(400) };
            spans.push((cursor, end.min(duration_ms)));
            cursor = end + if turn_total > 0 { turn_ms } else { 0 };
        }
        spans
    };

    let audio_path = req.audio_path.as_deref()
        .filter(|s| !s.trim().is_empty()).map(Path::new);
    if let Some(p) = audio_path {
        if !p.is_file() {
            return Err(inp(format!("audio {} not found", p.display())));
        }
        check_input_output(p, &output)?;
    }

    let mut notes = vec![
        "pages, panels and bubble text are caller data; art never invented or fetched".into(),
        format!("reading order: {reading}"),
    ];
    if placeholder_pages > 0 {
        notes.push(format!(
            "{placeholder_pages} page(s) without caller image drawn as labelled placeholder panels"
        ));
    }

    let pages = req.pages.clone();
    let orders: Vec<Vec<usize>> = pages.iter()
        .map(|p| reading_order(&p.panels, manga)).collect();
    let title = req.title.clone();
    let action_owned = action.to_string();

    // Draw one page into a fresh canvas (page-local rendering),
    // returning RGBA at canvas size for turn compositing.
    let draw_page = |page_idx: usize, local_ms: u64, span_ms: u64| -> Vec<u8> {
        let page = &pages[page_idx];
        let mut cv = Canvas::new(w, h, [pal.bg[0], pal.bg[1], pal.bg[2], 255]);
        // Desk gradient + page shadow/paper.
        for y in 0..h {
            let f = y as f32 / h.max(1) as f32;
            cv.rect(0.0, y as f32, w as f32, y as f32 + 1.0, pal.b, 0.10 * (1.0 - f));
        }
        cv.rounded_rect(page_rect.0 + 10.0, page_rect.1 + 14.0,
            page_rect.2 + 10.0, page_rect.3 + 14.0, 8.0, [0, 0, 0], 0.45);
        cv.rounded_rect(page_rect.0, page_rect.1, page_rect.2, page_rect.3,
            6.0, pal.page, 1.0);
        if let Some(img) = &page_imgs[page_idx] {
            cv.blit_rgba(img, pw_px, ph_px, page_rect.0, page_rect.1,
                page_rect.2, page_rect.3, "cover", 1.0, 0.0, 0.0, 1.0);
        }
        let order = &orders[page_idx];
        let n = order.len().max(1);
        // Reveal schedule: panels appear in reading order over
        // the first 75% of the page hold.
        let reveal_span = (span_ms as f64 * 0.75).max(1.0);
        let mut active_panel: Option<usize> = None;
        for (rank, &panel_idx) in order.iter().enumerate() {
            let panel = &page.panels[panel_idx];
            let appear = reveal_span * rank as f64 / n as f64;
            let shown = action_owned == "bubbles"
                || local_ms as f64 >= appear;
            let x0 = page_rect.0 + panel.x as f32 * page_w;
            let y0 = page_rect.1 + panel.y as f32 * page_h;
            let x1 = x0 + panel.w as f32 * page_w;
            let y1 = y0 + panel.h as f32 * page_h;
            if !shown {
                // Covered panel: halftone-ish muted block.
                cv.rect(x0, y0, x1, y1, pal.muted, 0.35);
                cv.rounded_rect(x0, y0, x1, y0 + 3.0, 2.0, pal.ink, 0.7);
                continue;
            }
            let since = (local_ms as f64 - appear).max(0.0);
            let is_active = since < reveal_span / n as f64;
            if is_active {
                active_panel = Some(panel_idx);
            }
            if let Some(img) = &panel_imgs[page_idx][panel_idx] {
                let iw = ((panel.w * pw_px as f64) as u32).max(8);
                let ih = ((panel.h * ph_px as f64) as u32).max(8);
                let zoom = if is_active { 1.0 + 0.05 * ease_out((since / 900.0).min(1.0)) } else { 1.0 };
                cv.blit_rgba(img, iw, ih, x0, y0, x1, y1, "cover", zoom, 0.0, 0.0, 1.0);
            } else if page_imgs[page_idx].is_none() {
                // Labelled placeholder art: sky/ground/sun shapes
                // vary by panel so reveal reads clearly.
                let hue_shift = (panel_idx * 47 % 90) as u8;
                cv.rect(x0, y0, x1, y1,
                    [180u8.saturating_sub(hue_shift), 200, 235], 1.0);
                cv.disc(x0 + (x1 - x0) * 0.78, y0 + (y1 - y0) * 0.24,
                    (y1 - y0) * 0.13, [255, 205, 84], 1.0);
                cv.triangle([(x0, y1), (x0 + (x1 - x0) * 0.45, y0 + (y1 - y0) * 0.45),
                    (x0 + (x1 - x0) * 0.8, y1)], [90, 150, 110], 1.0);
                cv.triangle([(x0 + (x1 - x0) * 0.4, y1),
                    (x0 + (x1 - x0) * 0.75, y0 + (y1 - y0) * 0.55), (x1, y1)],
                    [70, 125, 95], 1.0);
            }
            // Panel border; active panel accent + dim others.
            let border = if is_active { pal.a } else { pal.ink };
            let thick = if is_active { 6.0 } else { 3.5 };
            cv.line(x0, y0, x1, y0, thick, border, 1.0);
            cv.line(x1, y0, x1, y1, thick, border, 1.0);
            cv.line(x1, y1, x0, y1, thick, border, 1.0);
            cv.line(x0, y1, x0, y0, thick, border, 1.0);
            if !is_active && action_owned != "bubbles" {
                cv.rect(x0, y0, x1, y1, pal.page, 0.18);
            }
            if !panel.label.trim().is_empty() {
                cv.rounded_rect(x0 + 8.0, y1 - (y1 - y0) * 0.24,
                    x0 + (x1 - x0) * 0.62, y1 - 8.0, 8.0, pal.page, 0.92);
                cv.text(&panel.label, x0 + (x1 - x0) * 0.33, y1 - (y1 - y0) * 0.165,
                    ((y1 - y0) * 0.11).clamp(14.0, 40.0), pal.ink);
            }
        }
        if page.panels.is_empty() && page_imgs[page_idx].is_none() {
            cv.text(if page.title.is_empty() { "Caller page" } else { &page.title },
                w as f32 / 2.0, h as f32 / 2.0, 40.0, pal.muted);
        }
        // Bubbles appear with their panel (or staggered).
        for (bi, bubble) in page.bubbles.iter().enumerate() {
            let appear = if bubble.panel >= 0 {
                let rank = order.iter().position(|&p| p as i64 == bubble.panel)
                    .unwrap_or(order.len());
                reveal_span * rank as f64 / n as f64 + 250.0
            } else {
                reveal_span * (bi as f64 + 0.5) / page.bubbles.len().max(1) as f64
            };
            if action_owned == "panels" || (local_ms as f64) < appear {
                continue;
            }
            let pop = ((local_ms as f64 - appear) / 320.0).clamp(0.0, 1.0);
            draw_bubble(&mut cv, page_rect, bubble, &pal, pop);
        }
        let _ = active_panel;
        // Page number + title.
        cv.text(&format!("{} / {}", page_idx + 1, pages.len()),
            page_rect.2 - page_w * 0.07, page_rect.3 - page_h * 0.025,
            (page_h * 0.028).clamp(14.0, 32.0), pal.muted);
        if !page.title.trim().is_empty() {
            cv.text(&page.title, w as f32 / 2.0, page_rect.1 * 0.55,
                (page_h * 0.04).clamp(18.0, 46.0), pal.page);
        }
        cv.px
    };

    let render = |frame: u32| -> Vec<u8> {
        let at_ms = frame as u64 * 1000 / fps.max(1) as u64;
        // Locate page or turn transition.
        let mut page_idx = pages.len() - 1;
        let mut local_ms = at_ms.saturating_sub(page_spans[page_idx].0);
        let mut span_ms = page_spans[page_idx].1 - page_spans[page_idx].0;
        let mut turn: Option<(usize, f64)> = None;
        for (i, span) in page_spans.iter().enumerate() {
            if at_ms >= span.0 && at_ms < span.1 {
                page_idx = i;
                local_ms = at_ms - span.0;
                span_ms = span.1 - span.0;
                break;
            }
            if turn_total > 0 && i + 1 < page_spans.len()
                && at_ms >= span.1 && at_ms < page_spans[i + 1].0
            {
                page_idx = i;
                local_ms = span.1 - span.0;
                span_ms = local_ms;
                turn = Some((i, (at_ms - span.1) as f64 / turn_ms as f64));
                break;
            }
        }
        let base = draw_page(page_idx, local_ms, span_ms.max(1));
        let mut cv = Canvas::new(w, h, [pal.bg[0], pal.bg[1], pal.bg[2], 255]);
        cv.px = base;
        if let Some((from, prog)) = turn {
            let next_span = page_spans[from + 1].1 - page_spans[from + 1].0;
            let next = draw_page(from + 1, 0, next_span.max(1));
            let (out_scale, in_scale, fold_frac) = page_turn(ease_in_out(prog));
            // Incoming page underneath, revealed right of fold.
            let fold_x = page_rect.0 + fold_frac as f32 * page_w;
            cv.blit_rgba(&next, w, h, 0.0, 0.0, w as f32, h as f32,
                "cover", 1.0, 0.0, 0.0, 1.0);
            // Turning leaf: outgoing page compressed toward spine
            // (first half) then incoming leaf opening (second).
            let leaf = if prog < 0.5 { &cv.px.clone() } else { &next };
            let leaf_src = if prog < 0.5 {
                draw_page(from, span_ms, span_ms.max(1))
            } else {
                next.clone()
            };
            let _ = leaf;
            let scale = if prog < 0.5 { out_scale } else { in_scale } as f32;
            let leaf_w = page_w * scale.abs();
            if leaf_w > 2.0 {
                let (lx0, lx1) = if prog < 0.5 {
                    (fold_x - leaf_w, fold_x)
                } else {
                    (page_rect.0, page_rect.0 + leaf_w)
                };
                // Crop the page region out of the leaf frame,
                // then scale that crop into the turning strip.
                let (cx0, cy0) = (page_rect.0.max(0.0) as u32, page_rect.1.max(0.0) as u32);
                let mut crop = vec![0u8; (pw_px * ph_px * 4) as usize];
                for row in 0..ph_px {
                    let src_y = (cy0 + row).min(h - 1);
                    for col in 0..pw_px {
                        let src_x = (cx0 + col).min(w - 1);
                        let si = ((src_y * w + src_x) * 4) as usize;
                        let di = ((row * pw_px + col) * 4) as usize;
                        crop[di..di + 4].copy_from_slice(&leaf_src[si..si + 4]);
                    }
                }
                cv.blit_rgba(&crop, pw_px, ph_px, lx0, page_rect.1, lx1, page_rect.3,
                    "cover", 1.0, 0.0, 0.0, 1.0);
                // Fold shading + spine.
                cv.rect(fold_x - 3.0, page_rect.1, fold_x + 3.0, page_rect.3,
                    [0, 0, 0], 0.35);
                cv.line(page_rect.0, page_rect.1, page_rect.0, page_rect.3,
                    4.0, pal.ink, 0.8);
            }
        }
        if at_ms < 2600 && !title.trim().is_empty() {
            cv.rounded_rect(w as f32 * 0.22, h as f32 * 0.04,
                w as f32 * 0.78, h as f32 * 0.14, 16.0, pal.b, 0.92);
            cv.text(&title, w as f32 / 2.0, h as f32 * 0.09,
                (h as f32 * 0.052).clamp(24.0, 64.0), [255, 255, 255]);
        }
        cv.px
    };

    encode_rgba(&output, w, h, fps, frames, false, "qtrle", audio_path, render)?;
    let info = probe_media(&output)?;
    Ok(ComicResult {
        action: action.into(),
        output: output.display().to_string(),
        width: info.width,
        height: info.height,
        duration_ms: info.duration_ms,
        frames,
        pages: pages.len() as u32,
        panels: total_panels,
        bubbles: total_bubbles,
        reading: reading.into(),
        style: style_name.into(),
        placeholder_pages,
        verified: info.width == w && info.height == h
            && (info.duration_ms as i64 - duration_ms as i64).abs() <= 700,
        notes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn panel(x: f64, y: f64) -> ComicPanel {
        ComicPanel { x, y, w: 0.44, h: 0.4, label: String::new(), image: String::new() }
    }

    #[test]
    fn reading_order_and_turn_math() {
        let panels = vec![panel(0.04, 0.05), panel(0.52, 0.05), panel(0.04, 0.55), panel(0.52, 0.55)];
        assert_eq!(reading_order(&panels, false), vec![0, 1, 2, 3]);
        assert_eq!(reading_order(&panels, true), vec![1, 0, 3, 2]);
        let (out0, _, fold0) = page_turn(0.0);
        assert!((out0 - 1.0).abs() < 1e-9 && (fold0 - 1.0).abs() < 1e-9);
        let (out_mid, in_mid, fold_mid) = page_turn(0.5);
        assert!(out_mid.abs() < 1e-9 && in_mid.abs() < 1e-9);
        assert!((fold_mid - 0.5).abs() < 1e-9);
        let (_, in_end, _) = page_turn(1.0);
        assert!((in_end - 1.0).abs() < 1e-9);
    }

    #[test]
    fn refusals_are_named() {
        let no_pages = run_comic(&ComicRequest {
            action: "full".into(), output: "x.mp4".into(), ..Default::default()
        });
        assert!(format!("{:?}", no_pages.unwrap_err()).contains("caller pages"));
        let one_page_turn = run_comic(&ComicRequest {
            action: "page-turn".into(), output: "x.mp4".into(),
            pages: vec![ComicPage::default()], ..Default::default()
        });
        assert!(format!("{:?}", one_page_turn.unwrap_err()).contains("at least 2"));
    }
}
