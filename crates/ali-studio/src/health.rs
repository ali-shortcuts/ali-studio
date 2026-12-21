//! Multi-round-20 Round BH: health / meditation, native Rust.
//! Metrics are caller-supplied only — nothing is measured by
//! a sensor, diagnosed, or advised. Meditation/breathing are
//! visual timers with caller durations, not medical guidance.

use crate::raster::{check_canvas, encode_rgba, Canvas};
use crate::render_util::{inp, probe_media, Result};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct HealthMetric {
    pub name: String,
    #[serde(default)]
    pub unit: String,
    /// Caller values, oldest first (e.g. daily steps).
    #[serde(default)]
    pub points: Vec<f64>,
    /// Caller goal; <= 0 = no goal line.
    #[serde(default)]
    pub goal: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HealthRequest {
    /// charts | meditation | breathing | full
    pub action: String,
    #[serde(default)]
    pub output: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub metrics: Vec<HealthMetric>,
    /// Meditation length seconds (0 = 60; segment scales).
    #[serde(default)]
    pub meditation_s: u64,
    /// Bell every N seconds in meditation (0 = start/end only).
    #[serde(default)]
    pub bell_every_s: u64,
    /// Breathing phase seconds: inhale/hold/exhale/hold.
    #[serde(default)]
    pub inhale_s: f64,
    #[serde(default)]
    pub hold_in_s: f64,
    #[serde(default)]
    pub exhale_s: f64,
    #[serde(default)]
    pub hold_out_s: f64,
    #[serde(default)]
    pub cycles: u32,
    /// calm | dawn | minimal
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

impl Default for HealthRequest {
    fn default() -> Self {
        Self {
            action: "full".into(), output: String::new(), title: String::new(),
            metrics: Vec::new(), meditation_s: 0, bell_every_s: 0,
            inhale_s: 0.0, hold_in_s: 0.0, exhale_s: 0.0, hold_out_s: 0.0,
            cycles: 0, style: String::new(), width: 0, height: 0,
            duration_ms: 0, fps: 0, fa_digits: false,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct HealthResult {
    pub action: String,
    pub output: String,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u64,
    pub frames: u32,
    pub metrics: u32,
    pub cycles: u32,
    pub style: String,
    pub verified: bool,
    pub notes: Vec<String>,
}

/// (min, max, mean, last) of caller points.
pub fn metric_stats(points: &[f64]) -> Option<(f64, f64, f64, f64)> {
    if points.is_empty() { return None; }
    let lo = points.iter().copied().fold(f64::INFINITY, f64::min);
    let hi = points.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let mean = points.iter().sum::<f64>() / points.len() as f64;
    Some((lo, hi, mean, points[points.len() - 1]))
}

/// Breathing phase at `t_s`: (label, phase progress 0..1,
/// circle scale 0..1, cycle index). Default 4-4-4-4 box.
pub fn breath_phase(t_s: f64, phases: [f64; 4]) -> (&'static str, f64, f64, u32) {
    let total: f64 = phases.iter().sum();
    if total <= 0.0 { return ("inhale", 0.0, 0.0, 0); }
    let cycle = (t_s / total).floor().max(0.0) as u32;
    let mut t = t_s - cycle as f64 * total;
    let labels = ["inhale", "hold", "exhale", "hold"];
    for (i, &dur) in phases.iter().enumerate() {
        if dur <= 0.0 { continue; }
        if t < dur {
            let p = (t / dur).clamp(0.0, 1.0);
            let scale = match i {
                0 => crate::raster::ease_in_out(p),
                1 => 1.0,
                2 => 1.0 - crate::raster::ease_in_out(p),
                _ => 0.0,
            };
            return (labels[i], p, scale, cycle);
        }
        t -= dur;
    }
    ("hold", 1.0, 0.0, cycle)
}

struct Style { bg: [u8; 4], panel: [u8; 3], ink: [u8; 3], muted: [u8; 3], accent: [u8; 3], accent2: [u8; 3] }

fn style_colors(style: &str) -> Result<Style> {
    Ok(match style {
        "" | "calm" => Style { bg: [16, 34, 44, 255], panel: [26, 50, 62], ink: [240, 250, 248], muted: [165, 200, 200], accent: [110, 230, 200], accent2: [255, 205, 130] },
        "dawn" => Style { bg: [44, 28, 44, 255], panel: [62, 42, 62], ink: [252, 244, 238], muted: [215, 185, 195], accent: [255, 170, 130], accent2: [255, 220, 150] },
        "minimal" => Style { bg: [246, 248, 246, 255], panel: [255, 255, 255], ink: [32, 44, 44], muted: [115, 132, 130], accent: [20, 160, 140], accent2: [240, 160, 60] },
        other => return Err(inp(format!("unknown style {other:?} (calm|dawn|minimal)"))),
    })
}

fn fmt_num(v: f64) -> String {
    if (v - v.round()).abs() < 0.05 { format!("{:.0}", v) } else { format!("{v:.1}") }
}

const PALETTE: [[u8; 3]; 6] = [
    [110, 230, 200], [255, 205, 130], [140, 200, 255],
    [255, 160, 190], [190, 240, 150], [220, 190, 255],
];

pub fn run_health(req: &HealthRequest) -> Result<HealthResult> {
    let action = req.action.as_str();
    if !matches!(action, "charts" | "meditation" | "breathing" | "full") {
        return Err(inp(format!(
            "unknown health action {action:?} (charts|meditation|breathing|full)")));
    }
    if req.output.trim().is_empty() {
        return Err(inp("health needs output"));
    }
    if req.metrics.len() > 12 {
        return Err(inp("health caps: metrics 12"));
    }
    for m in &req.metrics {
        if m.name.trim().is_empty() {
            return Err(inp("health metric needs a name"));
        }
        if m.points.len() > 5000 || m.points.iter().any(|p| !p.is_finite()) || !m.goal.is_finite() {
            return Err(inp(format!("metric {}: bad points/goal", m.name)));
        }
    }
    let chartable = req.metrics.iter().filter(|m| !m.points.is_empty()).count();
    match action {
        "charts" if chartable == 0 => {
            return Err(inp("health charts needs metrics with points[] (caller data; nothing is sensed or diagnosed)"));
        }
        "full" if chartable == 0 && req.meditation_s == 0 && req.cycles == 0 => {
            // full still renders default meditation+breathing; allowed.
        }
        _ => {}
    }
    for (name, v) in [("inhale_s", req.inhale_s), ("hold_in_s", req.hold_in_s),
                      ("exhale_s", req.exhale_s), ("hold_out_s", req.hold_out_s)] {
        if !v.is_finite() || !(0.0..=60.0).contains(&v) {
            return Err(inp(format!("{name} outside 0..=60")));
        }
    }
    if req.meditation_s > 7200 || req.cycles > 100 {
        return Err(inp("health caps: meditation_s 7200, cycles 100"));
    }
    let style_name = if req.style.is_empty() { "calm" } else { &req.style };
    let st = style_colors(style_name)?;

    let phases = [
        if req.inhale_s > 0.0 { req.inhale_s } else { 4.0 },
        req.hold_in_s,
        if req.exhale_s > 0.0 { req.exhale_s } else { 4.0 },
        req.hold_out_s,
    ];
    // Default hold 4s only when caller gave no phase at all.
    let phases = if req.inhale_s == 0.0 && req.hold_in_s == 0.0
        && req.exhale_s == 0.0 && req.hold_out_s == 0.0 {
        [4.0, 4.0, 4.0, 4.0]
    } else { phases };
    let cycle_s: f64 = phases.iter().sum();
    let cycles = if req.cycles == 0 { 3 } else { req.cycles };
    let meditation_s = if req.meditation_s == 0 { 60 } else { req.meditation_s };

    let show_charts = matches!(action, "charts" | "full") && chartable > 0;
    let show_med = matches!(action, "meditation" | "full");
    let show_breath = matches!(action, "breathing" | "full");
    // Segment lengths are presentation lengths; the meditation
    // clock counts the caller duration compressed into its
    // segment (labelled in notes), breathing runs real phase
    // seconds scaled to its segment.
    let charts_ms = if show_charts { 7000 } else { 0 };
    let med_ms = if show_med { 8000 } else { 0 };
    let breath_ms = if show_breath {
        ((cycle_s * cycles as f64) * 1000.0) as u64
    } else { 0 };
    let planned = if req.duration_ms > 0 {
        req.duration_ms
    } else {
        (charts_ms + med_ms + breath_ms).max(4000)
    };
    let (w, h, duration_ms, fps) = check_canvas(
        if req.width == 0 { 1280 } else { req.width },
        if req.height == 0 { 720 } else { req.height },
        planned.max(500),
        if req.fps == 0 { 30 } else { req.fps },
    )?;
    let frames = (duration_ms * fps as u64 / 1000).max(1) as u32;
    let total_seg = charts_ms + med_ms + breath_ms;
    let scale = if total_seg > 0 { duration_ms as f64 / total_seg as f64 } else { 1.0 };
    let charts_seg = (charts_ms as f64 * scale) as u64;
    let med_seg = (med_ms as f64 * scale) as u64;

    let metrics = req.metrics.clone();
    let title = req.title.clone();
    let fa = req.fa_digits;
    let num = move |s: String| if fa { crate::dataviz::fa_digits(&s) } else { s };
    let bell_every = req.bell_every_s;
    let output = PathBuf::from(&req.output);
    encode_rgba(&output, w, h, fps, frames, false, "", None, |frame| {
        let ms = frame as u64 * 1000 / fps as u64;
        let t = ms as f32 / 1000.0;
        let mut cv = Canvas::new(w, h, st.bg);
        let (fw, fh) = (w as f32, h as f32);
        let head = if title.trim().is_empty() { "Health".to_string() } else { title.clone() };
        cv.text(&head, fw / 2.0, fh * 0.075, (fh * 0.055).clamp(24.0, 80.0), st.ink);
        cv.text("Caller data - not medical advice", fw / 2.0, fh * 0.955,
                (fh * 0.03).clamp(13.0, 42.0), st.muted);

        if show_charts && ms < charts_seg {
            let prog = (ms as f32 / charts_seg.max(1) as f32).clamp(0.0, 1.0);
            let cards: Vec<&HealthMetric> =
                metrics.iter().filter(|m| !m.points.is_empty()).take(4).collect();
            let n = cards.len().max(1) as f32;
            for (i, m) in cards.iter().enumerate() {
                let cx = fw * (0.06 + 0.88 * (i as f32 + 0.5) / n);
                let card_w = fw * 0.88 / n * 0.90;
                cv.rounded_rect(cx - card_w / 2.0, fh * 0.17, cx + card_w / 2.0, fh * 0.88, 18.0, st.panel, 0.96);
                let color = PALETTE[i % PALETTE.len()];
                cv.text(&m.name, cx, fh * 0.24, (fh * 0.042).clamp(18.0, 60.0), st.ink);
                let (lo, hi, mean, last) = metric_stats(&m.points).unwrap();
                let last_label = num(format!("{} {}", fmt_num(last), m.unit));
                cv.text(&last_label, cx, fh * 0.33, (fh * 0.065).clamp(26.0, 92.0), color);
                let avg_label = num(format!("avg {}", fmt_num(mean)));
                cv.text(&avg_label, cx, fh * 0.40, (fh * 0.032).clamp(14.0, 46.0), st.muted);
                // Bar chart of caller points.
                let (bx0, bx1, by0, by1) = (cx - card_w * 0.40, cx + card_w * 0.40, fh * 0.48, fh * 0.78);
                let top_val = hi.max(m.goal).max(1.0);
                let bottom_val = lo.min(0.0);
                let span = (top_val - bottom_val).max(1.0);
                let y_of = |v: f64| by1 - ((v - bottom_val) / span) as f32 * (by1 - by0);
                let count = m.points.len();
                let bar_w = (bx1 - bx0) / count.max(1) as f32;
                for (j, &p) in m.points.iter().enumerate() {
                    let grow = ((prog * 1.7) - j as f32 * 0.05).clamp(0.0, 1.0);
                    let x = bx0 + bar_w * j as f32;
                    let y_top = y_of(p);
                    let y_base = y_of(bottom_val.max(0.0).min(p));
                    let y = y_base - (y_base - y_top) * grow;
                    cv.rounded_rect(x + bar_w * 0.12, y, x + bar_w * 0.88, y_base.max(y + 2.0),
                                    4.0, color, 0.92);
                }
                if m.goal > 0.0 {
                    let gy = y_of(m.goal);
                    cv.line(bx0, gy, bx1, gy, 2.5, st.accent2, 0.95);
                    let goal_label = num(format!("goal {}", fmt_num(m.goal)));
                    cv.text(&goal_label, cx, fh * 0.83, (fh * 0.03).clamp(13.0, 42.0), st.accent2);
                }
            }
            return cv.px;
        }
        let ms2 = ms - charts_seg;
        if show_med && ms2 < med_seg {
            let prog = (ms2 as f64 / med_seg.max(1) as f64).clamp(0.0, 1.0);
            let remain = meditation_s as f64 * (1.0 - prog);
            let mm = (remain / 60.0).floor() as u64;
            let ss = (remain % 60.0).floor() as u64;
            // Ring progress.
            let (cx, cy, r) = (fw / 2.0, fh * 0.52, fh * 0.30);
            cv.ring(cx, cy, r, fh * 0.028, st.muted, 0.35);
            let steps = 90;
            let upto = (steps as f64 * prog) as usize;
            for i in 0..upto {
                let a = -std::f32::consts::FRAC_PI_2
                    + i as f32 / steps as f32 * std::f32::consts::TAU;
                cv.disc(cx + a.cos() * r, cy + a.sin() * r, fh * 0.020, st.accent, 1.0);
            }
            // Soft pulsing centre.
            let pulse = 0.5 + 0.5 * (t * std::f32::consts::TAU / 4.0).sin();
            cv.disc(cx, cy, r * (0.42 + 0.06 * pulse), st.accent, 0.16);
            let clock = num(format!("{mm:02}:{ss:02}"));
            cv.text(&clock, cx, cy, (fh * 0.13).clamp(48.0, 190.0), st.ink);
            cv.text("Meditation", cx, fh * 0.90, (fh * 0.045).clamp(20.0, 64.0), st.muted);
            // Bell marks.
            if bell_every > 0 {
                let elapsed = meditation_s as f64 * prog;
                let bells = (elapsed / bell_every as f64).floor() as u64;
                if bells > 0 {
                    let label = num(format!("bell {bells}"));
                    cv.text(&label, cx, fh * 0.16, (fh * 0.038).clamp(16.0, 54.0), st.accent2);
                }
            }
            return cv.px;
        }
        // Breathing.
        let bms = ms - charts_seg - med_seg;
        let bt = (bms as f64 / 1000.0) / scale.max(0.01);
        let (label, _p, circle, cycle) = breath_phase(bt, phases);
        let (cx, cy) = (fw / 2.0, fh * 0.50);
        let r = fh * (0.13 + 0.17 * circle as f32);
        for k in 0..3 {
            cv.ring(cx, cy, r + k as f32 * fh * 0.045, fh * 0.012, st.accent,
                    0.35 - 0.10 * k as f32);
        }
        cv.disc(cx, cy, r, st.accent, 0.30);
        cv.disc(cx, cy, r * 0.55, st.accent2, 0.35);
        cv.text(label, cx, cy, (fh * 0.07).clamp(30.0, 100.0), st.ink);
        let cyc_label = num(format!("cycle {} / {}", (cycle + 1).min(cycles), cycles));
        cv.text(&cyc_label, cx, fh * 0.90, (fh * 0.04).clamp(18.0, 56.0), st.muted);
        let pat = num(format!("{}-{}-{}-{}",
            phases[0], phases[1], phases[2], phases[3]));
        cv.text(&pat, cx, fh * 0.155, (fh * 0.038).clamp(16.0, 54.0), st.muted);
        cv.px
    })?;

    let info = probe_media(&output)?;
    Ok(HealthResult {
        action: action.into(),
        output: output.display().to_string(),
        width: info.width,
        height: info.height,
        duration_ms: info.duration_ms,
        frames,
        metrics: req.metrics.len() as u32,
        cycles,
        style: style_name.into(),
        verified: info.width == w && info.height == h
            && (info.duration_ms as i64 - duration_ms as i64).abs() <= 700,
        notes: vec![
            "caller metrics only; nothing sensed, diagnosed, or advised".into(),
            "meditation clock compresses caller duration into its segment".into(),
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stats_breath_and_refusals() {
        assert_eq!(metric_stats(&[10.0, 20.0, 30.0]), Some((10.0, 30.0, 20.0, 30.0)));
        assert_eq!(metric_stats(&[]), None);
        let phases = [4.0, 4.0, 4.0, 4.0];
        assert_eq!(breath_phase(0.0, phases).0, "inhale");
        assert_eq!(breath_phase(5.0, phases).0, "hold");
        assert_eq!(breath_phase(9.0, phases).0, "exhale");
        assert_eq!(breath_phase(13.0, phases).0, "hold");
        assert_eq!(breath_phase(17.0, phases).3, 1);
        assert!(breath_phase(4.0, phases).2 > 0.99);
        assert!(breath_phase(12.0, phases).2 < 0.01);
        for req in [
            HealthRequest { action: "charts".into(), output: "o.mp4".into(), ..Default::default() },
            HealthRequest { action: "bogus".into(), output: "o.mp4".into(), ..Default::default() },
            HealthRequest { action: "breathing".into(), output: "o.mp4".into(),
                inhale_s: 99.0, ..Default::default() },
        ] {
            assert!(run_health(&req).is_err());
        }
    }
}
