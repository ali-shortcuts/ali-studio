//! Multi-round-15 Round AQ: live stream studio, native Rust.
//!
//! Caller scenes (camera/screen/media/title/countdown/BRB) with
//! caller overlays are composited locally into a recordable MP4
//! (the rehearsal / local record). The RTMP side is a *plan
//! only*: a validated ffmpeg command template with a
//! `<STREAM_KEY>` placeholder. No stream key is accepted,
//! stored or printed, and nothing is ever streamed from here —
//! going live stays the owner's explicit act with their key.
//! Camera/screen scenes without a caller source render a
//! labelled placeholder (capture itself lives in `capture`).

use crate::driver_common::DriverError;
use crate::frameio;
use crate::raster::{check_canvas, encode_rgba, Canvas};
use crate::render_util::{inp, probe_media, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LiveScene {
    pub name: String,
    /// camera | screen | media | title | countdown | brb
    #[serde(default)]
    pub kind: String,
    /// Caller video/image for camera/screen/media scenes.
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub subtitle: String,
    /// Scene length; 0 = split the remaining duration evenly.
    #[serde(default)]
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LiveOverlay {
    pub text: String,
    /// lower-third | ticker | top-left | top-right | bug
    #[serde(default)]
    pub position: String,
    #[serde(default)]
    pub start_ms: u64,
    /// 0 = until the end.
    #[serde(default)]
    pub end_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LiveStreamRequest {
    /// scenes | overlays | countdown | rtmp-plan | record | full
    pub action: String,
    #[serde(default)]
    pub output: String,
    #[serde(default)]
    pub scenes: Vec<LiveScene>,
    #[serde(default)]
    pub overlays: Vec<LiveOverlay>,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub host: String,
    /// Countdown length for the countdown action/scene (0 = 5 s).
    #[serde(default)]
    pub countdown_s: u32,
    /// RTMP ingest base URL for the plan (no key; a key in the
    /// URL is refused). Empty = labelled placeholder host.
    #[serde(default)]
    pub rtmp_url: String,
    /// Must stay empty: keys are never accepted here.
    #[serde(default)]
    pub stream_key: String,
    /// Video bitrate kbps for the plan (0 = 4500).
    #[serde(default)]
    pub bitrate_kbps: u32,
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

impl Default for LiveStreamRequest {
    fn default() -> Self {
        Self {
            action: "full".into(), output: String::new(),
            scenes: Vec::new(), overlays: Vec::new(),
            title: String::new(), host: String::new(),
            countdown_s: 0, rtmp_url: String::new(),
            stream_key: String::new(), bitrate_kbps: 0,
            width: 0, height: 0, duration_ms: 0, fps: 0,
            fa_digits: false,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LiveStreamResult {
    pub action: String,
    pub output: String,
    pub duration_ms: u64,
    pub scenes: u32,
    pub scene_names: Vec<String>,
    pub overlays: u32,
    pub placeholder_scenes: u32,
    pub countdown_s: u32,
    /// RTMP plan lines (template only, key placeholder).
    pub rtmp_plan: Vec<String>,
    pub bitrate_kbps: u32,
    pub verified: bool,
    pub notes: Vec<String>,
}

/// Pure: refuse anything that looks like an embedded stream key.
/// A plan carries `<STREAM_KEY>`; a real key is the owner's.
pub fn validate_rtmp_url(url: &str) -> Result<String> {
    let u = url.trim();
    if u.is_empty() {
        return Ok("rtmp://<INGEST_HOST>/live".into());
    }
    if !(u.starts_with("rtmp://") || u.starts_with("rtmps://")) {
        return Err(inp(format!("rtmp_url must start rtmp:// or rtmps://: {u:?}")));
    }
    if u.contains(char::is_whitespace) {
        return Err(inp("rtmp_url contains whitespace"));
    }
    // Path deeper than /app (one segment) usually embeds the key.
    let after_scheme = u.split("://").nth(1).unwrap_or_default();
    let segments: Vec<&str> = after_scheme.split('/').filter(|s| !s.is_empty()).collect();
    if segments.len() > 2 {
        return Err(DriverError::Unsupported(
            "rtmp_url looks like it embeds a stream key (path deeper than /app); pass only the ingest base — keys are never accepted or stored here".into(),
        ));
    }
    if u.contains('@') {
        return Err(DriverError::Unsupported(
            "rtmp_url contains credentials; pass only the ingest base — keys are never accepted here".into(),
        ));
    }
    Ok(u.trim_end_matches('/').to_string())
}

/// Pure RTMP command template (plan only, never executed here).
pub fn rtmp_plan(url: &str, bitrate_kbps: u32, width: u32, height: u32, fps: u32) -> Vec<String> {
    let keyint = (fps.max(1) * 2).to_string();
    vec![
        format!("# Ali Studio RTMP plan — template only, nothing was streamed"),
        format!("# Replace <STREAM_KEY> yourself at go-live; the key never enters Ali Studio."),
        format!(
            "ffmpeg -re -i <LOCAL_RECORD_OR_CAPTURE> -c:v libx264 -preset veryfast -profile:v high -b:v {bitrate_kbps}k -maxrate {bitrate_kbps}k -bufsize {}k -pix_fmt yuv420p -g {keyint} -keyint_min {keyint} -sc_threshold 0 -r {fps} -s {width}x{height} -c:a aac -b:a 160k -ar 48000 -ac 2 -f flv {url}/<STREAM_KEY>",
            bitrate_kbps * 2
        ),
        format!("# keyframe interval {keyint} frames (2 s, sc_threshold 0), CBR video {bitrate_kbps} kbps + AAC 160 kbps; ffmpeg RTMP has no auto-reconnect — supervise/restart the process on drop"),
    ]
}

/// Pure scene timing: explicit durations win; zero-duration
/// scenes split what remains of the total evenly.
pub fn scene_spans(scenes: &[LiveScene], total_ms: u64) -> Vec<(u64, u64)> {
    let explicit: u64 = scenes.iter().map(|s| s.duration_ms).sum();
    let zeros = scenes.iter().filter(|s| s.duration_ms == 0).count() as u64;
    let each = if zeros > 0 {
        total_ms.saturating_sub(explicit) / zeros
    } else { 0 };
    let mut spans = Vec::new();
    let mut t = 0u64;
    for s in scenes {
        let d = if s.duration_ms > 0 { s.duration_ms } else { each.max(1) };
        spans.push((t, t + d));
        t += d;
    }
    spans
}

fn fa_num(n: u64, fa: bool) -> String {
    let s = n.to_string();
    if !fa { return s; }
    s.chars().map(|c| match c {
        '0'..='9' => char::from_u32(0x06F0 + c as u32 - '0' as u32).unwrap_or(c),
        _ => c,
    }).collect()
}

fn gradient(c: &mut Canvas, top: [u8; 3], bottom: [u8; 3]) {
    for y in 0..c.h {
        let f = y as f32 / c.h.max(1) as f32;
        let col = [
            (top[0] as f32 + (bottom[0] as f32 - top[0] as f32) * f) as u8,
            (top[1] as f32 + (bottom[1] as f32 - top[1] as f32) * f) as u8,
            (top[2] as f32 + (bottom[2] as f32 - top[2] as f32) * f) as u8,
        ];
        c.rect(0.0, y as f32, c.w as f32, y as f32 + 1.0, col, 1.0);
    }
}

struct SceneMedia {
    frames: Option<frameio::ClipFrames>,
    image: Option<Vec<u8>>,
}

fn load_scene_media(scene: &LiveScene, w: u32, h: u32) -> SceneMedia {
    if scene.source.trim().is_empty() {
        return SceneMedia { frames: None, image: None };
    }
    let p = Path::new(scene.source.trim());
    if !p.is_file() {
        return SceneMedia { frames: None, image: None };
    }
    let ext = p.extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase();
    if matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp" | "bmp") {
        let img = frameio::decode_rgba_image(p, w, h).ok();
        return SceneMedia { frames: None, image: img };
    }
    let frames = frameio::decode_clip(p, w, h).ok();
    SceneMedia { frames, image: None }
}

pub fn run_live_stream(req: &LiveStreamRequest) -> Result<LiveStreamResult> {
    let action = req.action.trim().to_ascii_lowercase();
    if !matches!(action.as_str(), "scenes" | "overlays" | "countdown" | "rtmp-plan" | "record" | "full") {
        return Err(inp(format!(
            "live-stream action {:?} unsupported (scenes|overlays|countdown|rtmp-plan|record|full)",
            req.action
        )));
    }
    if !req.stream_key.trim().is_empty() {
        return Err(DriverError::Unsupported(
            "stream keys are never accepted, stored or printed by Ali Studio; the RTMP plan carries a <STREAM_KEY> placeholder for the owner to fill at go-live".into(),
        ));
    }
    let (w, h, total_ms, fps) = check_canvas(req.width, req.height, req.duration_ms, req.fps)?;
    let bitrate = if req.bitrate_kbps == 0 { 4500 } else { req.bitrate_kbps };
    if !(500..=20000).contains(&bitrate) {
        return Err(inp(format!("bitrate_kbps {bitrate} outside 500..=20000")));
    }
    let url = validate_rtmp_url(&req.rtmp_url)?;
    let countdown_s = if req.countdown_s == 0 { 5 } else { req.countdown_s.min(600) };

    let mut scenes = req.scenes.clone();
    if action == "countdown" && scenes.is_empty() {
        scenes.push(LiveScene {
            name: "countdown".into(), kind: "countdown".into(),
            title: if req.title.is_empty() { "Starting soon".into() } else { req.title.clone() },
            duration_ms: countdown_s as u64 * 1000,
            ..Default::default()
        });
    }
    if scenes.is_empty() && action != "rtmp-plan" {
        return Err(inp(
            "live-stream needs caller scenes[] (camera/screen/media/title/countdown/brb); scenes are never invented",
        ));
    }
    for s in &scenes {
        let k = s.kind.trim().to_ascii_lowercase();
        if !k.is_empty() && !matches!(k.as_str(), "camera" | "screen" | "media" | "title" | "countdown" | "brb") {
            return Err(inp(format!("scene {:?} kind {:?} unsupported (camera|screen|media|title|countdown|brb)", s.name, s.kind)));
        }
    }
    let total = if action == "countdown" {
        countdown_s as u64 * 1000
    } else if scenes.iter().any(|s| s.duration_ms > 0) && req.duration_ms == 0 {
        scenes.iter().map(|s| s.duration_ms).sum::<u64>().max(500)
    } else {
        total_ms
    };
    let spans = scene_spans(&scenes, total);
    let plan = rtmp_plan(&url, bitrate, w, h, fps);
    let mut notes = vec![
        "local record/rehearsal only — nothing was streamed; RTMP is a plan template with <STREAM_KEY> placeholder".into(),
    ];

    if action == "rtmp-plan" {
        return Ok(LiveStreamResult {
            action, scenes: scenes.len() as u32,
            scene_names: scenes.iter().map(|s| s.name.clone()).collect(),
            overlays: req.overlays.len() as u32,
            countdown_s, rtmp_plan: plan, bitrate_kbps: bitrate,
            verified: true, notes, ..Default::default()
        });
    }

    if req.output.trim().is_empty() {
        return Err(inp(format!("live-stream action {action:?} needs output")));
    }
    let out = PathBuf::from(req.output.trim());
    if let Some(parent) = out.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .map_err(|e| inp(format!("create output dir {}: {e}", parent.display())))?;
    }
    let media: Vec<SceneMedia> = scenes.iter().map(|s| load_scene_media(s, w, h)).collect();
    let placeholders = scenes.iter().zip(&media)
        .filter(|(s, m)| {
            matches!(s.kind.trim().to_ascii_lowercase().as_str(), "camera" | "screen" | "media")
                && m.frames.is_none() && m.image.is_none()
        })
        .count() as u32;
    if placeholders > 0 {
        notes.push(format!(
            "{placeholders} camera/screen/media scene(s) had no caller source — labelled placeholder rendered (capture lives in the capture tool)"
        ));
    }
    let frames_total = ((total * fps as u64) / 1000).max(1) as u32;
    let title = req.title.clone();
    let host = req.host.clone();
    let overlays = req.overlays.clone();
    let fa = req.fa_digits;
    let audio_src = scenes.iter()
        .map(|s| s.source.trim().to_string())
        .find(|s| !s.is_empty() && Path::new(s).is_file()
            && !matches!(Path::new(s).extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase().as_str(),
                "png" | "jpg" | "jpeg" | "webp" | "bmp"));
    // Encode silent first, then mux caller audio padded to
    // the full record length (encode_rgba's -shortest would
    // cut a 9 s record to a 4 s camera clip and break the pipe).
    let silent_out = if audio_src.is_some() {
        out.with_extension("silent.mp4")
    } else { out.clone() };
    encode_rgba(&silent_out, w, h, fps, frames_total, false, "", None, |fi| {
        let t_ms = fi as u64 * 1000 / fps as u64;
        let idx = spans.iter().position(|&(a, b)| t_ms >= a && t_ms < b)
            .unwrap_or(spans.len().saturating_sub(1));
        let scene = &scenes[idx];
        let (s0, s1) = spans[idx];
        let local = t_ms.saturating_sub(s0);
        let span = (s1 - s0).max(1);
        let kind = scene.kind.trim().to_ascii_lowercase();
        let mut c = Canvas::new(w, h, [10, 12, 24, 255]);
        let m = &media[idx];
        if let Some(clip) = &m.frames {
            let src_fps = if clip.fps > 0.0 { clip.fps } else { 30.0 };
            let fi_src = ((local as f64 / 1000.0) * src_fps) as usize % clip.frames.len().max(1);
            let rgb = &clip.frames[fi_src.min(clip.frames.len() - 1)];
            let mut base = Canvas::from_rgb(clip.width, clip.height, rgb);
            // cover-fit blit
            c.blit_rgba(&base.px.clone(), clip.width, clip.height, 0.0, 0.0, w as f32, h as f32, "cover", 1.0, 0.0, 0.0, 1.0);
            let _ = &mut base;
        } else if let Some(img) = &m.image {
            c.blit_rgba(img, w, h, 0.0, 0.0, w as f32, h as f32, "cover", 1.0, 0.0, 0.0, 1.0);
        } else {
            let (top, bottom) = match kind.as_str() {
                "brb" => ([38, 24, 64], [12, 8, 28]),
                "countdown" => ([64, 24, 24], [20, 8, 12]),
                "screen" => ([16, 42, 64], [8, 16, 28]),
                _ => ([18, 28, 58], [8, 10, 24]),
            };
            gradient(&mut c, top, bottom);
            // subtle moving bars so placeholders read as live
            let shift = (t_ms / 40) as f32 % (w as f32 / 6.0);
            for i in 0..6 {
                let x = i as f32 * w as f32 / 6.0 + shift - w as f32 / 6.0;
                c.rect(x, 0.0, x + w as f32 / 24.0, h as f32, [255, 255, 255], 0.04);
            }
        }
        let cx = w as f32 / 2.0;
        let scene_title = if !scene.title.is_empty() { scene.title.clone() }
            else if !scene.name.is_empty() { scene.name.clone() }
            else { title.clone() };
        match kind.as_str() {
            "countdown" => {
                let remain = span.saturating_sub(local);
                let secs = (remain + 999) / 1000;
                c.text(&scene_title, cx, h as f32 * 0.30, h as f32 * 0.07, [255, 255, 255]);
                let pulse = 1.0 + 0.08 * ((local % 1000) as f32 / 1000.0);
                c.disc(cx, h as f32 * 0.58, h as f32 * 0.17 * pulse, [220, 60, 60], 0.9);
                c.text(&fa_num(secs, fa), cx, h as f32 * 0.58, h as f32 * 0.20, [255, 255, 255]);
            }
            "brb" => {
                c.text(if scene_title.is_empty() { "Be right back" } else { &scene_title },
                    cx, h as f32 * 0.44, h as f32 * 0.09, [255, 255, 255]);
                c.text(if scene.subtitle.is_empty() { "We will be right back" } else { &scene.subtitle },
                    cx, h as f32 * 0.58, h as f32 * 0.05, [200, 210, 255]);
            }
            "title" => {
                c.text(&scene_title, cx, h as f32 * 0.44, h as f32 * 0.10, [255, 255, 255]);
                if !scene.subtitle.is_empty() {
                    c.text(&scene.subtitle, cx, h as f32 * 0.60, h as f32 * 0.05, [200, 210, 255]);
                }
            }
            _ => {
                if m.frames.is_none() && m.image.is_none() {
                    let label = match kind.as_str() {
                        "camera" => "CAMERA",
                        "screen" => "SCREEN",
                        _ => "MEDIA",
                    };
                    c.ring(cx, h as f32 * 0.42, h as f32 * 0.13, 4.0, [255, 255, 255], 0.8);
                    c.text(label, cx, h as f32 * 0.42, h as f32 * 0.05, [255, 255, 255]);
                    c.text("placeholder — no caller source", cx, h as f32 * 0.62, h as f32 * 0.035, [180, 190, 220]);
                }
            }
        }
        // LIVE bug + scene name
        c.rounded_rect(18.0, 16.0, 118.0, 52.0, 8.0, [210, 40, 40], 0.95);
        c.text("LIVE", 68.0, 34.0, 22.0, [255, 255, 255]);
        if !scene.name.is_empty() {
            c.text(&scene.name, w as f32 - 130.0, 34.0, 20.0, [255, 255, 255]);
        }
        // overlays
        for ov in &overlays {
            if t_ms < ov.start_ms || (ov.end_ms > 0 && t_ms >= ov.end_ms) || ov.text.trim().is_empty() {
                continue;
            }
            match ov.position.trim().to_ascii_lowercase().as_str() {
                "ticker" => {
                    c.rect(0.0, h as f32 - 44.0, w as f32, h as f32, [12, 12, 20], 0.92);
                    let tw = c.text_width(&ov.text, 24.0);
                    let x = w as f32 - ((t_ms as f32 * 0.12) % (w as f32 + tw));
                    c.text(&ov.text, x + tw / 2.0, h as f32 - 22.0, 24.0, [255, 220, 120]);
                }
                "top-left" => {
                    c.rounded_rect(16.0, 64.0, 16.0 + c.text_width(&ov.text, 24.0) + 36.0, 104.0, 8.0, [10, 14, 30], 0.85);
                    c.text(&ov.text, 34.0 + c.text_width(&ov.text, 24.0) / 2.0, 84.0, 24.0, [255, 255, 255]);
                }
                "top-right" | "bug" => {
                    let tw = c.text_width(&ov.text, 24.0);
                    c.rounded_rect(w as f32 - tw - 52.0, 64.0, w as f32 - 16.0, 104.0, 8.0, [10, 14, 30], 0.85);
                    c.text(&ov.text, w as f32 - 34.0 - tw / 2.0, 84.0, 24.0, [255, 255, 255]);
                }
                _ => {
                    // lower-third
                    let y = h as f32 * 0.80;
                    c.rect(0.0, y, w as f32 * 0.62, y + h as f32 * 0.11, [16, 20, 44], 0.92);
                    c.rect(0.0, y, 8.0, y + h as f32 * 0.11, [255, 180, 40], 1.0);
                    let tw = c.text_width(&ov.text, h as f32 * 0.045);
                    c.text(&ov.text, 28.0 + tw / 2.0, y + h as f32 * 0.055, h as f32 * 0.045, [255, 255, 255]);
                }
            }
        }
        if !host.is_empty() && kind != "countdown" {
            let tw = c.text_width(&host, 22.0);
            c.rounded_rect(16.0, h as f32 - 96.0, 52.0 + tw, h as f32 - 58.0, 8.0, [10, 14, 30], 0.8);
            c.text(&host, 34.0 + tw / 2.0, h as f32 - 77.0, 22.0, [255, 255, 255]);
        }
        c.px
    })?;
    if let Some(src) = &audio_src {
        let total_s = format!("{:.3}", total as f64 / 1000.0);
        let status = std::process::Command::new("ffmpeg")
            .args(["-y", "-v", "error",
                "-i", &silent_out.to_string_lossy(),
                "-i", src,
                "-map", "0:v", "-map", "1:a?",
                "-c:v", "copy",
                "-af", "apad", "-t", &total_s,
                "-c:a", "aac", "-b:a", "160k", "-ar", "48000",
                &out.to_string_lossy()])
            .status()
            .map_err(|e| DriverError::MissingTool(format!("ffmpeg spawn: {e}")))?;
        let _ = std::fs::remove_file(&silent_out);
        if !status.success() {
            return Err(DriverError::FfmpegError(format!(
                "ffmpeg audio mux exit {}", status.code().unwrap_or(-1))));
        }
        notes.push(format!("audio carried from caller source {src}, padded to record length"));
    }
    let info = probe_media(&out)?;
    let verified = info.duration_ms > 0
        && (info.duration_ms as i64 - total as i64).abs() <= 400;
    Ok(LiveStreamResult {
        action,
        output: out.display().to_string(),
        duration_ms: info.duration_ms,
        scenes: scenes.len() as u32,
        scene_names: scenes.iter().map(|s| s.name.clone()).collect(),
        overlays: req.overlays.len() as u32,
        placeholder_scenes: placeholders,
        countdown_s,
        rtmp_plan: if req.action.trim().eq_ignore_ascii_case("full") { plan } else { Vec::new() },
        bitrate_kbps: bitrate,
        verified,
        notes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rtmp_url_key_refused() {
        assert!(validate_rtmp_url("rtmp://a.rtmp.youtube.com/live2").is_ok());
        assert!(validate_rtmp_url("rtmp://a.rtmp.youtube.com/live2/SECRETKEY123").is_err());
        assert!(validate_rtmp_url("https://example.com/live").is_err());
        assert_eq!(validate_rtmp_url("").unwrap(), "rtmp://<INGEST_HOST>/live");
        let plan = rtmp_plan("rtmp://h/live", 4500, 1280, 720, 30);
        assert!(plan.iter().any(|l| l.contains("<STREAM_KEY>") && l.contains("-g 60")));
    }

    #[test]
    fn scene_spans_split() {
        let scenes = vec![
            LiveScene { duration_ms: 2000, ..Default::default() },
            LiveScene::default(),
            LiveScene::default(),
        ];
        assert_eq!(scene_spans(&scenes, 8000), vec![(0, 2000), (2000, 5000), (5000, 8000)]);
    }

    #[test]
    fn key_and_no_scenes_refused() {
        let r = run_live_stream(&LiveStreamRequest {
            action: "full".into(), stream_key: "abc".into(), ..Default::default()
        });
        assert!(format!("{:?}", r.unwrap_err()).contains("never accepted"));
        let r = run_live_stream(&LiveStreamRequest {
            action: "record".into(), output: "/tmp/x.mp4".into(), ..Default::default()
        });
        assert!(format!("{:?}", r.unwrap_err()).contains("caller scenes"));
    }
}
