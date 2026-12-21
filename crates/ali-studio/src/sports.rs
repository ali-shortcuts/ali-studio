//! Multi-round-6 Round R: sports telestration, native Rust.
//!
//! Caller annotations over a caller clip: arrows, circles /
//! ellipses, spotlight dim, lines, zones, labels — positioned
//! by normalised coordinates, optionally tracked through caller
//! keyframe points (interpolated, never detected). Freeze
//! segments hold a frame while annotations draw on, then play
//! resumes. Scorebug overlay templates (classic / minimal /
//! broadcast) with caller teams, scores, clock and score
//! events. Native Rust raster over decoded frames at capped
//! working size; source audio carried (freeze stretches video,
//! audio is trimmed/padded by ffmpeg -shortest, labelled).

use crate::driver_common::check_input_output;
use crate::frameio;
use crate::raster::{ease_out, smoothstep, Canvas};
use crate::render_util::{inp, Result};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TrackPoint {
    pub at_ms: u64,
    /// Normalised 0..1 frame coordinates.
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Annotation {
    /// arrow | circle | ellipse | spotlight | line | zone | label
    pub kind: String,
    pub start_ms: u64,
    pub end_ms: u64,
    /// Primary point (normalised). Arrow/line: start point.
    #[serde(default)]
    pub x: f64,
    #[serde(default)]
    pub y: f64,
    /// Arrow/line end, zone opposite corner.
    #[serde(default)]
    pub x2: f64,
    #[serde(default)]
    pub y2: f64,
    /// Circle/spotlight radius (fraction of height).
    #[serde(default)]
    pub radius: f64,
    /// Ellipse radii (fraction of width/height).
    #[serde(default)]
    pub rx: f64,
    #[serde(default)]
    pub ry: f64,
    #[serde(default)]
    pub color: String,
    #[serde(default)]
    pub label: String,
    /// Draw-on animation duration (0 = 600 ms).
    #[serde(default)]
    pub draw_ms: u64,
    /// Caller track for the primary point (interpolated).
    #[serde(default)]
    pub track: Vec<TrackPoint>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FreezeSegment {
    pub at_ms: u64,
    pub hold_ms: u64,
    /// Annotations shown during the freeze; their start/end
    /// are relative to freeze start.
    #[serde(default)]
    pub annotations: Vec<Annotation>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ScoreEvent {
    pub at_ms: u64,
    pub home_score: u32,
    pub away_score: u32,
    #[serde(default)]
    pub clock: String,
    #[serde(default)]
    pub period: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Scorebug {
    pub home: String,
    pub away: String,
    #[serde(default)]
    pub home_score: u32,
    #[serde(default)]
    pub away_score: u32,
    #[serde(default)]
    pub clock: String,
    #[serde(default)]
    pub period: String,
    /// classic | minimal | broadcast
    #[serde(default)]
    pub template: String,
    #[serde(default)]
    pub home_color: String,
    #[serde(default)]
    pub away_color: String,
    /// top-left | top-right | bottom-left | bottom-right
    #[serde(default)]
    pub position: String,
    #[serde(default)]
    pub start_ms: u64,
    /// 0 = to end.
    #[serde(default)]
    pub end_ms: u64,
    #[serde(default)]
    pub events: Vec<ScoreEvent>,
    /// Run the clock forward from `clock` (mm:ss) in real time.
    #[serde(default)]
    pub running_clock: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SportsRequest {
    /// telestrate | freeze | scorebug | full
    pub action: String,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub output: String,
    #[serde(default)]
    pub annotations: Vec<Annotation>,
    #[serde(default)]
    pub freezes: Vec<FreezeSegment>,
    #[serde(default)]
    pub scorebug: Option<Scorebug>,
    #[serde(default)]
    pub max_width: u32,
    #[serde(default)]
    pub max_height: u32,
}

impl Default for SportsRequest {
    fn default() -> Self {
        Self {
            action: "full".into(),
            source: None,
            output: String::new(),
            annotations: Vec::new(),
            freezes: Vec::new(),
            scorebug: None,
            max_width: 0,
            max_height: 0,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SportsResult {
    pub action: String,
    pub output: String,
    pub width: u32,
    pub height: u32,
    pub source_duration_ms: u64,
    pub duration_ms: u64,
    pub frames: u32,
    pub annotations: u32,
    pub freezes: u32,
    pub freeze_added_ms: u64,
    pub scorebug_template: String,
    pub verified: bool,
    pub notes: Vec<String>,
}

/// Interpolated track position at `ms` (clamped at ends).
pub fn track_at(track: &[TrackPoint], ms: u64) -> Option<(f64, f64)> {
    if track.is_empty() {
        return None;
    }
    let mut pts: Vec<&TrackPoint> = track.iter().collect();
    pts.sort_by_key(|p| p.at_ms);
    if ms <= pts[0].at_ms {
        return Some((pts[0].x, pts[0].y));
    }
    if ms >= pts[pts.len() - 1].at_ms {
        let p = pts[pts.len() - 1];
        return Some((p.x, p.y));
    }
    for w in pts.windows(2) {
        if ms >= w[0].at_ms && ms <= w[1].at_ms {
            let f = (ms - w[0].at_ms) as f64 / (w[1].at_ms - w[0].at_ms).max(1) as f64;
            return Some((
                w[0].x + (w[1].x - w[0].x) * f,
                w[0].y + (w[1].y - w[0].y) * f,
            ));
        }
    }
    None
}

fn validate_annotation(a: &Annotation) -> Result<()> {
    match a.kind.as_str() {
        "arrow" | "circle" | "ellipse" | "spotlight" | "line" | "zone" | "label" => {}
        other => {
            return Err(inp(format!(
                "unknown annotation kind {other:?} (arrow|circle|ellipse|spotlight|line|zone|label)"
            )))
        }
    }
    if a.end_ms <= a.start_ms {
        return Err(inp(format!(
            "annotation {} end_ms {} <= start_ms {}",
            a.kind, a.end_ms, a.start_ms
        )));
    }
    for (name, v) in [("x", a.x), ("y", a.y), ("x2", a.x2), ("y2", a.y2)] {
        if !v.is_finite() || !(-0.2..=1.2).contains(&v) {
            return Err(inp(format!(
                "annotation {} {name}={v} outside normalised -0.2..1.2",
                a.kind
            )));
        }
    }
    if !a.color.is_empty() && frameio::parse_hex_color(&a.color).is_none() {
        return Err(inp(format!("annotation color {:?} is not RRGGBB", a.color)));
    }
    Ok(())
}

fn ann_color(a: &Annotation) -> [u8; 3] {
    if a.color.is_empty() {
        [255, 209, 102]
    } else {
        frameio::parse_hex_color(&a.color).unwrap_or([255, 209, 102])
    }
}

/// Draw one annotation at clip time `ms`. `draw_frac` 0..1 is
/// the draw-on progress. Coordinates normalised -> px.
fn draw_annotation(cv: &mut Canvas, a: &Annotation, ms: u64) {
    let (w, h) = (cv.w as f32, cv.h as f32);
    let draw_ms = if a.draw_ms == 0 { 600 } else { a.draw_ms };
    let draw_frac = ease_out(
        (ms.saturating_sub(a.start_ms)) as f64 / draw_ms as f64,
    ) as f32;
    // Fade out in the last 250 ms.
    let fade = if a.end_ms.saturating_sub(ms) < 250 {
        a.end_ms.saturating_sub(ms) as f32 / 250.0
    } else {
        1.0
    };
    let alpha = fade.clamp(0.0, 1.0);
    let (nx, ny) = track_at(&a.track, ms).unwrap_or((a.x, a.y));
    let (x, y) = (nx as f32 * w, ny as f32 * h);
    let (x2, y2) = (a.x2 as f32 * w, a.y2 as f32 * h);
    let color = ann_color(a);
    let thick = (h / 160.0).clamp(3.0, 8.0);
    match a.kind.as_str() {
        "arrow" => {
            let ex = x + (x2 - x) * draw_frac;
            let ey = y + (y2 - y) * draw_frac;
            if draw_frac > 0.15 {
                cv.arrow(x, y, ex, ey, thick, color, alpha);
            } else {
                cv.disc(x, y, thick, color, alpha);
            }
        }
        "line" => {
            let ex = x + (x2 - x) * draw_frac;
            let ey = y + (y2 - y) * draw_frac;
            cv.line(x, y, ex, ey, thick, color, alpha);
        }
        "circle" => {
            let r = if a.radius > 0.0 { a.radius as f32 * h } else { h * 0.12 };
            cv.ring(x, y, r * (0.6 + 0.4 * draw_frac), thick, color, alpha);
        }
        "ellipse" => {
            let rx = if a.rx > 0.0 { a.rx as f32 * w } else { w * 0.12 };
            let ry = if a.ry > 0.0 { a.ry as f32 * h } else { h * 0.08 };
            cv.ellipse_ring(x, y, rx, ry, thick, color, alpha);
            // Ground ellipse fill hint.
            cv.ellipse_ring(x, y, rx * 0.98, ry * 0.98, 1.5, color, alpha * 0.4);
        }
        "spotlight" => {
            let r = if a.radius > 0.0 { a.radius as f32 * h } else { h * 0.28 };
            cv.spotlight_dim(x, y, r * 1.25, r, 0.62 * alpha * draw_frac);
            cv.ring(x, y, r, thick * 0.7, color, alpha * 0.8);
        }
        "zone" => {
            let (zx, zy) = (x.min(x2), y.min(y2));
            let (zw, zh) = ((x2 - x).abs(), (y2 - y).abs());
            cv.rect(zx, zy, zx + zw * draw_frac, zy + zh, color, 0.18 * alpha);
            // Border.
            cv.line(zx, zy, zx + zw, zy, thick * 0.7, color, alpha);
            cv.line(zx, zy + zh, zx + zw, zy + zh, thick * 0.7, color, alpha);
            cv.line(zx, zy, zx, zy + zh, thick * 0.7, color, alpha);
            cv.line(zx + zw, zy, zx + zw, zy + zh, thick * 0.7, color, alpha);
        }
        "label" => {
            let size = (w / 34.0).clamp(16.0, 42.0);
            let text = if a.label.is_empty() { "•" } else { &a.label };
            let tw = cv.text_width(text, size);
            cv.rect(
                x - tw / 2.0 - 12.0,
                y - size * 0.75,
                x + tw / 2.0 + 12.0,
                y + size * 0.75,
                [10, 12, 18],
                0.72 * alpha,
            );
            cv.text(text, x, y, size, color);
        }
        _ => {}
    }
    if !a.label.is_empty() && a.kind != "label" && draw_frac > 0.6 {
        let size = (w / 44.0).clamp(14.0, 34.0);
        cv.text(&a.label, x, y - h * 0.055, size, color);
    }
}

fn parse_clock(s: &str) -> Option<u64> {
    let (m, sec) = s.trim().split_once(':')?;
    let m: u64 = m.parse().ok()?;
    let sec: u64 = sec.parse().ok()?;
    Some(m * 60 + sec)
}

fn fmt_clock(total_s: u64) -> String {
    format!("{}:{:02}", total_s / 60, total_s % 60)
}

/// Scorebug state at clip time: base + latest event <= ms,
/// running clock advances from its base/event time.
pub fn scorebug_at(sb: &Scorebug, ms: u64) -> (u32, u32, String, String) {
    let mut home = sb.home_score;
    let mut away = sb.away_score;
    let mut clock = sb.clock.clone();
    let mut period = sb.period.clone();
    let mut clock_base_ms = sb.start_ms;
    let mut events: Vec<&ScoreEvent> = sb.events.iter().collect();
    events.sort_by_key(|e| e.at_ms);
    for e in events {
        if e.at_ms <= ms {
            home = e.home_score;
            away = e.away_score;
            if !e.clock.is_empty() {
                clock = e.clock.clone();
                clock_base_ms = e.at_ms;
            }
            if !e.period.is_empty() {
                period = e.period.clone();
            }
        }
    }
    if sb.running_clock {
        if let Some(base) = parse_clock(&clock) {
            clock = fmt_clock(base + ms.saturating_sub(clock_base_ms) / 1000);
        }
    }
    (home, away, clock, period)
}

fn draw_scorebug(cv: &mut Canvas, sb: &Scorebug, ms: u64) {
    if ms < sb.start_ms || (sb.end_ms > 0 && ms > sb.end_ms) {
        return;
    }
    let (w, h) = (cv.w as f32, cv.h as f32);
    let (home_s, away_s, clock, period) = scorebug_at(sb, ms);
    let template = if sb.template.is_empty() {
        "classic"
    } else {
        &sb.template
    };
    let home_col = frameio::parse_hex_color(if sb.home_color.is_empty() {
        "1D6FDC"
    } else {
        &sb.home_color
    })
    .unwrap_or([29, 111, 220]);
    let away_col = frameio::parse_hex_color(if sb.away_color.is_empty() {
        "D64545"
    } else {
        &sb.away_color
    })
    .unwrap_or([214, 69, 69]);
    let scale = match template {
        "minimal" => 0.78,
        "broadcast" => 1.18,
        _ => 1.0,
    };
    let bh = h * 0.085 * scale;
    let bw = w * 0.40 * scale;
    let margin = w * 0.025;
    let (x0, y0) = match sb.position.as_str() {
        "top-right" => (w - margin - bw, h * 0.04),
        "bottom-left" => (margin, h * 0.96 - bh),
        "bottom-right" => (w - margin - bw, h * 0.96 - bh),
        _ => (margin, h * 0.04),
    };
    // Slide-in over 500 ms.
    let slide = smoothstep((ms.saturating_sub(sb.start_ms)) as f64 / 500.0) as f32;
    let x0 = x0 - (1.0 - slide) * bw * 0.4;
    let alpha = slide;
    let dark = [12, 14, 20];
    let light = [245, 246, 250];
    if template == "minimal" {
        cv.rect(x0, y0, x0 + bw, y0 + bh, dark, 0.55 * alpha);
    } else {
        cv.rect(x0, y0, x0 + bw, y0 + bh, dark, 0.88 * alpha);
        cv.rect(x0, y0 + bh - 4.0, x0 + bw, y0 + bh, home_col, alpha);
    }
    // Team colour chips + names + scores.
    let chip = bw * 0.035;
    let name_size = (bh * 0.42).clamp(13.0, 40.0);
    let score_size = (bh * 0.58).clamp(16.0, 52.0);
    let cy = y0 + bh / 2.0;
    cv.rect(x0 + 8.0, y0 + bh * 0.18, x0 + 8.0 + chip, y0 + bh * 0.82, home_col, alpha);
    cv.text(&sb.home, x0 + bw * 0.17, cy, name_size, light);
    cv.text(&home_s.to_string(), x0 + bw * 0.33, cy, score_size, light);
    cv.text("-", x0 + bw * 0.40, cy, name_size, [170, 175, 190]);
    cv.text(&away_s.to_string(), x0 + bw * 0.47, cy, score_size, light);
    cv.text(&sb.away, x0 + bw * 0.63, cy, name_size, light);
    cv.rect(
        x0 + bw * 0.74,
        y0 + bh * 0.18,
        x0 + bw * 0.74 + chip,
        y0 + bh * 0.82,
        away_col,
        alpha,
    );
    if !clock.is_empty() || !period.is_empty() {
        let txt = match (period.is_empty(), clock.is_empty()) {
            (false, false) => format!("{period}  {clock}"),
            (false, true) => period.clone(),
            _ => clock.clone(),
        };
        if template == "broadcast" {
            cv.rect(x0 + bw * 0.80, y0, x0 + bw, y0 + bh, [245, 166, 35], alpha);
            cv.text(&txt, x0 + bw * 0.90, cy, name_size, [16, 18, 24]);
        } else {
            cv.text(&txt, x0 + bw * 0.90, cy, name_size, [245, 166, 35]);
        }
    }
}

pub fn run_sports(req: &SportsRequest) -> Result<SportsResult> {
    match req.action.as_str() {
        "telestrate" | "freeze" | "scorebug" | "full" => {}
        other => {
            return Err(inp(format!(
                "unknown sports action {other:?} (telestrate|freeze|scorebug|full)"
            )))
        }
    }
    let source = req
        .source
        .clone()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| inp("sports needs source clip"))?;
    if req.output.trim().is_empty() {
        return Err(inp("sports needs output"));
    }
    let source_path = PathBuf::from(&source);
    let output = PathBuf::from(&req.output);
    check_input_output(&source_path, &output)?;
    let annotations = if req.action == "scorebug" {
        Vec::new()
    } else {
        req.annotations.clone()
    };
    let freezes = if req.action == "telestrate" || req.action == "scorebug" {
        Vec::new()
    } else {
        req.freezes.clone()
    };
    let scorebug = if req.action == "telestrate" || req.action == "freeze" {
        None
    } else {
        req.scorebug.clone()
    };
    if annotations.is_empty() && freezes.is_empty() && scorebug.is_none() {
        return Err(inp(
            "sports needs annotations[] / freezes[] / scorebug (caller data, never detected)",
        ));
    }
    if annotations.len() + freezes.len() > 500 {
        return Err(inp("too many annotations/freezes (cap 500)"));
    }
    for a in &annotations {
        validate_annotation(a)?;
    }
    for f in &freezes {
        if f.hold_ms == 0 || f.hold_ms > 30_000 {
            return Err(inp(format!(
                "freeze hold_ms {} outside 1..=30000",
                f.hold_ms
            )));
        }
        for a in &f.annotations {
            validate_annotation(a)?;
        }
    }
    if let Some(sb) = &scorebug {
        if sb.home.trim().is_empty() || sb.away.trim().is_empty() {
            return Err(inp("scorebug needs home and away team names"));
        }
        let template = if sb.template.is_empty() {
            "classic"
        } else {
            &sb.template
        };
        if !matches!(template, "classic" | "minimal" | "broadcast") {
            return Err(inp(format!(
                "unknown scorebug template {template:?} (classic|minimal|broadcast)"
            )));
        }
        if !sb.position.is_empty()
            && !matches!(
                sb.position.as_str(),
                "top-left" | "top-right" | "bottom-left" | "bottom-right"
            )
        {
            return Err(inp(format!("unknown scorebug position {:?}", sb.position)));
        }
    }

    let max_w = if req.max_width == 0 { 1280 } else { req.max_width };
    let max_h = if req.max_height == 0 { 720 } else { req.max_height };
    let clip = frameio::decode_clip(&source_path, max_w, max_h)?;
    let (w, h, fps) = (clip.width, clip.height, clip.fps);
    let src_frames = clip.frames.len();
    let frame_ms = 1000.0 / fps;
    let src_duration_ms = (src_frames as f64 * frame_ms).round() as u64;

    // Build output timeline: source frames, with freeze holds
    // inserted (frame repeated, annotations draw on).
    let mut freezes_sorted = freezes.clone();
    freezes_sorted.sort_by_key(|f| f.at_ms);
    let mut out_frames: Vec<Vec<u8>> = Vec::new();
    let mut freeze_added_ms = 0u64;
    let mut next_freeze = 0usize;
    let render_frame = |rgb: &[u8], clip_ms: u64, extra: &[Annotation], extra_ms: u64| -> Vec<u8> {
        let mut cv = Canvas::from_rgb(w, h, rgb);
        // Spotlight first (dims), then shapes, then scorebug.
        for a in annotations.iter().filter(|a| a.kind == "spotlight") {
            if clip_ms >= a.start_ms && clip_ms <= a.end_ms {
                draw_annotation(&mut cv, a, clip_ms);
            }
        }
        for a in annotations.iter().filter(|a| a.kind != "spotlight") {
            if clip_ms >= a.start_ms && clip_ms <= a.end_ms {
                draw_annotation(&mut cv, a, clip_ms);
            }
        }
        for a in extra {
            if extra_ms >= a.start_ms && extra_ms <= a.end_ms {
                draw_annotation(&mut cv, a, extra_ms);
            }
        }
        if let Some(sb) = &scorebug {
            draw_scorebug(&mut cv, sb, clip_ms);
        }
        cv.to_rgb()
    };
    for i in 0..src_frames {
        let clip_ms = (i as f64 * frame_ms).round() as u64;
        while next_freeze < freezes_sorted.len()
            && freezes_sorted[next_freeze].at_ms <= clip_ms
        {
            let f = &freezes_sorted[next_freeze];
            let hold_frames = ((f.hold_ms as f64 / frame_ms).round() as usize).max(1);
            for k in 0..hold_frames {
                let extra_ms = (k as f64 * frame_ms).round() as u64;
                out_frames.push(render_frame(&clip.frames[i], clip_ms, &f.annotations, extra_ms));
            }
            freeze_added_ms += f.hold_ms;
            next_freeze += 1;
        }
        out_frames.push(render_frame(&clip.frames[i], clip_ms, &[], 0));
    }
    // Freezes past the end hold the last frame.
    while next_freeze < freezes_sorted.len() {
        let f = &freezes_sorted[next_freeze];
        let hold_frames = ((f.hold_ms as f64 / frame_ms).round() as usize).max(1);
        for k in 0..hold_frames {
            let extra_ms = (k as f64 * frame_ms).round() as u64;
            out_frames.push(render_frame(
                &clip.frames[src_frames - 1],
                src_duration_ms,
                &f.annotations,
                extra_ms,
            ));
        }
        freeze_added_ms += f.hold_ms;
        next_freeze += 1;
    }
    if out_frames.len() > frameio::MAX_FRAMES {
        return Err(inp(format!(
            "output {} frames exceeds cap {} (trim clip/freezes)",
            out_frames.len(),
            frameio::MAX_FRAMES
        )));
    }
    if let Some(parent) = output.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .map_err(|e| inp(format!("create output dir {}: {e}", parent.display())))?;
    }
    if clip.has_audio && freeze_added_ms > 0 {
        // Freeze stretches video past the audio; encode silent
        // first, then mux source audio padded with silence to
        // the full output duration (encode_clip -shortest would
        // truncate the freeze holds away).
        let tmp = output.with_extension("freeze-tmp.mp4");
        frameio::encode_clip(&out_frames, w, h, fps, &tmp, None)?;
        let expected_s = (src_duration_ms + freeze_added_ms) as f64 / 1000.0;
        let args: Vec<String> = vec![
            "-y".into(), "-v".into(), "error".into(),
            "-i".into(), tmp.to_string_lossy().into_owned(),
            "-i".into(), source_path.to_string_lossy().into_owned(),
            "-map".into(), "0:v".into(),
            "-map".into(), "1:a?".into(),
            "-c:v".into(), "copy".into(),
            "-af".into(), "apad".into(),
            "-c:a".into(), "aac".into(), "-b:a".into(), "192k".into(),
            "-t".into(), format!("{expected_s:.3}"),
            output.to_string_lossy().into_owned(),
        ];
        let mux = crate::render_util::run_ffmpeg(&args, "sports freeze audio mux");
        let _ = std::fs::remove_file(&tmp);
        mux?;
    } else {
        frameio::encode_clip(
            &out_frames,
            w,
            h,
            fps,
            &output,
            if clip.has_audio {
                Some(source_path.as_path())
            } else {
                None
            },
        )?;
    }
    let info = crate::render_util::probe_media(&output)?;
    let expected_ms = src_duration_ms + freeze_added_ms;
    Ok(SportsResult {
        action: req.action.clone(),
        output: output.display().to_string(),
        width: info.width,
        height: info.height,
        source_duration_ms: src_duration_ms,
        duration_ms: info.duration_ms,
        frames: out_frames.len() as u32,
        annotations: annotations.len() as u32,
        freezes: freezes.len() as u32,
        freeze_added_ms,
        scorebug_template: scorebug
            .as_ref()
            .map(|sb| {
                if sb.template.is_empty() {
                    "classic".to_string()
                } else {
                    sb.template.clone()
                }
            })
            .unwrap_or_default(),
        verified: info.width == w
            && info.height == h
            && (info.duration_ms as i64 - expected_ms as i64).abs() <= 600,
        notes: vec![
            "caller annotations/track points interpolated, never detected".into(),
            format!("working size {w}x{h} (source {}x{})", clip.source_width, clip.source_height),
            if freeze_added_ms > 0 {
                "freeze holds stretch video; source audio silence-padded to output duration".into()
            } else {
                "no freeze segments".into()
            },
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn track_interpolation() {
        let track = vec![
            TrackPoint { at_ms: 0, x: 0.1, y: 0.2 },
            TrackPoint { at_ms: 1000, x: 0.5, y: 0.6 },
            TrackPoint { at_ms: 2000, x: 0.9, y: 0.6 },
        ];
        let (x, y) = track_at(&track, 500).unwrap();
        assert!((x - 0.3).abs() < 1e-9 && (y - 0.4).abs() < 1e-9);
        assert_eq!(track_at(&track, 5000), Some((0.9, 0.6)));
        assert_eq!(track_at(&[], 0), None);
    }

    #[test]
    fn scorebug_events_and_clock() {
        let sb = Scorebug {
            home: "Kabul".into(),
            away: "Herat".into(),
            home_score: 0,
            away_score: 0,
            clock: "10:00".into(),
            period: "1H".into(),
            running_clock: true,
            events: vec![ScoreEvent {
                at_ms: 60_000,
                home_score: 1,
                away_score: 0,
                clock: "25:30".into(),
                period: String::new(),
            }],
            ..Default::default()
        };
        assert_eq!(scorebug_at(&sb, 30_000), (0, 0, "10:30".into(), "1H".into()));
        assert_eq!(scorebug_at(&sb, 90_000), (1, 0, "26:00".into(), "1H".into()));
    }
}
