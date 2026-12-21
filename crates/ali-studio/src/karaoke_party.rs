//! Multi-round-19 Round BC: karaoke party, native Rust.
//! Lyrics, translations, timings and scores are caller-supplied
//! — singing is never judged, no pitch model, no weights.

use crate::frameio::decode_rgba_image;
use crate::presentation::{draw_wrapped, pad_audio};
use crate::raster::{check_canvas, encode_rgba, Canvas};
use crate::render_util::{inp, probe_media, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct KaraokeLine {
    pub text: String,
    /// Caller translation / second-language line (dual lyrics).
    #[serde(default)]
    pub translation: String,
    #[serde(default)]
    pub start_ms: u64,
    #[serde(default)]
    pub end_ms: u64,
    /// Caller singer label (colour-coded, never detected).
    #[serde(default)]
    pub singer: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct KaraokeScore {
    pub name: String,
    /// Caller score 0..=100; displayed, never judged here.
    #[serde(default)]
    pub score: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KaraokePartyRequest {
    /// dual | score | countdown | full
    pub action: String,
    #[serde(default)]
    pub output: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub source_path: Option<String>,
    #[serde(default)]
    pub lines: Vec<KaraokeLine>,
    #[serde(default)]
    pub scores: Vec<KaraokeScore>,
    /// Countdown intro length (3-2-1-GO); 0 = none (full: 3000).
    #[serde(default)]
    pub countdown_ms: u64,
    /// party | neon | minimal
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

impl Default for KaraokePartyRequest {
    fn default() -> Self {
        Self {
            action: "full".into(), output: String::new(), title: String::new(),
            source_path: None, lines: Vec::new(), scores: Vec::new(),
            countdown_ms: 0, style: String::new(), width: 0, height: 0,
            duration_ms: 0, fps: 0, fa_digits: false,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct KaraokePartyResult {
    pub action: String,
    pub output: String,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u64,
    pub frames: u32,
    pub lines: u32,
    pub singers: u32,
    pub winner: String,
    pub top_score: f64,
    pub countdown_ms: u64,
    pub style: String,
    pub verified: bool,
    pub notes: Vec<String>,
}

/// Fill fraction of a lyric line at `ms` (0 before, 1 after).
pub fn line_progress(start_ms: u64, end_ms: u64, ms: u64) -> f64 {
    if end_ms <= start_ms {
        return if ms >= start_ms { 1.0 } else { 0.0 };
    }
    ((ms.saturating_sub(start_ms)) as f64 / (end_ms - start_ms) as f64).clamp(0.0, 1.0)
}

/// Countdown label at `ms` into a `total_ms` countdown.
pub fn countdown_label(total_ms: u64, ms: u64) -> String {
    if total_ms == 0 || ms >= total_ms {
        return "GO!".into();
    }
    let remain = total_ms - ms;
    let step = (total_ms as f64 / 3.0).max(1.0);
    let n = ((remain as f64) / step).ceil() as u64;
    n.clamp(1, 3).to_string()
}

/// Highest caller score (name, score); empty when no scores.
pub fn winner(scores: &[KaraokeScore]) -> (String, f64) {
    scores.iter().fold((String::new(), 0.0f64), |(bn, bs), s| {
        if s.score > bs { (s.name.clone(), s.score) } else { (bn, bs) }
    })
}

struct Style { bg: [u8; 4], panel: [u8; 3], ink: [u8; 3], accent: [u8; 3], second: [u8; 3], muted: [u8; 3] }

fn style_colors(style: &str) -> Result<Style> {
    Ok(match style {
        "" | "party" => Style { bg: [26, 12, 44, 255], panel: [44, 24, 72], ink: [252, 248, 255], accent: [255, 205, 60], second: [90, 220, 255], muted: [190, 175, 220] },
        "neon" => Style { bg: [8, 10, 20, 255], panel: [16, 22, 40], ink: [240, 250, 255], accent: [60, 255, 190], second: [255, 80, 200], muted: [140, 160, 190] },
        "minimal" => Style { bg: [18, 18, 20, 255], panel: [30, 30, 34], ink: [246, 246, 248], accent: [250, 190, 70], second: [170, 200, 255], muted: [160, 160, 168] },
        other => return Err(inp(format!("unknown style {other:?} (party|neon|minimal)"))),
    })
}

const SINGER_COLORS: [[u8; 3]; 4] = [[255, 205, 60], [90, 220, 255], [255, 120, 180], [140, 255, 170]];

pub fn run_karaoke_party(req: &KaraokePartyRequest) -> Result<KaraokePartyResult> {
    let action = req.action.as_str();
    if !matches!(action, "dual" | "score" | "countdown" | "full") {
        return Err(inp(format!("unknown karaoke-party action {action:?} (dual|score|countdown|full)")));
    }
    if req.output.trim().is_empty() {
        return Err(inp("karaoke-party needs output"));
    }
    if req.lines.len() > 200 || req.scores.len() > 16 {
        return Err(inp("karaoke-party caps: lines 200, scores 16"));
    }
    for s in &req.scores {
        if !(0.0..=100.0).contains(&s.score) {
            return Err(inp(format!("score for {:?} outside 0..=100 (caller score)", s.name)));
        }
    }
    let has_source = req.source_path.as_deref().map(|s| !s.trim().is_empty()).unwrap_or(false);
    if let Some(p) = req.source_path.as_deref().filter(|s| !s.trim().is_empty()) {
        if !Path::new(p).exists() {
            return Err(inp(format!("source_path {p} not found")));
        }
    }
    match action {
        "dual" if req.lines.is_empty() => {
            return Err(inp("karaoke-party dual needs lines[] (caller lyrics/timings)"));
        }
        "score" if req.scores.is_empty() => {
            return Err(inp("karaoke-party score needs scores[] (caller scores; singing is never judged here)"));
        }
        "full" if req.lines.is_empty() && req.scores.is_empty() => {
            return Err(inp("karaoke-party full needs lines[] or scores[]"));
        }
        _ => {}
    }
    let style_name = if req.style.is_empty() { "party" } else { &req.style };
    let st = style_colors(style_name)?;

    // Normalise line timings: caller start/end, else sequential 3 s.
    let mut lines = req.lines.clone();
    let mut cursor = 0u64;
    for l in &mut lines {
        if l.end_ms <= l.start_ms {
            l.start_ms = cursor;
            l.end_ms = cursor + 3000;
        }
        cursor = cursor.max(l.end_ms);
    }
    lines.sort_by_key(|l| l.start_ms);
    let lyrics_end = lines.iter().map(|l| l.end_ms).max().unwrap_or(0);
    let countdown_ms = if action == "countdown" {
        if req.countdown_ms == 0 { 3000 } else { req.countdown_ms }
    } else if action == "full" && req.countdown_ms == 0 && !lines.is_empty() {
        3000
    } else {
        req.countdown_ms
    };
    let score_ms = if matches!(action, "score" | "full") && !req.scores.is_empty() { 4000 } else { 0 };
    let planned = if req.duration_ms > 0 {
        req.duration_ms
    } else {
        (countdown_ms + lyrics_end + score_ms).max(4000)
    };
    let (w, h, duration_ms, fps) = check_canvas(
        if req.width == 0 { 1280 } else { req.width },
        if req.height == 0 { 720 } else { req.height },
        planned.max(500),
        if req.fps == 0 { 30 } else { req.fps },
    )?;
    let frames = (duration_ms * fps as u64 / 1000).max(1) as u32;

    let backdrop: Option<Vec<u8>> = if has_source {
        decode_rgba_image(Path::new(req.source_path.as_ref().unwrap()), w, h).ok()
    } else { None };
    let audio: Option<PathBuf> = if has_source {
        pad_audio(Path::new(req.source_path.as_ref().unwrap()), duration_ms, "karaoke").ok()
    } else { None };

    let mut singer_names: Vec<String> = Vec::new();
    for l in &lines {
        if !l.singer.trim().is_empty() && !singer_names.contains(&l.singer) {
            singer_names.push(l.singer.clone());
        }
    }
    let (win_name, win_score) = winner(&req.scores);
    let scores = req.scores.clone();
    let title = req.title.clone();
    let fa = req.fa_digits;
    let output = PathBuf::from(&req.output);
    encode_rgba(&output, w, h, fps, frames, false, "", audio.as_deref(), |frame| {
        let ms = frame as u64 * 1000 / fps as u64;
        let mut cv = Canvas::new(w, h, st.bg);
        let (fw, fh) = (w as f32, h as f32);
        if let Some(img) = &backdrop {
            cv.blit_rgba(img, w, h, 0.0, 0.0, fw, fh, "cover", 1.0, 0.0, 0.0, 1.0);
            cv.rect(0.0, 0.0, fw, fh, [0, 0, 0], 0.45);
        }
        if !title.trim().is_empty() {
            cv.text(&title, fw / 2.0, fh * 0.08, (fh * 0.05).clamp(24.0, 72.0), st.ink);
        }
        if ms < countdown_ms {
            // Countdown intro with shrinking ring.
            let label = countdown_label(countdown_ms, ms);
            let label = if fa { crate::dataviz::fa_digits(&label) } else { label };
            let frac = ms as f32 / countdown_ms.max(1) as f32;
            cv.ring(fw / 2.0, fh * 0.52, fh * 0.30 * (1.0 - 0.25 * frac), 8.0, st.accent, 0.9);
            cv.text(&label, fw / 2.0, fh * 0.52, (fh * 0.22).clamp(60.0, 200.0), st.accent);
            cv.text("KARAOKE", fw / 2.0, fh * 0.88, (fh * 0.045).clamp(20.0, 64.0), st.muted);
            return cv.px;
        }
        let t = ms - countdown_ms;
        let in_score = score_ms > 0 && t >= lyrics_end;
        if in_score {
            let st_ms = t - lyrics_end;
            cv.text("SCORES", fw / 2.0, fh * 0.16, (fh * 0.06).clamp(28.0, 84.0), st.ink);
            let mut ranked = scores.clone();
            ranked.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal));
            for (i, s) in ranked.iter().enumerate() {
                let y = fh * (0.30 + 0.11 * i as f32);
                if y > fh * 0.92 { break; }
                let grow = ((st_ms as f32 / 1200.0) - i as f32 * 0.15).clamp(0.0, 1.0);
                let frac = (s.score as f32 / 100.0) * grow;
                let color = SINGER_COLORS[i % SINGER_COLORS.len()];
                cv.text(&s.name, fw * 0.20, y, (fh * 0.045).clamp(20.0, 64.0), st.ink);
                cv.rounded_rect(fw * 0.34, y - fh * 0.032, fw * 0.82, y + fh * 0.032, 10.0, st.panel, 0.9);
                cv.rounded_rect(fw * 0.34, y - fh * 0.032, fw * (0.34 + 0.48 * frac), y + fh * 0.032, 10.0, color, 1.0);
                let val = format!("{:.0}", s.score * grow as f64);
                let val = if fa { crate::dataviz::fa_digits(&val) } else { val };
                cv.text(&val, fw * 0.89, y, (fh * 0.05).clamp(22.0, 72.0), color);
                if i == 0 && grow >= 1.0 {
                    cv.text("WINNER", fw * 0.20, y - fh * 0.055, (fh * 0.03).clamp(14.0, 44.0), st.accent);
                }
            }
            return cv.px;
        }
        // Dual lyrics: current line big with fill, translation
        // below, next line preview.
        let cur = lines.iter().rposition(|l| t >= l.start_ms).unwrap_or(0);
        if let Some(l) = lines.get(cur) {
            let singer_idx = singer_names.iter().position(|n| n == &l.singer).unwrap_or(0);
            let color = if l.singer.trim().is_empty() { st.accent } else { SINGER_COLORS[singer_idx % 4] };
            if !l.singer.trim().is_empty() {
                cv.rounded_rect(fw * 0.06, fh * 0.14, fw * 0.30, fh * 0.21, 12.0, color, 1.0);
                cv.text(&l.singer, fw * 0.18, fh * 0.175, (fh * 0.04).clamp(18.0, 56.0), [20, 16, 28]);
            }
            let size = (fh * 0.085).clamp(32.0, 110.0);
            // Base line muted, filled portion clipped by progress.
            cv.text(&l.text, fw / 2.0, fh * 0.44, size, st.muted);
            let tw = cv.text_width(&l.text, size).min(fw * 0.92);
            let prog = line_progress(l.start_ms, l.end_ms, t) as f32;
            let fill_w = tw * prog;
            // Draw filled text into a temp canvas then copy the
            // left slice (true karaoke wipe).
            let mut tmp = Canvas::new(w, h, [0, 0, 0, 0]);
            tmp.text(&l.text, fw / 2.0, fh * 0.44, size, color);
            let rtl = l.text.chars().any(|c| ('\u{0600}'..='\u{06ff}').contains(&c));
            let (x0, x1) = if rtl {
                (((fw + tw) / 2.0 - fill_w).max(0.0) as u32, ((fw + tw) / 2.0).min(fw) as u32)
            } else {
                (((fw - tw) / 2.0).max(0.0) as u32, ((fw - tw) / 2.0 + fill_w).min(fw) as u32)
            };
            for y in 0..h {
                for x in x0..x1 {
                    let i = ((y * w + x) * 4) as usize;
                    if tmp.px[i + 3] > 0 {
                        cv.px[i..i + 4].copy_from_slice(&tmp.px[i..i + 4]);
                    }
                }
            }
            // Progress underline.
            cv.rounded_rect((fw - tw) / 2.0, fh * 0.52, (fw + tw) / 2.0, fh * 0.535, 6.0, st.panel, 0.9);
            if rtl {
                cv.rounded_rect((fw + tw) / 2.0 - fill_w, fh * 0.52, (fw + tw) / 2.0, fh * 0.535, 6.0, color, 1.0);
            } else {
                cv.rounded_rect((fw - tw) / 2.0, fh * 0.52, (fw - tw) / 2.0 + fill_w, fh * 0.535, 6.0, color, 1.0);
            }
            if !l.translation.trim().is_empty() {
                draw_wrapped(&mut cv, &l.translation, fw / 2.0, fh * 0.63, (fh * 0.05).clamp(22.0, 72.0), fw * 0.88, st.second);
            }
            if let Some(next) = lines.get(cur + 1) {
                cv.text(&next.text, fw / 2.0, fh * 0.80, (fh * 0.045).clamp(20.0, 64.0), st.muted);
                if !next.translation.trim().is_empty() {
                    cv.text(&next.translation, fw / 2.0, fh * 0.87, (fh * 0.035).clamp(16.0, 52.0), st.muted);
                }
            }
            let counter = format!("{} / {}", cur + 1, lines.len());
            let counter = if fa { crate::dataviz::fa_digits(&counter) } else { counter };
            cv.text(&counter, fw * 0.92, fh * 0.08, (fh * 0.035).clamp(16.0, 52.0), st.muted);
        }
        cv.px
    })?;

    let info = probe_media(&output)?;
    Ok(KaraokePartyResult {
        action: action.into(),
        output: output.display().to_string(),
        width: info.width,
        height: info.height,
        duration_ms: info.duration_ms,
        frames,
        lines: req.lines.len() as u32,
        singers: singer_names.len() as u32,
        winner: win_name,
        top_score: win_score,
        countdown_ms,
        style: style_name.into(),
        verified: info.width == w && info.height == h
            && (info.duration_ms as i64 - duration_ms as i64).abs() <= 700,
        notes: vec![
            "caller lyrics/translations/timings only; nothing transcribed or translated here".into(),
            "scores are caller-supplied and only displayed; singing is never judged".into(),
            "source audio carried when a source clip is given".into(),
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_countdown_winner_and_refusals() {
        assert_eq!(line_progress(1000, 3000, 500), 0.0);
        assert!((line_progress(1000, 3000, 2000) - 0.5).abs() < 1e-9);
        assert_eq!(line_progress(1000, 3000, 9000), 1.0);
        assert_eq!(countdown_label(3000, 0), "3");
        assert_eq!(countdown_label(3000, 1500), "2");
        assert_eq!(countdown_label(3000, 2900), "1");
        assert_eq!(countdown_label(3000, 3000), "GO!");
        let scores = vec![
            KaraokeScore { name: "A".into(), score: 80.0 },
            KaraokeScore { name: "B".into(), score: 95.0 },
        ];
        assert_eq!(winner(&scores), ("B".to_string(), 95.0));
        for req in [
            KaraokePartyRequest { action: "dual".into(), output: "o.mp4".into(), ..Default::default() },
            KaraokePartyRequest { action: "score".into(), output: "o.mp4".into(), ..Default::default() },
            KaraokePartyRequest { action: "bogus".into(), output: "o.mp4".into(), ..Default::default() },
            KaraokePartyRequest {
                action: "score".into(), output: "o.mp4".into(),
                scores: vec![KaraokeScore { name: "X".into(), score: 140.0 }],
                ..Default::default()
            },
        ] {
            assert!(run_karaoke_party(&req).is_err());
        }
    }
}
