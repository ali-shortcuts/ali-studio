//! Multi-round-13 Round AM: travel vlog, native Rust.
//!
//! Caller route coordinates (drawn map, no tile download), day
//! chapters, a speed-ramp over caller footage, photo inserts,
//! and caller budget cards. Places/prices are never invented.

use crate::dataviz::{fa_digits, fmt_value};
use crate::driver_common::check_input_output;
use crate::frameio;
use crate::map_route::{
    fmt_distance, parse_geojson, parse_gpx, route_distance_m, Coord,
};
use crate::meme::wrap_text;
use crate::raster::{
    check_canvas, ease_in_out, ease_out, encode_rgba, read_bounded_text, smoothstep, Canvas,
};
use crate::render_util::{inp, probe_media, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TravelDay {
    pub day: u32,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub location: String,
    pub start_ms: u64,
    pub end_ms: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TravelPhoto {
    pub path: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub day: u32,
    /// Insert time in full/chapters renders (0 = sequence order).
    #[serde(default)]
    pub at_ms: u64,
    #[serde(default)]
    pub hold_ms: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BudgetItem {
    pub label: String,
    pub amount: f64,
    #[serde(default)]
    pub currency: String,
    #[serde(default)]
    pub day: u32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SpeedKey {
    pub at_ms: u64,
    pub speed: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TravelVlogRequest {
    /// map | chapters | speed-ramp | photos | budget | full
    pub action: String,
    #[serde(default)]
    pub output: String,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub sources: Vec<String>,
    #[serde(default)]
    pub music_path: Option<String>,
    #[serde(default)]
    pub audio_path: Option<String>,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub destination: String,
    #[serde(default)]
    pub coords: Vec<Coord>,
    #[serde(default)]
    pub gpx_path: Option<String>,
    #[serde(default)]
    pub geojson_path: Option<String>,
    #[serde(default)]
    pub markers: Vec<Coord>,
    #[serde(default)]
    pub days: Vec<TravelDay>,
    #[serde(default)]
    pub photos: Vec<TravelPhoto>,
    #[serde(default)]
    pub budget: Vec<BudgetItem>,
    #[serde(default)]
    pub speed_keys: Vec<SpeedKey>,
    /// sunset | ocean | minimal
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

impl Default for TravelVlogRequest {
    fn default() -> Self {
        Self {
            action: "full".into(), output: String::new(), source: None,
            sources: Vec::new(), music_path: None, audio_path: None,
            title: String::new(), destination: String::new(), coords: Vec::new(),
            gpx_path: None, geojson_path: None, markers: Vec::new(),
            days: Vec::new(), photos: Vec::new(), budget: Vec::new(),
            speed_keys: Vec::new(), style: String::new(), width: 0, height: 0,
            duration_ms: 0, fps: 0, fa_digits: false,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TravelChapter {
    pub start_ms: u64,
    pub title: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TravelVlogResult {
    pub action: String,
    pub output: String,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u64,
    pub frames: u32,
    pub clips: u32,
    pub photos: u32,
    pub route_points: u32,
    pub distance_m: f64,
    pub chapters: Vec<TravelChapter>,
    pub youtube_chapters: String,
    pub budget_totals: Vec<(String, f64)>,
    pub style: String,
    pub verified: bool,
    pub notes: Vec<String>,
}

struct Palette { bg: [u8; 3], land: [u8; 3], panel: [u8; 3], ink: [u8; 3], muted: [u8; 3], a: [u8; 3], b: [u8; 3] }

fn palette(style: &str) -> Result<Palette> {
    Ok(match style {
        "" | "sunset" => Palette { bg: [24, 18, 34], land: [42, 34, 54], panel: [30, 24, 44], ink: [255, 248, 238], muted: [205, 190, 205], a: [255, 170, 66], b: [255, 92, 120] },
        "ocean" => Palette { bg: [8, 30, 44], land: [16, 52, 66], panel: [12, 42, 58], ink: [240, 252, 255], muted: [170, 210, 220], a: [64, 220, 200], b: [255, 205, 84] },
        "minimal" => Palette { bg: [244, 245, 248], land: [232, 238, 244], panel: [255, 255, 255], ink: [28, 34, 44], muted: [100, 110, 124], a: [42, 110, 220], b: [235, 105, 70] },
        other => return Err(inp(format!("unknown style {other:?} (sunset|ocean|minimal)"))),
    })
}

/// Pure budget totals grouped by currency (blank = USD label
/// only when caller omitted it; amounts are caller data).
pub fn budget_totals(items: &[BudgetItem]) -> Vec<(String, f64)> {
    let mut map: BTreeMap<String, f64> = BTreeMap::new();
    for item in items {
        let cur = if item.currency.trim().is_empty() {
            "USD".to_string()
        } else {
            item.currency.trim().to_ascii_uppercase()
        };
        *map.entry(cur).or_insert(0.0) += item.amount;
    }
    map.into_iter().collect()
}

/// Pure speed-ramp integration: output time -> source time by
/// integrating piecewise-linear speed keys. Keys are output
/// timeline times; before the first / after the last key the
/// edge speed holds.
pub fn source_time_at(keys: &[SpeedKey], out_ms: u64) -> u64 {
    if keys.is_empty() {
        return out_ms;
    }
    let mut sorted = keys.to_vec();
    sorted.sort_by_key(|k| k.at_ms);
    let speed_at = |t: u64| -> f64 {
        if t <= sorted[0].at_ms {
            return sorted[0].speed;
        }
        for w in sorted.windows(2) {
            if t >= w[0].at_ms && t <= w[1].at_ms {
                let span = (w[1].at_ms - w[0].at_ms).max(1) as f64;
                let f = (t - w[0].at_ms) as f64 / span;
                return w[0].speed + (w[1].speed - w[0].speed) * f;
            }
        }
        sorted.last().unwrap().speed
    };
    // Numeric integration in <=50 ms steps (exact for linear).
    let mut src = 0.0f64;
    let mut t = 0u64;
    while t < out_ms {
        let step = (out_ms - t).min(50);
        src += (speed_at(t) + speed_at(t + step)) / 2.0 * step as f64;
        t += step;
    }
    src.round() as u64
}

pub fn speed_at(keys: &[SpeedKey], out_ms: u64) -> f64 {
    if keys.is_empty() {
        return 1.0;
    }
    let mut sorted = keys.to_vec();
    sorted.sort_by_key(|k| k.at_ms);
    if out_ms <= sorted[0].at_ms {
        return sorted[0].speed;
    }
    for w in sorted.windows(2) {
        if out_ms >= w[0].at_ms && out_ms <= w[1].at_ms {
            let f = (out_ms - w[0].at_ms) as f64
                / (w[1].at_ms - w[0].at_ms).max(1) as f64;
            return w[0].speed + (w[1].speed - w[0].speed) * f;
        }
    }
    sorted.last().unwrap().speed
}

fn youtube_text(chapters: &[TravelChapter], fa: bool) -> String {
    chapters.iter().map(|c| {
        let s = c.start_ms / 1000;
        let t = if s >= 3600 {
            format!("{}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60)
        } else {
            format!("{}:{:02}", s / 60, s % 60)
        };
        let t = if fa { fa_digits(&t) } else { t };
        format!("{t} {}", c.title)
    }).collect::<Vec<_>>().join("\n")
}

fn draw_wrapped(cv: &mut Canvas, text: &str, cx: f32, cy: f32, size: f32, max_w: f32, color: [u8; 3]) {
    let lines = wrap_text(cv, text, size, max_w);
    let lh = size * 1.24;
    let start = cy - lh * lines.len().saturating_sub(1) as f32 / 2.0;
    for (i, line) in lines.iter().enumerate() {
        cv.text(line, cx, start + i as f32 * lh, size, color);
    }
}

fn load_coords(req: &TravelVlogRequest) -> Result<Vec<Coord>> {
    let mut coords = req.coords.clone();
    if let Some(p) = req.gpx_path.as_deref().filter(|s| !s.trim().is_empty()) {
        coords.extend(parse_gpx(&read_bounded_text(Path::new(p), 16 * 1024 * 1024)?)?);
    }
    if let Some(p) = req.geojson_path.as_deref().filter(|s| !s.trim().is_empty()) {
        coords.extend(parse_geojson(&read_bounded_text(Path::new(p), 16 * 1024 * 1024)?)?);
    }
    if coords.len() > 20_000 {
        return Err(inp("travel-vlog route points cap 20000"));
    }
    for c in coords.iter().chain(req.markers.iter()) {
        if !(-90.0..=90.0).contains(&c.lat) || !(-180.0..=180.0).contains(&c.lon) {
            return Err(inp(format!("travel-vlog coordinate out of range {},{}", c.lat, c.lon)));
        }
    }
    Ok(coords)
}

pub fn run_travel_vlog(req: &TravelVlogRequest) -> Result<TravelVlogResult> {
    let action = req.action.as_str();
    if !matches!(action, "map" | "chapters" | "speed-ramp" | "photos" | "budget" | "full") {
        return Err(inp(format!(
            "unknown travel-vlog action {action:?} (map|chapters|speed-ramp|photos|budget|full)"
        )));
    }
    if req.output.trim().is_empty() {
        return Err(inp("travel-vlog needs output"));
    }
    let style_name = if req.style.is_empty() { "sunset" } else { &req.style };
    let pal = palette(style_name)?;
    let output = PathBuf::from(&req.output);
    let coords = load_coords(req)?;
    if action == "map" && coords.len() < 2 {
        return Err(inp("travel-vlog map needs caller coords/gpx_path/geojson_path (no tiles downloaded)"));
    }
    if action == "chapters" && req.days.is_empty() {
        return Err(inp("travel-vlog chapters needs caller days[]"));
    }
    if action == "photos" && req.photos.is_empty() {
        return Err(inp("travel-vlog photos needs caller photos[]"));
    }
    if action == "budget" && req.budget.is_empty() {
        return Err(inp("travel-vlog budget needs caller budget[] items (prices never invented)"));
    }
    if req.days.len() > 90 || req.photos.len() > 200 || req.budget.len() > 500 {
        return Err(inp("travel-vlog days/photos/budget caps 90/200/500"));
    }
    let mut days = req.days.clone();
    days.sort_by_key(|d| d.start_ms);
    for d in &days {
        if d.end_ms <= d.start_ms {
            return Err(inp(format!("travel-vlog day {} needs end_ms > start_ms", d.day)));
        }
    }
    for w in days.windows(2) {
        if w[1].start_ms < w[0].end_ms {
            return Err(inp("travel-vlog days overlap; chapter ranges must not overlap"));
        }
    }
    for item in &req.budget {
        if item.label.trim().is_empty() || !item.amount.is_finite() || item.amount < 0.0 {
            return Err(inp("travel-vlog budget item needs label and amount >= 0"));
        }
    }
    for key in &req.speed_keys {
        if !(0.05..=20.0).contains(&key.speed) {
            return Err(inp("travel-vlog speed key outside 0.05..=20"));
        }
    }

    let mut source_names = req.sources.clone();
    if let Some(s) = req.source.clone().filter(|s| !s.trim().is_empty()) {
        source_names.insert(0, s);
    }
    source_names.retain(|s| !s.trim().is_empty());
    source_names.dedup();
    if source_names.len() > 12 {
        return Err(inp("travel-vlog sources cap 12"));
    }
    if action == "speed-ramp" && source_names.is_empty() {
        return Err(inp("travel-vlog speed-ramp needs source caller footage"));
    }
    if action == "full"
        && source_names.is_empty() && req.photos.is_empty()
        && coords.len() < 2 && days.is_empty() && req.budget.is_empty()
    {
        return Err(inp("travel-vlog full needs caller source/photos/coords/days/budget"));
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
    let mut clips = Vec::new();
    for name in &source_names {
        let p = PathBuf::from(name);
        if !p.is_file() {
            return Err(inp(format!("source clip {} not found", p.display())));
        }
        check_input_output(&p, &output)?;
        clips.push(frameio::decode_clip(&p, w, h)?);
    }
    let mut photo_imgs: Vec<Vec<u8>> = Vec::new();
    for photo in &req.photos {
        let p = PathBuf::from(&photo.path);
        if !p.is_file() {
            return Err(inp(format!("photo {} not found", p.display())));
        }
        check_input_output(&p, &output)?;
        photo_imgs.push(frameio::decode_rgba_image(&p, w, h)?);
    }

    let source_ms: u64 = clips.iter().map(|c| c.duration_ms).sum();
    let days_ms = days.iter().map(|d| d.end_ms).max().unwrap_or(0);
    let default_ms = match action {
        "map" => 6000,
        "photos" => (req.photos.len() as u64 * 2400).max(3000),
        "budget" => 6000,
        "chapters" => days_ms.max(source_ms).max(6000),
        "speed-ramp" => {
            // Output length that consumes the source at ramp speeds:
            // binary-search source_time_at == source_ms.
            if req.speed_keys.is_empty() {
                source_ms
            } else {
                let (mut lo, mut hi) = (500u64, 300_000u64);
                while lo < hi {
                    let mid = (lo + hi) / 2;
                    if source_time_at(&req.speed_keys, mid) < source_ms {
                        lo = mid + 1;
                    } else {
                        hi = mid;
                    }
                }
                lo
            }
        }
        _ => source_ms.max(days_ms).max(9000),
    };
    let want_ms = if req.duration_ms > 0 { req.duration_ms } else { default_ms };
    let (_, _, duration_ms, _) = check_canvas(w, h, want_ms.clamp(500, 300_000), fps)?;
    let frames = ((duration_ms as f64 * fps as f64) / 1000.0).round().max(1.0) as u32;
    let distance = route_distance_m(&coords);
    let totals = budget_totals(&req.budget);
    let chapters: Vec<TravelChapter> = days.iter().map(|d| TravelChapter {
        start_ms: d.start_ms.min(duration_ms),
        title: {
            let mut t = format!("Day {}", d.day);
            if !d.title.trim().is_empty() {
                t.push_str(&format!(" — {}", d.title));
            }
            if !d.location.trim().is_empty() {
                t.push_str(&format!(" · {}", d.location));
            }
            t
        },
    }).collect();
    let mut notes = vec![
        "drawn map style; no map tiles downloaded, not real cartography".into(),
        "places, days and prices are caller data, never invented".into(),
    ];
    if !req.speed_keys.is_empty() {
        notes.push("speed ramp integrates caller speed keys over output time".into());
    }

    let audio_name = req.music_path.clone().filter(|s| !s.trim().is_empty())
        .or_else(|| req.audio_path.clone().filter(|s| !s.trim().is_empty()))
        .or_else(|| source_names.first().cloned());
    let audio_path = audio_name.as_deref().map(Path::new);
    if let Some(p) = audio_path {
        check_input_output(p, &output)?;
    }

    // Map projection precomputed.
    let mean_lat = if coords.is_empty() {
        0.0
    } else {
        coords.iter().map(|c| c.lat).sum::<f64>() / coords.len() as f64
    };
    let kx = mean_lat.to_radians().cos().max(0.05);
    let proj: Vec<(f64, f64)> = coords.iter().map(|c| (c.lon * kx, -c.lat)).collect();
    let marker_proj: Vec<(f64, f64)> = req.markers.iter().map(|c| (c.lon * kx, -c.lat)).collect();
    let (mut min_x, mut min_y) = (f64::INFINITY, f64::INFINITY);
    let (mut max_x, mut max_y) = (f64::NEG_INFINITY, f64::NEG_INFINITY);
    for p in proj.iter().chain(marker_proj.iter()) {
        min_x = min_x.min(p.0); max_x = max_x.max(p.0);
        min_y = min_y.min(p.1); max_y = max_y.max(p.1);
    }
    if !proj.is_empty() {
        if max_x - min_x < 1e-6 { min_x -= 0.001; max_x += 0.001; }
        if max_y - min_y < 1e-6 { min_y -= 0.001; max_y += 0.001; }
    }

    let title = if req.title.trim().is_empty() {
        req.destination.clone()
    } else {
        req.title.clone()
    };
    let destination = req.destination.clone();
    let action_owned = action.to_string();
    let fa = req.fa_digits;
    let photos = req.photos.clone();
    let budget = req.budget.clone();
    let speed_keys = req.speed_keys.clone();
    let markers = req.markers.clone();
    let coord_labels: Vec<String> = coords.iter().map(|c| c.label.clone()).collect();

    let draw_map = |cv: &mut Canvas, reveal: f64| {
        cv.rect(0.0, 0.0, w as f32, h as f32, pal.bg, 1.0);
        let plot = (w as f32 * 0.08, h as f32 * 0.17, w as f32 * 0.92, h as f32 * 0.86);
        cv.rounded_rect(plot.0 - 12.0, plot.1 - 12.0, plot.2 + 12.0, plot.3 + 12.0,
            18.0, pal.land, 1.0);
        if proj.len() < 2 {
            draw_wrapped(cv, "No caller route", w as f32 / 2.0, h as f32 / 2.0,
                34.0, w as f32 * 0.7, pal.muted);
            return;
        }
        let scale = ((plot.2 - plot.0) as f64 / (max_x - min_x))
            .min((plot.3 - plot.1) as f64 / (max_y - min_y));
        let (cx, cy) = ((min_x + max_x) / 2.0, (min_y + max_y) / 2.0);
        let to_px = |p: (f64, f64)| -> (f32, f32) {
            (
                (plot.0 + plot.2) / 2.0 + ((p.0 - cx) * scale) as f32,
                (plot.1 + plot.3) / 2.0 + ((p.1 - cy) * scale) as f32,
            )
        };
        // Graticule.
        for i in 0..=6 {
            let x = plot.0 + (plot.2 - plot.0) * i as f32 / 6.0;
            cv.line(x, plot.1, x, plot.3, 1.0, pal.muted, 0.28);
            let y = plot.1 + (plot.3 - plot.1) * i as f32 / 6.0;
            cv.line(plot.0, y, plot.2, y, 1.0, pal.muted, 0.28);
        }
        let px: Vec<(f32, f32)> = proj.iter().map(|p| to_px(*p)).collect();
        let stride = (px.len() / 1500).max(1);
        let faint: Vec<(f32, f32)> = px.iter().step_by(stride).copied().collect();
        cv.polyline(&faint, 5.0, pal.muted, 0.45);
        // Reveal by point fraction (distance-weighted enough for
        // caller routes; total distance reported separately).
        let upto = ((px.len() - 1) as f64 * reveal.clamp(0.0, 1.0)).round() as usize;
        let travelled: Vec<(f32, f32)> = px[..=upto].iter().step_by(stride).copied().collect();
        cv.polyline(&travelled, 13.0, pal.a, 0.25);
        cv.polyline(&travelled, 5.0, pal.a, 1.0);
        let head = px[upto];
        cv.disc(head.0, head.1, 15.0, pal.a, 0.35);
        cv.disc(head.0, head.1, 8.0, [255, 255, 255], 1.0);
        cv.disc(head.0, head.1, 5.5, pal.b, 1.0);
        for (i, p) in [px[0], *px.last().unwrap()].iter().enumerate() {
            cv.disc(p.0, p.1, 9.0, [255, 255, 255], 1.0);
            cv.disc(p.0, p.1, 6.0, if i == 0 { [52, 199, 123] } else { pal.b }, 1.0);
            let label = if i == 0 { &coord_labels[0] } else { coord_labels.last().unwrap() };
            if !label.trim().is_empty() {
                cv.text(label, p.0, p.1 - 24.0, (w as f32 / 52.0).clamp(14.0, 30.0), pal.ink);
            }
        }
        for (i, m) in markers.iter().enumerate() {
            let p = to_px(marker_proj[i]);
            cv.disc(p.0, p.1, 7.0, pal.b, 1.0);
            if !m.label.trim().is_empty() {
                cv.text(&m.label, p.0, p.1 - 20.0, (w as f32 / 58.0).clamp(13.0, 27.0), pal.ink);
            }
        }
        cv.text("N", w as f32 * 0.95, h as f32 * 0.09, 24.0, pal.ink);
        cv.triangle([(w as f32 * 0.95, h as f32 * 0.115),
            (w as f32 * 0.938, h as f32 * 0.15), (w as f32 * 0.962, h as f32 * 0.15)], pal.a, 1.0);
        let travelled_m = distance * reveal.clamp(0.0, 1.0);
        cv.text(&fmt_distance(travelled_m, fa), w as f32 * 0.86, h as f32 * 0.945,
            (w as f32 / 34.0).clamp(17.0, 42.0), pal.a);
    };

    let draw_budget = |cv: &mut Canvas, prog: f64| {
        cv.rect(0.0, 0.0, w as f32, h as f32, pal.bg, 1.0);
        cv.rounded_rect(w as f32 * 0.12, h as f32 * 0.10,
            w as f32 * 0.88, h as f32 * 0.90, 22.0, pal.panel, 0.98);
        cv.text(if fa { "هزینه‌ها" } else { "Budget" }, w as f32 / 2.0, h as f32 * 0.18,
            (h as f32 * 0.07).clamp(28.0, 76.0), pal.ink);
        let shown = ((budget.len() as f64) * ease_out(prog)).ceil() as usize;
        let rows = budget.len().min(9);
        for (i, item) in budget.iter().take(rows).enumerate() {
            if i >= shown {
                break;
            }
            let y = h as f32 * (0.30 + i as f32 * 0.052);
            let label = if item.day > 0 {
                format!("{} · Day {}", item.label, item.day)
            } else {
                item.label.clone()
            };
            cv.text(&label, w as f32 * 0.38, y, (h as f32 * 0.038).clamp(17.0, 42.0), pal.ink);
            let amount = format!("{} {}", fmt_value(item.amount, 2, fa),
                if item.currency.trim().is_empty() { "USD" } else { item.currency.trim() });
            cv.text(&amount, w as f32 * 0.72, y, (h as f32 * 0.038).clamp(17.0, 42.0), pal.a);
        }
        if budget.len() > rows {
            cv.text(&format!("+{} more", budget.len() - rows), w as f32 / 2.0,
                h as f32 * 0.79, 22.0, pal.muted);
        }
        let total_text = totals.iter().map(|(cur, amount)| {
            format!("{} {}", fmt_value(*amount, 2, fa), cur)
        }).collect::<Vec<_>>().join("  ·  ");
        cv.line(w as f32 * 0.20, h as f32 * 0.82, w as f32 * 0.80, h as f32 * 0.82,
            3.0, pal.a, 0.9);
        cv.text(&format!("{} {total_text}", if fa { "جمع" } else { "Total" }),
            w as f32 / 2.0, h as f32 * 0.875,
            (h as f32 * 0.052).clamp(24.0, 60.0), pal.b);
    };

    let render = |frame: u32| -> Vec<u8> {
        let at_ms = frame as u64 * 1000 / fps.max(1) as u64;
        let t = at_ms as f64 / duration_ms.max(1) as f64;
        let mut cv = Canvas::new(w, h, [pal.bg[0], pal.bg[1], pal.bg[2], 255]);

        let map_span = match action_owned.as_str() {
            "map" => Some((0, duration_ms)),
            "full" if coords.len() >= 2 => Some((0, (duration_ms as f64 * 0.20) as u64)),
            _ => None,
        };
        let budget_span = match action_owned.as_str() {
            "budget" => Some((0, duration_ms)),
            "full" if !budget.is_empty() => {
                Some(((duration_ms as f64 * 0.82) as u64, duration_ms))
            }
            _ => None,
        };

        if let Some((a, b)) = map_span.filter(|(a, b)| at_ms >= *a && at_ms < *b) {
            let reveal = ease_in_out((at_ms - a) as f64 / (b - a).max(1) as f64);
            draw_map(&mut cv, reveal);
        } else if let Some((a, b)) = budget_span.filter(|(a, b)| at_ms >= *a && at_ms < *b) {
            draw_budget(&mut cv, (at_ms - a) as f64 / (b - a).max(1) as f64);
        } else {
            // Main footage / photo sequence / gradient.
            let photo_insert = photos.iter().enumerate().find(|(_, p)| {
                p.at_ms > 0 && at_ms >= p.at_ms
                    && at_ms < p.at_ms + if p.hold_ms == 0 { 2200 } else { p.hold_ms }
            });
            if action_owned == "photos" && !photo_imgs.is_empty() {
                let per = duration_ms / photos.len().max(1) as u64;
                let idx = ((at_ms / per.max(1)) as usize).min(photos.len() - 1);
                let local = (at_ms % per.max(1)) as f64 / per.max(1) as f64;
                let zoom = 1.02 + 0.13 * smoothstep(local);
                let pan = if idx % 2 == 0 { -0.35 + 0.7 * local } else { 0.35 - 0.7 * local };
                cv.blit_rgba(&photo_imgs[idx], w, h, 0.0, 0.0, w as f32, h as f32,
                    "cover", zoom, pan, 0.0, 1.0);
                if !photos[idx].label.trim().is_empty() {
                    cv.rounded_rect(w as f32 * 0.06, h as f32 * 0.82,
                        w as f32 * 0.62, h as f32 * 0.93, 14.0, pal.panel, 0.90);
                    cv.text(&photos[idx].label, w as f32 * 0.34, h as f32 * 0.875,
                        (h as f32 * 0.045).clamp(20.0, 52.0), pal.ink);
                }
            } else if let Some((idx, photo)) = photo_insert {
                let hold = if photo.hold_ms == 0 { 2200 } else { photo.hold_ms };
                let local = (at_ms - photo.at_ms) as f64 / hold as f64;
                cv.blit_rgba(&photo_imgs[idx], w, h, 0.0, 0.0, w as f32, h as f32,
                    "cover", 1.02 + 0.10 * smoothstep(local), 0.0, 0.0, 1.0);
                if !photo.label.trim().is_empty() {
                    cv.rounded_rect(w as f32 * 0.06, h as f32 * 0.82,
                        w as f32 * 0.62, h as f32 * 0.93, 14.0, pal.panel, 0.90);
                    cv.text(&photo.label, w as f32 * 0.34, h as f32 * 0.875,
                        (h as f32 * 0.045).clamp(20.0, 52.0), pal.ink);
                }
            } else if !clips.is_empty() {
                // Concatenated caller clips; speed ramp warps time.
                let src_ms = if action_owned == "speed-ramp" || !speed_keys.is_empty() {
                    source_time_at(&speed_keys, at_ms)
                } else {
                    at_ms
                };
                let mut cursor = 0u64;
                let mut chosen = &clips[0];
                let mut local = src_ms;
                for clip in &clips {
                    if src_ms < cursor + clip.duration_ms {
                        chosen = clip;
                        local = src_ms - cursor;
                        break;
                    }
                    cursor += clip.duration_ms;
                    chosen = clip;
                    local = clip.duration_ms.saturating_sub(1);
                }
                let fi = ((local as f64 * chosen.fps / 1000.0) as usize)
                    .min(chosen.frames.len().saturating_sub(1));
                let rgba = Canvas::from_rgb(chosen.width, chosen.height, &chosen.frames[fi]).px;
                cv.blit_rgba(&rgba, chosen.width, chosen.height, 0.0, 0.0,
                    w as f32, h as f32, "cover", 1.0, 0.0, 0.0, 1.0);
                if action_owned == "speed-ramp" || !speed_keys.is_empty() {
                    let speed = speed_at(&speed_keys, at_ms);
                    let label = format!("{speed:.2}×");
                    let label = if fa { fa_digits(&label) } else { label };
                    cv.rounded_rect(w as f32 * 0.80, h as f32 * 0.055,
                        w as f32 * 0.95, h as f32 * 0.145, 14.0, pal.panel, 0.92);
                    cv.text(&label, w as f32 * 0.875, h as f32 * 0.10,
                        (h as f32 * 0.05).clamp(22.0, 58.0), pal.a);
                }
            } else if !photo_imgs.is_empty() {
                let idx = ((t * photos.len() as f64) as usize).min(photos.len() - 1);
                cv.blit_rgba(&photo_imgs[idx], w, h, 0.0, 0.0, w as f32, h as f32,
                    "cover", 1.08, 0.0, 0.0, 1.0);
            } else {
                for y in 0..h {
                    let f = y as f32 / h.max(1) as f32;
                    cv.rect(0.0, y as f32, w as f32, y as f32 + 1.0, pal.land, 1.0 - f * 0.3);
                }
            }

            // Day chapter card at each day start.
            if matches!(action_owned.as_str(), "chapters" | "full") {
                if let Some(day) = days.iter().find(|d| {
                    at_ms >= d.start_ms && at_ms < d.start_ms + 2600
                }) {
                    let prog = (at_ms - day.start_ms) as f64 / 2600.0;
                    let alpha = if prog > 0.82 { (1.0 - prog) / 0.18 } else { 1.0 } as f32;
                    cv.rect(0.0, 0.0, w as f32, h as f32, pal.bg, 0.45 * alpha);
                    cv.rounded_rect(w as f32 * 0.20, h as f32 * 0.34,
                        w as f32 * 0.80, h as f32 * 0.66, 22.0, pal.panel, 0.96 * alpha);
                    let day_label = format!("{} {}", if fa { "روز" } else { "Day" }, day.day);
                    let day_label = if fa { fa_digits(&day_label) } else { day_label };
                    cv.text(&day_label, w as f32 / 2.0, h as f32 * 0.43,
                        (h as f32 * 0.075).clamp(30.0, 88.0), pal.a);
                    if !day.title.trim().is_empty() {
                        draw_wrapped(&mut cv, &day.title, w as f32 / 2.0, h as f32 * 0.52,
                            (h as f32 * 0.052).clamp(24.0, 64.0), w as f32 * 0.52, pal.ink);
                    }
                    if !day.location.trim().is_empty() {
                        cv.text(&day.location, w as f32 / 2.0, h as f32 * 0.60,
                            (h as f32 * 0.038).clamp(18.0, 46.0), pal.muted);
                    }
                }
                // Persistent day chip.
                if let Some(day) = days.iter().find(|d| at_ms >= d.start_ms && at_ms < d.end_ms) {
                    let label = format!("{} {}", if fa { "روز" } else { "Day" }, day.day);
                    let label = if fa { fa_digits(&label) } else { label };
                    cv.rounded_rect(w as f32 * 0.045, h as f32 * 0.05,
                        w as f32 * 0.20, h as f32 * 0.13, 12.0, pal.panel, 0.90);
                    cv.text(&label, w as f32 * 0.122, h as f32 * 0.09,
                        (h as f32 * 0.04).clamp(18.0, 46.0), pal.a);
                }
            }
        }

        if at_ms < 2600 && (!title.trim().is_empty() || !destination.trim().is_empty())
            && action_owned != "budget"
        {
            cv.rounded_rect(w as f32 * 0.16, h as f32 * 0.055,
                w as f32 * 0.84, h as f32 * 0.20, 18.0, pal.panel, 0.88);
            if !title.trim().is_empty() {
                draw_wrapped(&mut cv, &title, w as f32 / 2.0, h as f32 * 0.105,
                    (h as f32 * 0.058).clamp(26.0, 72.0), w as f32 * 0.60, pal.ink);
            }
            if !destination.trim().is_empty() && destination != title {
                cv.text(&destination, w as f32 / 2.0, h as f32 * 0.165,
                    (h as f32 * 0.036).clamp(17.0, 44.0), pal.a);
            }
        }
        cv.px
    };

    encode_rgba(&output, w, h, fps, frames, false, "qtrle", audio_path, render)?;
    let info = probe_media(&output)?;
    Ok(TravelVlogResult {
        action: action.into(),
        output: output.display().to_string(),
        width: info.width,
        height: info.height,
        duration_ms: info.duration_ms,
        frames,
        clips: clips.len() as u32,
        photos: photos.len() as u32,
        route_points: coords.len() as u32,
        distance_m: distance,
        youtube_chapters: youtube_text(&chapters, fa),
        chapters,
        budget_totals: totals,
        style: style_name.into(),
        verified: info.width == w && info.height == h
            && (info.duration_ms as i64 - duration_ms as i64).abs() <= 700,
        notes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn budget_and_speed_ramp_math() {
        let totals = budget_totals(&[
            BudgetItem { label: "Hotel".into(), amount: 120.0, currency: "usd".into(), day: 1 },
            BudgetItem { label: "Food".into(), amount: 30.5, currency: "USD".into(), day: 1 },
            BudgetItem { label: "Taxi".into(), amount: 900.0, currency: "AFN".into(), day: 2 },
        ]);
        assert_eq!(totals, vec![("AFN".into(), 900.0), ("USD".into(), 150.5)]);
        let keys = vec![
            SpeedKey { at_ms: 0, speed: 1.0 },
            SpeedKey { at_ms: 2000, speed: 3.0 },
            SpeedKey { at_ms: 4000, speed: 1.0 },
        ];
        // 0-2s avg speed 2 -> 4000; 2-4s avg 2 -> +4000.
        assert_eq!(source_time_at(&keys, 2000), 4000);
        assert_eq!(source_time_at(&keys, 4000), 8000);
        assert!((speed_at(&keys, 1000) - 2.0).abs() < 1e-9);
        assert_eq!(source_time_at(&[], 1234), 1234);
    }

    #[test]
    fn refusals_are_named() {
        let no_budget = run_travel_vlog(&TravelVlogRequest {
            action: "budget".into(), output: "x.mp4".into(), ..Default::default()
        });
        assert!(format!("{:?}", no_budget.unwrap_err()).contains("caller budget"));
        let overlap = run_travel_vlog(&TravelVlogRequest {
            action: "chapters".into(), output: "x.mp4".into(),
            days: vec![
                TravelDay { day: 1, title: String::new(), location: String::new(), start_ms: 0, end_ms: 5000 },
                TravelDay { day: 2, title: String::new(), location: String::new(), start_ms: 4000, end_ms: 9000 },
            ],
            ..Default::default()
        });
        assert!(format!("{:?}", overlap.unwrap_err()).contains("overlap"));
    }
}
