//! Multi-round-7 Round T: meme / short pack, native Rust.
//!
//! Caller clip or image with top/bottom impact text, reaction
//! layout (main + PiP face-cam corner), duet side-by-side,
//! stitch (first clip then second, labelled), and caption
//! burn styles (classic | subtitle | bold | karaoke from
//! caller word timings). Native Rust raster over decoded
//! frames at capped working size; source audio carried
//! (stitch: both audios concatenated via ffmpeg). Text is
//! caller-supplied, never invented.

use crate::driver_common::check_input_output;
use crate::frameio::{self, ClipFrames};
use crate::raster::{ease_out, Canvas};
use crate::render_util::{inp, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MemeWord {
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemeRequest {
    /// caption | reaction | duet | stitch | full
    pub action: String,
    #[serde(default)]
    pub source: Option<String>,
    /// Reaction/duet/stitch second clip or image.
    #[serde(default)]
    pub second_source: Option<String>,
    #[serde(default)]
    pub output: String,
    #[serde(default)]
    pub top_text: String,
    #[serde(default)]
    pub bottom_text: String,
    /// classic | subtitle | bold | karaoke
    #[serde(default)]
    pub caption_style: String,
    #[serde(default)]
    pub caption_text: String,
    #[serde(default)]
    pub words: Vec<MemeWord>,
    /// vertical | horizontal (duet split; default by aspect)
    #[serde(default)]
    pub layout: String,
    /// top-left | top-right | bottom-left | bottom-right
    #[serde(default)]
    pub pip_position: String,
    #[serde(default)]
    pub pip_fraction: f64,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    /// Still-image duration.
    #[serde(default)]
    pub duration_ms: u64,
    #[serde(default)]
    pub max_width: u32,
    #[serde(default)]
    pub max_height: u32,
}

impl Default for MemeRequest {
    fn default() -> Self {
        Self {
            action: "caption".into(),
            source: None,
            second_source: None,
            output: String::new(),
            top_text: String::new(),
            bottom_text: String::new(),
            caption_style: String::new(),
            caption_text: String::new(),
            words: Vec::new(),
            layout: String::new(),
            pip_position: String::new(),
            pip_fraction: 0.0,
            width: 0,
            height: 0,
            duration_ms: 0,
            max_width: 0,
            max_height: 0,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MemeResult {
    pub action: String,
    pub output: String,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u64,
    pub frames: u32,
    pub layout: String,
    pub caption_style: String,
    pub verified: bool,
    pub notes: Vec<String>,
}

struct Media {
    frames: Vec<Vec<u8>>, // RGBA
    w: u32,
    h: u32,
    fps: f64,
    has_audio: bool,
    is_image: bool,
    path: PathBuf,
}

fn load_media(path: &Path, max_w: u32, max_h: u32, still_ms: u64, fps: f64) -> Result<Media> {
    if !path.exists() {
        return Err(inp(format!("media {} not found", path.display())));
    }
    let probe = frameio::probe(path)?;
    let is_image = probe.duration_ms == 0
        || matches!(
            path.extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase().as_str(),
            "png" | "jpg" | "jpeg" | "webp" | "bmp" | "gif"
        ) && probe.duration_ms <= 100;
    if is_image {
        let (w, h) = frameio::working_size(probe.width.max(2), probe.height.max(2), max_w, max_h);
        let rgba = frameio::decode_rgba_image(path, w, h)?;
        let count = ((still_ms.max(500) as f64 / 1000.0) * fps).round().max(1.0) as usize;
        return Ok(Media {
            frames: vec![rgba; count],
            w,
            h,
            fps,
            has_audio: false,
            is_image: true,
            path: path.to_path_buf(),
        });
    }
    let clip: ClipFrames = frameio::decode_clip(path, max_w, max_h)?;
    let frames = clip
        .frames
        .iter()
        .map(|rgb| {
            let mut rgba = vec![0u8; (clip.width * clip.height * 4) as usize];
            for (i, p) in rgb.chunks_exact(3).enumerate() {
                rgba[i * 4..i * 4 + 3].copy_from_slice(p);
                rgba[i * 4 + 3] = 255;
            }
            rgba
        })
        .collect();
    Ok(Media {
        frames,
        w: clip.width,
        h: clip.height,
        fps: clip.fps,
        has_audio: clip.has_audio,
        is_image: false,
        path: path.to_path_buf(),
    })
}

impl Media {
    fn frame_at(&self, ms: u64) -> &[u8] {
        let idx = ((ms as f64 / 1000.0) * self.fps) as usize;
        &self.frames[idx.min(self.frames.len() - 1)]
    }
    fn duration_ms(&self) -> u64 {
        (self.frames.len() as f64 * 1000.0 / self.fps).round() as u64
    }
}

/// Wrap text to width; returns lines.
pub fn wrap_text(cv: &Canvas, text: &str, size: f32, max_w: f32) -> Vec<String> {
    let mut lines = Vec::new();
    for para in text.split('\n') {
        let mut cur = String::new();
        for word in para.split_whitespace() {
            let trial = if cur.is_empty() {
                word.to_string()
            } else {
                format!("{cur} {word}")
            };
            if cv.text_width(&trial, size) > max_w && !cur.is_empty() {
                lines.push(cur);
                cur = word.to_string();
            } else {
                cur = trial;
            }
        }
        if !cur.is_empty() {
            lines.push(cur);
        }
    }
    lines
}

fn draw_impact(cv: &mut Canvas, text: &str, top: bool) {
    if text.trim().is_empty() {
        return;
    }
    let (w, h) = (cv.w as f32, cv.h as f32);
    let mut size = (h * 0.085).clamp(22.0, 96.0);
    let mut lines = wrap_text(cv, &text.to_uppercase(), size, w * 0.92);
    while lines.len() > 3 && size > 16.0 {
        size *= 0.85;
        lines = wrap_text(cv, &text.to_uppercase(), size, w * 0.92);
    }
    let lh = size * 1.18;
    let start_y = if top {
        size * 0.75
    } else {
        h - size * 0.75 - lh * (lines.len() - 1) as f32
    };
    for (i, line) in lines.iter().enumerate() {
        cv.outlined_text(line, w / 2.0, start_y + i as f32 * lh, size, [255, 255, 255], [0, 0, 0]);
    }
}

fn draw_caption(cv: &mut Canvas, req: &MemeRequest, style: &str, ms: u64) {
    let (w, h) = (cv.w as f32, cv.h as f32);
    match style {
        "subtitle" | "bold" => {
            let text = if !req.caption_text.trim().is_empty() {
                &req.caption_text
            } else {
                &req.bottom_text
            };
            if text.trim().is_empty() {
                return;
            }
            let size = if style == "bold" {
                (h * 0.062).clamp(20.0, 72.0)
            } else {
                (h * 0.045).clamp(16.0, 48.0)
            };
            let lines = wrap_text(cv, text, size, w * 0.88);
            let lh = size * 1.25;
            let box_h = lh * lines.len() as f32 + size * 0.7;
            let y1 = h * 0.96;
            let y0 = y1 - box_h;
            if style == "subtitle" {
                cv.rounded_rect(w * 0.05, y0, w * 0.95, y1, size * 0.35, [0, 0, 0], 0.72);
            }
            for (i, line) in lines.iter().enumerate() {
                let y = y0 + size * 0.85 + i as f32 * lh;
                if style == "bold" {
                    cv.outlined_text(line, w / 2.0, y, size, [255, 220, 60], [0, 0, 0]);
                } else {
                    cv.text(line, w / 2.0, y, size, [255, 255, 255]);
                }
            }
        }
        "karaoke" => {
            if req.words.is_empty() {
                // Fall back to bold caption, labelled in notes.
                draw_caption(cv, req, "bold", ms);
                return;
            }
            // Current line: words within a 2.5 s window around ms.
            let size = (h * 0.058).clamp(20.0, 68.0);
            let visible: Vec<&MemeWord> = req
                .words
                .iter()
                .filter(|wd| wd.end_ms + 1200 >= ms && wd.start_ms <= ms + 1600)
                .collect();
            if visible.is_empty() {
                return;
            }
            let widths: Vec<f32> = visible
                .iter()
                .map(|wd| cv.text_width(&wd.text, size) + size * 0.35)
                .collect();
            let total: f32 = widths.iter().sum();
            let mut x = w / 2.0 - total / 2.0;
            let y = h * 0.88;
            cv.rounded_rect(
                x - 18.0,
                y - size * 0.85,
                x + total + 18.0,
                y + size * 0.85,
                size * 0.4,
                [0, 0, 0],
                0.65,
            );
            for (wd, wd_w) in visible.iter().zip(&widths) {
                let active = ms >= wd.start_ms && ms <= wd.end_ms;
                let color = if active { [255, 210, 40] } else { [255, 255, 255] };
                cv.outlined_text(&wd.text, x + wd_w / 2.0, y, size, color, [0, 0, 0]);
                x += wd_w;
            }
        }
        _ => {} // classic handled by impact top/bottom
    }
}

pub fn run_meme(req: &MemeRequest) -> Result<MemeResult> {
    match req.action.as_str() {
        "caption" | "reaction" | "duet" | "stitch" | "full" => {}
        other => {
            return Err(inp(format!(
                "unknown meme action {other:?} (caption|reaction|duet|stitch|full)"
            )))
        }
    }
    if req.output.trim().is_empty() {
        return Err(inp("meme needs output"));
    }
    let style = if req.caption_style.is_empty() {
        "classic"
    } else {
        &req.caption_style
    };
    if !matches!(style, "classic" | "subtitle" | "bold" | "karaoke") {
        return Err(inp(format!(
            "unknown caption_style {style:?} (classic|subtitle|bold|karaoke)"
        )));
    }
    let source = req
        .source
        .clone()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| inp("meme needs source clip/image"))?;
    let output = PathBuf::from(&req.output);
    check_input_output(Path::new(&source), &output)?;
    let needs_second = matches!(req.action.as_str(), "reaction" | "duet" | "stitch" | "full");
    let second_path = req.second_source.clone().filter(|s| !s.trim().is_empty());
    if needs_second && second_path.is_none() {
        return Err(inp(format!(
            "meme {} needs second_source (reaction/duet/stitch partner)",
            req.action
        )));
    }
    if let Some(p) = &second_path {
        check_input_output(Path::new(p), &output)?;
    }
    let max_w = if req.max_width == 0 { 1080 } else { req.max_width };
    let max_h = if req.max_height == 0 { 1920 } else { req.max_height };
    let still_ms = if req.duration_ms == 0 { 4000 } else { req.duration_ms };
    let main = load_media(Path::new(&source), max_w, max_h, still_ms, 30.0)?;
    let second = match &second_path {
        Some(p) => Some(load_media(Path::new(p), max_w, max_h, still_ms, main.fps)?),
        None => None,
    };
    let fps = main.fps.clamp(1.0, 60.0);
    // Canvas: explicit, else main size (duet doubles one axis).
    let layout = if !req.layout.is_empty() {
        req.layout.clone()
    } else if main.h >= main.w {
        "vertical".into()
    } else {
        "horizontal".into()
    };
    if !matches!(layout.as_str(), "vertical" | "horizontal") {
        return Err(inp(format!("unknown layout {layout:?} (vertical|horizontal)")));
    }
    let (mut cw, mut ch) = (main.w, main.h);
    if req.action == "duet" || req.action == "full" {
        if layout == "vertical" {
            cw = main.w * 2;
        } else {
            ch = main.h * 2;
        }
    }
    if req.width > 0 {
        cw = req.width & !1;
    }
    if req.height > 0 {
        ch = req.height & !1;
    }
    if cw > 3840 || ch > 3840 || cw < 64 || ch < 64 {
        return Err(inp(format!("canvas {cw}x{ch} outside 64..3840")));
    }
    let main_dur = main.duration_ms();
    let second_dur = second.as_ref().map(|s| s.duration_ms()).unwrap_or(0);
    let total_ms = if req.action == "stitch" {
        main_dur + second_dur
    } else {
        main_dur.max(if req.action == "caption" { 0 } else { second_dur.min(main_dur) })
    };
    let frames = ((total_ms as f64 / 1000.0) * fps).round().max(1.0) as u32;
    if frames as usize > frameio::MAX_FRAMES {
        return Err(inp(format!(
            "output {frames} frames exceeds cap {} (trim sources)",
            frameio::MAX_FRAMES
        )));
    }
    let pip_frac = if req.pip_fraction > 0.0 {
        req.pip_fraction.clamp(0.1, 0.6)
    } else {
        0.32
    };
    let pip_pos = if req.pip_position.is_empty() {
        "bottom-right"
    } else {
        &req.pip_position
    };
    if !matches!(pip_pos, "top-left" | "top-right" | "bottom-left" | "bottom-right") {
        return Err(inp(format!("unknown pip_position {pip_pos:?}")));
    }
    let mut out_frames: Vec<Vec<u8>> = Vec::with_capacity(frames as usize);
    for f in 0..frames {
        let ms = (f as f64 * 1000.0 / fps).round() as u64;
        let mut cv = Canvas::new(cw, ch, [12, 12, 16, 255]);
        let (w, h) = (cw as f32, ch as f32);
        match req.action.as_str() {
            "reaction" => {
                cv.blit_rgba(main.frame_at(ms), main.w, main.h, 0.0, 0.0, w, h, "cover", 1.0, 0.0, 0.0, 1.0);
                if let Some(sec) = &second {
                    let pw = w * pip_frac as f32;
                    let ph = pw * sec.h as f32 / sec.w as f32;
                    let m = w * 0.03;
                    let (px, py) = match pip_pos {
                        "top-left" => (m, m),
                        "top-right" => (w - pw - m, m),
                        "bottom-left" => (m, h - ph - m),
                        _ => (w - pw - m, h - ph - m),
                    };
                    // Pop-in scale over first 300 ms.
                    let pop = 0.7 + 0.3 * ease_out((ms as f64 / 300.0).min(1.0)) as f32;
                    let (pw2, ph2) = (pw * pop, ph * pop);
                    let (px2, py2) = (px + (pw - pw2) / 2.0, py + (ph - ph2) / 2.0);
                    cv.rounded_rect(px2 - 4.0, py2 - 4.0, px2 + pw2 + 4.0, py2 + ph2 + 4.0, 14.0, [255, 255, 255], 1.0);
                    cv.blit_rgba(sec.frame_at(ms), sec.w, sec.h, px2, py2, px2 + pw2, py2 + ph2, "cover", 1.0, 0.0, 0.0, 1.0);
                }
            }
            "duet" | "full" => {
                if let Some(sec) = &second {
                    if layout == "vertical" {
                        cv.blit_rgba(main.frame_at(ms), main.w, main.h, 0.0, 0.0, w / 2.0, h, "cover", 1.0, 0.0, 0.0, 1.0);
                        cv.blit_rgba(sec.frame_at(ms), sec.w, sec.h, w / 2.0, 0.0, w, h, "cover", 1.0, 0.0, 0.0, 1.0);
                        cv.rect(w / 2.0 - 2.0, 0.0, w / 2.0 + 2.0, h, [255, 255, 255], 0.9);
                    } else {
                        cv.blit_rgba(main.frame_at(ms), main.w, main.h, 0.0, 0.0, w, h / 2.0, "cover", 1.0, 0.0, 0.0, 1.0);
                        cv.blit_rgba(sec.frame_at(ms), sec.w, sec.h, 0.0, h / 2.0, w, h, "cover", 1.0, 0.0, 0.0, 1.0);
                        cv.rect(0.0, h / 2.0 - 2.0, w, h / 2.0 + 2.0, [255, 255, 255], 0.9);
                    }
                }
            }
            "stitch" => {
                if ms < main_dur {
                    cv.blit_rgba(main.frame_at(ms), main.w, main.h, 0.0, 0.0, w, h, "cover", 1.0, 0.0, 0.0, 1.0);
                    let size = (h * 0.04).clamp(16.0, 40.0);
                    cv.rounded_rect(w * 0.04, h * 0.04, w * 0.04 + size * 5.2, h * 0.04 + size * 1.7, size * 0.4, [220, 40, 60], 0.95);
                    cv.text("STITCH", w * 0.04 + size * 2.6, h * 0.04 + size * 0.88, size, [255, 255, 255]);
                    // Countdown bar to the stitch point.
                    let frac = ms as f64 / main_dur.max(1) as f64;
                    cv.rect(0.0, h - 8.0, w * frac as f32, h, [220, 40, 60], 1.0);
                } else if let Some(sec) = &second {
                    cv.blit_rgba(sec.frame_at(ms - main_dur), sec.w, sec.h, 0.0, 0.0, w, h, "cover", 1.0, 0.0, 0.0, 1.0);
                }
            }
            _ => {
                cv.blit_rgba(main.frame_at(ms), main.w, main.h, 0.0, 0.0, w, h, "cover", 1.0, 0.0, 0.0, 1.0);
            }
        }
        if style == "classic" {
            draw_impact(&mut cv, &req.top_text, true);
            draw_impact(&mut cv, &req.bottom_text, false);
        } else {
            if !req.top_text.trim().is_empty() {
                draw_impact(&mut cv, &req.top_text, true);
            }
            draw_caption(&mut cv, req, style, ms);
        }
        out_frames.push(cv.to_rgb());
    }
    if let Some(parent) = output.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .map_err(|e| inp(format!("create output dir {}: {e}", parent.display())))?;
    }
    // Audio: stitch concatenates both; others carry main.
    let stitch_audio = req.action == "stitch"
        && main.has_audio
        && second.as_ref().map(|s| s.has_audio).unwrap_or(false);
    if stitch_audio {
        let tmp = output.with_extension("meme-tmp.mp4");
        frameio::encode_clip(&out_frames, cw, ch, fps, &tmp, None)?;
        let sec = second.as_ref().unwrap();
        let args: Vec<String> = vec![
            "-y".into(), "-v".into(), "error".into(),
            "-i".into(), tmp.to_string_lossy().into_owned(),
            "-i".into(), main.path.to_string_lossy().into_owned(),
            "-i".into(), sec.path.to_string_lossy().into_owned(),
            "-filter_complex".into(),
            "[1:a][2:a]concat=n=2:v=0:a=1[a]".into(),
            "-map".into(), "0:v".into(), "-map".into(), "[a]".into(),
            "-c:v".into(), "copy".into(),
            "-c:a".into(), "aac".into(), "-b:a".into(), "192k".into(),
            "-shortest".into(),
            output.to_string_lossy().into_owned(),
        ];
        let mux = crate::render_util::run_ffmpeg(&args, "meme stitch audio concat");
        let _ = std::fs::remove_file(&tmp);
        mux?;
    } else {
        frameio::encode_clip(
            &out_frames,
            cw,
            ch,
            fps,
            &output,
            if main.has_audio { Some(main.path.as_path()) } else { None },
        )?;
    }
    let info = crate::render_util::probe_media(&output)?;
    Ok(MemeResult {
        action: req.action.clone(),
        output: output.display().to_string(),
        width: info.width,
        height: info.height,
        duration_ms: info.duration_ms,
        frames,
        layout: layout.clone(),
        caption_style: style.to_string(),
        verified: info.width == cw
            && info.height == ch
            && (info.duration_ms as i64 - total_ms as i64).abs() <= 700,
        notes: vec![
            "caller text/clips only, never invented".into(),
            format!(
                "main {}x{}{}",
                main.w,
                main.h,
                if main.is_image { " (still image)" } else { "" }
            ),
            if style == "karaoke" && req.words.is_empty() {
                "karaoke without caller words fell back to bold caption (labelled)".into()
            } else if stitch_audio {
                "stitch audio concatenated from both clips".into()
            } else {
                "source audio carried when present".into()
            },
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::driver_common::DriverError;

    #[test]
    fn wrap_and_refusals() {
        let cv = Canvas::new(640, 360, [0, 0, 0, 255]);
        let lines = wrap_text(&cv, "one two three four five six seven eight", 40.0, 300.0);
        assert!(lines.len() >= 2);
        let req = MemeRequest {
            action: "duet".into(),
            source: Some("a.mp4".into()),
            output: "o.mp4".into(),
            ..Default::default()
        };
        assert!(run_meme(&req).is_err()); // no second_source
        let req = MemeRequest {
            action: "bogus".into(),
            output: "o.mp4".into(),
            ..Default::default()
        };
        match run_meme(&req) {
            Err(DriverError::Input(_)) => {}
            other => panic!("expected input refusal, got {other:?}"),
        }
    }
}
