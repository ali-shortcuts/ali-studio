//! Multi-round-17 Round AW: documentary film, native Rust.
//! Caller archival photos/scenes, caller narration (music
//! sidechain-ducked under it), a drawn route map from caller
//! coordinates (no tiles downloaded), a caller history timeline
//! and scrolling credits. Nothing is invented or transcribed;
//! no weights.

use crate::frameio::decode_rgba_image;
use crate::presentation::{draw_wrapped, pad_audio};
use crate::raster::{check_canvas, ease_in_out, encode_rgba, Canvas};
use crate::render_util::{inp, probe_media, run_ffmpeg, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DocScene {
    /// Caller archival photo/clip still; empty = drawn card.
    #[serde(default)]
    pub image: String,
    #[serde(default)]
    pub title: String,
    /// Caller caption / narration text for the scene.
    #[serde(default)]
    pub text: String,
    /// Caller year label (e.g. "1953").
    #[serde(default)]
    pub year: String,
    #[serde(default)]
    pub place: String,
    /// Apply sepia archival treatment (default true for photos).
    #[serde(default)]
    pub archival: Option<bool>,
    #[serde(default)]
    pub hold_ms: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DocPlace {
    pub name: String,
    pub lat: f64,
    pub lon: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DocEvent {
    pub year: String,
    pub label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DocumentaryRequest {
    /// narration | archive | map | timeline | credits | full
    pub action: String,
    #[serde(default)]
    pub output: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub subtitle: String,
    #[serde(default)]
    pub scenes: Vec<DocScene>,
    #[serde(default)]
    pub narration_path: Option<String>,
    #[serde(default)]
    pub music_path: Option<String>,
    /// Caller places for the drawn map (no tiles fetched).
    #[serde(default)]
    pub places: Vec<DocPlace>,
    /// Caller history events for the timeline.
    #[serde(default)]
    pub events: Vec<DocEvent>,
    /// Caller credit lines, scrolling.
    #[serde(default)]
    pub credits: Vec<String>,
    /// classic | cinema | paper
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

impl Default for DocumentaryRequest {
    fn default() -> Self {
        Self {
            action: "full".into(), output: String::new(), title: String::new(),
            subtitle: String::new(), scenes: Vec::new(), narration_path: None,
            music_path: None, places: Vec::new(), events: Vec::new(),
            credits: Vec::new(), style: String::new(), width: 0, height: 0,
            duration_ms: 0, fps: 0, fa_digits: false,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DocumentaryResult {
    pub action: String,
    pub output: String,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u64,
    pub frames: u32,
    pub scenes: u32,
    pub archival_photos: u32,
    pub placeholder_scenes: u32,
    pub map_places: u32,
    pub timeline_events: u32,
    pub credit_lines: u32,
    pub narration: bool,
    pub music_ducked: bool,
    pub style: String,
    pub verified: bool,
    pub notes: Vec<String>,
}

struct Style { bg: [u8; 4], panel: [u8; 3], ink: [u8; 3], accent: [u8; 3], muted: [u8; 3] }

fn style_colors(style: &str) -> Result<Style> {
    Ok(match style {
        "" | "classic" => Style { bg: [18, 16, 14, 255], panel: [28, 25, 22], ink: [240, 234, 220], accent: [214, 164, 84], muted: [170, 158, 138] },
        "cinema" => Style { bg: [8, 10, 16, 255], panel: [16, 20, 30], ink: [238, 242, 250], accent: [110, 180, 240], muted: [150, 165, 185] },
        "paper" => Style { bg: [244, 238, 224, 255], panel: [252, 248, 238], ink: [48, 40, 30], accent: [170, 90, 40], muted: [120, 104, 84] },
        other => return Err(inp(format!("unknown style {other:?} (classic|cinema|paper)"))),
    })
}

/// Project caller lat/lon into the map box (equirectangular,
/// padded). Pure and unit-tested.
pub fn project_places(places: &[DocPlace], x0: f32, y0: f32, x1: f32, y1: f32) -> Vec<(f32, f32)> {
    if places.is_empty() {
        return Vec::new();
    }
    let (mut la0, mut la1, mut lo0, mut lo1) = (f64::MAX, f64::MIN, f64::MAX, f64::MIN);
    for p in places {
        la0 = la0.min(p.lat); la1 = la1.max(p.lat);
        lo0 = lo0.min(p.lon); lo1 = lo1.max(p.lon);
    }
    let dlat = (la1 - la0).max(0.5);
    let dlon = (lo1 - lo0).max(0.5);
    let pad_x = (x1 - x0) * 0.10;
    let pad_y = (y1 - y0) * 0.12;
    places
        .iter()
        .map(|p| {
            let fx = ((p.lon - lo0) / dlon) as f32;
            let fy = ((p.lat - la0) / dlat) as f32;
            (
                x0 + pad_x + fx * (x1 - x0 - 2.0 * pad_x),
                y1 - pad_y - fy * (y1 - y0 - 2.0 * pad_y),
            )
        })
        .collect()
}

/// Sepia + grain + vignette over a canvas region (archival look).
fn archival_treat(cv: &mut Canvas, w: u32, h: u32, seed: u32) {
    let mut state = seed.wrapping_mul(2654435761).max(1);
    for y in 0..h as i32 {
        for x in 0..w as i32 {
            let i = ((y as u32 * w + x as u32) * 4) as usize;
            if i + 2 >= cv.px.len() { continue; }
            let (r, g, b) = (cv.px[i] as f32, cv.px[i + 1] as f32, cv.px[i + 2] as f32);
            let lum = 0.299 * r + 0.587 * g + 0.114 * b;
            state ^= state << 13; state ^= state >> 17; state ^= state << 5;
            let grain = ((state % 17) as f32) - 8.0;
            let dx = (x as f32 / w as f32 - 0.5) * 2.0;
            let dy = (y as f32 / h as f32 - 0.5) * 2.0;
            let vig = 1.0 - 0.35 * (dx * dx + dy * dy).min(1.0);
            cv.px[i] = ((lum * 1.07 + 18.0 + grain) * vig).clamp(0.0, 255.0) as u8;
            cv.px[i + 1] = ((lum * 0.92 + 8.0 + grain) * vig).clamp(0.0, 255.0) as u8;
            cv.px[i + 2] = ((lum * 0.68 + grain) * vig).clamp(0.0, 255.0) as u8;
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Seg { Title, Scene(usize), Map, Timeline, Credits }

fn build_audio(req: &DocumentaryRequest, duration_ms: u64) -> Result<(Option<PathBuf>, bool)> {
    let narration = req.narration_path.clone().filter(|s| !s.trim().is_empty());
    let music = req.music_path.clone().filter(|s| !s.trim().is_empty());
    for (label, p) in [("narration", &narration), ("music", &music)] {
        if let Some(p) = p {
            if !Path::new(p).exists() {
                return Err(inp(format!("{label} {p} not found")));
            }
        }
    }
    match (&narration, &music) {
        (None, None) => Ok((None, false)),
        (Some(n), None) => Ok((Some(pad_audio(Path::new(n), duration_ms, "doc")?), false)),
        (None, Some(m)) => Ok((Some(pad_audio(Path::new(m), duration_ms, "doc")?), false)),
        (Some(n), Some(m)) => {
            // Real sidechain ducking: narration keys the music
            // compressor, so music dips only while speaking.
            let tmp = std::env::temp_dir().join(format!("ali-studio-doc-{}", std::process::id()));
            std::fs::create_dir_all(&tmp).map_err(|e| inp(format!("temp dir: {e}")))?;
            let out = tmp.join("ducked.wav");
            let secs = duration_ms as f64 / 1000.0;
            let args: Vec<String> = vec![
                "-y".into(), "-v".into(), "error".into(),
                "-i".into(), n.clone(),
                "-stream_loop".into(), "-1".into(), "-i".into(), m.clone(),
                "-filter_complex".into(),
                "[0:a]aresample=44100,asplit=2[narr][key];\
                 [1:a]aresample=44100,volume=0.55[mus];\
                 [mus][key]sidechaincompress=threshold=0.03:ratio=8:attack=20:release=300[duck];\
                 [narr][duck]amix=inputs=2:normalize=0,apad,atrim=0:SECS[out]"
                    .replace("SECS", &format!("{secs:.3}")),
                "-map".into(), "[out]".into(),
                "-c:a".into(), "pcm_s16le".into(),
                out.to_string_lossy().into_owned(),
            ];
            run_ffmpeg(&args, "documentary duck mix")?;
            Ok((Some(out), true))
        }
    }
}

pub fn run_documentary(req: &DocumentaryRequest) -> Result<DocumentaryResult> {
    let action = req.action.as_str();
    if !matches!(action, "narration" | "archive" | "map" | "timeline" | "credits" | "full") {
        return Err(inp(format!(
            "unknown documentary action {action:?} (narration|archive|map|timeline|credits|full)"
        )));
    }
    if req.output.trim().is_empty() {
        return Err(inp("documentary needs output"));
    }
    if req.scenes.len() > 64 || req.places.len() > 64 || req.events.len() > 64 || req.credits.len() > 200 {
        return Err(inp("documentary caps: scenes/places/events 64, credits 200"));
    }
    for p in &req.places {
        if !(-90.0..=90.0).contains(&p.lat) || !(-180.0..=180.0).contains(&p.lon) {
            return Err(inp(format!("place {:?} lat/lon out of range", p.name)));
        }
    }
    let has_narration = req.narration_path.as_deref().map(|s| !s.trim().is_empty()).unwrap_or(false);
    let photo_scenes = req.scenes.iter().filter(|s| !s.image.trim().is_empty()).count();
    match action {
        "narration" if !has_narration => {
            return Err(inp("documentary narration needs narration_path (caller recording)"));
        }
        "archive" if photo_scenes == 0 => {
            return Err(inp("documentary archive needs scenes[] with caller archival images"));
        }
        "map" if req.places.len() < 2 => {
            return Err(inp("documentary map needs places[] with at least 2 caller coordinates"));
        }
        "timeline" if req.events.is_empty() => {
            return Err(inp("documentary timeline needs events[] (caller history)"));
        }
        "credits" if req.credits.is_empty() => {
            return Err(inp("documentary credits needs credits[] lines"));
        }
        _ => {}
    }
    if req.scenes.is_empty() && req.places.is_empty() && req.events.is_empty() && req.credits.is_empty() {
        return Err(inp("documentary needs scenes, places, events or credits (caller material)"));
    }
    let style_name = if req.style.is_empty() { "classic" } else { &req.style };
    let st = style_colors(style_name)?;

    // Segment plan.
    let mut segs: Vec<(Seg, u64)> = Vec::new();
    let want_title = !req.title.trim().is_empty() && matches!(action, "full" | "narration" | "archive");
    if want_title {
        segs.push((Seg::Title, 2200));
    }
    let want_scenes = matches!(action, "full" | "narration" | "archive");
    if want_scenes {
        for (i, s) in req.scenes.iter().enumerate() {
            segs.push((Seg::Scene(i), if s.hold_ms == 0 { 4000 } else { s.hold_ms.max(1000) }));
        }
    }
    if matches!(action, "full" | "map") && req.places.len() >= 2 {
        segs.push((Seg::Map, 4500));
    }
    if matches!(action, "full" | "timeline") && !req.events.is_empty() {
        segs.push((Seg::Timeline, (1500 + req.events.len() as u64 * 700).clamp(3000, 12000)));
    }
    if matches!(action, "full" | "credits") && !req.credits.is_empty() {
        segs.push((Seg::Credits, (2000 + req.credits.len() as u64 * 650).clamp(3000, 30000)));
    }
    if segs.is_empty() {
        return Err(inp("documentary: nothing to render for this action"));
    }
    // Scale to caller duration when given.
    let natural: u64 = segs.iter().map(|s| s.1).sum();
    if req.duration_ms > 0 && natural > 0 {
        let scale = req.duration_ms as f64 / natural as f64;
        for s in &mut segs {
            s.1 = ((s.1 as f64 * scale) as u64).max(600);
        }
    }
    let total_ms: u64 = segs.iter().map(|s| s.1).sum();
    let mut spans: Vec<(Seg, u64, u64)> = Vec::new();
    let mut t = 0u64;
    for (seg, hold) in &segs {
        spans.push((*seg, t, t + hold));
        t += hold;
    }
    let (w, h, duration_ms, fps) = check_canvas(
        if req.width == 0 { 1280 } else { req.width },
        if req.height == 0 { 720 } else { req.height },
        total_ms.max(500),
        if req.fps == 0 { 30 } else { req.fps },
    )?;
    let frames = (duration_ms * fps as u64 / 1000).max(1) as u32;

    let mut images: Vec<Option<Vec<u8>>> = Vec::new();
    let mut placeholders = 0u32;
    let mut archival_photos = 0u32;
    for (i, s) in req.scenes.iter().enumerate() {
        if s.image.trim().is_empty() {
            placeholders += 1;
            images.push(None);
        } else {
            let path = Path::new(s.image.trim());
            if !path.exists() {
                return Err(inp(format!("scene {} image {} not found", i + 1, s.image)));
            }
            archival_photos += 1;
            images.push(Some(decode_rgba_image(path, w, h)?));
        }
    }
    let (audio, ducked) = build_audio(req, duration_ms)?;
    let output = PathBuf::from(&req.output);
    let scenes = req.scenes.clone();
    let places = req.places.clone();
    let events = req.events.clone();
    let credits = req.credits.clone();
    let title = req.title.clone();
    let subtitle = req.subtitle.clone();
    let fa = req.fa_digits;
    let num = move |s: &str| -> String {
        if fa { crate::dataviz::fa_digits(s) } else { s.to_string() }
    };
    encode_rgba(&output, w, h, fps, frames, false, "", audio.as_deref(), |frame| {
        let ms = frame as u64 * 1000 / fps as u64;
        let mut cv = Canvas::new(w, h, st.bg);
        let (fw, fh) = (w as f32, h as f32);
        let (seg, s0, s1) = spans.iter().find(|&&(_, a, b)| ms >= a && ms < b)
            .copied().unwrap_or(*spans.last().unwrap());
        let local = ms - s0;
        let prog = local as f64 / (s1 - s0).max(1) as f64;
        // Letterbox bars (cinema framing).
        let bar = fh * 0.055;
        match seg {
            Seg::Title => {
                let a = ease_in_out((prog * 2.0).min(1.0)) as f32;
                cv.line(fw * 0.30, fh * 0.40, fw * 0.70, fh * 0.40, 3.0, st.accent, a);
                draw_wrapped(&mut cv, &title, fw / 2.0, fh * 0.50, (fh * 0.085).clamp(30.0, 96.0), fw * 0.84, st.ink);
                if !subtitle.trim().is_empty() {
                    cv.text(&subtitle, fw / 2.0, fh * 0.63, (fh * 0.042).clamp(18.0, 48.0), st.muted);
                }
                cv.line(fw * 0.30, fh * 0.70, fw * 0.70, fh * 0.70, 3.0, st.accent, a);
            }
            Seg::Scene(idx) => {
                let scene = &scenes[idx];
                let zoom = 1.0 + 0.07 * prog;
                if let Some(img) = &images[idx] {
                    cv.blit_rgba(img, w, h, 0.0, 0.0, fw, fh, "cover", zoom, 0.0, 0.0, 1.0);
                    if scene.archival.unwrap_or(true) {
                        archival_treat(&mut cv, w, h, idx as u32 + 7);
                    }
                } else {
                    cv.disc(fw * 0.80, fh * 0.22, fh * 0.09, st.accent, 0.55);
                    cv.ellipse_ring(fw * 0.30, fh * 1.02, fw * 0.55, fh * 0.34, fh * 0.30, st.panel, 1.0);
                    cv.ellipse_ring(fw * 0.82, fh * 1.05, fw * 0.48, fh * 0.30, fh * 0.26, st.panel, 1.0);
                    if !scene.title.trim().is_empty() {
                        draw_wrapped(&mut cv, &scene.title, fw / 2.0, fh * 0.42, (fh * 0.07).clamp(26.0, 80.0), fw * 0.8, st.ink);
                    }
                }
                // Lower-third caption.
                let cap_h = fh * 0.20;
                cv.rect(0.0, fh - bar - cap_h, fw, fh - bar, [0, 0, 0], 0.55);
                cv.rect(fw * 0.05, fh - bar - cap_h, fw * 0.055, fh - bar, st.accent, 1.0);
                let ts = (fh * 0.05).clamp(20.0, 56.0);
                if !scene.title.trim().is_empty() && images[idx].is_some() {
                    let tw = cv.text_width(&scene.title, ts);
                    cv.text(&scene.title, fw * 0.075 + tw / 2.0, fh - bar - cap_h + ts * 0.85, ts, [255, 255, 255]);
                }
                if !scene.text.trim().is_empty() {
                    draw_wrapped(&mut cv, &scene.text, fw * 0.52, fh - bar - cap_h * 0.38, ts * 0.72, fw * 0.86, [235, 230, 218]);
                }
                let meta = [scene.year.trim(), scene.place.trim()]
                    .iter().filter(|s| !s.is_empty()).cloned().collect::<Vec<_>>().join(" · ");
                if !meta.is_empty() {
                    let meta = num(&meta);
                    let mw = cv.text_width(&meta, ts * 0.7);
                    cv.rounded_rect(fw * 0.94 - mw - 24.0, bar + fh * 0.03, fw * 0.94, bar + fh * 0.03 + ts * 1.1, 10.0, [0, 0, 0], 0.5);
                    cv.text(&meta, fw * 0.94 - mw / 2.0 - 12.0, bar + fh * 0.03 + ts * 0.55, ts * 0.7, st.accent);
                }
            }
            Seg::Map => {
                let (x0, y0, x1, y1) = (fw * 0.07, fh * 0.16, fw * 0.93, fh * 0.82);
                cv.rounded_rect(x0, y0, x1, y1, 18.0, st.panel, 1.0);
                // Graticule.
                for i in 1..6 {
                    let gx = x0 + (x1 - x0) * i as f32 / 6.0;
                    let gy = y0 + (y1 - y0) * i as f32 / 6.0;
                    cv.line(gx, y0 + 8.0, gx, y1 - 8.0, 1.0, st.muted, 0.25);
                    cv.line(x0 + 8.0, gy, x1 - 8.0, gy, 1.0, st.muted, 0.25);
                }
                let pts = project_places(&places, x0, y0, x1, y1);
                let reveal = ease_in_out(prog) * (pts.len() - 1) as f64;
                for i in 0..pts.len() - 1 {
                    let seg_prog = (reveal - i as f64).clamp(0.0, 1.0) as f32;
                    if seg_prog <= 0.0 { break; }
                    let (ax, ay) = pts[i];
                    let (bx, by) = pts[i + 1];
                    cv.line(ax, ay, ax + (bx - ax) * seg_prog, ay + (by - ay) * seg_prog, 4.0, st.accent, 0.95);
                }
                let fs = (fh * 0.038).clamp(15.0, 42.0);
                for (i, (px, py)) in pts.iter().enumerate() {
                    let reached = reveal >= i as f64 - 0.001;
                    cv.disc(*px, *py, if reached { 9.0 } else { 5.0 }, st.accent, if reached { 1.0 } else { 0.4 });
                    cv.ring(*px, *py, if reached { 15.0 } else { 9.0 }, 2.5, st.accent, if reached { 0.8 } else { 0.3 });
                    if !places[i].name.trim().is_empty() {
                        cv.text(&places[i].name, *px, py - fh * 0.045, fs, st.ink);
                    }
                }
                cv.text(if title.trim().is_empty() { "Map" } else { &title }, fw / 2.0, fh * 0.09, (fh * 0.05).clamp(20.0, 56.0), st.ink);
                cv.text("drawn from caller coordinates — no map tiles", fw / 2.0, fh * 0.90, fs * 0.8, st.muted);
            }
            Seg::Timeline => {
                cv.text("Timeline", fw / 2.0, fh * 0.14, (fh * 0.055).clamp(22.0, 62.0), st.ink);
                let (x0, x1, y) = (fw * 0.08, fw * 0.92, fh * 0.52);
                cv.line(x0, y, x1, y, 4.0, st.muted, 0.7);
                let n = events.len().max(1);
                let fs = (fh * 0.036).clamp(14.0, 40.0);
                for (i, ev) in events.iter().enumerate() {
                    let fx = if n == 1 { 0.5 } else { i as f32 / (n - 1) as f32 };
                    let x = x0 + fx * (x1 - x0);
                    let shown = prog * n as f64 >= i as f64 + 0.5;
                    let a = if shown { 1.0 } else { 0.3 };
                    cv.disc(x, y, if shown { 10.0 } else { 6.0 }, st.accent, a);
                    let above = i % 2 == 0;
                    let ly = if above { y - fh * 0.16 } else { y + fh * 0.16 };
                    cv.line(x, y, x, ly, 2.0, st.accent, a * 0.8);
                    cv.text(&num(&ev.year), x, ly - fs * 0.8, fs * 1.15, st.accent);
                    draw_wrapped(&mut cv, &ev.label, x, ly + fs * 0.9, fs * 0.85, fw * 0.20, st.ink);
                }
            }
            Seg::Credits => {
                let fs = (fh * 0.045).clamp(18.0, 52.0);
                let lh = fs * 1.9;
                let total_h = lh * credits.len() as f32;
                let scroll = (fh + total_h) * prog as f32;
                for (i, line) in credits.iter().enumerate() {
                    let y = fh + lh * i as f32 - scroll + lh / 2.0;
                    if y < -lh || y > fh + lh { continue; }
                    let is_head = line.starts_with('#');
                    let text = line.trim_start_matches('#').trim();
                    cv.text(text, fw / 2.0, y, if is_head { fs * 1.25 } else { fs },
                        if is_head { st.accent } else { st.ink });
                }
            }
        }
        cv.rect(0.0, 0.0, fw, bar, [0, 0, 0], 1.0);
        cv.rect(0.0, fh - bar, fw, fh, [0, 0, 0], 1.0);
        cv.px
    })?;

    let info = probe_media(&output)?;
    let mut notes = vec![
        "caller scenes/narration/places/events/credits only, never invented".into(),
        "map drawn from caller coordinates, no tiles downloaded".into(),
    ];
    if ducked {
        notes.push("music sidechain-ducked under narration".into());
    }
    if placeholders > 0 {
        notes.push(format!("{placeholders} scene(s) had no photo — drawn card"));
    }
    Ok(DocumentaryResult {
        action: action.into(),
        output: output.display().to_string(),
        width: info.width,
        height: info.height,
        duration_ms: info.duration_ms,
        frames,
        scenes: req.scenes.len() as u32,
        archival_photos,
        placeholder_scenes: placeholders,
        map_places: req.places.len() as u32,
        timeline_events: req.events.len() as u32,
        credit_lines: req.credits.len() as u32,
        narration: has_narration,
        music_ducked: ducked,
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
    fn projection_and_refusals() {
        let places = vec![
            DocPlace { name: "Kabul".into(), lat: 34.53, lon: 69.17 },
            DocPlace { name: "Herat".into(), lat: 34.35, lon: 62.20 },
        ];
        let pts = project_places(&places, 0.0, 0.0, 1000.0, 600.0);
        assert_eq!(pts.len(), 2);
        assert!(pts[1].0 < pts[0].0, "Herat west of Kabul");
        assert!(project_places(&[], 0.0, 0.0, 10.0, 10.0).is_empty());
        for (action, req) in [
            ("narration", DocumentaryRequest { action: "narration".into(), output: "o.mp4".into(), scenes: vec![DocScene::default()], ..Default::default() }),
            ("map", DocumentaryRequest { action: "map".into(), output: "o.mp4".into(), places: places[..1].to_vec(), ..Default::default() }),
            ("timeline", DocumentaryRequest { action: "timeline".into(), output: "o.mp4".into(), scenes: vec![DocScene::default()], ..Default::default() }),
            ("credits", DocumentaryRequest { action: "credits".into(), output: "o.mp4".into(), scenes: vec![DocScene::default()], ..Default::default() }),
            ("archive", DocumentaryRequest { action: "archive".into(), output: "o.mp4".into(), scenes: vec![DocScene::default()], ..Default::default() }),
        ] {
            assert!(run_documentary(&req).is_err(), "{action} must refuse");
        }
        let bad = DocumentaryRequest {
            action: "map".into(), output: "o.mp4".into(),
            places: vec![DocPlace { name: "X".into(), lat: 200.0, lon: 0.0 }, places[0].clone()],
            ..Default::default()
        };
        assert!(run_documentary(&bad).is_err());
    }
}
