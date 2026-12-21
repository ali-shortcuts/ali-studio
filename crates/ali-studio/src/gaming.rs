//! Multi-round-9 Round Y: gaming montage, native Rust.
//! Caller kill/highlight markers (never detected) cut into a
//! montage with intro/outro cards, facecam PiP layout, kill
//! counter + marker banners, and beat sync: segment cuts are
//! snapped to beats detected in caller music (deterministic
//! onset-flux, labelled) with a beat pulse ring. No weights.

use crate::driver_common::check_input_output;
use crate::frameio;
use crate::meme::wrap_text;
use crate::raster::{check_canvas, ease_out, encode_rgba, Canvas};
use crate::render_util::{inp, probe_media, run_ffmpeg, Result};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GameMarker {
    pub at_ms: u64,
    /// kill | highlight | death | clutch | ace | custom
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub label: String,
    /// Segment window around the marker (0 = defaults).
    #[serde(default)]
    pub pre_ms: u64,
    #[serde(default)]
    pub post_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GamingRequest {
    /// montage | facecam | intro | outro | full
    pub action: String,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub facecam: Option<String>,
    #[serde(default)]
    pub music_path: Option<String>,
    #[serde(default)]
    pub output: String,
    #[serde(default)]
    pub player: String,
    #[serde(default)]
    pub game: String,
    #[serde(default)]
    pub markers: Vec<GameMarker>,
    /// neon | esports | minimal
    #[serde(default)]
    pub style: String,
    /// bottom-right | bottom-left | top-right | top-left
    #[serde(default)]
    pub facecam_position: String,
    /// Facecam width fraction 0.1..0.5 (0 = 0.26).
    #[serde(default)]
    pub facecam_scale: f64,
    #[serde(default)]
    pub beat_sync: bool,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    #[serde(default)]
    pub fps: u32,
    #[serde(default)]
    pub fa_digits: bool,
}

impl Default for GamingRequest {
    fn default() -> Self {
        Self {
            action: "full".into(), source: None, facecam: None, music_path: None,
            output: String::new(), player: String::new(), game: String::new(),
            markers: Vec::new(), style: String::new(), facecam_position: String::new(),
            facecam_scale: 0.0, beat_sync: false, width: 0, height: 0, fps: 0,
            fa_digits: false,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GamingResult {
    pub action: String,
    pub output: String,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u64,
    pub frames: u32,
    pub markers: u32,
    pub segments: Vec<[u64; 2]>,
    pub beats: u32,
    pub bpm: Option<f64>,
    pub cuts_snapped: u32,
    pub facecam: bool,
    pub style: String,
    pub verified: bool,
    pub notes: Vec<String>,
}

struct Style { bg: [u8; 4], panel: [u8; 3], ink: [u8; 3], accent: [u8; 3], accent2: [u8; 3] }

fn style_colors(style: &str) -> Result<Style> {
    Ok(match style {
        "" | "neon" => Style { bg: [10, 8, 24, 255], panel: [22, 18, 48], ink: [245, 245, 255], accent: [0, 229, 255], accent2: [255, 45, 149] },
        "esports" => Style { bg: [12, 14, 18, 255], panel: [24, 28, 36], ink: [255, 255, 255], accent: [255, 200, 40], accent2: [230, 40, 40] },
        "minimal" => Style { bg: [245, 246, 248, 255], panel: [255, 255, 255], ink: [24, 26, 32], accent: [40, 110, 220], accent2: [220, 60, 90] },
        other => return Err(inp(format!("unknown style {other:?} (neon|esports|minimal)"))),
    })
}

pub fn marker_kind_label(kind: &str) -> &'static str {
    match kind {
        "" | "kill" => "KILL",
        "highlight" => "HIGHLIGHT",
        "death" => "DEATH",
        "clutch" => "CLUTCH",
        "ace" => "ACE",
        _ => "PLAY",
    }
}

/// Segment windows around markers, clamped to the clip and
/// merged when overlapping. Pure, unit-tested.
pub fn plan_segments(markers: &[GameMarker], duration_ms: u64) -> Vec<(u64, u64, usize)> {
    let mut segs: Vec<(u64, u64, usize)> = markers.iter().enumerate().map(|(i, m)| {
        let pre = if m.pre_ms == 0 { 2000 } else { m.pre_ms };
        let post = if m.post_ms == 0 { 2000 } else { m.post_ms };
        (m.at_ms.saturating_sub(pre), (m.at_ms + post).min(duration_ms), i)
    }).filter(|(a, b, _)| b > a).collect();
    segs.sort_by_key(|s| s.0);
    let mut merged: Vec<(u64, u64, usize)> = Vec::new();
    for s in segs {
        if let Some(last) = merged.last_mut() {
            if s.0 <= last.1 {
                last.1 = last.1.max(s.1);
                continue;
            }
        }
        merged.push(s);
    }
    merged
}

/// Snap each segment's output-timeline end to the nearest beat
/// (within 350 ms) by trimming/extending the source window.
/// Returns (adjusted segments, snapped count). Pure.
pub fn snap_to_beats(
    segments: &[(u64, u64, usize)],
    beats_ms: &[u64],
    intro_ms: u64,
    duration_ms: u64,
) -> (Vec<(u64, u64, usize)>, u32) {
    let mut out = Vec::new();
    let mut cursor = intro_ms;
    let mut snapped = 0;
    for &(start, end, idx) in segments {
        let len = end - start;
        let target_end = cursor + len;
        let mut new_len = len;
        if let Some(beat) = beats_ms.iter().copied()
            .min_by_key(|b| (*b as i64 - target_end as i64).abs())
        {
            let delta = beat as i64 - target_end as i64;
            if delta != 0 && delta.abs() <= 350 {
                let cand = len as i64 + delta;
                if cand >= 800 && start + cand as u64 <= duration_ms {
                    new_len = cand as u64;
                    snapped += 1;
                }
            }
        }
        out.push((start, start + new_len, idx));
        cursor += new_len;
    }
    (out, snapped)
}

fn draw_wrapped(cv: &mut Canvas, text: &str, cx: f32, cy: f32, size: f32, max_w: f32, color: [u8; 3]) {
    let lines = wrap_text(cv, text, size, max_w);
    let lh = size * 1.25;
    let start = cy - lh * (lines.len().saturating_sub(1)) as f32 / 2.0;
    for (i, line) in lines.iter().enumerate() {
        cv.text(line, cx, start + i as f32 * lh, size, color);
    }
}

fn card(cv: &mut Canvas, st: &Style, title: &str, sub: &str, prog: f64, outro: bool) {
    let (fw, fh) = (cv.w as f32, cv.h as f32);
    // Diagonal accent stripes.
    for i in 0..5 {
        let x = fw * (0.08 + i as f32 * 0.05) + (prog as f32) * fw * 0.04;
        cv.line(x, fh, x + fw * 0.22, 0.0, 6.0, if i % 2 == 0 { st.accent } else { st.accent2 }, 0.35);
    }
    let p = ease_out((prog * 2.2).min(1.0)) as f32;
    let size = (fh * 0.11).clamp(34.0, 110.0);
    if !title.trim().is_empty() {
        cv.outlined_text(title, fw / 2.0, fh * (0.44 - 0.03 * (1.0 - p)), size, st.ink, st.bg[..3].try_into().unwrap());
    }
    cv.line(fw * 0.40, fh * 0.56, fw * (0.40 + 0.20 * p), fh * 0.56, 6.0, st.accent2, 1.0);
    if !sub.trim().is_empty() {
        draw_wrapped(cv, sub, fw / 2.0, fh * 0.66, size * 0.42, fw * 0.85, st.accent);
    }
    if outro {
        cv.text("GG", fw / 2.0, fh * 0.82, size * 0.6, st.accent2);
    }
}

pub fn run_gaming(req: &GamingRequest) -> Result<GamingResult> {
    let action = req.action.as_str();
    if !matches!(action, "montage" | "facecam" | "intro" | "outro" | "full") {
        return Err(inp(format!("unknown gaming action {action:?} (montage|facecam|intro|outro|full)")));
    }
    if req.output.trim().is_empty() {
        return Err(inp("gaming needs output"));
    }
    let style_name = if req.style.is_empty() { "neon" } else { &req.style };
    let st = style_colors(style_name)?;
    if req.markers.len() > 64 {
        return Err(inp("gaming markers cap 64"));
    }
    for m in &req.markers {
        if !matches!(m.kind.as_str(), "" | "kill" | "highlight" | "death" | "clutch" | "ace" | "custom") {
            return Err(inp(format!("unknown marker kind {:?} (kill|highlight|death|clutch|ace|custom)", m.kind)));
        }
    }
    let pos = if req.facecam_position.is_empty() { "bottom-right" } else { &req.facecam_position };
    if !matches!(pos, "bottom-right" | "bottom-left" | "top-right" | "top-left") {
        return Err(inp(format!("unknown facecam_position {pos:?}")));
    }
    let output = PathBuf::from(&req.output);
    let card_only = matches!(action, "intro" | "outro");
    let want_intro = matches!(action, "intro" | "full");
    let want_outro = matches!(action, "outro" | "full");
    let intro_ms = if want_intro { 2000 } else { 0 };
    let outro_ms = if want_outro { 2000 } else { 0 };

    let (w, h, fps) = {
        let (w, h, _, fps) = check_canvas(
            if req.width == 0 { 1280 } else { req.width },
            if req.height == 0 { 720 } else { req.height },
            4000,
            if req.fps == 0 { 30 } else { req.fps },
        )?;
        (w, h, fps)
    };

    // Source clip (not needed for card-only actions).
    let mut clip: Option<frameio::ClipFrames> = None;
    let mut source_path: Option<PathBuf> = None;
    if !card_only {
        let src = req.source.clone().filter(|s| !s.trim().is_empty())
            .ok_or_else(|| inp("gaming montage/facecam/full needs source clip"))?;
        let sp = PathBuf::from(&src);
        check_input_output(&sp, &output)?;
        clip = Some(frameio::decode_clip(&sp, w, h)?);
        source_path = Some(sp);
    }
    let src_duration = clip.as_ref().map(|c| c.duration_ms).unwrap_or(0);
    let src_fps = clip.as_ref().map(|c| c.fps).unwrap_or(fps as f64);

    // Facecam clip.
    let mut face: Option<frameio::ClipFrames> = None;
    if action == "facecam" || (action == "full" && req.facecam.is_some()) {
        let fc = req.facecam.clone().filter(|s| !s.trim().is_empty())
            .ok_or_else(|| inp("gaming facecam needs facecam clip"))?;
        let fp = PathBuf::from(&fc);
        if !fp.exists() {
            return Err(inp(format!("facecam {} not found", fp.display())));
        }
        face = Some(frameio::decode_clip(&fp, 640, 480)?);
    }

    // Segments.
    let mut segments: Vec<(u64, u64, usize)> = Vec::new();
    if !card_only {
        if req.markers.is_empty() {
            if action == "facecam" {
                segments = vec![(0, src_duration, 0)];
            } else {
                return Err(inp("gaming montage/full needs markers[] (caller kill/highlight times, never detected)"));
            }
        } else {
            for m in &req.markers {
                if m.at_ms > src_duration {
                    return Err(inp(format!("marker at_ms {} past source duration {src_duration}", m.at_ms)));
                }
            }
            segments = plan_segments(&req.markers, src_duration);
        }
    }

    // Beat sync from caller music.
    let mut beats: Vec<u64> = Vec::new();
    let mut bpm: Option<f64> = None;
    let mut snapped = 0u32;
    let music = req.music_path.clone().filter(|s| !s.trim().is_empty()).map(PathBuf::from);
    if let Some(mp) = &music {
        if !mp.exists() {
            return Err(inp(format!("music {} not found", mp.display())));
        }
    }
    if req.beat_sync {
        let mp = music.as_ref().ok_or_else(|| inp("gaming beat_sync needs music_path"))?;
        let br = crate::color_audio::detect_beats(mp, 250, 2.0)
            .map_err(|e| inp(format!("beat detection: {e}")))?;
        beats = br.beats_ms;
        bpm = br.bpm;
        if beats.is_empty() {
            return Err(inp("gaming beat_sync: no beats measured in music (labelled onset-flux)"));
        }
        let (adj, n) = snap_to_beats(&segments, &beats, intro_ms, src_duration);
        segments = adj;
        snapped = n;
    }

    let montage_ms: u64 = segments.iter().map(|s| s.1 - s.0).sum();
    let total_ms = intro_ms + montage_ms + outro_ms;
    if total_ms == 0 {
        return Err(inp("gaming produced empty timeline"));
    }
    let (_, _, duration_ms, _) = check_canvas(w, h, total_ms.max(500), fps)?;
    let frames = (duration_ms * fps as u64 / 1000).max(1) as u32;

    // Audio: music looped to length, else segment audio concat.
    let tmp_dir = std::env::temp_dir().join(format!("ali-studio-gaming-{}", std::process::id()));
    std::fs::create_dir_all(&tmp_dir).map_err(|e| inp(format!("temp dir: {e}")))?;
    let mut audio_file: Option<PathBuf> = None;
    if let Some(mp) = &music {
        let looped = tmp_dir.join("music-loop.wav");
        run_ffmpeg(&[
            "-y".into(), "-v".into(), "error".into(),
            "-stream_loop".into(), "-1".into(),
            "-i".into(), mp.to_string_lossy().into_owned(),
            "-t".into(), format!("{:.3}", duration_ms as f64 / 1000.0),
            "-af".into(), "loudnorm=I=-14:TP=-1.5:LRA=11".into(),
            "-c:a".into(), "pcm_s16le".into(),
            looped.to_string_lossy().into_owned(),
        ], "gaming music loop")?;
        audio_file = Some(looped);
    } else if let (Some(sp), Some(c)) = (&source_path, &clip) {
        if c.has_audio && !segments.is_empty() {
            let seg_audio = tmp_dir.join("segments.wav");
            let mut filter = String::new();
            for (i, s) in segments.iter().enumerate() {
                filter.push_str(&format!(
                    "[0:a]atrim=start={:.3}:end={:.3},asetpts=PTS-STARTPTS[a{i}];",
                    s.0 as f64 / 1000.0, s.1 as f64 / 1000.0
                ));
            }
            for i in 0..segments.len() {
                filter.push_str(&format!("[a{i}]"));
            }
            filter.push_str(&format!("concat=n={}:v=0:a=1,adelay={intro_ms}|{intro_ms},apad,atrim=0:{:.3}[out]", segments.len(), duration_ms as f64 / 1000.0));
            let r = run_ffmpeg(&[
                "-y".into(), "-v".into(), "error".into(),
                "-i".into(), sp.to_string_lossy().into_owned(),
                "-filter_complex".into(), filter,
                "-map".into(), "[out]".into(),
                "-c:a".into(), "pcm_s16le".into(),
                seg_audio.to_string_lossy().into_owned(),
            ], "gaming segment audio");
            if r.is_ok() {
                audio_file = Some(seg_audio);
            }
        }
    }

    let player = if req.player.trim().is_empty() { "PLAYER".to_string() } else { req.player.clone() };
    let game = req.game.clone();
    let markers = req.markers.clone();
    let segs = segments.clone();
    let beats_c = beats.clone();
    let fa = req.fa_digits;
    let num = move |n: u64| -> String {
        let s = n.to_string();
        if fa { crate::dataviz::fa_digits(&s) } else { s }
    };
    let scale = if req.facecam_scale == 0.0 { 0.26 } else { req.facecam_scale.clamp(0.1, 0.5) };
    let pos_s = pos.to_string();

    let encode = encode_rgba(&output, w, h, fps, frames, false, "", audio_file.as_deref(), |frame| {
        let ms = frame as u64 * 1000 / fps as u64;
        let mut cv = Canvas::new(w, h, st.bg);
        let (fw, fh) = (w as f32, h as f32);
        if ms < intro_ms {
            card(&mut cv, &st, &player, &game, ms as f64 / intro_ms as f64, false);
            return cv.px;
        }
        if ms >= intro_ms + montage_ms {
            let local = ms - intro_ms - montage_ms;
            card(&mut cv, &st, &player, &game, local as f64 / outro_ms.max(1) as f64, true);
            return cv.px;
        }
        // Montage segment.
        let mut cursor = intro_ms;
        let mut seg_idx = 0usize;
        let mut seg_local = 0u64;
        for (i, s) in segs.iter().enumerate() {
            if ms < cursor + (s.1 - s.0) {
                seg_idx = i;
                seg_local = ms - cursor;
                break;
            }
            cursor += s.1 - s.0;
            seg_idx = i;
            seg_local = s.1 - s.0;
        }
        let seg = segs[seg_idx];
        let src_ms = seg.0 + seg_local;
        if let Some(c) = &clip {
            let fi = ((src_ms as f64 / 1000.0) * src_fps) as usize;
            let fi = fi.min(c.frames.len() - 1);
            let base = Canvas::from_rgb(c.width, c.height, &c.frames[fi]);
            cv.blit_rgba(&base.px, c.width, c.height, 0.0, 0.0, fw, fh, "cover", 1.0, 0.0, 0.0, 1.0);
        }
        // Beat pulse: ring flash near a beat.
        if !beats_c.is_empty() {
            if let Some(b) = beats_c.iter().copied().min_by_key(|b| (*b as i64 - ms as i64).abs()) {
                let d = (ms as i64 - b as i64).abs();
                if d < 160 {
                    let a = 1.0 - d as f32 / 160.0;
                    cv.ring(fw / 2.0, fh / 2.0, fh * (0.30 + 0.10 * (1.0 - a)), 5.0, st.accent, a * 0.7);
                }
            }
        }
        // Marker banner (first 1.4 s of segment).
        if seg_local < 1400 {
            if let Some(m) = markers.get(seg.2) {
                let p = ease_out((seg_local as f64 / 350.0).min(1.0)) as f32;
                let label = if m.label.trim().is_empty() {
                    marker_kind_label(&m.kind).to_string()
                } else {
                    m.label.clone()
                };
                let size = (fh * 0.075).clamp(26.0, 76.0);
                let tw = cv.text_width(&label, size);
                let bx = fw * 0.05 - (1.0 - p) * fw * 0.3;
                cv.rounded_rect(bx, fh * 0.08, bx + tw + 48.0, fh * 0.08 + size * 1.5, 12.0, st.panel, 0.88);
                cv.rect(bx, fh * 0.08, bx + 8.0, fh * 0.08 + size * 1.5, st.accent2, 1.0);
                cv.text(&label, bx + 24.0 + tw / 2.0, fh * 0.08 + size * 0.75, size, st.ink);
            }
        }
        // Kill counter.
        if !markers.is_empty() {
            let kills = markers.iter().filter(|m| matches!(m.kind.as_str(), "" | "kill" | "ace" | "clutch")).count();
            let shown = (seg_idx + 1).min(kills.max(1));
            let text = format!("{} / {}", num(shown as u64), num(kills as u64));
            let size = (fh * 0.05).clamp(20.0, 50.0);
            let tw = cv.text_width(&text, size);
            cv.rounded_rect(fw - tw - 56.0, fh * 0.05, fw - 24.0, fh * 0.05 + size * 1.6, 10.0, st.panel, 0.85);
            cv.text(&text, fw - 40.0 - tw / 2.0, fh * 0.05 + size * 0.8, size, st.accent);
        }
        // Facecam PiP.
        if let Some(f) = &face {
            let pw = fw * scale as f32;
            let ph = pw * f.height as f32 / f.width.max(1) as f32;
            let margin = fw * 0.025;
            let (x0, y0) = match pos_s.as_str() {
                "bottom-left" => (margin, fh - margin - ph),
                "top-right" => (fw - margin - pw, margin),
                "top-left" => (margin, margin),
                _ => (fw - margin - pw, fh - margin - ph),
            };
            let fi = ((ms as f64 / 1000.0) * f.fps) as usize % f.frames.len().max(1);
            let fbase = Canvas::from_rgb(f.width, f.height, &f.frames[fi]);
            cv.rounded_rect(x0 - 5.0, y0 - 5.0, x0 + pw + 5.0, y0 + ph + 5.0, 14.0, st.accent, 1.0);
            cv.blit_rgba(&fbase.px, f.width, f.height, x0, y0, x0 + pw, y0 + ph, "cover", 1.0, 0.0, 0.0, 1.0);
        }
        cv.px
    });
    let _ = std::fs::remove_dir_all(&tmp_dir);
    encode?;
    let info = probe_media(&output)?;
    Ok(GamingResult {
        action: action.into(),
        output: output.display().to_string(),
        width: info.width,
        height: info.height,
        duration_ms: info.duration_ms,
        frames,
        markers: req.markers.len() as u32,
        segments: segments.iter().map(|s| [s.0, s.1]).collect(),
        beats: beats.len() as u32,
        bpm,
        cuts_snapped: snapped,
        facecam: face.is_some(),
        style: style_name.into(),
        verified: info.width == w && info.height == h
            && (info.duration_ms as i64 - duration_ms as i64).abs() <= 700,
        notes: vec![
            "caller markers only, never detected".into(),
            if req.beat_sync {
                format!("cuts snapped to {} detected beats (onset-flux, labelled), {snapped} snapped", beats.len())
            } else {
                "beat sync off".into()
            },
            if music.is_some() { "music looped + loudnorm -14 LUFS".into() } else { "segment source audio carried".into() },
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segments_merge_and_snap() {
        let markers = vec![
            GameMarker { at_ms: 5000, kind: "kill".into(), ..Default::default() },
            GameMarker { at_ms: 7000, kind: "ace".into(), ..Default::default() },
            GameMarker { at_ms: 20000, kind: "clutch".into(), pre_ms: 1000, post_ms: 1000, ..Default::default() },
        ];
        let segs = plan_segments(&markers, 30000);
        assert_eq!(segs.len(), 2);
        assert_eq!((segs[0].0, segs[0].1), (3000, 9000));
        let (adj, snapped) = snap_to_beats(&[(0, 4000, 0)], &[0, 2000, 4200], 0, 30000);
        assert_eq!(snapped, 1);
        assert_eq!(adj[0].1, 4200);
        assert_eq!(marker_kind_label("ace"), "ACE");
        let bad = GamingRequest { action: "montage".into(), output: "o.mp4".into(), ..Default::default() };
        assert!(run_gaming(&bad).is_err());
    }
}
