//! Multi-round-5 Round O: animated data visualisation.
//!
//! Bar / line / pie / counter charts rendered natively in
//! Rust from caller CSV or JSON data — no browser, no chart
//! library. Persian labels are shaped with the bundled
//! Liberation Sans; fa/ps labels are shaped and need a caller fa/ps font for glyphs; Persian digits are optional. Animation is an
//! eased reveal (bars grow, line draws, pie sweeps, counter
//! counts) with a hold at the end. Output MP4 (opaque) or
//! transparent MOV (qtrle argb / ProRes 4444; alpha is
//! re-probed on the written file and a dropped alpha refuses
//! unsupported instead of faking transparency — VP9/AV1 WebM
//! alpha is dropped by this ffmpeg and therefore refused).
//!
//! Honest limits: single series, linear scale from zero
//! (negative values supported on bar/line), no axes log
//! scale; data is caller-supplied, never invented.

use crate::driver_common::{check_input_output, DriverError};
use crate::frameio;
use crate::render_util::{inp, Result};
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DataPoint {
    pub label: String,
    pub value: f64,
    /// RRGGBB hex; empty = palette colour by index.
    #[serde(default)]
    pub color: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DatavizRequest {
    /// bar | line | pie | counter
    pub action: String,
    #[serde(default)]
    pub output: String,
    /// Inline data points.
    #[serde(default)]
    pub data: Vec<DataPoint>,
    /// CSV file: label,value[,color] with optional header.
    #[serde(default)]
    pub csv_path: Option<String>,
    /// JSON file: [{label,value,color?}] or {data:[...]}.
    #[serde(default)]
    pub json_path: Option<String>,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub subtitle: String,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    /// Total duration (0 = 4000 ms; reveal 70%, hold 30%).
    #[serde(default)]
    pub duration_ms: u64,
    #[serde(default)]
    pub fps: u32,
    /// Background RRGGBB (default 12121E dark).
    #[serde(default)]
    pub background: String,
    /// Transparent background (output .mov qtrle/prores).
    #[serde(default)]
    pub transparent: bool,
    /// transparent codec: qtrle | prores (default qtrle).
    #[serde(default)]
    pub alpha_codec: String,
    /// Render Eastern Arabic digits (U+06F0..) in labels/values.
    #[serde(default)]
    pub fa_digits: bool,
    /// Counter: prefix/suffix/decimals.
    #[serde(default)]
    pub prefix: String,
    #[serde(default)]
    pub suffix: String,
    #[serde(default)]
    pub decimals: u32,
    /// Show value labels (default true).
    #[serde(default)]
    pub show_values: Option<bool>,
}

impl Default for DatavizRequest {
    fn default() -> Self {
        Self {
            action: "bar".into(),
            output: String::new(),
            data: Vec::new(),
            csv_path: None,
            json_path: None,
            title: String::new(),
            subtitle: String::new(),
            width: 0,
            height: 0,
            duration_ms: 0,
            fps: 0,
            background: String::new(),
            transparent: false,
            alpha_codec: String::new(),
            fa_digits: false,
            prefix: String::new(),
            suffix: String::new(),
            decimals: 0,
            show_values: None,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DatavizResult {
    pub action: String,
    pub output: String,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u64,
    pub frames: u32,
    pub points: u32,
    pub min_value: f64,
    pub max_value: f64,
    pub pix_fmt: String,
    pub transparent: bool,
    pub verified: bool,
    pub notes: Vec<String>,
}

pub const PALETTE: [[u8; 3]; 8] = [
    [245, 166, 35],  // amber
    [64, 156, 255],  // blue
    [52, 199, 123],  // green
    [255, 99, 132],  // rose
    [153, 102, 255], // violet
    [255, 159, 64],  // orange
    [75, 192, 192],  // teal
    [201, 203, 207], // grey
];

pub fn fa_digits(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '0'..='9' => char::from_u32(0x06F0 + (c as u32 - '0' as u32)).unwrap_or(c),
            '.' => '\u{66b}',
            ',' => '\u{66c}',
            _ => c,
        })
        .collect()
}

pub fn fmt_value(v: f64, decimals: u32, fa: bool) -> String {
    let s = if decimals == 0 && v.fract() == 0.0 {
        format!("{}", v as i64)
    } else {
        format!("{v:.decimals$}", decimals = decimals as usize)
    };
    // Thousands separators on the integer part.
    let (sign, rest) = if let Some(r) = s.strip_prefix('-') {
        ("-", r)
    } else {
        ("", s.as_str())
    };
    let (int, frac) = match rest.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (rest, None),
    };
    let mut grouped = String::new();
    for (i, c) in int.chars().enumerate() {
        if i > 0 && (int.len() - i) % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(c);
    }
    let mut out = format!("{sign}{grouped}");
    if let Some(f) = frac {
        out.push('.');
        out.push_str(f);
    }
    if fa {
        fa_digits(&out)
    } else {
        out
    }
}

pub fn parse_csv(text: &str) -> Result<Vec<DataPoint>> {
    let mut points = Vec::new();
    for (lineno, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        // Simple CSV: label may be quoted; no embedded commas
        // inside quotes beyond one level (documented limit).
        let fields: Vec<String> = split_csv_line(line);
        if fields.len() < 2 {
            return Err(inp(format!("csv line {} needs label,value", lineno + 1)));
        }
        let value: f64 = match fields[1].trim().parse() {
            Ok(v) => v,
            Err(_) => {
                // Header row only when the value column is
                // actually named like one; a bad number on
                // line 1 is an error, never silently dropped.
                let head = fields[1].trim().to_ascii_lowercase();
                if points.is_empty()
                    && lineno == 0
                    && matches!(
                        head.as_str(),
                        "value" | "amount" | "count" | "total"
                    )
                {
                    continue;
                }
                return Err(inp(format!(
                    "csv line {} value {:?} is not a number",
                    lineno + 1,
                    fields[1]
                )));
            }
        };
        points.push(DataPoint {
            label: fields[0].trim().trim_matches('"').to_string(),
            value,
            color: fields.get(2).map(|s| s.trim().to_string()).unwrap_or_default(),
        });
    }
    Ok(points)
}

fn split_csv_line(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    for c in line.chars() {
        match c {
            '"' => in_quotes = !in_quotes,
            ',' if !in_quotes => {
                fields.push(cur.clone());
                cur.clear();
            }
            _ => cur.push(c),
        }
    }
    fields.push(cur);
    fields
}

pub fn parse_json_data(text: &str) -> Result<Vec<DataPoint>> {
    let v: serde_json::Value =
        serde_json::from_str(text).map_err(|e| inp(format!("json data: {e}")))?;
    let arr = if let Some(a) = v.as_array() {
        a.clone()
    } else if let Some(a) = v["data"].as_array() {
        a.clone()
    } else {
        return Err(inp("json data must be [{label,value}] or {data:[...]}"));
    };
    let mut points = Vec::new();
    for item in &arr {
        let label = item["label"].as_str().unwrap_or_default().to_string();
        let value = item["value"]
            .as_f64()
            .ok_or_else(|| inp(format!("json point {label:?} needs numeric value")))?;
        points.push(DataPoint {
            label,
            value,
            color: item["color"].as_str().unwrap_or_default().to_string(),
        });
    }
    Ok(points)
}

fn load_data(req: &DatavizRequest) -> Result<Vec<DataPoint>> {
    let mut points = req.data.clone();
    if let Some(p) = &req.csv_path {
        let text = read_bounded(Path::new(p))?;
        points.extend(parse_csv(&text)?);
    }
    if let Some(p) = &req.json_path {
        let text = read_bounded(Path::new(p))?;
        points.extend(parse_json_data(&text)?);
    }
    if points.is_empty() {
        return Err(inp(
            "dataviz needs data[] or csv_path/json_path (data is never invented)",
        ));
    }
    if points.len() > 200 {
        return Err(inp(format!("{} data points exceeds cap 200", points.len())));
    }
    for p in &points {
        if !p.value.is_finite() {
            return Err(inp(format!("data point {:?} value not finite", p.label)));
        }
        if !p.color.is_empty() && frameio::parse_hex_color(&p.color).is_none() {
            return Err(inp(format!(
                "data point {:?} color {:?} is not RRGGBB",
                p.label, p.color
            )));
        }
    }
    Ok(points)
}

fn read_bounded(path: &Path) -> Result<String> {
    let meta = std::fs::metadata(path)
        .map_err(|e| inp(format!("data file {}: {e}", path.display())))?;
    if meta.len() > 4 * 1024 * 1024 {
        return Err(inp(format!("data file {} exceeds 4 MiB cap", path.display())));
    }
    std::fs::read_to_string(path).map_err(|e| inp(format!("read {}: {e}", path.display())))
}

fn point_color(p: &DataPoint, i: usize) -> [u8; 3] {
    if p.color.is_empty() {
        PALETTE[i % PALETTE.len()]
    } else {
        frameio::parse_hex_color(&p.color).unwrap_or(PALETTE[i % PALETTE.len()])
    }
}

// --- tiny RGBA raster -------------------------------------------------------

struct Canvas {
    w: u32,
    h: u32,
    px: Vec<u8>, // RGBA
}

impl Canvas {
    fn new(w: u32, h: u32, bg: [u8; 4]) -> Self {
        let mut px = vec![0u8; (w * h * 4) as usize];
        for p in px.chunks_exact_mut(4) {
            p.copy_from_slice(&bg);
        }
        Self { w, h, px }
    }
    fn blend(&mut self, x: i32, y: i32, color: [u8; 3], a: f32) {
        if x < 0 || y < 0 || x >= self.w as i32 || y >= self.h as i32 || a <= 0.0 {
            return;
        }
        let i = ((y as u32 * self.w + x as u32) * 4) as usize;
        let dst_a = self.px[i + 3] as f32 / 255.0;
        let out_a = a + dst_a * (1.0 - a);
        if out_a <= 0.0 {
            return;
        }
        for c in 0..3 {
            let v = (color[c] as f32 * a + self.px[i + c] as f32 * dst_a * (1.0 - a)) / out_a;
            self.px[i + c] = v.round().clamp(0.0, 255.0) as u8;
        }
        self.px[i + 3] = (out_a * 255.0).round() as u8;
    }
    fn rect(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, color: [u8; 3], a: f32) {
        for y in y0.floor() as i32..y1.ceil() as i32 {
            for x in x0.floor() as i32..x1.ceil() as i32 {
                self.blend(x, y, color, a);
            }
        }
    }
    fn disc(&mut self, cx: f32, cy: f32, r: f32, color: [u8; 3], a: f32) {
        for y in (cy - r).floor() as i32..=(cy + r).ceil() as i32 {
            for x in (cx - r).floor() as i32..=(cx + r).ceil() as i32 {
                let d = ((x as f32 - cx).powi(2) + (y as f32 - cy).powi(2)).sqrt();
                let cov = (r + 0.5 - d).clamp(0.0, 1.0);
                self.blend(x, y, color, a * cov);
            }
        }
    }
    fn sector(
        &mut self,
        cx: f32,
        cy: f32,
        r: f32,
        start_deg: f32,
        sweep_deg: f32,
        color: [u8; 3],
    ) {
        if sweep_deg <= 0.0 {
            return;
        }
        for y in (cy - r).floor() as i32..=(cy + r).ceil() as i32 {
            for x in (cx - r).floor() as i32..=(cx + r).ceil() as i32 {
                let dx = x as f32 - cx;
                let dy = y as f32 - cy;
                let d = (dx * dx + dy * dy).sqrt();
                if d > r + 0.5 {
                    continue;
                }
                // Angle clockwise from 12 o'clock.
                let mut ang = dx.atan2(-dy).to_degrees();
                if ang < 0.0 {
                    ang += 360.0;
                }
                let mut rel = ang - start_deg;
                while rel < 0.0 {
                    rel += 360.0;
                }
                if rel <= sweep_deg {
                    let cov = (r + 0.5 - d).clamp(0.0, 1.0);
                    self.blend(x, y, color, cov);
                }
            }
        }
    }
    fn line(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, thick: f32, color: [u8; 3]) {
        let steps = ((x1 - x0).abs().max((y1 - y0).abs()) * 2.0).ceil() as i32;
        for i in 0..=steps.max(1) {
            let f = i as f32 / steps.max(1) as f32;
            self.disc(x0 + (x1 - x0) * f, y0 + (y1 - y0) * f, thick / 2.0, color, 1.0);
        }
    }
    /// Text via frameio on an RGB view, alpha preserved.
    fn text(&mut self, text: &str, cx: f32, cy: f32, size: f32, color: [u8; 3]) {
        // Composite text onto RGB copy; where text drew, alpha
        // becomes opaque (shadow pass included — acceptable and
        // labelled: text is opaque even on transparent bg).
        let mut rgb: Vec<u8> = Vec::with_capacity((self.w * self.h * 3) as usize);
        for p in self.px.chunks_exact(4) {
            rgb.extend_from_slice(&p[..3]);
        }
        let before = rgb.clone();
        frameio::draw_text_rgb(&mut rgb, self.w, self.h, text, cx, cy, size, color);
        for i in 0..(self.w * self.h) as usize {
            if rgb[i * 3..i * 3 + 3] != before[i * 3..i * 3 + 3] {
                self.px[i * 4..i * 4 + 3].copy_from_slice(&rgb[i * 3..i * 3 + 3]);
                self.px[i * 4 + 3] = 255;
            }
        }
    }
}

fn ease_out(t: f64) -> f64 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

pub fn run_dataviz(req: &DatavizRequest) -> Result<DatavizResult> {
    match req.action.as_str() {
        "bar" | "line" | "pie" | "counter" => {}
        other => {
            return Err(inp(format!(
                "unknown dataviz action {other:?} (bar|line|pie|counter)"
            )))
        }
    }
    if req.output.trim().is_empty() {
        return Err(inp(format!("action {:?} needs output", req.action)));
    }
    let output = PathBuf::from(&req.output);
    for p in [&req.csv_path, &req.json_path].into_iter().flatten() {
        check_input_output(Path::new(p), &output)?;
    }
    if let Some(parent) = output.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .map_err(|e| inp(format!("create output dir {}: {e}", parent.display())))?;
    }
    let points = load_data(req)?;
    if req.action == "pie" && points.iter().any(|p| p.value < 0.0) {
        return Err(inp("pie values must be >= 0"));
    }
    if req.action == "pie" && points.iter().map(|p| p.value).sum::<f64>() <= 0.0 {
        return Err(inp("pie values sum to zero"));
    }
    if req.action == "line" && points.len() < 2 {
        return Err(inp("line chart needs at least 2 points"));
    }
    let w = if req.width == 0 { 1280 } else { req.width } & !1;
    let h = if req.height == 0 { 720 } else { req.height } & !1;
    if w > 3840 || h > 2160 || w < 160 || h < 160 {
        return Err(inp(format!("canvas {w}x{h} outside 160..3840x2160")));
    }
    let duration_ms = if req.duration_ms == 0 { 4000 } else { req.duration_ms };
    if !(500..=60_000).contains(&duration_ms) {
        return Err(inp(format!("duration_ms {duration_ms} outside 500..=60000")));
    }
    let fps = if req.fps == 0 { 30 } else { req.fps };
    if !(1..=60).contains(&fps) {
        return Err(inp(format!("fps {fps} outside 1..=60")));
    }
    let bg = if req.transparent {
        [0, 0, 0, 0]
    } else {
        let c = frameio::parse_hex_color(if req.background.is_empty() {
            "12121E"
        } else {
            &req.background
        })
        .ok_or_else(|| inp(format!("background {:?} is not RRGGBB", req.background)))?;
        [c[0], c[1], c[2], 255]
    };
    let ext = output
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if req.transparent && ext != "mov" {
        return Err(DriverError::Unsupported(format!(
            "transparent dataviz needs .mov output (qtrle/prores alpha); .{ext} alpha is dropped by this ffmpeg (VP9/AV1 WebM measured) and is refused instead of faked"
        )));
    }
    if !req.transparent && !matches!(ext.as_str(), "mp4" | "mov" | "mkv" | "webm") {
        return Err(inp(format!(
            "dataviz output extension {ext:?} unsupported (mp4|mov|mkv|webm)"
        )));
    }
    let alpha_codec = match req.alpha_codec.trim().to_ascii_lowercase().as_str() {
        "" | "qtrle" => "qtrle",
        "prores" => "prores_ks",
        other => return Err(inp(format!("unknown alpha_codec {other:?} (qtrle|prores)"))),
    };

    let min_v = points.iter().map(|p| p.value).fold(f64::INFINITY, f64::min);
    let max_v = points.iter().map(|p| p.value).fold(f64::NEG_INFINITY, f64::max);
    let frames = ((duration_ms as f64 * fps as f64) / 1000.0).round() as u32;
    let show_values = req.show_values.unwrap_or(true);
    let text_color = [240, 240, 245];
    let muted = [170, 175, 190];

    // Layout.
    let margin = w as f32 * 0.07;
    let title_h = if req.title.is_empty() { h as f32 * 0.06 } else { h as f32 * 0.20 };
    let plot_x0 = margin;
    let plot_x1 = w as f32 - margin;
    let plot_y0 = title_h;
    let plot_y1 = h as f32 * 0.86;

    let render_frame = |progress: f64| -> Vec<u8> {
        let mut cv = Canvas::new(w, h, bg);
        if !req.title.is_empty() {
            cv.text(&req.title, w as f32 / 2.0, h as f32 * 0.09,
                    (w as f32 / 24.0).clamp(24.0, 64.0), text_color);
        }
        if !req.subtitle.is_empty() {
            cv.text(&req.subtitle, w as f32 / 2.0, h as f32 * 0.16,
                    (w as f32 / 40.0).clamp(16.0, 36.0), muted);
        }
        let p = ease_out(progress);
        match req.action.as_str() {
            "bar" => {
                let lo = min_v.min(0.0);
                let hi = max_v.max(0.0);
                let span = (hi - lo).max(f64::EPSILON);
                let zero_y = plot_y1 - ((0.0 - lo) / span) as f32 * (plot_y1 - plot_y0);
                cv.line(plot_x0, zero_y, plot_x1, zero_y, 2.0, muted);
                let n = points.len() as f32;
                let slot = (plot_x1 - plot_x0) / n;
                let bar_w = slot * 0.62;
                for (i, pt) in points.iter().enumerate() {
                    // Stagger: each bar starts slightly later.
                    let local = ease_out((progress * 1.3 - i as f64 * 0.06).clamp(0.0, 1.0));
                    let v = pt.value * local;
                    let y = plot_y1 - ((v - lo) / span) as f32 * (plot_y1 - plot_y0);
                    let x = plot_x0 + slot * i as f32 + (slot - bar_w) / 2.0;
                    let (top, bottom) = if y < zero_y { (y, zero_y) } else { (zero_y, y) };
                    cv.rect(x, top, x + bar_w, bottom, point_color(pt, i), 1.0);
                    if show_values && local > 0.9 {
                        cv.text(
                            &fmt_value(pt.value, req.decimals, req.fa_digits),
                            x + bar_w / 2.0,
                            if pt.value >= 0.0 { top - 16.0 } else { bottom + 16.0 },
                            (w as f32 / 44.0).clamp(14.0, 32.0),
                            text_color,
                        );
                    }
                    cv.text(&pt.label, x + bar_w / 2.0, plot_y1 + h as f32 * 0.045,
                            (w as f32 / 48.0).clamp(13.0, 30.0), muted);
                }
            }
            "line" => {
                let lo = min_v.min(0.0);
                let hi = max_v.max(0.0);
                let span = (hi - lo).max(f64::EPSILON);
                let zero_y = plot_y1 - ((0.0 - lo) / span) as f32 * (plot_y1 - plot_y0);
                cv.line(plot_x0, zero_y, plot_x1, zero_y, 2.0, muted);
                let n = points.len();
                let xy = |i: usize, v: f64| -> (f32, f32) {
                    let x = plot_x0 + (plot_x1 - plot_x0) * i as f32 / (n - 1).max(1) as f32;
                    let y = plot_y1 - ((v - lo) / span) as f32 * (plot_y1 - plot_y0);
                    (x, y)
                };
                // Draw-on: reveal fraction of the polyline.
                let total_seg = (n - 1) as f64;
                let revealed = p * total_seg;
                let color = point_color(&points[0], 0);
                for i in 0..n - 1 {
                    if revealed <= i as f64 {
                        break;
                    }
                    let f = (revealed - i as f64).clamp(0.0, 1.0);
                    let (x0, y0) = xy(i, points[i].value);
                    let (x1, y1) = xy(i + 1, points[i + 1].value);
                    cv.line(x0, y0, x0 + (x1 - x0) * f as f32, y0 + (y1 - y0) * f as f32,
                            (h as f32 / 160.0).clamp(3.0, 8.0), color);
                }
                for (i, pt) in points.iter().enumerate() {
                    if revealed >= i as f64 {
                        let (x, y) = xy(i, pt.value);
                        cv.disc(x, y, (h as f32 / 90.0).clamp(4.0, 10.0), point_color(pt, i), 1.0);
                        if show_values && progress > 0.85 {
                            cv.text(&fmt_value(pt.value, req.decimals, req.fa_digits),
                                    x, y - 20.0, (w as f32 / 48.0).clamp(13.0, 30.0), text_color);
                        }
                    }
                    let (x, _) = xy(i, pt.value);
                    cv.text(&pt.label, x, plot_y1 + h as f32 * 0.045,
                            (w as f32 / 52.0).clamp(12.0, 28.0), muted);
                }
            }
            "pie" => {
                let total: f64 = points.iter().map(|pt| pt.value).sum();
                let cx = w as f32 * 0.38;
                let cy = (plot_y0 + plot_y1) / 2.0;
                let r = ((plot_y1 - plot_y0) / 2.0).min(w as f32 * 0.30);
                let mut start = 0.0f32;
                for (i, pt) in points.iter().enumerate() {
                    let sweep = (pt.value / total * 360.0) as f32;
                    let drawn = (sweep as f64 * p) as f32;
                    // Donut hole painted after all sectors.
                    cv.sector(cx, cy, r, start, drawn.min(sweep), point_color(pt, i));
                    start += sweep;
                }
                // Donut centre.
                let hole = if req.transparent { [0, 0, 0] } else { [bg[0], bg[1], bg[2]] };
                if req.transparent {
                    // Punch alpha hole.
                    for y in (cy - r * 0.55).floor() as i32..=(cy + r * 0.55).ceil() as i32 {
                        for x in (cx - r * 0.55).floor() as i32..=(cx + r * 0.55).ceil() as i32 {
                            let d = ((x as f32 - cx).powi(2) + (y as f32 - cy).powi(2)).sqrt();
                            if d < r * 0.55 && x >= 0 && y >= 0 && x < w as i32 && y < h as i32 {
                                let idx = ((y as u32 * w + x as u32) * 4) as usize;
                                cv.px[idx + 3] = 0;
                            }
                        }
                    }
                } else {
                    cv.disc(cx, cy, r * 0.55, hole, 1.0);
                }
                // Legend.
                let lx = w as f32 * 0.68;
                let row_h = ((plot_y1 - plot_y0) / points.len().max(1) as f32).min(44.0);
                for (i, pt) in points.iter().enumerate() {
                    let y = plot_y0 + row_h * (i as f32 + 0.5);
                    cv.rect(lx, y - 9.0, lx + 18.0, y + 9.0, point_color(pt, i), 1.0);
                    let pct = pt.value / total * 100.0;
                    let label = if show_values {
                        format!("{}  {}%", pt.label, fmt_value(pct, 1, req.fa_digits))
                    } else {
                        pt.label.clone()
                    };
                    cv.text(&label, lx + w as f32 * 0.11, y,
                            (w as f32 / 44.0).clamp(14.0, 32.0), text_color);
                }
            }
            _ => {
                // counter: first point counts up (extra points are
                // shown as small captions under it).
                let target = points[0].value;
                let v = target * p;
                let text = format!(
                    "{}{}{}",
                    req.prefix,
                    fmt_value(v, req.decimals, req.fa_digits),
                    req.suffix
                );
                cv.text(&text, w as f32 / 2.0, h as f32 * 0.48,
                        (w as f32 / 8.0).clamp(48.0, 180.0), point_color(&points[0], 0));
                if !points[0].label.is_empty() {
                    cv.text(&points[0].label, w as f32 / 2.0, h as f32 * 0.66,
                            (w as f32 / 32.0).clamp(18.0, 48.0), muted);
                }
                for (i, pt) in points.iter().enumerate().skip(1) {
                    cv.text(
                        &format!("{}: {}", pt.label, fmt_value(pt.value * p, req.decimals, req.fa_digits)),
                        w as f32 / 2.0,
                        h as f32 * (0.74 + 0.06 * (i - 1) as f32),
                        (w as f32 / 44.0).clamp(14.0, 32.0),
                        text_color,
                    );
                }
            }
        }
        cv.px
    };

    // Encode: raw RGBA pipe to ffmpeg.
    let mut args: Vec<String> = vec![
        "-y".into(), "-v".into(), "error".into(),
        "-f".into(), "rawvideo".into(),
        "-pix_fmt".into(), "rgba".into(),
        "-s".into(), format!("{w}x{h}"),
        "-r".into(), fps.to_string(),
        "-i".into(), "-".into(),
        "-an".into(),
    ];
    if req.transparent {
        if alpha_codec == "qtrle" {
            args.extend(["-c:v".into(), "qtrle".into(), "-pix_fmt".into(), "argb".into()]);
        } else {
            args.extend([
                "-c:v".into(), "prores_ks".into(),
                "-profile:v".into(), "4444".into(),
                "-pix_fmt".into(), "yuva444p10le".into(),
            ]);
        }
    } else if ext == "webm" {
        args.extend([
            "-c:v".into(), "libvpx-vp9".into(),
            "-pix_fmt".into(), "yuv420p".into(),
            "-b:v".into(), "0".into(), "-crf".into(), "32".into(),
        ]);
    } else {
        args.extend([
            "-c:v".into(), "libx264".into(),
            "-preset".into(), "veryfast".into(),
            "-pix_fmt".into(), "yuv420p".into(),
        ]);
    }
    args.push(output.to_string_lossy().into_owned());

    let mut child = std::process::Command::new("ffmpeg")
        .args(&args)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| DriverError::MissingTool(format!("ffmpeg spawn: {e}")))?;
    {
        let stdin = child.stdin.as_mut().ok_or_else(|| inp("ffmpeg stdin"))?;
        for i in 0..frames {
            // Reveal over first 70%, hold the rest.
            let t = i as f64 / frames.max(1) as f64;
            let progress = (t / 0.7).clamp(0.0, 1.0);
            let frame = render_frame(progress);
            stdin
                .write_all(&frame)
                .map_err(|e| DriverError::FfmpegError(format!("ffmpeg pipe: {e}")))?;
        }
    }
    drop(child.stdin.take());
    let out = child
        .wait_with_output()
        .map_err(|e| inp(format!("ffmpeg dataviz: {e}")))?;
    if !out.status.success() {
        return Err(DriverError::FfmpegError(format!(
            "ffmpeg dataviz exit {}: {}",
            out.status.code().unwrap_or(-1),
            crate::render_util::tail(&String::from_utf8_lossy(&out.stderr), 600)
        )));
    }
    let info = crate::render_util::probe_media(&output)?;
    let alpha_kept = info.pix_fmt.contains("argb")
        || info.pix_fmt.contains("yuva")
        || info.pix_fmt.contains("rgba");
    if req.transparent && !alpha_kept {
        let _ = std::fs::remove_file(&output);
        return Err(DriverError::Unsupported(format!(
            "transparent output lost alpha (pix_fmt {}); refused instead of faking transparency",
            info.pix_fmt
        )));
    }
    Ok(DatavizResult {
        action: req.action.clone(),
        output: output.display().to_string(),
        width: info.width,
        height: info.height,
        duration_ms: info.duration_ms,
        frames,
        points: points.len() as u32,
        min_value: min_v,
        max_value: max_v,
        pix_fmt: info.pix_fmt.clone(),
        transparent: req.transparent,
        verified: info.width == w
            && info.height == h
            && (info.duration_ms as i64 - duration_ms as i64).abs() <= 400
            && (!req.transparent || alpha_kept),
        notes: vec![
            "native Rust chart raster (no browser/library); caller data, eased reveal + hold".into(),
            if req.transparent {
                format!("transparent {} alpha re-probed ({})", alpha_codec, info.pix_fmt)
            } else {
                "opaque background".into()
            },
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_header_quotes_and_refusal() {
        let pts = parse_csv("label,value,color\n\"\u{627}\u{644}\u{641}, \u{628}\",12,FF0000\nB,3.5,\n").unwrap();
        assert_eq!(pts.len(), 2);
        assert_eq!(pts[0].label, "\u{627}\u{644}\u{641}, \u{628}");
        assert_eq!(pts[1].value, 3.5);
        assert!(parse_csv("A,xyz\nB,2\n").is_err());
    }

    #[test]
    fn json_forms() {
        assert_eq!(parse_json_data(r#"[{"label":"a","value":2}]"#).unwrap().len(), 1);
        assert_eq!(
            parse_json_data(r#"{"data":[{"label":"a","value":2}]}"#).unwrap()[0].value,
            2.0
        );
        assert!(parse_json_data(r#"{"x":1}"#).is_err());
    }

    #[test]
    fn value_formatting_fa() {
        assert_eq!(fmt_value(1234567.0, 0, false), "1,234,567");
        assert_eq!(fmt_value(1234.5, 1, false), "1,234.5");
        assert_eq!(fmt_value(1234.0, 0, true), "\u{6f1}\u{66c}\u{6f2}\u{6f3}\u{6f4}");
        assert_eq!(fmt_value(-42.0, 0, false), "-42");
    }
}
