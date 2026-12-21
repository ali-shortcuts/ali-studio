//! Multi-round-8 Round W: news broadcast pack, native Rust.
//! Lower thirds, scrolling ticker, split-screen interview,
//! weather/map caller-data cards, breaking-news banner.
//! All headlines/names/temperatures caller-supplied — nothing
//! fetched or invented, no weights. Source clip frames are
//! decoded at working size and composited in the raster.

use crate::driver_common::check_input_output;
use crate::frameio::{self, ClipFrames};
use crate::meme::wrap_text;
use crate::raster::{check_canvas, ease_out, encode_rgba, Canvas};
use crate::render_util::{inp, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WeatherCity {
    pub city: String,
    #[serde(default)]
    pub temp: String,
    #[serde(default)]
    pub condition: String,
    /// Normalised map pin 0..1 (caller position).
    #[serde(default)]
    pub x: f64,
    #[serde(default)]
    pub y: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NewsRequest {
    /// lower-third | ticker | split | weather | breaking | full
    pub action: String,
    #[serde(default)]
    pub output: String,
    #[serde(default)]
    pub source: Option<String>,
    /// Second guest clip for split interview.
    #[serde(default)]
    pub second_source: Option<String>,
    #[serde(default)]
    pub channel: String,
    #[serde(default)]
    pub headline: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub location: String,
    #[serde(default)]
    pub ticker_items: Vec<String>,
    #[serde(default)]
    pub cities: Vec<WeatherCity>,
    #[serde(default)]
    pub left_name: String,
    #[serde(default)]
    pub right_name: String,
    /// studio | classic | minimal
    #[serde(default)]
    pub style: String,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    #[serde(default)]
    pub fps: u32,
    #[serde(default)]
    pub duration_ms: u64,
    #[serde(default)]
    pub fa_digits: bool,
}

impl Default for NewsRequest {
    fn default() -> Self {
        Self {
            action: "full".into(),
            output: String::new(),
            source: None,
            second_source: None,
            channel: String::new(),
            headline: String::new(),
            name: String::new(),
            title: String::new(),
            location: String::new(),
            ticker_items: Vec::new(),
            cities: Vec::new(),
            left_name: String::new(),
            right_name: String::new(),
            style: String::new(),
            width: 0,
            height: 0,
            fps: 0,
            duration_ms: 0,
            fa_digits: false,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct NewsResult {
    pub action: String,
    pub output: String,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u64,
    pub frames: u32,
    pub cities: u32,
    pub ticker_items: u32,
    pub style: String,
    pub verified: bool,
    pub notes: Vec<String>,
}

struct Style {
    bg: [u8; 4],
    panel: [u8; 3],
    ink: [u8; 3],
    accent: [u8; 3],
    alert: [u8; 3],
}

fn style_colors(style: &str) -> Result<Style> {
    Ok(match style {
        "" | "studio" => Style {
            bg: [10, 18, 34, 255],
            panel: [16, 28, 52],
            ink: [245, 248, 252],
            accent: [230, 40, 50],
            alert: [200, 20, 35],
        },
        "classic" => Style {
            bg: [24, 24, 28, 255],
            panel: [36, 36, 42],
            ink: [250, 250, 248],
            accent: [240, 180, 40],
            alert: [200, 30, 30],
        },
        "minimal" => Style {
            bg: [240, 242, 246, 255],
            panel: [255, 255, 255],
            ink: [22, 28, 40],
            accent: [20, 90, 200],
            alert: [200, 30, 40],
        },
        other => {
            return Err(inp(format!(
                "unknown style {other:?} (studio|classic|minimal)"
            )))
        }
    })
}

/// Ticker x offset for a given time: text scrolls left at
/// `speed_px_s`, wrapping over text width + canvas width.
pub fn ticker_offset(ms: u64, text_w: f32, canvas_w: f32, speed_px_s: f32) -> f32 {
    let span = text_w + canvas_w;
    if span <= 0.0 {
        return canvas_w;
    }
    canvas_w - ((ms as f32 / 1000.0 * speed_px_s) % span)
}

fn load_clip(path: &Path, max_w: u32, max_h: u32) -> Result<ClipFrames> {
    if !path.exists() {
        return Err(inp(format!("source {} not found", path.display())));
    }
    frameio::decode_clip(path, max_w, max_h)
}

fn clip_canvas(clip: &ClipFrames, ms: u64, w: u32, h: u32) -> Canvas {
    let idx = ((ms as f64 / 1000.0) * clip.fps) as usize;
    let rgb = &clip.frames[idx.min(clip.frames.len() - 1)];
    let mut rgba = vec![0u8; (clip.width * clip.height * 4) as usize];
    for (i, p) in rgb.chunks_exact(3).enumerate() {
        rgba[i * 4..i * 4 + 3].copy_from_slice(p);
        rgba[i * 4 + 3] = 255;
    }
    let mut cv = Canvas::new(w, h, [0, 0, 0, 255]);
    cv.blit_rgba(&rgba, clip.width, clip.height, 0.0, 0.0, w as f32, h as f32, "cover", 1.0, 0.0, 0.0, 1.0);
    cv
}

fn draw_lower_third(cv: &mut Canvas, st: &Style, name: &str, title: &str, location: &str, ms: u64) {
    if name.trim().is_empty() && title.trim().is_empty() {
        return;
    }
    let (fw, fh) = (cv.w as f32, cv.h as f32);
    let slide = ease_out((ms as f64 / 600.0).min(1.0)) as f32;
    let size = (fh * 0.052).clamp(20.0, 56.0);
    let name_w = cv.text_width(name, size);
    let title_w = cv.text_width(title, size * 0.66);
    let card_w = (name_w.max(title_w) + size * 2.2).clamp(fw * 0.34, fw * 0.86);
    let card_h = size * 2.5;
    let x0 = fw * 0.045 - (1.0 - slide) * card_w;
    let y1 = fh * 0.90;
    let y0 = y1 - card_h;
    cv.rect(x0, y0, x0 + card_w, y1, st.panel, 0.92);
    cv.rect(x0, y0, x0 + size * 0.28, y1, st.accent, 1.0);
    cv.text(name, x0 + size * 0.85 + name_w / 2.0, y0 + size * 0.82, size, st.ink);
    if !title.trim().is_empty() {
        cv.text(title, x0 + size * 0.85 + title_w / 2.0, y0 + size * 1.78, size * 0.66, st.ink);
    }
    if !location.trim().is_empty() {
        let ls = size * 0.6;
        let lw = cv.text_width(location, ls) + ls * 1.6;
        cv.rect(x0, y0 - ls * 1.7, x0 + lw, y0, st.accent, 0.95);
        cv.text(location, x0 + lw / 2.0, y0 - ls * 0.85, ls, [255, 255, 255]);
    }
}

fn draw_ticker(cv: &mut Canvas, st: &Style, channel: &str, items: &[String], ms: u64) {
    if items.is_empty() {
        return;
    }
    let (fw, fh) = (cv.w as f32, cv.h as f32);
    let bar_h = (fh * 0.075).clamp(34.0, 76.0);
    let y0 = fh - bar_h;
    cv.rect(0.0, y0, fw, fh, [12, 12, 16], 0.94);
    let size = bar_h * 0.52;
    let text = items.join("   •   ");
    let tw = cv.text_width(&text, size);
    let x = ticker_offset(ms, tw, fw, fw * 0.16);
    cv.text(&text, x + tw / 2.0, y0 + bar_h / 2.0, size, [255, 255, 255]);
    if !channel.trim().is_empty() {
        let cw = cv.text_width(channel, size) + size * 1.8;
        cv.rect(0.0, y0, cw, fh, st.accent, 1.0);
        cv.text(channel, cw / 2.0, y0 + bar_h / 2.0, size, [255, 255, 255]);
    }
}

fn draw_breaking(cv: &mut Canvas, st: &Style, headline: &str, ms: u64) {
    if headline.trim().is_empty() {
        return;
    }
    let (fw, fh) = (cv.w as f32, cv.h as f32);
    let bar_h = (fh * 0.11).clamp(48.0, 110.0);
    let slide = ease_out((ms as f64 / 450.0).min(1.0)) as f32;
    let y0 = -(1.0 - slide) * bar_h;
    cv.rect(0.0, y0, fw, y0 + bar_h, st.alert, 0.97);
    // Pulsing LIVE-style dot (label is caller headline only).
    let pulse = 0.65 + 0.35 * ((ms as f64 / 280.0).sin() as f32);
    let size = (bar_h * 0.5).clamp(20.0, 54.0);
    cv.disc(fw * 0.045, y0 + bar_h / 2.0, size * 0.34, [255, 255, 255], pulse);
    let lines = wrap_text(cv, headline, size, fw * 0.86);
    let line = lines.first().cloned().unwrap_or_default();
    let tw = cv.text_width(&line, size);
    cv.text(&line, fw * 0.09 + tw / 2.0, y0 + bar_h / 2.0, size, [255, 255, 255]);
}

pub fn run_news(req: &NewsRequest) -> Result<NewsResult> {
    let action = req.action.as_str();
    if !matches!(action, "lower-third" | "ticker" | "split" | "weather" | "breaking" | "full") {
        return Err(inp(format!(
            "unknown news action {action:?} (lower-third|ticker|split|weather|breaking|full)"
        )));
    }
    if req.output.trim().is_empty() {
        return Err(inp("news needs output"));
    }
    let style_name = if req.style.is_empty() { "studio" } else { &req.style };
    let st = style_colors(style_name)?;
    let output = PathBuf::from(&req.output);
    if req.ticker_items.len() > 32 {
        return Err(inp("news ticker cap 32 items"));
    }
    if req.cities.len() > 24 {
        return Err(inp("news cities cap 24"));
    }
    for c in &req.cities {
        if !(0.0..=1.0).contains(&c.x) || !(0.0..=1.0).contains(&c.y) {
            return Err(inp(format!(
                "city {:?} pin ({}, {}) outside normalised 0..1",
                c.city, c.x, c.y
            )));
        }
    }
    let want_lower = matches!(action, "lower-third" | "full");
    let want_ticker = matches!(action, "ticker" | "full");
    let want_breaking = matches!(action, "breaking" | "full");
    if want_lower && req.name.trim().is_empty() && req.title.trim().is_empty() {
        return Err(inp("news lower-third/full needs name or title (caller)"));
    }
    if action == "ticker" && req.ticker_items.is_empty() {
        return Err(inp("news ticker needs ticker_items[] (caller headlines)"));
    }
    if want_breaking && req.headline.trim().is_empty() {
        return Err(inp("news breaking/full needs headline (caller)"));
    }
    if action == "weather" && req.cities.is_empty() {
        return Err(inp("news weather needs cities[] (caller data, never fetched)"));
    }
    let w_req = if req.width == 0 { 1280 } else { req.width };
    let h_req = if req.height == 0 { 720 } else { req.height };
    let source = req.source.clone().filter(|s| !s.trim().is_empty()).map(PathBuf::from);
    let second = req.second_source.clone().filter(|s| !s.trim().is_empty()).map(PathBuf::from);
    if action == "split" && (source.is_none() || second.is_none()) {
        return Err(inp("news split needs source and second_source (two caller clips)"));
    }
    let mut clip = None;
    let mut clip2 = None;
    let mut src_ms = 0u64;
    if let Some(src) = &source {
        check_input_output(src, &output)?;
        let c = load_clip(src, w_req, h_req)?;
        src_ms = c.duration_ms;
        clip = Some(c);
    }
    if let Some(src) = &second {
        check_input_output(src, &output)?;
        clip2 = Some(load_clip(src, w_req, h_req)?);
    }
    let total_ms = if req.duration_ms > 0 {
        req.duration_ms
    } else if src_ms > 0 {
        src_ms
    } else {
        6000
    };
    let (w, h, duration_ms, fps) = check_canvas(
        w_req,
        h_req,
        total_ms,
        if req.fps == 0 { 30 } else { req.fps },
    )?;
    let frames = (duration_ms * fps as u64 / 1000).max(1) as u32;
    let channel = req.channel.clone();
    let headline = req.headline.clone();
    let name = req.name.clone();
    let title = req.title.clone();
    let location = req.location.clone();
    let items = req.ticker_items.clone();
    let cities: Vec<WeatherCity> = req
        .cities
        .iter()
        .map(|c| {
            let mut c = c.clone();
            if req.fa_digits {
                c.temp = crate::dataviz::fa_digits(&c.temp);
            }
            c
        })
        .collect();
    let left_name = req.left_name.clone();
    let right_name = req.right_name.clone();
    let is_weather = action == "weather";
    let is_split = action == "split";
    let audio_src = source.clone().filter(|_| clip.as_ref().map(|c| c.has_audio).unwrap_or(false));
    encode_rgba(
        &output, w, h, fps, frames, false, "",
        audio_src.as_deref(),
        |frame| {
            let ms = frame as u64 * 1000 / fps as u64;
            let (fw, fh) = (w as f32, h as f32);
            let mut cv = if is_split {
                let mut cv = Canvas::new(w, h, st.bg);
                if let (Some(a), Some(b)) = (&clip, &clip2) {
                    for (c, x0) in [(a, 0.0f32), (b, fw / 2.0)] {
                        let idx = ((ms as f64 / 1000.0) * c.fps) as usize;
                        let rgb = &c.frames[idx.min(c.frames.len() - 1)];
                        let mut rgba = vec![0u8; (c.width * c.height * 4) as usize];
                        for (i, p) in rgb.chunks_exact(3).enumerate() {
                            rgba[i * 4..i * 4 + 3].copy_from_slice(p);
                            rgba[i * 4 + 3] = 255;
                        }
                        cv.blit_rgba(&rgba, c.width, c.height, x0, 0.0, x0 + fw / 2.0, fh, "cover", 1.0, 0.0, 0.0, 1.0);
                    }
                }
                cv.rect(fw / 2.0 - 3.0, 0.0, fw / 2.0 + 3.0, fh, st.accent, 1.0);
                let size = (fh * 0.05).clamp(20.0, 52.0);
                for (label, cx) in [(&left_name, fw * 0.25), (&right_name, fw * 0.75)] {
                    if !label.trim().is_empty() {
                        let tw = cv.text_width(label, size);
                        cv.rounded_rect(cx - tw / 2.0 - size, fh * 0.86, cx + tw / 2.0 + size, fh * 0.86 + size * 1.8, size * 0.3, st.panel, 0.9);
                        cv.text(label, cx, fh * 0.86 + size * 0.92, size, st.ink);
                    }
                }
                cv
            } else if is_weather {
                let mut cv = Canvas::new(w, h, st.bg);
                // Drawn map panel (caller pins, not real cartography).
                let (mx0, my0, mx1, my1) = (fw * 0.05, fh * 0.16, fw * 0.62, fh * 0.92);
                cv.rounded_rect(mx0, my0, mx1, my1, 18.0, st.panel, 1.0);
                for i in 1..6 {
                    let gx = mx0 + (mx1 - mx0) * i as f32 / 6.0;
                    let gy = my0 + (my1 - my0) * i as f32 / 6.0;
                    cv.line(gx, my0 + 8.0, gx, my1 - 8.0, 1.5, st.ink, 0.14);
                    cv.line(mx0 + 8.0, gy, mx1 - 8.0, gy, 1.5, st.ink, 0.14);
                }
                let size = (fh * 0.055).clamp(22.0, 58.0);
                let head = if headline.trim().is_empty() { "Weather" } else { &headline };
                cv.text(head, fw / 2.0, fh * 0.085, size, st.ink);
                for (i, c) in cities.iter().enumerate() {
                    let appear = ease_out(((ms as f64 / 900.0) - i as f64 * 0.18).clamp(0.0, 1.0)) as f32;
                    if appear <= 0.0 {
                        continue;
                    }
                    let px = mx0 + c.x as f32 * (mx1 - mx0);
                    let py = my0 + c.y as f32 * (my1 - my0);
                    cv.disc(px, py, size * 0.34, st.accent, 0.35 * appear);
                    cv.disc(px, py, size * 0.2, st.accent, appear);
                    let label = format!("{} {}", c.city, c.temp).trim().to_string();
                    let lw = cv.text_width(&label, size * 0.62);
                    cv.rounded_rect(px - lw / 2.0 - 10.0, py - size * 1.25, px + lw / 2.0 + 10.0, py - size * 0.45, 8.0, st.panel, 0.92 * appear);
                    cv.text(&label, px, py - size * 0.85, size * 0.62, st.ink);
                }
                // City cards right column.
                let card_x = fw * 0.66;
                let card_w = fw * 0.30;
                let rows = cities.len().max(1) as f32;
                let card_h = (((fh * 0.76) - (rows - 1.0) * 10.0) / rows).clamp(36.0, fh * 0.2);
                for (i, c) in cities.iter().enumerate() {
                    let appear = ease_out(((ms as f64 / 900.0) - i as f64 * 0.18).clamp(0.0, 1.0)) as f32;
                    if appear <= 0.0 {
                        continue;
                    }
                    let y0 = fh * 0.16 + i as f32 * (card_h + 10.0);
                    if y0 + card_h > fh * 0.96 {
                        break;
                    }
                    cv.rounded_rect(card_x, y0, card_x + card_w, y0 + card_h, 14.0, st.panel, appear);
                    cv.rect(card_x, y0, card_x + 8.0, y0 + card_h, st.accent, appear);
                    let cs = (card_h * 0.34).clamp(16.0, 44.0);
                    let city_w = cv.text_width(&c.city, cs);
                    cv.text(&c.city, card_x + 24.0 + city_w / 2.0, y0 + card_h * 0.36, cs, st.ink);
                    let detail = format!("{}  {}", c.temp, c.condition).trim().to_string();
                    let dw = cv.text_width(&detail, cs * 0.8);
                    cv.text(&detail, card_x + 24.0 + dw / 2.0, y0 + card_h * 0.74, cs * 0.8, st.accent);
                }
                cv
            } else if let Some(c) = &clip {
                clip_canvas(c, ms, w, h)
            } else {
                let mut cv = Canvas::new(w, h, st.bg);
                // Studio backdrop arcs.
                for i in 0..5 {
                    cv.ring(fw * 0.85, fh * 0.2, fh * (0.18 + i as f32 * 0.13), 3.0, st.accent, 0.16);
                }
                cv
            };
            if want_breaking && !is_weather {
                draw_breaking(&mut cv, &st, &headline, ms);
            }
            if want_lower && !is_weather && !is_split {
                draw_lower_third(&mut cv, &st, &name, &title, &location, ms);
            }
            if want_ticker && !is_weather {
                draw_ticker(&mut cv, &st, &channel, &items, ms);
            }
            if !channel.trim().is_empty() && !want_ticker {
                let size = (fh * 0.045).clamp(18.0, 46.0);
                let cw = cv.text_width(&channel, size) + size * 1.6;
                cv.rounded_rect(fw - cw - fw * 0.03, fh * 0.04, fw - fw * 0.03, fh * 0.04 + size * 1.8, size * 0.3, st.accent, 0.95);
                cv.text(&channel, fw - fw * 0.03 - cw / 2.0, fh * 0.04 + size * 0.92, size, [255, 255, 255]);
            }
            cv.px
        },
    )?;
    let info = crate::render_util::probe_media(&output)?;
    Ok(NewsResult {
        action: action.into(),
        output: output.display().to_string(),
        width: info.width,
        height: info.height,
        duration_ms: info.duration_ms,
        frames,
        cities: req.cities.len() as u32,
        ticker_items: req.ticker_items.len() as u32,
        style: style_name.into(),
        verified: info.width == w
            && info.height == h
            && (info.duration_ms as i64 - duration_ms as i64).abs() <= 700,
        notes: vec![
            "caller headlines/names/weather only, never fetched or invented".into(),
            "weather map is a drawn panel with caller pins, not real cartography".into(),
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ticker_wrap_and_refusals() {
        assert_eq!(ticker_offset(0, 500.0, 1000.0, 160.0), 1000.0);
        assert!(ticker_offset(1000, 500.0, 1000.0, 160.0) < 1000.0);
        // Wraps after span/speed seconds.
        let span_ms = ((1500.0 / 160.0) * 1000.0) as u64;
        assert!((ticker_offset(span_ms, 500.0, 1000.0, 160.0) - 1000.0).abs() < 2.0);
        assert!(style_colors("studio").is_ok());
        assert!(style_colors("neon").is_err());
        let req = NewsRequest { action: "weather".into(), output: "o.mp4".into(), ..Default::default() };
        assert!(run_news(&req).is_err()); // no cities
        let req = NewsRequest { action: "split".into(), output: "o.mp4".into(), ..Default::default() };
        assert!(run_news(&req).is_err()); // needs two clips
        let req = NewsRequest {
            action: "weather".into(),
            output: "o.mp4".into(),
            cities: vec![WeatherCity { city: "Kabul".into(), x: 2.0, y: 0.5, ..Default::default() }],
            ..Default::default()
        };
        assert!(run_news(&req).is_err()); // pin out of range
    }
}
