//! Multi-round-8 Round V: event / wedding pack, native Rust.
//! Elegant intro titles, Ken Burns photo film, speech-over-music
//! sidechain ducking (reuses color_audio::duck_music), highlight
//! reel (reuses smart_local deterministic scoring), credits roll.
//! All names/photos/music caller-supplied — nothing invented,
//! no weights. `full` composes intro + photo film + credits in
//! one raster timeline; when speech+music are given the ducked
//! mix is padded/trimmed to the exact film length before muxing.

use crate::driver_common::check_input_output;
use crate::frameio;
use crate::raster::{check_canvas, ease_in_out, ease_out, encode_rgba, Canvas};
use crate::render_util::{inp, run_ffmpeg, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EventPhoto {
    pub path: String,
    #[serde(default)]
    pub caption: String,
    #[serde(default)]
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CreditLine {
    #[serde(default)]
    pub role: String,
    #[serde(default)]
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventRequest {
    /// intro | photo-film | duck | highlight | credits | full
    pub action: String,
    #[serde(default)]
    pub output: String,
    /// Caller clip for highlight (and duck video mux base).
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub photos: Vec<EventPhoto>,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub subtitle: String,
    #[serde(default)]
    pub date: String,
    #[serde(default)]
    pub venue: String,
    #[serde(default)]
    pub credits: Vec<CreditLine>,
    #[serde(default)]
    pub thanks: String,
    /// Speech/voice track for ducking.
    #[serde(default)]
    pub speech_path: Option<String>,
    #[serde(default)]
    pub music_path: Option<String>,
    /// Highlight target length (default 15000).
    #[serde(default)]
    pub target_ms: u64,
    /// wedding | birthday | corporate | minimal
    #[serde(default)]
    pub style: String,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    #[serde(default)]
    pub fps: u32,
    #[serde(default)]
    pub photo_ms: u64,
    #[serde(default)]
    pub fa_digits: bool,
}

impl Default for EventRequest {
    fn default() -> Self {
        Self {
            action: "full".into(),
            output: String::new(),
            source: None,
            photos: Vec::new(),
            title: String::new(),
            subtitle: String::new(),
            date: String::new(),
            venue: String::new(),
            credits: Vec::new(),
            thanks: String::new(),
            speech_path: None,
            music_path: None,
            target_ms: 0,
            style: String::new(),
            width: 0,
            height: 0,
            fps: 0,
            photo_ms: 0,
            fa_digits: false,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EventResult {
    pub action: String,
    pub output: String,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u64,
    pub frames: u32,
    pub photos: u32,
    pub credits: u32,
    pub style: String,
    pub measured_lufs: Option<f64>,
    pub verified: bool,
    pub notes: Vec<String>,
}

struct Style {
    bg: [u8; 4],
    panel: [u8; 3],
    ink: [u8; 3],
    accent: [u8; 3],
}

fn style_colors(style: &str) -> Result<Style> {
    Ok(match style {
        "" | "wedding" => Style {
            bg: [24, 20, 26, 255],
            panel: [38, 32, 42],
            ink: [250, 246, 238],
            accent: [212, 175, 105],
        },
        "birthday" => Style {
            bg: [22, 18, 40, 255],
            panel: [38, 32, 66],
            ink: [255, 250, 240],
            accent: [255, 120, 170],
        },
        "corporate" => Style {
            bg: [14, 22, 34, 255],
            panel: [22, 34, 52],
            ink: [240, 246, 252],
            accent: [60, 160, 230],
        },
        "minimal" => Style {
            bg: [246, 244, 240, 255],
            panel: [255, 255, 255],
            ink: [34, 32, 30],
            accent: [150, 110, 70],
        },
        other => {
            return Err(inp(format!(
                "unknown style {other:?} (wedding|birthday|corporate|minimal)"
            )))
        }
    })
}

/// Credits roll duration: base + per-line, capped.
pub fn credits_ms(lines: usize) -> u64 {
    if lines == 0 {
        0
    } else {
        (2400 + lines as u64 * 650).min(30_000)
    }
}

struct LoadedPhoto {
    rgba: Vec<u8>,
    w: u32,
    h: u32,
    caption: String,
    duration_ms: u64,
}

fn load_photo(p: &EventPhoto, def_ms: u64) -> Result<LoadedPhoto> {
    let path = Path::new(&p.path);
    if !path.exists() {
        return Err(inp(format!("photo {} not found", path.display())));
    }
    let probe = frameio::probe(path)?;
    if probe.width == 0 || probe.height == 0 {
        return Err(inp(format!("photo {} has no image stream", path.display())));
    }
    let (w, h) = frameio::working_size(probe.width.max(2), probe.height.max(2), 1600, 1600);
    let (w, h) = (w.max(2), h.max(2));
    Ok(LoadedPhoto {
        rgba: frameio::decode_rgba_image(path, w, h)?,
        w,
        h,
        caption: p.caption.clone(),
        duration_ms: if p.duration_ms == 0 { def_ms } else { p.duration_ms },
    })
}

/// Duck speech+music (or loop music alone) and pad/trim to an
/// exact length so encode_rgba's -shortest cannot truncate.
fn prepare_audio(
    speech: Option<&Path>,
    music: Option<&Path>,
    total_ms: u64,
    tag: &str,
) -> Result<Option<PathBuf>> {
    if speech.is_none() && music.is_none() {
        return Ok(None);
    }
    let dir = std::env::temp_dir().join(format!("ali-studio-event-{}-{tag}", std::process::id()));
    std::fs::create_dir_all(&dir).map_err(|e| inp(format!("temp dir: {e}")))?;
    let raw = dir.join("mix.wav");
    match (speech, music) {
        (Some(sp), Some(mu)) => {
            crate::color_audio::duck_music(sp, mu, &raw, &Default::default())
                .map_err(|e| inp(format!("ducking: {e}")))?;
        }
        (Some(sp), None) => {
            run_ffmpeg(
                &[
                    "-y".into(), "-v".into(), "error".into(),
                    "-i".into(), sp.to_string_lossy().into_owned(),
                    "-vn".into(), "-c:a".into(), "pcm_s16le".into(),
                    raw.to_string_lossy().into_owned(),
                ],
                "speech copy",
            )?;
        }
        (None, Some(mu)) => {
            run_ffmpeg(
                &[
                    "-y".into(), "-v".into(), "error".into(),
                    "-stream_loop".into(), "-1".into(),
                    "-i".into(), mu.to_string_lossy().into_owned(),
                    "-vn".into(), "-c:a".into(), "pcm_s16le".into(),
                    raw.to_string_lossy().into_owned(),
                ],
                "music loop",
            )?;
        }
        (None, None) => unreachable!(),
    }
    let exact = dir.join("exact.wav");
    let secs = total_ms as f64 / 1000.0;
    run_ffmpeg(
        &[
            "-y".into(), "-v".into(), "error".into(),
            "-i".into(), raw.to_string_lossy().into_owned(),
            "-af".into(), format!("apad,atrim=0:{secs:.3},afade=t=out:st={:.3}:d=0.8", (secs - 0.8).max(0.0)),
            "-c:a".into(), "pcm_s16le".into(),
            exact.to_string_lossy().into_owned(),
        ],
        "audio pad/trim",
    )?;
    Ok(Some(exact))
}

fn draw_ornament(cv: &mut Canvas, cx: f32, y: f32, half: f32, accent: [u8; 3], a: f32) {
    cv.line(cx - half, y, cx - half * 0.18, y, 2.5, accent, a);
    cv.line(cx + half * 0.18, y, cx + half, y, 2.5, accent, a);
    // Diamond.
    let d = half * 0.09;
    cv.triangle([(cx, y - d), (cx + d, y), (cx, y + d)], accent, a);
    cv.triangle([(cx, y - d), (cx - d, y), (cx, y + d)], accent, a);
}

pub fn run_event(req: &EventRequest) -> Result<EventResult> {
    let action = req.action.as_str();
    if !matches!(action, "intro" | "photo-film" | "duck" | "highlight" | "credits" | "full") {
        return Err(inp(format!(
            "unknown event action {action:?} (intro|photo-film|duck|highlight|credits|full)"
        )));
    }
    if req.output.trim().is_empty() {
        return Err(inp("event needs output"));
    }
    let style_name = if req.style.is_empty() { "wedding" } else { &req.style };
    let st = style_colors(style_name)?;
    let output = PathBuf::from(&req.output);
    let speech = req.speech_path.clone().filter(|s| !s.trim().is_empty()).map(PathBuf::from);
    let music = req.music_path.clone().filter(|s| !s.trim().is_empty()).map(PathBuf::from);
    for p in [&speech, &music].into_iter().flatten() {
        if !p.exists() {
            return Err(inp(format!("audio {} not found", p.display())));
        }
        check_input_output(p, &output)?;
    }

    // --- duck: audio-only or muxed onto caller source video ---
    if action == "duck" {
        let (Some(sp), Some(mu)) = (&speech, &music) else {
            return Err(inp("event duck needs speech_path and music_path (caller tracks)"));
        };
        if let Some(src) = req.source.clone().filter(|s| !s.trim().is_empty()) {
            let src = PathBuf::from(src);
            if !src.exists() {
                return Err(inp(format!("source {} not found", src.display())));
            }
            check_input_output(&src, &output)?;
            let probe = crate::render_util::probe_media(&src)?;
            let mix = prepare_audio(Some(sp), Some(mu), probe.duration_ms, "duck")?
                .ok_or_else(|| inp("duck mix missing"))?;
            run_ffmpeg(
                &[
                    "-y".into(), "-v".into(), "error".into(),
                    "-i".into(), src.to_string_lossy().into_owned(),
                    "-i".into(), mix.to_string_lossy().into_owned(),
                    "-map".into(), "0:v".into(), "-map".into(), "1:a".into(),
                    "-c:v".into(), "copy".into(), "-c:a".into(), "aac".into(),
                    "-b:a".into(), "192k".into(), "-shortest".into(),
                    output.to_string_lossy().into_owned(),
                ],
                "duck mux",
            )?;
            let info = crate::render_util::probe_media(&output)?;
            return Ok(EventResult {
                action: action.into(),
                output: output.display().to_string(),
                width: info.width,
                height: info.height,
                duration_ms: info.duration_ms,
                style: style_name.into(),
                measured_lufs: crate::color_audio::measure_lufs(&output),
                verified: (info.duration_ms as i64 - probe.duration_ms as i64).abs() <= 700,
                notes: vec!["speech sidechain-ducks music under caller video".into()],
                ..Default::default()
            });
        }
        let r = crate::color_audio::duck_music(sp, mu, &output, &Default::default())
            .map_err(|e| inp(format!("ducking: {e}")))?;
        return Ok(EventResult {
            action: action.into(),
            output: r.output,
            duration_ms: r.duration_ms,
            style: style_name.into(),
            measured_lufs: r.measured_lufs,
            verified: r.verified,
            notes: r.applied,
            ..Default::default()
        });
    }

    // --- highlight: deterministic smart_local scoring ---
    if action == "highlight" {
        let Some(src) = req.source.clone().filter(|s| !s.trim().is_empty()) else {
            return Err(inp("event highlight needs source clip"));
        };
        let target = if req.target_ms == 0 { 15_000 } else { req.target_ms };
        let r = crate::smart_local::highlight_reel(&crate::smart_local::HighlightRequest {
            source: src,
            output: Some(req.output.clone()),
            segment_ms: 2000,
            target_ms: target,
            scene_threshold: 0.4,
            face_boxes: Vec::new(),
        })?;
        let info = crate::render_util::probe_media(&output)?;
        return Ok(EventResult {
            action: action.into(),
            output: req.output.clone(),
            width: info.width,
            height: info.height,
            duration_ms: r.measured_ms.unwrap_or(info.duration_ms),
            style: style_name.into(),
            verified: r.verified.unwrap_or(false),
            notes: vec![
                format!("deterministic highlight: {}", r.weights),
                format!("selected {}ms of {}ms", r.selected_ms, r.duration_ms),
            ],
            ..Default::default()
        });
    }

    // --- raster actions ---
    let want_intro = matches!(action, "intro" | "full");
    let want_photos = matches!(action, "photo-film" | "full");
    let want_credits = matches!(action, "credits" | "full");
    if want_intro && req.title.trim().is_empty() {
        return Err(inp("event intro/full needs title (caller names, never invented)"));
    }
    if want_photos && req.photos.is_empty() {
        return Err(inp("event photo-film/full needs photos[] (caller photos)"));
    }
    if want_credits && req.credits.is_empty() && req.thanks.trim().is_empty() {
        return Err(inp("event credits/full needs credits[] or thanks"));
    }
    if req.photos.len() > 64 {
        return Err(inp("event photos cap 64"));
    }
    if req.credits.len() > 64 {
        return Err(inp("event credits cap 64"));
    }
    let def_photo_ms = if req.photo_ms == 0 { 3000 } else { req.photo_ms };
    let mut photos = Vec::new();
    if want_photos || (want_intro && !req.photos.is_empty()) {
        for p in &req.photos {
            check_input_output(Path::new(&p.path), &output)?;
            photos.push(load_photo(p, def_photo_ms)?);
        }
    }
    let intro_ms = if want_intro { 3000 } else { 0 };
    let photos_ms: u64 = if want_photos {
        photos.iter().map(|p| p.duration_ms).sum()
    } else {
        0
    };
    let cred_ms = if want_credits {
        credits_ms(req.credits.len()).max(if req.thanks.trim().is_empty() { 0 } else { 3000 })
    } else {
        0
    };
    let total_ms = intro_ms + photos_ms + cred_ms;
    let (w, h, duration_ms, fps) = check_canvas(
        if req.width == 0 { 1280 } else { req.width },
        if req.height == 0 { 720 } else { req.height },
        total_ms,
        if req.fps == 0 { 30 } else { req.fps },
    )?;
    let frames = (duration_ms * fps as u64 / 1000).max(1) as u32;
    let audio = prepare_audio(speech.as_deref(), music.as_deref(), duration_ms, "film")?;
    let mut photo_starts = Vec::new();
    let mut acc = intro_ms;
    for p in &photos {
        photo_starts.push(acc);
        acc += p.duration_ms;
    }
    let credits_start = intro_ms + photos_ms;
    let n_photos = if want_photos { photos.len() } else { 0 };
    let title = req.title.clone();
    let subtitle = req.subtitle.clone();
    let date = if req.fa_digits {
        crate::dataviz::fa_digits(&req.date)
    } else {
        req.date.clone()
    };
    let venue = req.venue.clone();
    let credits = req.credits.clone();
    let thanks = req.thanks.clone();
    encode_rgba(
        &output, w, h, fps, frames, false, "",
        audio.as_deref(),
        |frame| {
            let ms = frame as u64 * 1000 / fps as u64;
            let mut cv = Canvas::new(w, h, st.bg);
            let (fw, fh) = (w as f32, h as f32);
            if ms < intro_ms {
                if let Some(p) = photos.first() {
                    let zoom = 1.04 + 0.06 * ease_in_out(ms as f64 / intro_ms as f64);
                    cv.blit_rgba(&p.rgba, p.w, p.h, 0.0, 0.0, fw, fh, "cover", zoom, 0.0, 0.0, 1.0);
                    cv.rect(0.0, 0.0, fw, fh, [0, 0, 0], 0.48);
                }
                // Double frame border.
                let m = fh * 0.045;
                for (off, a) in [(0.0f32, 0.9f32), (10.0, 0.45)] {
                    cv.line(m + off, m + off, fw - m - off, m + off, 2.0, st.accent, a);
                    cv.line(m + off, fh - m - off, fw - m - off, fh - m - off, 2.0, st.accent, a);
                    cv.line(m + off, m + off, m + off, fh - m - off, 2.0, st.accent, a);
                    cv.line(fw - m - off, m + off, fw - m - off, fh - m - off, 2.0, st.accent, a);
                }
                let p = ease_out((ms as f64 / 1400.0).min(1.0)) as f32;
                let size = (fh * 0.095).clamp(30.0, 96.0);
                if !subtitle.trim().is_empty() {
                    cv.text(&subtitle, fw / 2.0, fh * 0.30, size * 0.42, st.accent);
                }
                cv.text(&title, fw / 2.0, fh * (0.46 - 0.03 * (1.0 - p)), size, st.ink);
                draw_ornament(&mut cv, fw / 2.0, fh * 0.56, fw * 0.16 * p, st.accent, p);
                if !date.trim().is_empty() {
                    cv.text(&date, fw / 2.0, fh * 0.65, size * 0.5, st.ink);
                }
                if !venue.trim().is_empty() {
                    cv.text(&venue, fw / 2.0, fh * 0.73, size * 0.42, st.ink);
                }
            } else if ms < credits_start && n_photos > 0 {
                let mut idx = n_photos - 1;
                for i in 0..n_photos {
                    if ms < photo_starts[i] + photos[i].duration_ms {
                        idx = i;
                        break;
                    }
                }
                let local = ms - photo_starts[idx];
                let prog = local as f64 / photos[idx].duration_ms.max(1) as f64;
                let dir = if idx % 2 == 0 { 1.0 } else { -1.0 };
                let zoom = 1.02 + 0.16 * ease_in_out(prog);
                let pan = dir * (prog - 0.5) * 0.8;
                let p = &photos[idx];
                cv.blit_rgba(&p.rgba, p.w, p.h, 0.0, 0.0, fw, fh, "cover", zoom, pan, 0.0, 1.0);
                if idx > 0 && local < 500 {
                    let prev = &photos[idx - 1];
                    let a = 1.0 - local as f32 / 500.0;
                    cv.blit_rgba(&prev.rgba, prev.w, prev.h, 0.0, 0.0, fw, fh, "cover", 1.18, -dir * 0.4, 0.0, a);
                }
                if !p.caption.trim().is_empty() {
                    let size = (fh * 0.045).clamp(18.0, 46.0);
                    let tw = cv.text_width(&p.caption, size);
                    let bw = (tw + size * 2.0).min(fw * 0.92);
                    let slide = ease_out((prog * 4.0).min(1.0)) as f32;
                    let y0 = fh * 0.86 + (1.0 - slide) * size;
                    cv.rounded_rect(fw / 2.0 - bw / 2.0, y0, fw / 2.0 + bw / 2.0, y0 + size * 1.8, size * 0.4, st.panel, 0.82);
                    cv.text(&p.caption, fw / 2.0, y0 + size * 0.92, size, st.ink);
                }
                // Progress dots.
                let dot_y = fh * 0.955;
                let span = (n_photos as f32 - 1.0) * 22.0;
                for i in 0..n_photos {
                    let x = fw / 2.0 - span / 2.0 + i as f32 * 22.0;
                    if i == idx {
                        cv.disc(x, dot_y, 6.0, st.accent, 1.0);
                    } else {
                        cv.disc(x, dot_y, 4.0, [255, 255, 255], 0.45);
                    }
                }
            } else {
                // Credits roll upward.
                if let Some(p) = photos.last() {
                    cv.blit_rgba(&p.rgba, p.w, p.h, 0.0, 0.0, fw, fh, "cover", 1.08, 0.0, 0.0, 1.0);
                    cv.rect(0.0, 0.0, fw, fh, [0, 0, 0], 0.62);
                }
                let local = ms - credits_start;
                let prog = local as f64 / cred_ms.max(1) as f64;
                let size = (fh * 0.052).clamp(20.0, 54.0);
                let line_h = size * 2.1;
                let total_h = line_h * (credits.len() as f32 + 2.5);
                let start_y = fh * 1.05 - (fh + total_h) * prog as f32;
                let mut y = start_y;
                if !title.trim().is_empty() {
                    cv.text(&title, fw / 2.0, y, size * 1.15, st.accent);
                    y += line_h * 1.2;
                }
                for c in &credits {
                    if !c.role.trim().is_empty() {
                        cv.text(&c.role, fw / 2.0, y, size * 0.62, st.accent);
                        y += line_h * 0.55;
                    }
                    cv.text(&c.name, fw / 2.0, y, size, st.ink);
                    y += line_h;
                }
                if !thanks.trim().is_empty() {
                    y += line_h * 0.4;
                    draw_ornament(&mut cv, fw / 2.0, y - line_h * 0.5, fw * 0.12, st.accent, 0.9);
                    cv.text(&thanks, fw / 2.0, y, size * 0.9, st.ink);
                }
            }
            cv.px
        },
    )?;
    let info = crate::render_util::probe_media(&output)?;
    Ok(EventResult {
        action: action.into(),
        output: output.display().to_string(),
        width: info.width,
        height: info.height,
        duration_ms: info.duration_ms,
        frames,
        photos: n_photos as u32,
        credits: req.credits.len() as u32,
        style: style_name.into(),
        measured_lufs: if audio.is_some() {
            crate::color_audio::measure_lufs(&output)
        } else {
            None
        },
        verified: info.width == w
            && info.height == h
            && (info.duration_ms as i64 - duration_ms as i64).abs() <= 700,
        notes: vec![
            "caller names/photos/music only, never invented".into(),
            format!("timeline intro {intro_ms}ms + photos {photos_ms}ms + credits {cred_ms}ms"),
            if speech.is_some() && music.is_some() {
                "speech sidechain-ducks music, padded/trimmed to film length".into()
            } else {
                "no ducking (needs speech_path + music_path)".into()
            },
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credits_timing_and_refusals() {
        assert_eq!(credits_ms(0), 0);
        assert_eq!(credits_ms(4), 5000);
        assert!(style_colors("wedding").is_ok());
        assert!(style_colors("neon").is_err());
        let req = EventRequest { action: "full".into(), output: "o.mp4".into(), ..Default::default() };
        assert!(run_event(&req).is_err()); // no title
        let req = EventRequest {
            action: "duck".into(),
            output: "o.wav".into(),
            speech_path: Some("s.wav".into()),
            ..Default::default()
        };
        assert!(run_event(&req).is_err()); // no music
        let req = EventRequest { action: "highlight".into(), output: "o.mp4".into(), ..Default::default() };
        assert!(run_event(&req).is_err()); // no source
    }
}
