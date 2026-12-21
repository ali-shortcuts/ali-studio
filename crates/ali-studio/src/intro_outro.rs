//! Multi-round-11 Round AG: intro/outro builder, native Rust.
//! Logo reveal styles, channel name, drawn subscribe animation
//! (bell + button, all vector-drawn — no platform assets), end
//! screen cards with caller video slots. Caller logo/name/data
//! only; nothing downloaded, no weights.

use crate::frameio;
use crate::meme::wrap_text;
use crate::raster::{check_canvas, ease_out, encode_rgba, smoothstep, Canvas};
use crate::render_util::{inp, probe_media, run_ffmpeg, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EndCard {
    pub title: String,
    #[serde(default)]
    pub subtitle: String,
    /// Optional caller thumbnail image.
    #[serde(default)]
    pub image: Option<String>,
    #[serde(default)]
    pub duration: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IntroOutroRequest {
    /// intro | outro | subscribe | end-screen | full
    pub action: String,
    #[serde(default)]
    pub output: String,
    #[serde(default)]
    pub channel: String,
    #[serde(default)]
    pub tagline: String,
    /// Caller logo image (PNG with alpha preferred).
    #[serde(default)]
    pub logo: Option<String>,
    /// Optional background clip (looped, dimmed) / music.
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub music_path: Option<String>,
    /// reveal: zoom | slide | wipe | rings | minimal
    #[serde(default)]
    pub style: String,
    /// dark | light | brand (accent background)
    #[serde(default)]
    pub theme: String,
    #[serde(default)]
    pub accent: String,
    #[serde(default)]
    pub subscribe_text: String,
    #[serde(default)]
    pub subscribed_text: String,
    #[serde(default)]
    pub cards: Vec<EndCard>,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    /// 0 = by action (intro 3.5s, subscribe 4s, end 8s, full 12s).
    #[serde(default)]
    pub duration_ms: u64,
    #[serde(default)]
    pub fps: u32,
    #[serde(default)]
    pub transparent: bool,
}

impl Default for IntroOutroRequest {
    fn default() -> Self {
        Self {
            action: "full".into(), output: String::new(), channel: String::new(),
            tagline: String::new(), logo: None, source: None, music_path: None,
            style: String::new(), theme: String::new(), accent: String::new(),
            subscribe_text: String::new(), subscribed_text: String::new(),
            cards: Vec::new(), width: 0, height: 0, duration_ms: 0, fps: 0,
            transparent: false,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct IntroOutroResult {
    pub action: String,
    pub output: String,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u64,
    pub frames: u32,
    pub cards: u32,
    pub style: String,
    pub verified: bool,
    pub notes: Vec<String>,
}

struct Theme { bg: [u8; 4], bg2: [u8; 3], ink: [u8; 3], sub: [u8; 3], panel: [u8; 3] }

fn theme(name: &str, accent: [u8; 3]) -> Result<Theme> {
    Ok(match name {
        "" | "dark" => Theme { bg: [14, 16, 24, 255], bg2: [30, 34, 52], ink: [248, 248, 252], sub: [180, 186, 205], panel: [30, 34, 48] },
        "light" => Theme { bg: [246, 247, 250, 255], bg2: [226, 232, 244], ink: [24, 26, 34], sub: [90, 96, 112], panel: [255, 255, 255] },
        "brand" => Theme { bg: [accent[0], accent[1], accent[2], 255], bg2: accent, ink: [255, 255, 255], sub: [240, 240, 240], panel: [20, 20, 26] },
        other => return Err(inp(format!("unknown theme {other:?} (dark|light|brand)"))),
    })
}

fn parse_accent(s: &str) -> Result<[u8; 3]> {
    if s.trim().is_empty() {
        return Ok([255, 60, 70]);
    }
    frameio::parse_hex_color(s.trim())
        .ok_or_else(|| inp(format!("accent {s:?} is not #RRGGBB")))
}

/// Segment timeline for `full`: intro, subscribe, end-screen.
/// Pure: returns (segment, start_ms, end_ms) scaled to total.
pub fn full_segments(total_ms: u64) -> Vec<(&'static str, u64, u64)> {
    let intro = (total_ms as f64 * 0.30) as u64;
    let sub = (total_ms as f64 * 0.62) as u64;
    vec![
        ("intro", 0, intro),
        ("subscribe", intro, sub),
        ("end-screen", sub, total_ms),
    ]
}

/// Subscribe button state at local t (0..1): 0 idle, click at
/// 0.45, subscribed after, bell rings 0.62..0.9. Pure.
pub fn subscribe_state(t: f64) -> (bool, f64, f64) {
    let subscribed = t >= 0.50;
    let press = if (0.42..0.54).contains(&t) {
        1.0 - ((t - 0.48) / 0.06).abs().clamp(0.0, 1.0)
    } else {
        0.0
    };
    let bell = if (0.62..0.92).contains(&t) {
        ((t - 0.62) / 0.30 * std::f64::consts::TAU * 3.0).sin()
            * (1.0 - (t - 0.62) / 0.30)
    } else {
        0.0
    };
    (subscribed, press, bell)
}

fn draw_bell(cv: &mut Canvas, cx: f32, cy: f32, r: f32, color: [u8; 3], swing: f64) {
    let dx = (swing * r as f64 * 0.35) as f32;
    // Dome + skirt + clapper, all drawn.
    cv.disc(cx + dx, cy - r * 0.25, r * 0.72, color, 1.0);
    cv.rect(cx + dx - r * 0.72, cy - r * 0.25, cx + dx + r * 0.72, cy + r * 0.55, color, 1.0);
    cv.rounded_rect(cx + dx - r * 0.95, cy + r * 0.45, cx + dx + r * 0.95, cy + r * 0.72, r * 0.14, color, 1.0);
    cv.disc(cx + dx, cy + r * 0.92, r * 0.20, color, 1.0);
    cv.disc(cx + dx, cy - r * 1.02, r * 0.16, color, 1.0);
    if swing.abs() > 0.15 {
        for s in [-1.0f32, 1.0] {
            cv.ring(cx + dx + s * r * 1.25, cy, r * 0.42, 3.0, color, 0.55);
        }
    }
}

fn draw_cursor(cv: &mut Canvas, x: f32, y: f32, size: f32) {
    let pts = [
        (x, y),
        (x, y + size),
        (x + size * 0.30, y + size * 0.72),
        (x + size * 0.48, y + size * 1.05),
        (x + size * 0.62, y + size * 0.98),
        (x + size * 0.44, y + size * 0.66),
        (x + size * 0.72, y + size * 0.66),
    ];
    for i in 1..pts.len() - 1 {
        cv.triangle([pts[0], pts[i], pts[i + 1]], [255, 255, 255], 1.0);
    }
    cv.polyline(&[pts[0], pts[1], pts[2], pts[3], pts[4], pts[5], pts[6], pts[0]], 2.0, [20, 20, 26], 1.0);
}

#[allow(clippy::too_many_arguments)]
fn draw_intro(
    cv: &mut Canvas, t: f64, style: &str, th: &Theme, accent: [u8; 3],
    channel: &str, tagline: &str, logo: &Option<(Vec<u8>, u32, u32)>,
) {
    let (fw, fh) = (cv.w as f32, cv.h as f32);
    let (cx, cy) = (fw / 2.0, fh * 0.44);
    let logo_r = fh * 0.17;
    match style {
        "rings" => {
            for i in 0..3 {
                let rt = ((t * 1.4 - i as f64 * 0.16).clamp(0.0, 1.0)) as f32;
                if rt > 0.0 {
                    cv.ring(cx, cy, logo_r * (0.7 + rt * 1.5), 4.0, accent, (1.0 - rt) * 0.8);
                }
            }
        }
        "wipe" => {
            let wt = smoothstep((t / 0.55).clamp(0.0, 1.0)) as f32;
            cv.rect(fw * (0.5 - 0.42 * wt), cy + logo_r * 1.35,
                fw * (0.5 + 0.42 * wt), cy + logo_r * 1.35 + 5.0, accent, 1.0);
        }
        _ => {}
    }
    // Logo: caller image, else drawn monogram disc.
    let (scale, alpha, slide) = match style {
        "zoom" => (0.55 + 0.45 * ease_out((t / 0.5).clamp(0.0, 1.0)), 1.0, 0.0),
        "slide" => (1.0, 1.0, (1.0 - ease_out((t / 0.5).clamp(0.0, 1.0))) as f32 * -fw * 0.35),
        "minimal" => (1.0, (t / 0.6).clamp(0.0, 1.0) as f32, 0.0),
        _ => (0.8 + 0.2 * ease_out((t / 0.5).clamp(0.0, 1.0)), 1.0, 0.0),
    };
    let r = logo_r * scale as f32;
    if let Some((img, iw, ih)) = logo {
        cv.blit_rgba(img, *iw, *ih, cx + slide - r, cy - r, cx + slide + r, cy + r,
            "contain", 1.0, 0.0, 0.0, alpha);
    } else {
        cv.disc(cx + slide, cy, r, accent, alpha);
        cv.ring(cx + slide, cy, r, 4.0, th.ink, alpha * 0.9);
        let initial: String = channel.chars().take(1).collect();
        if !initial.is_empty() {
            cv.text(&initial, cx + slide, cy, r * 1.05, [255, 255, 255]);
        }
        // Play triangle badge.
        cv.triangle([
            (cx + slide + r * 0.52, cy + r * 0.62),
            (cx + slide + r * 0.52, cy + r * 1.02),
            (cx + slide + r * 0.88, cy + r * 0.82),
        ], th.ink, alpha);
    }
    // Channel name letters rise in.
    let name_t = ease_out(((t - 0.30) / 0.45).clamp(0.0, 1.0));
    if name_t > 0.0 && !channel.trim().is_empty() {
        let size = (fh * 0.085).clamp(30.0, 110.0);
        let y = fh * 0.70 + (1.0 - name_t as f32) * fh * 0.05;
        cv.outlined_text(channel, cx, y, size, th.ink, [0, 0, 0]);
        let tw = cv.text_width(channel, size);
        cv.rect(cx - tw / 2.0, y + size * 0.62, cx - tw / 2.0 + tw * name_t as f32,
            y + size * 0.62 + 5.0, accent, 1.0);
    }
    let tag_t = ease_out(((t - 0.55) / 0.4).clamp(0.0, 1.0));
    if tag_t > 0.0 && !tagline.trim().is_empty() {
        let size = (fh * 0.04).clamp(17.0, 48.0);
        for (i, line) in wrap_text(cv, tagline, size, fw * 0.86).iter().enumerate() {
            cv.text(line, cx, fh * 0.83 + i as f32 * size * 1.3, size, th.sub);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_subscribe(
    cv: &mut Canvas, t: f64, th: &Theme, accent: [u8; 3], channel: &str,
    sub_text: &str, subbed_text: &str, logo: &Option<(Vec<u8>, u32, u32)>,
) {
    let (fw, fh) = (cv.w as f32, cv.h as f32);
    let (subscribed, press, bell) = subscribe_state(t);
    let enter = ease_out((t / 0.22).clamp(0.0, 1.0)) as f32;
    let cy = fh * (0.56 - 0.06 * enter);
    // Card.
    let (cw, ch) = (fw * 0.62, fh * 0.30);
    let (x0, y0) = ((fw - cw) / 2.0, cy - ch / 2.0);
    cv.rounded_rect(x0 + 6.0, y0 + 8.0, x0 + cw + 6.0, y0 + ch + 8.0, 22.0, [0, 0, 0], 0.35 * enter);
    cv.rounded_rect(x0, y0, x0 + cw, y0 + ch, 22.0, th.panel, enter);
    // Avatar + channel.
    let ar = ch * 0.30;
    let (ax, ay) = (x0 + cw * 0.13, cy);
    if let Some((img, iw, ih)) = logo {
        cv.blit_rgba(img, *iw, *ih, ax - ar, ay - ar, ax + ar, ay + ar, "contain", 1.0, 0.0, 0.0, enter);
    } else {
        cv.disc(ax, ay, ar, accent, enter);
        let initial: String = channel.chars().take(1).collect();
        if !initial.is_empty() {
            cv.text(&initial, ax, ay, ar * 1.05, [255, 255, 255]);
        }
    }
    let nsize = (fh * 0.052).clamp(22.0, 64.0);
    let nw = cv.text_width(channel, nsize);
    cv.text(channel, x0 + cw * 0.13 + ar + 18.0 + nw / 2.0, cy - nsize * 0.55, nsize, th.ink);
    let s2 = "▶  Ali Studio";
    let sw = cv.text_width(s2, nsize * 0.55);
    cv.text(s2, x0 + cw * 0.13 + ar + 18.0 + sw / 2.0, cy + nsize * 0.55, nsize * 0.55, th.sub);
    // Button.
    let label = if subscribed { subbed_text } else { sub_text };
    let bsize = (fh * 0.042).clamp(18.0, 52.0);
    let bw = cv.text_width(label, bsize) * 1.25 + bsize * 2.6;
    let bh = bsize * 1.9 * (1.0 - press as f32 * 0.10);
    let bx1 = x0 + cw * 0.96;
    let bx0 = bx1 - bw - ch * 0.42;
    let btn_col = if subscribed { [90, 96, 110] } else { accent };
    cv.rounded_rect(bx0, cy - bh / 2.0, bx0 + bw, cy + bh / 2.0, bh / 2.0, btn_col, enter);
    cv.text(label, bx0 + bw / 2.0, cy, bsize, [255, 255, 255]);
    // Bell.
    let bell_col = if subscribed { accent } else { th.sub };
    draw_bell(cv, bx1 - ch * 0.16, cy, ch * 0.15, bell_col, bell);
    // Cursor travels to button, clicks, then to bell.
    let (tx, ty) = if t < 0.58 {
        (bx0 + bw / 2.0, cy + bh * 0.2)
    } else {
        (bx1 - ch * 0.16, cy)
    };
    let travel = ease_out(((t - 0.15) / 0.30).clamp(0.0, 1.0)) as f32;
    let travel2 = ease_out(((t - 0.54) / 0.12).clamp(0.0, 1.0)) as f32;
    let start = (fw * 0.85, fh * 0.95);
    let mid = (bx0 + bw / 2.0, cy + bh * 0.2);
    let cur = if t < 0.54 {
        (start.0 + (mid.0 - start.0) * travel, start.1 + (mid.1 - start.1) * travel)
    } else {
        (mid.0 + (tx - mid.0) * travel2, mid.1 + (ty - mid.1) * travel2)
    };
    if t > 0.12 && t < 0.97 {
        if press > 0.4 {
            cv.ring(cur.0, cur.1, 16.0 + press as f32 * 22.0, 3.0, accent, 0.8);
        }
        draw_cursor(cv, cur.0, cur.1, fh * 0.055);
    }
    // Confetti burst on subscribe.
    if (0.50..0.85).contains(&t) {
        let bt = ((t - 0.50) / 0.35) as f32;
        for i in 0..36 {
            let ang = i as f32 / 36.0 * std::f32::consts::TAU;
            let dist = bt * fh * 0.30 * (0.6 + (i % 5) as f32 * 0.14);
            let x = bx0 + bw / 2.0 + ang.cos() * dist;
            let y = cy + ang.sin() * dist + bt * bt * fh * 0.10;
            let col = [accent, [255, 205, 60], [80, 220, 160], [90, 160, 255]][i % 4];
            cv.disc(x, y, 4.5 * (1.0 - bt * 0.5), col, (1.0 - bt) * 0.95);
        }
    }
}

fn draw_end_screen(
    cv: &mut Canvas, t: f64, th: &Theme, accent: [u8; 3], channel: &str,
    cards: &[EndCard], card_imgs: &[Option<Vec<u8>>], logo: &Option<(Vec<u8>, u32, u32)>,
) {
    let (fw, fh) = (cv.w as f32, cv.h as f32);
    let title_size = (fh * 0.06).clamp(24.0, 76.0);
    let enter = ease_out((t / 0.18).clamp(0.0, 1.0)) as f32;
    cv.outlined_text(channel, fw / 2.0, fh * 0.11, title_size, th.ink, [0, 0, 0]);
    cv.rect(fw * 0.42, fh * 0.11 + title_size * 0.62, fw * (0.42 + 0.16 * enter),
        fh * 0.11 + title_size * 0.62 + 5.0, accent, 1.0);
    let n = cards.len().max(1);
    let cols = if n <= 2 { n } else if n <= 4 { 2 } else { 3 };
    let rows = n.div_ceil(cols);
    let area = (fw * 0.08, fh * 0.24, fw * 0.92, fh * 0.92);
    let cell_w = (area.2 - area.0) / cols as f32;
    let cell_h = (area.3 - area.1) / rows as f32;
    for (i, card) in cards.iter().enumerate() {
        let ct = ease_out(((t - 0.12 - i as f64 * 0.09) / 0.35).clamp(0.0, 1.0)) as f32;
        if ct <= 0.0 {
            continue;
        }
        let (col, row) = ((i % cols) as f32, (i / cols) as f32);
        let pad = 16.0;
        let x0 = area.0 + col * cell_w + pad;
        let y0 = area.1 + row * cell_h + pad + (1.0 - ct) * 36.0;
        let x1 = area.0 + (col + 1.0) * cell_w - pad;
        let y1 = area.1 + (row + 1.0) * cell_h - pad + (1.0 - ct) * 36.0;
        cv.rounded_rect(x0 + 5.0, y0 + 7.0, x1 + 5.0, y1 + 7.0, 18.0, [0, 0, 0], 0.32 * ct);
        cv.rounded_rect(x0, y0, x1, y1, 18.0, th.panel, ct);
        let thumb_h = (y1 - y0) * 0.62;
        if let Some(Some(img)) = card_imgs.get(i) {
            cv.blit_rgba(img, 640, 360, x0 + 10.0, y0 + 10.0, x1 - 10.0, y0 + thumb_h,
                "cover", 1.0, 0.0, 0.0, ct);
        } else {
            cv.rounded_rect(x0 + 10.0, y0 + 10.0, x1 - 10.0, y0 + thumb_h, 12.0, accent, 0.85 * ct);
            let (pcx, pcy) = ((x0 + x1) / 2.0, y0 + thumb_h / 2.0 + 5.0);
            let pr = thumb_h * 0.20;
            cv.disc(pcx, pcy, pr * 1.35, [0, 0, 0], 0.35 * ct);
            cv.triangle([(pcx - pr * 0.55, pcy - pr * 0.8), (pcx - pr * 0.55, pcy + pr * 0.8),
                (pcx + pr * 0.85, pcy)], [255, 255, 255], ct);
        }
        if !card.duration.trim().is_empty() {
            let ds = (fh * 0.028).clamp(13.0, 30.0);
            let dw = cv.text_width(&card.duration, ds);
            cv.rounded_rect(x1 - dw - 30.0, y0 + thumb_h - ds * 1.5, x1 - 18.0,
                y0 + thumb_h - 8.0, 6.0, [0, 0, 0], 0.75 * ct);
            cv.text(&card.duration, x1 - 24.0 - dw / 2.0, y0 + thumb_h - ds * 0.82, ds, [255, 255, 255]);
        }
        let tsize = ((y1 - y0) * 0.115).clamp(16.0, 42.0);
        for (li, line) in wrap_text(cv, &card.title, tsize, x1 - x0 - 36.0).iter().take(2).enumerate() {
            let lw = cv.text_width(line, tsize);
            cv.text(line, x0 + 18.0 + lw / 2.0, y0 + thumb_h + tsize * (0.85 + li as f32 * 1.25), tsize, th.ink);
        }
        if !card.subtitle.trim().is_empty() {
            let ssize = tsize * 0.72;
            let sw = cv.text_width(&card.subtitle, ssize);
            cv.text(&card.subtitle, x0 + 18.0 + sw / 2.0, y1 - ssize * 0.9, ssize, th.sub);
        }
    }
    if cards.is_empty() {
        // Channel card fallback.
        let r = fh * 0.16;
        if let Some((img, iw, ih)) = logo {
            cv.blit_rgba(img, *iw, *ih, fw / 2.0 - r, fh * 0.52 - r, fw / 2.0 + r, fh * 0.52 + r,
                "contain", 1.0, 0.0, 0.0, enter);
        } else {
            cv.disc(fw / 2.0, fh * 0.52, r, accent, enter);
            let initial: String = channel.chars().take(1).collect();
            if !initial.is_empty() {
                cv.text(&initial, fw / 2.0, fh * 0.52, r * 1.05, [255, 255, 255]);
            }
        }
    }
}

pub fn run_intro_outro(req: &IntroOutroRequest) -> Result<IntroOutroResult> {
    let action = req.action.as_str();
    if !matches!(action, "intro" | "outro" | "subscribe" | "end-screen" | "full") {
        return Err(inp(format!(
            "unknown intro-outro action {action:?} (intro|outro|subscribe|end-screen|full)"
        )));
    }
    if req.output.trim().is_empty() {
        return Err(inp("intro-outro needs output"));
    }
    if req.channel.trim().is_empty() {
        return Err(inp("intro-outro needs channel name (caller data)"));
    }
    let style = if req.style.is_empty() { "zoom" } else { &req.style };
    if !matches!(style, "zoom" | "slide" | "wipe" | "rings" | "minimal") {
        return Err(inp(format!("unknown style {style:?} (zoom|slide|wipe|rings|minimal)")));
    }
    if req.cards.len() > 6 {
        return Err(inp("end-screen cards cap 6"));
    }
    let accent = parse_accent(&req.accent)?;
    let th = theme(&req.theme, accent)?;
    let output = PathBuf::from(&req.output);
    let default_ms = match action {
        "intro" | "outro" => 3500,
        "subscribe" => 4000,
        "end-screen" => 8000,
        _ => 12000,
    };
    let (w, h, duration_ms, fps) = check_canvas(
        if req.width == 0 { 1280 } else { req.width },
        if req.height == 0 { 720 } else { req.height },
        if req.duration_ms == 0 { default_ms } else { req.duration_ms },
        if req.fps == 0 { 30 } else { req.fps },
    )?;
    let frames = (duration_ms * fps as u64 / 1000).max(1) as u32;
    let logo: Option<(Vec<u8>, u32, u32)> = match req.logo.clone().filter(|s| !s.trim().is_empty()) {
        Some(p) => {
            let img = frameio::decode_rgba_image(Path::new(&p), 512, 512)?;
            Some((img, 512, 512))
        }
        None => None,
    };
    let card_imgs: Vec<Option<Vec<u8>>> = req.cards.iter().map(|c| {
        c.image.clone().filter(|s| !s.trim().is_empty())
            .and_then(|p| frameio::decode_rgba_image(Path::new(&p), 640, 360).ok())
    }).collect();
    let mut clip: Option<frameio::ClipFrames> = None;
    if let Some(src) = req.source.clone().filter(|s| !s.trim().is_empty()) {
        crate::driver_common::check_input_output(Path::new(&src), &output)?;
        clip = Some(frameio::decode_clip(Path::new(&src), w, h)?);
    }
    let music = req.music_path.clone().filter(|s| !s.trim().is_empty()).map(PathBuf::from);
    if let Some(mp) = &music {
        if !mp.exists() {
            return Err(inp(format!("music {} not found", mp.display())));
        }
    }
    let sub_text = if req.subscribe_text.trim().is_empty() { "Subscribe" } else { &req.subscribe_text }.to_string();
    let subbed_text = if req.subscribed_text.trim().is_empty() { "Subscribed ✓" } else { &req.subscribed_text }.to_string();
    let channel = req.channel.clone();
    let tagline = req.tagline.clone();
    let cards = req.cards.clone();
    let style_owned = style.to_string();
    let action_owned = action.to_string();
    let transparent = req.transparent;
    // encode_rgba uses -shortest: loop short music to duration
    // so the frame pipe never breaks (measured demo failure).
    let mut looped_music: Option<PathBuf> = None;
    if let Some(mp) = &music {
        // Always loop+trim: probe_media needs a video stream,
        // music may be audio-only (measured demo failure).
        {
            let tmp = std::env::temp_dir()
                .join(format!("ali-studio-intro-music-{}.wav", std::process::id()));
            run_ffmpeg(&[
                "-y".into(), "-v".into(), "error".into(),
                "-stream_loop".into(), "-1".into(),
                "-i".into(), mp.to_string_lossy().into_owned(),
                "-t".into(), format!("{:.3}", duration_ms as f64 / 1000.0),
                "-c:a".into(), "pcm_s16le".into(),
                tmp.to_string_lossy().into_owned(),
            ], "intro music loop")?;
            looped_music = Some(tmp);
        }
    }
    let audio_ref = looped_music.as_deref().or(music.as_deref());
    let encode = encode_rgba(&output, w, h, fps, frames, transparent, "",
        audio_ref, |frame| {
        let ms = frame as u64 * 1000 / fps as u64;
        let t = ms as f64 / duration_ms.max(1) as f64;
        let mut cv = Canvas::new(w, h, if transparent { [0, 0, 0, 0] } else { th.bg });
        let (fw, fh) = (w as f32, h as f32);
        if !transparent {
            for y in 0..h {
                let tt = y as f32 / h as f32;
                let col = [
                    (th.bg[0] as f32 + (th.bg2[0] as f32 - th.bg[0] as f32) * tt) as u8,
                    (th.bg[1] as f32 + (th.bg2[1] as f32 - th.bg[1] as f32) * tt) as u8,
                    (th.bg[2] as f32 + (th.bg2[2] as f32 - th.bg[2] as f32) * tt) as u8,
                ];
                cv.rect(0.0, y as f32, fw, y as f32 + 1.0, col, 1.0);
            }
            // Accent corner glow.
            cv.disc(fw * 0.92, fh * 0.06, fh * 0.42, accent, 0.13);
            cv.disc(fw * 0.05, fh * 0.96, fh * 0.36, accent, 0.10);
        }
        if let Some(c) = &clip {
            let fi = if c.duration_ms > 0 {
                (((ms % c.duration_ms) as f64 / 1000.0) * c.fps) as usize
            } else { 0 };
            let fi = fi.min(c.frames.len() - 1);
            let base = Canvas::from_rgb(c.width, c.height, &c.frames[fi]);
            cv.blit_rgba(&base.px, c.width, c.height, 0.0, 0.0, fw, fh, "cover", 1.0, 0.0, 0.0, 0.4);
        }
        match action_owned.as_str() {
            "intro" => draw_intro(&mut cv, t, &style_owned, &th, accent, &channel, &tagline, &logo),
            "outro" => {
                // Outro = intro reversed feel: end card + thanks.
                draw_intro(&mut cv, (t * 1.15).min(1.0), &style_owned, &th, accent, &channel,
                    if tagline.trim().is_empty() { "Thanks for watching" } else { &tagline }, &logo);
            }
            "subscribe" => draw_subscribe(&mut cv, t, &th, accent, &channel, &sub_text, &subbed_text, &logo),
            "end-screen" => draw_end_screen(&mut cv, t, &th, accent, &channel, &cards, &card_imgs, &logo),
            _ => {
                // full: intro -> subscribe -> end-screen, crossfade
                // by segment-local t (hard cut + enter anims).
                let segs = full_segments(duration_ms);
                let (seg, s0, s1) = segs.iter()
                    .find(|(_, a, b)| ms >= *a && ms < *b)
                    .copied().unwrap_or(segs[2]);
                let lt = (ms.saturating_sub(s0)) as f64 / (s1 - s0).max(1) as f64;
                match seg {
                    "intro" => draw_intro(&mut cv, lt, &style_owned, &th, accent, &channel, &tagline, &logo),
                    "subscribe" => draw_subscribe(&mut cv, lt, &th, accent, &channel, &sub_text, &subbed_text, &logo),
                    _ => draw_end_screen(&mut cv, lt, &th, accent, &channel, &cards, &card_imgs, &logo),
                }
            }
        }
        // Fade out last 300 ms (not on transparent).
        if !transparent && duration_ms - ms < 300 {
            let a = 1.0 - (duration_ms - ms) as f32 / 300.0;
            cv.rect(0.0, 0.0, fw, fh, [0, 0, 0], a.clamp(0.0, 1.0));
        }
        cv.px
    });
    if let Some(tmp) = &looped_music {
        let _ = std::fs::remove_file(tmp);
    }
    encode?;
    let info = probe_media(&output)?;
    Ok(IntroOutroResult {
        action: action.into(),
        output: output.display().to_string(),
        width: info.width,
        height: info.height,
        duration_ms: info.duration_ms,
        frames,
        cards: req.cards.len() as u32,
        style: style.into(),
        verified: info.width == w && info.height == h
            && (info.duration_ms as i64 - duration_ms as i64).abs() <= 700,
        notes: vec![
            "all graphics drawn natively in Rust (bell/button/cursor/cards); no platform assets".into(),
            if logo.is_some() { "caller logo image used".into() } else { "monogram logo drawn from channel initial".into() },
            match action {
                "full" => "segments: intro 30% + subscribe 32% + end-screen 38%".into(),
                "end-screen" => format!("{} caller end cards", req.cards.len()),
                _ => format!("style {style}"),
            },
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segments_and_subscribe() {
        let segs = full_segments(12000);
        assert_eq!(segs.len(), 3);
        assert_eq!(segs[0].1, 0);
        assert_eq!(segs[2].2, 12000);
        assert!(!subscribe_state(0.2).0);
        assert!(subscribe_state(0.7).0);
        assert!(subscribe_state(0.48).1 > 0.9);
        assert!(parse_accent("#ff3c46").is_ok());
        assert!(parse_accent("red").is_err());
        let bad = IntroOutroRequest { action: "intro".into(), output: "o.mp4".into(), ..Default::default() };
        assert!(run_intro_outro(&bad).is_err());
    }
}
