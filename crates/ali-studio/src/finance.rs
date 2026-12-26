//! Multi-round-20 Round BG: finance charts, native Rust.
//! Every number is caller-supplied — no prices are fetched,
//! no returns are promised, and nothing here is financial
//! advice. Change/allocation figures are plain arithmetic
//! on the caller's own numbers, labelled as such.

use crate::presentation::draw_wrapped;
use crate::raster::{check_canvas, encode_rgba, Canvas};
use crate::render_util::{inp, probe_media, Result};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FinanceAsset {
    pub symbol: String,
    #[serde(default)]
    pub name: String,
    /// Caller price/value series, oldest first.
    #[serde(default)]
    pub points: Vec<f64>,
    /// Caller current value (portfolio); <= 0 = not shown.
    #[serde(default)]
    pub value: f64,
    /// Caller currency label, e.g. "USD".
    #[serde(default)]
    pub currency: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FinanceRequest {
    /// chart | ticker | portfolio | full
    pub action: String,
    #[serde(default)]
    pub output: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub assets: Vec<FinanceAsset>,
    /// dark | light | terminal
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

impl Default for FinanceRequest {
    fn default() -> Self {
        Self {
            action: "full".into(), output: String::new(), title: String::new(),
            assets: Vec::new(), style: String::new(), width: 0, height: 0,
            duration_ms: 0, fps: 0, fa_digits: false,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FinanceResult {
    pub action: String,
    pub output: String,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u64,
    pub frames: u32,
    pub assets: u32,
    /// Sum of caller portfolio values (arithmetic only).
    pub total_value: f64,
    pub style: String,
    pub verified: bool,
    pub notes: Vec<String>,
}

/// Percent change first -> last; None when not computable.
/// Computed as last/|first| - sign(first) so extreme opposite
/// values (e.g. -1e308 -> 1e308 = +200%) do not overflow.
pub fn change_pct(points: &[f64]) -> Option<f64> {
    if points.len() < 2 { return None; }
    let first = points[0];
    let last = points[points.len() - 1];
    if first == 0.0 || !first.is_finite() || !last.is_finite() { return None; }
    let pct = (last - first) / first.abs() * 100.0;
    if pct.is_finite() {
        return Some(pct);
    }
    // Overflowed subtraction (extreme opposite values): the
    // scaled form stays finite there.
    let pct = (last / first.abs() - first.signum()) * 100.0;
    pct.is_finite().then_some(pct)
}

/// Allocation shares (percent) from caller values. Non-finite
/// or non-positive values get no share; the rest are scaled by
/// the largest value first so huge portfolios cannot overflow
/// the total into inf/NaN shares.
pub fn allocations(values: &[f64]) -> Vec<f64> {
    let usable = |v: &f64| v.is_finite() && *v > 0.0;
    let max = values.iter().copied().filter(usable).fold(0.0f64, f64::max);
    if max <= 0.0 { return values.iter().map(|_| 0.0).collect(); }
    let total: f64 = values.iter().filter(|v| usable(v)).map(|v| v / max).sum();
    values.iter()
        .map(|v| if usable(v) { v / max / total * 100.0 } else { 0.0 })
        .collect()
}

struct Style { bg: [u8; 4], panel: [u8; 3], ink: [u8; 3], muted: [u8; 3], up: [u8; 3], down: [u8; 3], accent: [u8; 3] }

fn style_colors(style: &str) -> Result<Style> {
    Ok(match style {
        "" | "dark" => Style { bg: [12, 18, 28, 255], panel: [22, 32, 48], ink: [240, 246, 252], muted: [150, 168, 190], up: [60, 220, 140], down: [255, 100, 110], accent: [255, 205, 80] },
        "light" => Style { bg: [246, 248, 252, 255], panel: [255, 255, 255], ink: [26, 36, 54], muted: [110, 124, 144], up: [10, 160, 90], down: [215, 50, 65], accent: [230, 150, 20] },
        "terminal" => Style { bg: [4, 12, 8, 255], panel: [8, 22, 14], ink: [170, 255, 200], muted: [90, 160, 120], up: [60, 255, 150], down: [255, 90, 90], accent: [255, 220, 90] },
        other => return Err(inp(format!("unknown style {other:?} (dark|light|terminal)"))),
    })
}

const PALETTE: [[u8; 3]; 8] = [
    [90, 200, 255], [255, 190, 80], [160, 230, 140], [255, 140, 200],
    [190, 160, 255], [255, 140, 110], [120, 230, 220], [240, 240, 160],
];

pub fn run_finance(req: &FinanceRequest) -> Result<FinanceResult> {
    let action = req.action.as_str();
    if !matches!(action, "chart" | "ticker" | "portfolio" | "full") {
        return Err(inp(format!(
            "unknown finance action {action:?} (chart|ticker|portfolio|full)")));
    }
    if req.output.trim().is_empty() {
        return Err(inp("finance needs output"));
    }
    if req.assets.len() > 24 {
        return Err(inp("finance caps: assets 24"));
    }
    let text_ok = |s: &str, cap: usize| {
        s.chars().count() <= cap && !s.chars().any(|c| c.is_control())
    };
    if !text_ok(&req.title, 200) {
        return Err(inp("finance title: cap 200 chars, no control characters"));
    }
    for a in &req.assets {
        if a.symbol.trim().is_empty() || !text_ok(&a.symbol, 32) {
            return Err(inp("finance asset needs a symbol (cap 32 chars, no control characters)"));
        }
        if !text_ok(&a.name, 120) || !text_ok(&a.currency, 16) {
            return Err(inp(format!(
                "asset {}: name cap 120 / currency cap 16 chars, no control characters",
                a.symbol
            )));
        }
        if a.points.len() > 5000 {
            return Err(inp(format!("asset {}: points cap 5000", a.symbol)));
        }
        if a.points.iter().any(|p| !p.is_finite()) || !a.value.is_finite() {
            return Err(inp(format!("asset {}: non-finite number", a.symbol)));
        }
    }
    // One total can only carry one currency: distinct non-empty
    // currencies among valued assets refuse instead of summing
    // USD+EUR under the first label.
    let mut currencies: Vec<String> = req.assets.iter()
        .filter(|a| a.value > 0.0 && !a.currency.trim().is_empty())
        .map(|a| a.currency.trim().to_ascii_uppercase())
        .collect();
    currencies.sort();
    currencies.dedup();
    if currencies.len() > 1 {
        return Err(inp(format!(
            "finance portfolio mixes currencies ({}); convert to one currency first",
            currencies.join(", ")
        )));
    }
    let total_check: f64 = req.assets.iter().filter(|a| a.value > 0.0).map(|a| a.value).sum();
    if !total_check.is_finite() {
        return Err(inp("finance portfolio total overflows finite numbers"));
    }
    let chartable: Vec<&FinanceAsset> = req.assets.iter().filter(|a| a.points.len() >= 2).collect();
    let valued: Vec<&FinanceAsset> = req.assets.iter().filter(|a| a.value > 0.0).collect();
    match action {
        "chart" if chartable.is_empty() => {
            return Err(inp("finance chart needs an asset with points[2+] (caller data; nothing is fetched)"));
        }
        "ticker" if req.assets.is_empty() => {
            return Err(inp("finance ticker needs assets[] (caller data)"));
        }
        "portfolio" if valued.is_empty() => {
            return Err(inp("finance portfolio needs assets with value > 0 (caller data)"));
        }
        "full" if req.assets.is_empty() => {
            return Err(inp("finance full needs assets[] (caller data; not financial advice)"));
        }
        _ => {}
    }
    let style_name = if req.style.is_empty() { "dark" } else { &req.style };
    let st = style_colors(style_name)?;

    let show_chart = matches!(action, "chart" | "full") && !chartable.is_empty();
    let show_ticker = matches!(action, "ticker" | "full") && !req.assets.is_empty();
    let show_port = matches!(action, "portfolio" | "full") && !valued.is_empty();
    let chart_ms = if show_chart { 7000 } else { 0 };
    let ticker_ms = if show_ticker { 6000 } else { 0 };
    let port_ms = if show_port { 6000 } else { 0 };
    let planned = if req.duration_ms > 0 {
        req.duration_ms
    } else {
        (chart_ms + ticker_ms + port_ms).max(4000)
    };
    let (w, h, duration_ms, fps) = check_canvas(
        if req.width == 0 { 1280 } else { req.width },
        if req.height == 0 { 720 } else { req.height },
        planned.max(500),
        if req.fps == 0 { 30 } else { req.fps },
    )?;
    let frames = (duration_ms * fps as u64 / 1000).max(1) as u32;
    let scale = if chart_ms + ticker_ms + port_ms > 0 {
        duration_ms as f64 / (chart_ms + ticker_ms + port_ms) as f64
    } else { 1.0 };
    let chart_seg = (chart_ms as f64 * scale) as u64;
    let ticker_seg = (ticker_ms as f64 * scale) as u64;

    let assets = req.assets.clone();
    let title = req.title.clone();
    let fa = req.fa_digits;
    let num = move |s: String| if fa { crate::dataviz::fa_digits(&s) } else { s };
    let total_value: f64 = assets.iter().filter(|a| a.value > 0.0).map(|a| a.value).sum();
    let output = PathBuf::from(&req.output);
    encode_rgba(&output, w, h, fps, frames, false, "", None, |frame| {
        let ms = frame as u64 * 1000 / fps as u64;
        let t = ms as f32 / 1000.0;
        let mut cv = Canvas::new(w, h, st.bg);
        let (fw, fh) = (w as f32, h as f32);
        let head = if title.trim().is_empty() { "Finance".to_string() } else { title.clone() };
        cv.text(&head, fw / 2.0, fh * 0.075, (fh * 0.055).clamp(24.0, 80.0), st.ink);
        // Standing disclaimer, always visible.
        cv.text("Caller data - not financial advice", fw / 2.0, fh * 0.955,
                (fh * 0.03).clamp(13.0, 42.0), st.muted);

        // Hold the last shown segment to the end: a chart/ticker
        // action must never fall through into portfolio cards.
        if show_chart && (ms < chart_seg || (!show_ticker && !show_port)) {
            let prog = (ms as f32 / chart_seg.max(1) as f32).clamp(0.0, 1.0);
            let reveal = (prog * 1.25).min(1.0);
            let (x0, x1, y0, y1) = (fw * 0.09, fw * 0.96, fh * 0.20, fh * 0.82);
            cv.rounded_rect(fw * 0.05, fh * 0.14, fw * 0.98, fh * 0.89, 18.0, st.panel, 0.96);
            // Normalised overlay: each series scaled to its own min/max.
            let chart_assets: Vec<&FinanceAsset> =
                assets.iter().filter(|a| a.points.len() >= 2).collect();
            for g in 0..=4 {
                let gy = y0 + (y1 - y0) * g as f32 / 4.0;
                cv.line(x0, gy, x1, gy, 1.5, st.muted, 0.35);
            }
            let max_n = chart_assets.iter().map(|a| a.points.len()).max().unwrap_or(2);
            for (ai, a) in chart_assets.iter().enumerate() {
                let lo = a.points.iter().copied().fold(f64::INFINITY, f64::min);
                let hi = a.points.iter().copied().fold(f64::NEG_INFINITY, f64::max);
                let span = if hi > lo { hi - lo } else { 1.0 };
                let n = a.points.len();
                let upto = ((n as f32 * reveal) as usize).clamp(2, n);
                let pts: Vec<(f32, f32)> = a.points[..upto].iter().enumerate().map(|(i, p)| {
                    let x = x0 + (x1 - x0) * i as f32 / (max_n - 1).max(1) as f32;
                    let y = y1 - ((p - lo) / span) as f32 * (y1 - y0);
                    (x, y)
                }).collect();
                let color = PALETTE[ai % PALETTE.len()];
                cv.polyline(&pts, (fh * 0.006).clamp(3.0, 9.0), color, 1.0);
                if let Some(&(lx, ly)) = pts.last() {
                    cv.disc(lx, ly, fh * 0.014, color, 1.0);
                }
                // Legend row with last value + change.
                let lx = fw * (0.10 + 0.22 * ai as f32);
                if lx < fw * 0.95 {
                    cv.disc(lx - fw * 0.025, fh * 0.165, fh * 0.011, color, 1.0);
                    let last = a.points[n - 1];
                    let chg = change_pct(&a.points)
                        .map(|c| format!("{c:+.1}%")).unwrap_or_default();
                    let label = num(format!("{} {:.2} {}", a.symbol, last, chg));
                    let tw = cv.text_width(&label, (fh * 0.034).clamp(15.0, 48.0));
                    cv.text(&label, lx + tw / 2.0, fh * 0.165,
                            (fh * 0.034).clamp(15.0, 48.0), st.ink);
                }
            }
            // Min/max of first series as axis labels.
            if let Some(a) = chart_assets.first() {
                let lo = a.points.iter().copied().fold(f64::INFINITY, f64::min);
                let hi = a.points.iter().copied().fold(f64::NEG_INFINITY, f64::max);
                cv.text(&num(format!("{hi:.2}")), fw * 0.072, y0, (fh * 0.03).clamp(13.0, 42.0), st.muted);
                cv.text(&num(format!("{lo:.2}")), fw * 0.072, y1, (fh * 0.03).clamp(13.0, 42.0), st.muted);
            }
            return cv.px;
        }
        let ms2 = ms.saturating_sub(chart_seg);
        if show_ticker && (ms2 < ticker_seg || !show_port) {
            // Big symbol cards + scrolling ticker tape.
            let n = assets.len().min(6);
            for (i, a) in assets.iter().take(n).enumerate() {
                let cx = fw * (0.10 + 0.16 * i as f32) + fw * 0.06;
                if cx > fw * 0.98 { break; }
                cv.rounded_rect(cx - fw * 0.072, fh * 0.24, cx + fw * 0.072, fh * 0.62, 16.0, st.panel, 0.96);
                cv.text(&a.symbol, cx, fh * 0.32, (fh * 0.045).clamp(20.0, 64.0), st.ink);
                if let Some(&last) = a.points.last() {
                    cv.text(&num(format!("{last:.2}")), cx, fh * 0.43,
                            (fh * 0.05).clamp(22.0, 72.0), st.accent);
                } else if a.value > 0.0 {
                    cv.text(&num(format!("{:.2}", a.value)), cx, fh * 0.43,
                            (fh * 0.05).clamp(22.0, 72.0), st.accent);
                }
                if let Some(c) = change_pct(&a.points) {
                    let arrow = if c >= 0.0 { "^" } else { "v" };
                    cv.text(&num(format!("{arrow} {c:+.1}%")), cx, fh * 0.54,
                            (fh * 0.04).clamp(18.0, 56.0),
                            if c >= 0.0 { st.up } else { st.down });
                }
                if !a.name.trim().is_empty() {
                    draw_wrapped(&mut cv, &a.name, cx, fh * 0.585,
                                 (fh * 0.028).clamp(12.0, 40.0), fw * 0.13, st.muted);
                }
            }
            // Ticker tape.
            cv.rect(0.0, fh * 0.78, fw, fh * 0.90, st.panel, 1.0);
            cv.rect(0.0, fh * 0.78, fw, fh * 0.79, st.accent, 1.0);
            let items: Vec<String> = assets.iter().map(|a| {
                let last = a.points.last().copied().unwrap_or(a.value);
                let chg = change_pct(&a.points)
                    .map(|c| format!(" {c:+.1}%")).unwrap_or_default();
                num(format!("{} {:.2}{}", a.symbol, last, chg))
            }).collect();
            let tape = items.join("    |    ");
            let size = (fh * 0.055).clamp(24.0, 80.0);
            let tw = cv.text_width(&tape, size).max(1.0);
            let speed = fw * 0.16;
            let off = (t * speed) % (tw + fw * 0.3);
            let x = fw - off + tw / 2.0;
            cv.text(&tape, x, fh * 0.84, size, st.ink);
            cv.text(&tape, x + tw + fw * 0.3, fh * 0.84, size, st.ink);
            return cv.px;
        }
        // Portfolio cards.
        let vals: Vec<f64> = assets.iter().map(|a| a.value).collect();
        let allocs = allocations(&vals);
        // Label the total only when every valued asset carries
        // that same currency; an unlabelled asset makes the
        // total's currency unknown.
        let valued: Vec<&FinanceAsset> = assets.iter().filter(|a| a.value > 0.0).collect();
        let currency = if !valued.is_empty()
            && valued.iter().all(|a| !a.currency.trim().is_empty())
        {
            valued[0].currency.trim().to_string()
        } else {
            String::new()
        };
        let total_label = num(format!("Total {:.2} {}", total_value, currency));
        cv.text(&total_label, fw / 2.0, fh * 0.16, (fh * 0.06).clamp(26.0, 84.0), st.accent);
        let rows: Vec<usize> = (0..assets.len()).filter(|&i| assets[i].value > 0.0).collect();
        let port_seg = duration_ms.saturating_sub(chart_seg + ticker_seg).max(1);
        let prog = (ms.saturating_sub(chart_seg + ticker_seg) as f32 / port_seg as f32)
            .clamp(0.0, 1.0);
        for (row, &i) in rows.iter().enumerate().take(8) {
            let a = &assets[i];
            let y = fh * (0.27 + 0.082 * row as f32);
            let color = PALETTE[i % PALETTE.len()];
            cv.disc(fw * 0.10, y, fh * 0.016, color, 1.0);
            let label = if a.name.trim().is_empty() {
                a.symbol.clone()
            } else {
                format!("{} {}", a.symbol, a.name)
            };
            let tw = cv.text_width(&label, (fh * 0.04).clamp(18.0, 56.0));
            cv.text(&label, fw * 0.135 + tw / 2.0, y, (fh * 0.04).clamp(18.0, 56.0), st.ink);
            // Allocation bar.
            let grow = ((prog * 1.8) - row as f32 * 0.12).clamp(0.0, 1.0);
            cv.rounded_rect(fw * 0.42, y - fh * 0.022, fw * 0.78, y + fh * 0.022, 8.0, st.panel, 1.0);
            let bw = fw * 0.36 * (allocs[i] as f32 / 100.0) * grow;
            if bw > 4.0 {
                cv.rounded_rect(fw * 0.42, y - fh * 0.022, fw * 0.42 + bw, y + fh * 0.022, 8.0, color, 1.0);
            }
            let val = num(format!("{:.2}  {:.1}%", a.value, allocs[i]));
            let vw = cv.text_width(&val, (fh * 0.04).clamp(18.0, 56.0));
            cv.text(&val, fw * 0.80 + vw / 2.0, y, (fh * 0.04).clamp(18.0, 56.0), st.ink);
        }
        cv.px
    })?;

    let info = probe_media(&output)?;
    Ok(FinanceResult {
        action: action.into(),
        output: output.display().to_string(),
        width: info.width,
        height: info.height,
        duration_ms: info.duration_ms,
        frames,
        assets: req.assets.len() as u32,
        total_value,
        style: style_name.into(),
        verified: info.width == w && info.height == h
            && (info.duration_ms as i64 - duration_ms as i64).abs() <= 700,
        notes: {
            let mut notes = vec![
                "caller data only; nothing fetched, no financial advice".to_string(),
                "change/allocation are arithmetic on caller numbers".to_string(),
            ];
            if show_ticker && req.assets.len() > 6 {
                notes.push(format!(
                    "ticker cards show first 6 of {} assets (tape shows all)",
                    req.assets.len()
                ));
            }
            let valued_n = req.assets.iter().filter(|a| a.value > 0.0).count();
            if show_port && valued_n > 8 {
                notes.push(format!("portfolio rows show first 8 of {valued_n} valued assets"));
            }
            notes
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn math_and_refusals() {
        assert_eq!(change_pct(&[100.0, 110.0]), Some(10.0));
        assert_eq!(change_pct(&[100.0, 90.0]), Some(-10.0));
        assert_eq!(change_pct(&[100.0]), None);
        assert_eq!(change_pct(&[0.0, 5.0]), None);
        let a = allocations(&[300.0, 100.0, 0.0]);
        assert!((a[0] - 75.0).abs() < 1e-9 && (a[1] - 25.0).abs() < 1e-9 && a[2] == 0.0);
        assert!(allocations(&[0.0, 0.0]).iter().all(|v| *v == 0.0));
        for req in [
            FinanceRequest { action: "chart".into(), output: "o.mp4".into(), ..Default::default() },
            FinanceRequest { action: "portfolio".into(), output: "o.mp4".into(),
                assets: vec![FinanceAsset { symbol: "X".into(), ..Default::default() }],
                ..Default::default() },
            FinanceRequest { action: "bogus".into(), output: "o.mp4".into(), ..Default::default() },
            FinanceRequest { action: "ticker".into(), output: "o.mp4".into(),
                assets: vec![FinanceAsset { symbol: " ".into(), ..Default::default() }],
                ..Default::default() },
        ] {
            assert!(run_finance(&req).is_err());
        }
    }
}
