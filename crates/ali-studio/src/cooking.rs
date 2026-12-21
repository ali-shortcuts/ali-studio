//! Multi-round-9 Round Z: cooking pack, native Rust.
//! Caller recipe steps + ingredients (never invented): step
//! cards over a caller clip (or generated board), ingredient
//! list card, per-step timer overlay (countdown ring), and a
//! top-down crop guide (thirds + safe margins + centre cross)
//! for overhead shots. No weights.

use crate::driver_common::check_input_output;
use crate::frameio;
use crate::meme::wrap_text;
use crate::raster::{check_canvas, ease_out, encode_rgba, Canvas};
use crate::render_util::{inp, probe_media, run_ffmpeg, Result};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RecipeStep {
    pub title: String,
    #[serde(default)]
    pub description: String,
    /// Screen time for this step (0 = 4 s).
    #[serde(default)]
    pub duration_ms: u64,
    /// Cooking timer shown counting down (0 = none).
    #[serde(default)]
    pub timer_s: u64,
    /// Source clip start for this step (0 = sequential split).
    #[serde(default)]
    pub start_ms: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Ingredient {
    pub name: String,
    #[serde(default)]
    pub amount: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CookingRequest {
    /// full | steps | ingredients | timer | guide
    pub action: String,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub output: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub steps: Vec<RecipeStep>,
    #[serde(default)]
    pub ingredients: Vec<Ingredient>,
    /// warm | fresh | minimal
    #[serde(default)]
    pub style: String,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    #[serde(default)]
    pub fps: u32,
    #[serde(default)]
    pub audio_path: Option<String>,
    #[serde(default)]
    pub fa_digits: bool,
}

impl Default for CookingRequest {
    fn default() -> Self {
        Self {
            action: "full".into(), source: None, output: String::new(),
            title: String::new(), steps: Vec::new(), ingredients: Vec::new(),
            style: String::new(), width: 0, height: 0, fps: 0,
            audio_path: None, fa_digits: false,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CookingResult {
    pub action: String,
    pub output: String,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u64,
    pub frames: u32,
    pub steps: u32,
    pub ingredients: u32,
    pub timers: u32,
    pub style: String,
    pub verified: bool,
    pub notes: Vec<String>,
}

struct Style { bg: [u8; 4], panel: [u8; 3], ink: [u8; 3], accent: [u8; 3] }

fn style_colors(style: &str) -> Result<Style> {
    Ok(match style {
        "" | "warm" => Style { bg: [38, 24, 16, 255], panel: [58, 38, 24], ink: [255, 244, 230], accent: [255, 160, 60] },
        "fresh" => Style { bg: [18, 36, 26, 255], panel: [28, 54, 38], ink: [240, 255, 244], accent: [120, 220, 140] },
        "minimal" => Style { bg: [248, 246, 242, 255], panel: [255, 255, 255], ink: [36, 30, 24], accent: [210, 90, 40] },
        other => return Err(inp(format!("unknown style {other:?} (warm|fresh|minimal)"))),
    })
}

/// mm:ss for a timer, pure.
pub fn fmt_timer(total_s: u64) -> String {
    format!("{}:{:02}", total_s / 60, total_s % 60)
}

/// Step screen windows on the output timeline. Pure.
pub fn step_windows(steps: &[RecipeStep], intro_ms: u64) -> Vec<(u64, u64)> {
    let mut cursor = intro_ms;
    steps.iter().map(|s| {
        let dur = if s.duration_ms == 0 { 4000 } else { s.duration_ms.clamp(1000, 60_000) };
        let w = (cursor, cursor + dur);
        cursor += dur;
        w
    }).collect()
}

fn draw_wrapped(cv: &mut Canvas, text: &str, cx: f32, cy: f32, size: f32, max_w: f32, color: [u8; 3]) {
    let lines = wrap_text(cv, text, size, max_w);
    let lh = size * 1.25;
    let start = cy - lh * (lines.len().saturating_sub(1)) as f32 / 2.0;
    for (i, line) in lines.iter().enumerate() {
        cv.text(line, cx, start + i as f32 * lh, size, color);
    }
}

fn draw_left(cv: &mut Canvas, text: &str, x: f32, cy: f32, size: f32, color: [u8; 3]) {
    let tw = cv.text_width(text, size);
    cv.text(text, x + tw / 2.0, cy, size, color);
}

pub fn run_cooking(req: &CookingRequest) -> Result<CookingResult> {
    let action = req.action.as_str();
    if !matches!(action, "full" | "steps" | "ingredients" | "timer" | "guide") {
        return Err(inp(format!("unknown cooking action {action:?} (full|steps|ingredients|timer|guide)")));
    }
    if req.output.trim().is_empty() {
        return Err(inp("cooking needs output"));
    }
    let style_name = if req.style.is_empty() { "warm" } else { &req.style };
    let st = style_colors(style_name)?;
    if req.steps.len() > 32 || req.ingredients.len() > 64 {
        return Err(inp("cooking caps: steps 32, ingredients 64"));
    }
    for s in &req.steps {
        if s.title.trim().is_empty() {
            return Err(inp("recipe step title empty"));
        }
    }
    let want_steps = matches!(action, "full" | "steps" | "timer");
    let want_ingredients = matches!(action, "full" | "ingredients");
    if want_steps && req.steps.is_empty() {
        return Err(inp("cooking full/steps/timer needs steps[] (caller recipe, never invented)"));
    }
    if action == "ingredients" && req.ingredients.is_empty() {
        return Err(inp("cooking ingredients needs ingredients[]"));
    }
    if action == "timer" && req.steps.iter().all(|s| s.timer_s == 0) {
        return Err(inp("cooking timer needs a step with timer_s > 0"));
    }
    let output = PathBuf::from(&req.output);
    let (w, h, fps) = {
        let (w, h, _, fps) = check_canvas(
            if req.width == 0 { 1280 } else { req.width },
            if req.height == 0 { 720 } else { req.height },
            4000,
            if req.fps == 0 { 30 } else { req.fps },
        )?;
        (w, h, fps)
    };
    // Optional source clip.
    let mut clip: Option<frameio::ClipFrames> = None;
    let mut source_path: Option<PathBuf> = None;
    if let Some(src) = req.source.clone().filter(|s| !s.trim().is_empty()) {
        let sp = PathBuf::from(&src);
        check_input_output(&sp, &output)?;
        clip = Some(frameio::decode_clip(&sp, w, h)?);
        source_path = Some(sp);
    } else if action == "guide" {
        return Err(inp("cooking guide needs source clip (top-down shot to guide)"));
    }
    let src_fps = clip.as_ref().map(|c| c.fps).unwrap_or(fps as f64);
    let src_duration = clip.as_ref().map(|c| c.duration_ms).unwrap_or(0);

    let intro_ms = if req.title.trim().is_empty() || action == "guide" { 0 } else { 2000 };
    let ingredients_ms = if want_ingredients && !req.ingredients.is_empty() {
        1500 + (req.ingredients.len() as u64 * 450).min(6000)
    } else { 0 };
    let windows = step_windows(&req.steps, intro_ms + ingredients_ms);
    let steps_ms: u64 = windows.iter().map(|w| w.1 - w.0).sum();
    let guide_ms = if action == "guide" { src_duration.clamp(1000, 30_000) } else { 0 };
    let total_ms = intro_ms + ingredients_ms + if action == "guide" { guide_ms } else { steps_ms };
    if total_ms == 0 {
        return Err(inp("cooking produced empty timeline"));
    }
    let (_, _, duration_ms, _) = check_canvas(w, h, total_ms.max(500), fps)?;
    let frames = (duration_ms * fps as u64 / 1000).max(1) as u32;
    let audio = req.audio_path.clone().filter(|s| !s.trim().is_empty()).map(PathBuf::from);
    if let Some(a) = &audio {
        if !a.exists() {
            return Err(inp(format!("audio {} not found", a.display())));
        }
    }
    let audio_src = audio.as_deref().or_else(|| {
        if clip.as_ref().map(|c| c.has_audio).unwrap_or(false) {
            source_path.as_deref()
        } else { None }
    });
    // Pad audio to the full timeline: encode_rgba uses
    // -shortest, so a shorter source track would truncate
    // intro/ingredients/steps video (measured in tests).
    let tmp_dir = std::env::temp_dir().join(format!("ali-studio-cooking-{}", std::process::id()));
    let mut padded: Option<PathBuf> = None;
    if let Some(src) = audio_src {
        std::fs::create_dir_all(&tmp_dir).map_err(|e| inp(format!("temp dir: {e}")))?;
        let out_wav = tmp_dir.join("audio-padded.wav");
        run_ffmpeg(&[
            "-y".into(), "-v".into(), "error".into(),
            "-i".into(), src.to_string_lossy().into_owned(),
            "-vn".into(),
            "-af".into(), "apad".into(),
            "-t".into(), format!("{:.3}", duration_ms as f64 / 1000.0),
            "-c:a".into(), "pcm_s16le".into(),
            out_wav.to_string_lossy().into_owned(),
        ], "cooking audio pad")?;
        padded = Some(out_wav);
    }
    let audio_ref = padded.as_deref();

    let title = req.title.clone();
    let steps = req.steps.clone();
    let ingredients = req.ingredients.clone();
    let fa = req.fa_digits;
    let num = move |n: u64| -> String {
        let s = n.to_string();
        if fa { crate::dataviz::fa_digits(&s) } else { s }
    };
    let timers = req.steps.iter().filter(|s| s.timer_s > 0).count() as u32;

    let encode = encode_rgba(&output, w, h, fps, frames, false, "", audio_ref, |frame| {
        let ms = frame as u64 * 1000 / fps as u64;
        let mut cv = Canvas::new(w, h, st.bg);
        let (fw, fh) = (w as f32, h as f32);
        // Background: source frame when in steps/guide, else board.
        let bg_at = |cv: &mut Canvas, src_ms: u64| {
            if let Some(c) = &clip {
                let fi = (((src_ms as f64 / 1000.0) * src_fps) as usize).min(c.frames.len() - 1);
                let base = Canvas::from_rgb(c.width, c.height, &c.frames[fi]);
                cv.blit_rgba(&base.px, c.width, c.height, 0.0, 0.0, fw, fh, "cover", 1.0, 0.0, 0.0, 1.0);
                cv.rect(0.0, fh * 0.62, fw, fh, [0, 0, 0], 0.45);
            }
        };
        if action == "guide" {
            bg_at(&mut cv, ms.min(src_duration));
            // Top-down crop guide: thirds, safe margins, centre.
            let guide = [255, 220, 80];
            for f in [1.0f32 / 3.0, 2.0 / 3.0] {
                cv.line(fw * f, 0.0, fw * f, fh, 2.5, guide, 0.85);
                cv.line(0.0, fh * f, fw, fh * f, 2.5, guide, 0.85);
            }
            let m = fh * 0.06;
            cv.line(m, m, fw - m, m, 3.0, st.accent, 0.95);
            cv.line(m, fh - m, fw - m, fh - m, 3.0, st.accent, 0.95);
            cv.line(m, m, m, fh - m, 3.0, st.accent, 0.95);
            cv.line(fw - m, m, fw - m, fh - m, 3.0, st.accent, 0.95);
            cv.line(fw / 2.0 - 30.0, fh / 2.0, fw / 2.0 + 30.0, fh / 2.0, 3.0, guide, 1.0);
            cv.line(fw / 2.0, fh / 2.0 - 30.0, fw / 2.0, fh / 2.0 + 30.0, 3.0, guide, 1.0);
            cv.ring(fw / 2.0, fh / 2.0, fh * 0.16, 3.0, guide, 0.9);
            let size = (fh * 0.045).clamp(18.0, 44.0);
            cv.rounded_rect(fw * 0.30, fh * 0.03, fw * 0.70, fh * 0.03 + size * 1.7, 10.0, st.panel, 0.9);
            cv.text(if title.trim().is_empty() { "TOP-DOWN GUIDE" } else { &title }, fw / 2.0, fh * 0.03 + size * 0.85, size, st.ink);
            return cv.px;
        }
        if ms < intro_ms {
            let p = ease_out((ms as f64 / 800.0).min(1.0)) as f32;
            let size = (fh * 0.10).clamp(32.0, 100.0);
            cv.disc(fw / 2.0, fh * 0.34, size * 0.8, st.accent, 1.0);
            cv.text("🍳", fw / 2.0, fh * 0.34, size * 0.9, st.ink);
            draw_wrapped(&mut cv, &title, fw / 2.0, fh * (0.58 - 0.02 * (1.0 - p)), size, fw * 0.88, st.ink);
            cv.line(fw * 0.42, fh * 0.70, fw * (0.42 + 0.16 * p), fh * 0.70, 5.0, st.accent, 1.0);
            return cv.px;
        }
        if ms < intro_ms + ingredients_ms {
            let local = ms - intro_ms;
            let size = (fh * 0.055).clamp(22.0, 56.0);
            draw_wrapped(&mut cv, if title.trim().is_empty() { "Ingredients" } else { &title }, fw / 2.0, fh * 0.12, size * 1.15, fw * 0.9, st.ink);
            let cols = if ingredients.len() > 8 { 2 } else { 1 };
            let rows = ingredients.len().div_ceil(cols);
            let row_h = (fh * 0.72 / rows.max(1) as f32).min(fh * 0.11);
            for (i, ing) in ingredients.iter().enumerate() {
                let appear_ms = i as u64 * 220;
                if local < appear_ms { continue; }
                let p = ease_out(((local - appear_ms) as f64 / 400.0).min(1.0)) as f32;
                let col = i / rows.max(1);
                let row = i % rows.max(1);
                let x = fw * (0.10 + col as f32 * 0.46) + (1.0 - p) * 40.0;
                let y = fh * 0.24 + row as f32 * row_h;
                cv.disc(x, y, row_h * 0.16, st.accent, p);
                let label = if ing.amount.trim().is_empty() {
                    ing.name.clone()
                } else {
                    format!("{} — {}", ing.name, ing.amount)
                };
                draw_left(&mut cv, &label, x + row_h * 0.4, y, (row_h * 0.52).clamp(16.0, 44.0), st.ink);
            }
            return cv.px;
        }
        // Steps.
        let idx = windows.iter().position(|win| ms >= win.0 && ms < win.1)
            .unwrap_or(windows.len().saturating_sub(1));
        let (win_start, win_end) = windows[idx];
        let local = ms.saturating_sub(win_start);
        let step = &steps[idx];
        // Source mapping: explicit start or sequential split.
        let src_ms = if step.start_ms > 0 {
            step.start_ms + local
        } else if src_duration > 0 && !steps.is_empty() {
            let per = src_duration / steps.len() as u64;
            idx as u64 * per + local.min(per)
        } else { local };
        bg_at(&mut cv, src_ms.min(src_duration));
        let p = ease_out((local as f64 / 450.0).min(1.0)) as f32;
        // Step card bottom.
        let card_y = fh * (0.68 + 0.04 * (1.0 - p));
        cv.rounded_rect(fw * 0.05, card_y, fw * 0.95, fh * 0.95, 18.0, st.panel, 0.92);
        let size = (fh * 0.06).clamp(24.0, 62.0);
        let badge = format!("{} / {}", num(idx as u64 + 1), num(steps.len() as u64));
        cv.disc(fw * 0.11, card_y + size * 0.95, size * 0.72, st.accent, 1.0);
        cv.text(&badge, fw * 0.11, card_y + size * 0.95, size * 0.52, [24, 18, 12]);
        draw_left(&mut cv, &step.title, fw * 0.19, card_y + size * 0.80, size, st.ink);
        if !step.description.trim().is_empty() {
            let lines = wrap_text(&cv, &step.description, size * 0.55, fw * 0.68);
            for (i, line) in lines.iter().take(2).enumerate() {
                draw_left(&mut cv, line, fw * 0.19, card_y + size * (1.55 + i as f32 * 0.68), size * 0.55, st.ink);
            }
        }
        // Progress segments.
        let seg_w = fw * 0.9 / steps.len().max(1) as f32;
        for i in 0..steps.len() {
            let x0 = fw * 0.05 + i as f32 * seg_w;
            cv.rounded_rect(x0, fh * 0.045, x0 + seg_w - 8.0, fh * 0.045 + 8.0, 4.0, st.ink, 0.35);
            let fill = if i < idx { 1.0 } else if i == idx {
                local as f32 / (win_end - win_start).max(1) as f32
            } else { 0.0 };
            if fill > 0.0 {
                cv.rounded_rect(x0, fh * 0.045, x0 + (seg_w - 8.0) * fill, fh * 0.045 + 8.0, 4.0, st.accent, 1.0);
            }
        }
        // Timer overlay: countdown scaled to step screen time,
        // labelled with real cooking duration.
        if step.timer_s > 0 {
            let frac_left = 1.0 - local as f64 / (win_end - win_start).max(1) as f64;
            let remain_s = (step.timer_s as f64 * frac_left).ceil() as u64;
            let cx = fw * 0.88;
            let cy = fh * 0.24;
            let r = fh * 0.11;
            cv.disc(cx, cy, r * 1.12, st.panel, 0.92);
            cv.ring(cx, cy, r, 8.0, st.ink, 0.3);
            let steps_n = 60;
            for i in 0..steps_n {
                let a = i as f64 / steps_n as f64;
                if a > frac_left { break; }
                let ang = -std::f64::consts::FRAC_PI_2 + a * std::f64::consts::TAU;
                cv.disc(cx + ang.cos() as f32 * r, cy + ang.sin() as f32 * r, 5.0, st.accent, 1.0);
            }
            let t = fmt_timer(remain_s);
            let t = if fa { crate::dataviz::fa_digits(&t) } else { t };
            cv.text(&t, cx, cy, r * 0.62, st.ink);
        }
        cv.px
    });
    let _ = std::fs::remove_dir_all(&tmp_dir);
    encode?;
    let info = probe_media(&output)?;
    Ok(CookingResult {
        action: action.into(),
        output: output.display().to_string(),
        width: info.width,
        height: info.height,
        duration_ms: info.duration_ms,
        frames,
        steps: req.steps.len() as u32,
        ingredients: req.ingredients.len() as u32,
        timers,
        style: style_name.into(),
        verified: info.width == w && info.height == h
            && (info.duration_ms as i64 - duration_ms as i64).abs() <= 700,
        notes: vec![
            "caller recipe only, never invented".into(),
            format!("timeline intro {intro_ms}ms + ingredients {ingredients_ms}ms + steps {steps_ms}ms"),
            "timer overlay counts the real timer_s scaled to step screen time".into(),
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timer_and_windows_and_refusals() {
        assert_eq!(fmt_timer(125), "2:05");
        let steps = vec![
            RecipeStep { title: "a".into(), duration_ms: 3000, ..Default::default() },
            RecipeStep { title: "b".into(), ..Default::default() },
        ];
        assert_eq!(step_windows(&steps, 2000), vec![(2000, 5000), (5000, 9000)]);
        let bad = CookingRequest { action: "steps".into(), output: "o.mp4".into(), ..Default::default() };
        assert!(run_cooking(&bad).is_err());
        let bad = CookingRequest {
            action: "timer".into(), output: "o.mp4".into(),
            steps: vec![RecipeStep { title: "x".into(), ..Default::default() }],
            ..Default::default()
        };
        assert!(run_cooking(&bad).is_err());
    }
}
