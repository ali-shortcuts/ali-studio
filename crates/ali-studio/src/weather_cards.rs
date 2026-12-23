//! Multi-round-19 Round BD: weather / news data cards,
//! native Rust. Every value is caller-supplied — no forecast
//! is fetched or invented, no network, no weights.

use crate::presentation::draw_wrapped;
use crate::raster::{check_canvas, encode_rgba, Canvas};
use crate::render_util::{inp, probe_media, Result};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WeatherDay {
    /// Caller label, e.g. "Today" / "Saturday".
    pub label: String,
    /// sunny | partly | cloudy | rain | storm | snow | fog | clear-night
    #[serde(default)]
    pub condition: String,
    /// Caller temperature (in `unit`); f64::NAN-free, use has_temp.
    #[serde(default)]
    pub temp: f64,
    #[serde(default)]
    pub has_temp: bool,
    #[serde(default)]
    pub low: f64,
    #[serde(default)]
    pub high: f64,
    #[serde(default)]
    pub has_range: bool,
    /// Caller humidity percent 0..=100; negative = not shown.
    #[serde(default = "neg")]
    pub humidity: f64,
    /// Caller wind km/h; negative = not shown.
    #[serde(default = "neg")]
    pub wind_kmh: f64,
    /// Caller precipitation chance percent; negative = hidden.
    #[serde(default = "neg")]
    pub precip_pct: f64,
    #[serde(default)]
    pub note: String,
}

fn neg() -> f64 { -1.0 }

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct NewsCard {
    pub title: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub time_label: String,
    #[serde(default)]
    pub hold_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WeatherCardsRequest {
    /// today | forecast | news | full
    pub action: String,
    #[serde(default)]
    pub output: String,
    #[serde(default)]
    pub city: String,
    /// C | F (caller values are already in this unit)
    #[serde(default)]
    pub unit: String,
    #[serde(default)]
    pub days: Vec<WeatherDay>,
    #[serde(default)]
    pub news: Vec<NewsCard>,
    /// sky | studio | minimal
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

impl Default for WeatherCardsRequest {
    fn default() -> Self {
        Self {
            action: "full".into(), output: String::new(), city: String::new(),
            unit: String::new(), days: Vec::new(), news: Vec::new(),
            style: String::new(), width: 0, height: 0, duration_ms: 0,
            fps: 0, fa_digits: false,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WeatherCardsResult {
    pub action: String,
    pub output: String,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u64,
    pub frames: u32,
    pub days: u32,
    pub news: u32,
    pub unit: String,
    pub style: String,
    pub verified: bool,
    pub notes: Vec<String>,
}

pub fn valid_condition(c: &str) -> bool {
    matches!(c, "" | "sunny" | "partly" | "cloudy" | "rain" | "storm" | "snow" | "fog" | "clear-night")
}

/// Fraction of `v` inside [lo, hi] for the temp-range bar.
pub fn range_frac(v: f64, lo: f64, hi: f64) -> f64 {
    if hi <= lo { return 0.5; }
    ((v - lo) / (hi - lo)).clamp(0.0, 1.0)
}

struct Style { bg: [u8; 4], panel: [u8; 3], ink: [u8; 3], accent: [u8; 3], muted: [u8; 3] }

fn style_colors(style: &str) -> Result<Style> {
    Ok(match style {
        "" | "sky" => Style { bg: [18, 52, 96, 255], panel: [28, 74, 128], ink: [250, 252, 255], accent: [255, 205, 70], muted: [180, 210, 240] },
        "studio" => Style { bg: [14, 18, 30, 255], panel: [26, 34, 54], ink: [246, 248, 252], accent: [70, 200, 255], muted: [160, 175, 200] },
        "minimal" => Style { bg: [244, 246, 250, 255], panel: [255, 255, 255], ink: [30, 38, 52], accent: [240, 140, 40], muted: [110, 122, 140] },
        other => return Err(inp(format!("unknown style {other:?} (sky|studio|minimal)"))),
    })
}

/// Drawn weather icon (no assets): sun/cloud/rain/storm/snow/fog.
fn draw_icon(cv: &mut Canvas, cond: &str, cx: f32, cy: f32, r: f32, ink: [u8; 3], accent: [u8; 3], t: f32) {
    let cloud = |cv: &mut Canvas, cx: f32, cy: f32, r: f32| {
        cv.disc(cx - r * 0.45, cy + r * 0.10, r * 0.52, ink, 1.0);
        cv.disc(cx + r * 0.05, cy - r * 0.18, r * 0.66, ink, 1.0);
        cv.disc(cx + r * 0.52, cy + r * 0.12, r * 0.48, ink, 1.0);
        cv.rect(cx - r * 0.95, cy, cx + r * 0.98, cy + r * 0.55, ink, 1.0);
    };
    match cond {
        "sunny" => {
            for i in 0..8 {
                let a = i as f32 * std::f32::consts::PI / 4.0 + t * 0.15;
                cv.line(cx + a.cos() * r * 0.72, cy + a.sin() * r * 0.72,
                        cx + a.cos() * r * 1.05, cy + a.sin() * r * 1.05, r * 0.12, accent, 1.0);
            }
            cv.disc(cx, cy, r * 0.58, accent, 1.0);
        }
        "clear-night" => {
            cv.disc(cx, cy, r * 0.72, accent, 1.0);
            cv.disc(cx + r * 0.38, cy - r * 0.22, r * 0.60, [18, 52, 96], 1.0);
            cv.disc(cx + r * 0.75, cy + r * 0.45, r * 0.10, ink, 1.0);
            cv.disc(cx - r * 0.80, cy - r * 0.55, r * 0.08, ink, 1.0);
        }
        "partly" => {
            cv.disc(cx - r * 0.42, cy - r * 0.42, r * 0.42, accent, 1.0);
            cloud(cv, cx + r * 0.18, cy + r * 0.22, r * 0.78);
        }
        "cloudy" => cloud(cv, cx, cy, r),
        "rain" | "storm" => {
            cloud(cv, cx, cy - r * 0.28, r * 0.92);
            if cond == "storm" {
                cv.triangle([(cx - r * 0.08, cy + r * 0.28), (cx + r * 0.38, cy + r * 0.28), (cx - r * 0.02, cy + r * 0.95)], accent, 1.0);
                cv.triangle([(cx - r * 0.02, cy + r * 0.55), (cx + r * 0.30, cy + r * 0.55), (cx - r * 0.28, cy + r * 1.15)], accent, 1.0);
            } else {
                for i in -1..=1 {
                    let x = cx + i as f32 * r * 0.5;
                    let drop = ((t * 1.4 + i as f32 * 0.33) % 1.0) * r * 0.3;
                    cv.line(x, cy + r * 0.42 + drop, x - r * 0.14, cy + r * 0.85 + drop, r * 0.10, [110, 190, 255], 1.0);
                }
            }
        }
        "snow" => {
            cloud(cv, cx, cy - r * 0.28, r * 0.92);
            for i in -1..=1 {
                for j in 0..2 {
                    let x = cx + i as f32 * r * 0.52;
                    let y = cy + r * (0.55 + 0.42 * j as f32);
                    for k in 0..3 {
                        let a = k as f32 * std::f32::consts::PI / 3.0;
                        cv.line(x - a.cos() * r * 0.16, y - a.sin() * r * 0.16,
                                x + a.cos() * r * 0.16, y + a.sin() * r * 0.16, r * 0.06, ink, 1.0);
                    }
                }
            }
        }
        "fog" => {
            cloud(cv, cx, cy - r * 0.35, r * 0.85);
            for j in 0..3 {
                let y = cy + r * (0.35 + 0.30 * j as f32);
                let off = ((t * 0.4 + j as f32 * 0.3).sin()) * r * 0.12;
                cv.line(cx - r * 0.8 + off, y, cx + r * 0.8 + off, y, r * 0.10, ink, 0.75);
            }
        }
        _ => cloud(cv, cx, cy, r),
    }
}

pub fn run_weather_cards(req: &WeatherCardsRequest) -> Result<WeatherCardsResult> {
    let action = req.action.as_str();
    if !matches!(action, "today" | "forecast" | "news" | "full") {
        return Err(inp(format!("unknown weather-cards action {action:?} (today|forecast|news|full)")));
    }
    if req.output.trim().is_empty() {
        return Err(inp("weather-cards needs output"));
    }
    if req.days.len() > 14 || req.news.len() > 20 {
        return Err(inp("weather-cards caps: days 14, news 20"));
    }
    for d in &req.days {
        if !valid_condition(&d.condition) {
            return Err(inp(format!(
                "unknown condition {:?} (sunny|partly|cloudy|rain|storm|snow|fog|clear-night)", d.condition)));
        }
        if d.has_range && d.high < d.low {
            return Err(inp(format!("day {:?}: high < low", d.label)));
        }
    }
    match action {
        "today" | "forecast" if req.days.is_empty() => {
            return Err(inp("weather-cards today/forecast needs days[] (caller forecast values; nothing is fetched)"));
        }
        "news" if req.news.is_empty() => {
            return Err(inp("weather-cards news needs news[] (caller headlines)"));
        }
        "full" if req.days.is_empty() && req.news.is_empty() => {
            return Err(inp("weather-cards full needs days[] or news[]"));
        }
        _ => {}
    }
    let unit = if req.unit.is_empty() { "C" } else { req.unit.as_str() };
    if !matches!(unit, "C" | "F") {
        return Err(inp(format!("unknown unit {unit:?} (C|F)")));
    }
    let style_name = if req.style.is_empty() { "sky" } else { &req.style };
    let st = style_colors(style_name)?;

    // Segment plan: today card, forecast strip, news cards.
    let show_today = matches!(action, "today" | "full") && !req.days.is_empty();
    let show_forecast = matches!(action, "forecast" | "full") && req.days.len() > 1;
    let show_news = matches!(action, "news" | "full") && !req.news.is_empty();
    let today_ms = if show_today { 5000 } else { 0 };
    let forecast_ms = if show_forecast { 6000 } else if action == "forecast" { 6000 } else { 0 };
    let news_spans: Vec<(usize, u64, u64)> = {
        let mut v = Vec::new();
        let mut t = 0u64;
        if show_news {
            for (i, n) in req.news.iter().enumerate() {
                let hold = if n.hold_ms == 0 { 4000 } else { n.hold_ms.max(1000) };
                v.push((i, t, t + hold));
                t += hold;
            }
        }
        v
    };
    let news_ms = news_spans.last().map(|&(_, _, b)| b).unwrap_or(0);
    let planned = if req.duration_ms > 0 {
        req.duration_ms
    } else {
        (today_ms + forecast_ms + news_ms).max(4000)
    };
    let (w, h, duration_ms, fps) = check_canvas(
        if req.width == 0 { 1280 } else { req.width },
        if req.height == 0 { 720 } else { req.height },
        planned.max(500),
        if req.fps == 0 { 30 } else { req.fps },
    )?;
    let frames = (duration_ms * fps as u64 / 1000).max(1) as u32;

    let days = req.days.clone();
    let news = req.news.clone();
    let city = req.city.clone();
    let unit_s = unit.to_string();
    let fa = req.fa_digits;
    let num = move |s: String| if fa { crate::dataviz::fa_digits(&s) } else { s };
    let output = PathBuf::from(&req.output);
    encode_rgba(&output, w, h, fps, frames, false, "", None, |frame| {
        let ms = frame as u64 * 1000 / fps as u64;
        let t = ms as f32 / 1000.0;
        let mut cv = Canvas::new(w, h, st.bg);
        let (fw, fh) = (w as f32, h as f32);
        // Soft gradient bands.
        for i in 0..6 {
            cv.rect(0.0, fh * i as f32 / 6.0, fw, fh * (i + 1) as f32 / 6.0,
                    [255, 255, 255], 0.015 * i as f32);
        }
        if ms < today_ms {
            let d = &days[0];
            if !city.trim().is_empty() {
                cv.text(&city, fw / 2.0, fh * 0.12, (fh * 0.07).clamp(30.0, 96.0), st.ink);
            }
            if !d.label.trim().is_empty() {
                cv.text(&d.label, fw / 2.0, fh * 0.21, (fh * 0.045).clamp(20.0, 64.0), st.muted);
            }
            draw_icon(&mut cv, &d.condition, fw * 0.30, fh * 0.52, fh * 0.20, st.ink, st.accent, t);
            if d.has_temp {
                let temp = num(format!("{:.0}°{}", d.temp, unit_s));
                cv.text(&temp, fw * 0.68, fh * 0.50, (fh * 0.20).clamp(60.0, 220.0), st.ink);
            }
            let mut chips: Vec<String> = Vec::new();
            if d.has_range { chips.push(num(format!("{:.0}° / {:.0}°", d.low, d.high))); }
            if d.humidity >= 0.0 { chips.push(num(format!("{:.0}%", d.humidity))); }
            if d.wind_kmh >= 0.0 { chips.push(num(format!("{:.0} km/h", d.wind_kmh))); }
            if d.precip_pct >= 0.0 { chips.push(num(format!("{:.0}% rain", d.precip_pct))); }
            for (i, chip) in chips.iter().enumerate() {
                let x = fw * (0.18 + 0.21 * i as f32);
                cv.rounded_rect(x - fw * 0.09, fh * 0.80, x + fw * 0.09, fh * 0.89, 14.0, st.panel, 0.92);
                cv.text(chip, x, fh * 0.845, (fh * 0.04).clamp(18.0, 56.0), st.ink);
            }
            if !d.note.trim().is_empty() {
                draw_wrapped(&mut cv, &d.note, fw / 2.0, fh * 0.95, (fh * 0.035).clamp(16.0, 52.0), fw * 0.9, st.muted);
            }
            return cv.px;
        }
        let ms2 = ms - today_ms;
        if ms2 < forecast_ms {
            let prog = (ms2 as f32 / forecast_ms.max(1) as f32).min(1.0);
            let head = if city.trim().is_empty() { "Forecast".to_string() } else { city.clone() };
            cv.text(&head, fw / 2.0, fh * 0.11, (fh * 0.06).clamp(26.0, 84.0), st.ink);
            let n = days.len().max(1) as f32;
            let lo_all = days.iter().filter(|d| d.has_range).map(|d| d.low).fold(f64::INFINITY, f64::min);
            let hi_all = days.iter().filter(|d| d.has_range).map(|d| d.high).fold(f64::NEG_INFINITY, f64::max);
            for (i, d) in days.iter().enumerate() {
                let cx = fw * (0.08 + 0.84 * (i as f32 + 0.5) / n);
                let card_w = fw * 0.84 / n * 0.88;
                let rise = ((prog * 1.6) - i as f32 * 0.12).clamp(0.0, 1.0);
                let top = fh * (0.24 + 0.10 * (1.0 - rise));
                cv.rounded_rect(cx - card_w / 2.0, top, cx + card_w / 2.0, fh * 0.88, 18.0, st.panel, 0.94);
                cv.text(&d.label, cx, top + fh * 0.06, (fh * 0.04).clamp(16.0, 54.0), st.muted);
                draw_icon(&mut cv, &d.condition, cx, top + fh * 0.22, fh * 0.085, st.ink, st.accent, t + i as f32);
                if d.has_temp {
                    let temp = num(format!("{:.0}°", d.temp));
                    cv.text(&temp, cx, top + fh * 0.40, (fh * 0.065).clamp(24.0, 88.0), st.ink);
                }
                if d.has_range && lo_all.is_finite() {
                    // Animated low-high range bar.
                    let bar_y = fh * 0.72;
                    let a = range_frac(d.low, lo_all, hi_all) as f32;
                    let b = range_frac(d.high, lo_all, hi_all) as f32;
                    cv.rounded_rect(cx - card_w * 0.38, bar_y, cx + card_w * 0.38, bar_y + fh * 0.025, 6.0, st.muted, 0.35);
                    let x0 = cx - card_w * 0.38 + card_w * 0.76 * a * rise;
                    let x1 = cx - card_w * 0.38 + card_w * 0.76 * (a + (b - a) * rise);
                    cv.rounded_rect(x0, bar_y, x1.max(x0 + 4.0), bar_y + fh * 0.025, 6.0, st.accent, 1.0);
                    let range = num(format!("{:.0}°–{:.0}°", d.low, d.high));
                    cv.text(&range, cx, fh * 0.80, (fh * 0.035).clamp(14.0, 48.0), st.muted);
                }
                if d.precip_pct >= 0.0 {
                    let p = num(format!("{:.0}%", d.precip_pct));
                    cv.text(&p, cx, fh * 0.845, (fh * 0.032).clamp(13.0, 44.0), [140, 205, 255]);
                }
            }
            return cv.px;
        }
        // News cards.
        let nt = ms2 - forecast_ms;
        if let Some(&(idx, a, b)) = news_spans.iter().find(|&&(_, a, b)| nt >= a && nt < b)
            .or_else(|| news_spans.last())
        {
            let n = &news[idx];
            let prog = (nt - a) as f32 / (b - a).max(1) as f32;
            let slide = crate::raster::ease_out((prog * 5.0).min(1.0) as f64) as f32;
            cv.rounded_rect(fw * 0.06, fh * 0.14, fw * 0.94, fh * 0.86, 24.0, st.panel, 0.96);
            cv.rect(fw * 0.06, fh * 0.14, fw * (0.06 + 0.88 * slide), fh * 0.165, st.accent, 1.0);
            if !n.time_label.trim().is_empty() || !n.source.trim().is_empty() {
                let meta = [n.source.trim(), n.time_label.trim()].iter()
                    .filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join(" · ");
                cv.text(&meta, fw / 2.0, fh * 0.24, (fh * 0.038).clamp(16.0, 54.0), st.muted);
            }
            draw_wrapped(&mut cv, &n.title, fw / 2.0, fh * 0.42, (fh * 0.075).clamp(30.0, 100.0), fw * 0.82, st.ink);
            if !n.summary.trim().is_empty() {
                draw_wrapped(&mut cv, &n.summary, fw / 2.0, fh * 0.66, (fh * 0.045).clamp(20.0, 64.0), fw * 0.80, st.muted);
            }
            let counter = num(format!("{} / {}", idx + 1, news.len()));
            cv.text(&counter, fw / 2.0, fh * 0.93, (fh * 0.035).clamp(16.0, 52.0), st.muted);
        }
        cv.px
    })?;

    let info = probe_media(&output)?;
    Ok(WeatherCardsResult {
        action: action.into(),
        output: output.display().to_string(),
        width: info.width,
        height: info.height,
        duration_ms: info.duration_ms,
        frames,
        days: req.days.len() as u32,
        news: req.news.len() as u32,
        unit: unit.into(),
        style: style_name.into(),
        verified: info.width == w && info.height == h
            && (info.duration_ms as i64 - duration_ms as i64).abs() <= 700,
        notes: vec![
            "caller forecast/headline values only; nothing fetched or invented".into(),
            "icons are drawn shapes, not platform assets".into(),
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conditions_range_and_refusals() {
        assert!(valid_condition("rain") && valid_condition(""));
        assert!(!valid_condition("hail-of-frogs"));
        assert!((range_frac(15.0, 10.0, 20.0) - 0.5).abs() < 1e-9);
        assert_eq!(range_frac(5.0, 10.0, 20.0), 0.0);
        assert_eq!(range_frac(1.0, 2.0, 2.0), 0.5);
        for req in [
            WeatherCardsRequest { action: "today".into(), output: "o.mp4".into(), ..Default::default() },
            WeatherCardsRequest { action: "news".into(), output: "o.mp4".into(), ..Default::default() },
            WeatherCardsRequest { action: "bogus".into(), output: "o.mp4".into(), ..Default::default() },
            WeatherCardsRequest {
                action: "today".into(), output: "o.mp4".into(),
                days: vec![WeatherDay { label: "x".into(), condition: "meteors".into(), ..Default::default() }],
                ..Default::default()
            },
        ] {
            assert!(run_weather_cards(&req).is_err());
        }
    }
}
