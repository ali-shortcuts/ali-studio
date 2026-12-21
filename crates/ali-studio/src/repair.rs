//! Multi-round-15 Round AR: video repair, native Rust + ffmpeg.
//!
//! Probe a possibly-corrupt file (container boxes scanned in
//! Rust, ffprobe run tolerantly — its failure is data, not a
//! refusal), remux with error tolerance (stream copy first,
//! re-encode fallback labelled), fix audio sync offset/drift,
//! deinterlace, and convert fps. Every repair re-probes the
//! written file; unrecoverable input is refused by name with
//! what was found. Nothing is invented: a file with no
//! decodable stream stays broken and says so.

use crate::driver_common::{check_input_output, run_with_timeout, DriverError};
use crate::render_util::{inp, probe_media, run_ffmpeg, tail, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RepairRequest {
    /// probe | remux | sync | deinterlace | fps | full
    pub action: String,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub output: String,
    /// Audio shift in ms: positive delays audio, negative
    /// delays video (sync/full).
    #[serde(default)]
    pub offset_ms: i64,
    /// Audio drift correction: audio plays at this rate factor
    /// (1.0 = none; e.g. 0.999 for drift). 0 = 1.0.
    #[serde(default)]
    pub drift_factor: f64,
    /// yadif | bwdif | w3fdif (deinterlace/full; empty = yadif)
    #[serde(default)]
    pub deinterlace: String,
    /// Target fps (fps/full; 0 = keep).
    #[serde(default)]
    pub target_fps: f64,
    /// fps method: fps | minterpolate | blend (empty = fps)
    #[serde(default)]
    pub fps_method: String,
    /// Force re-encode in remux instead of stream copy.
    #[serde(default)]
    pub reencode: bool,
}

impl Default for RepairRequest {
    fn default() -> Self {
        Self {
            action: "full".into(), source: None, output: String::new(),
            offset_ms: 0, drift_factor: 0.0, deinterlace: String::new(),
            target_fps: 0.0, fps_method: String::new(), reencode: false,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RepairResult {
    pub action: String,
    pub source: String,
    pub output: String,
    pub container: String,
    pub file_bytes: u64,
    pub boxes: Vec<String>,
    pub issues: Vec<String>,
    pub recoverable: bool,
    pub method: String,
    pub duration_ms: u64,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub has_audio: bool,
    pub av_start_diff_ms: Option<i64>,
    pub verified: bool,
    pub notes: Vec<String>,
}

/// Pure MP4/MOV top-level box scan (type + offset), bounded.
pub fn scan_boxes(data: &[u8]) -> Vec<(String, u64, u64)> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos + 8 <= data.len() && out.len() < 64 {
        let size32 = u32::from_be_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]]) as u64;
        let kind = String::from_utf8_lossy(&data[pos + 4..pos + 8]).into_owned();
        if !kind.chars().all(|c| c.is_ascii_graphic() || c == ' ') {
            break;
        }
        let (size, header) = if size32 == 1 && pos + 16 <= data.len() {
            (u64::from_be_bytes(data[pos + 8..pos + 16].try_into().unwrap()), 16)
        } else if size32 == 0 {
            ((data.len() - pos) as u64, 8)
        } else {
            (size32, 8)
        };
        if size < header {
            break;
        }
        out.push((kind, pos as u64, size));
        if size == 0 || pos as u64 + size > data.len() as u64 {
            break;
        }
        pos += size as usize;
    }
    out
}

fn container_of(path: &Path, head: &[u8]) -> String {
    if head.len() >= 12 && &head[4..8] == b"ftyp" {
        let brand = String::from_utf8_lossy(&head[8..12]).trim().to_string();
        return format!("mp4/mov (brand {brand})");
    }
    if head.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
        return "matroska/webm (ebml)".into();
    }
    if head.len() >= 12 && &head[0..4] == b"RIFF" && &head[8..12] == b"AVI " {
        return "avi (riff)".into();
    }
    if head.first() == Some(&0x47) {
        return "mpeg-ts (sync byte)".into();
    }
    path.extension().and_then(|e| e.to_str()).unwrap_or("unknown").to_ascii_lowercase()
}

struct ProbeOut {
    ok: bool,
    value: Option<serde_json::Value>,
    err: String,
}

fn ffprobe_tolerant(path: &Path) -> ProbeOut {
    let args: Vec<String> = vec![
        "-v".into(), "error".into(),
        "-show_streams".into(), "-show_format".into(),
        "-of".into(), "json".into(),
        path.to_string_lossy().into_owned(),
    ];
    match run_with_timeout("ffprobe", &args, None, 120, None) {
        Ok((code, out, err)) => ProbeOut {
            ok: code == 0,
            value: serde_json::from_str(&out).ok(),
            err: tail(&err, 400),
        },
        Err(e) => ProbeOut { ok: false, value: None, err: format!("{e:?}") },
    }
}

fn av_start_diff_ms(v: &serde_json::Value) -> Option<i64> {
    let streams = v["streams"].as_array()?;
    let start = |kind: &str| -> Option<f64> {
        streams.iter()
            .find(|s| s["codec_type"].as_str() == Some(kind))
            .and_then(|s| s["start_time"].as_str())
            .and_then(|s| s.parse::<f64>().ok())
    };
    match (start("video"), start("audio")) {
        (Some(vv), Some(aa)) => Some(((aa - vv) * 1000.0).round() as i64),
        _ => None,
    }
}

fn diagnose(path: &Path) -> (Vec<String>, Vec<String>, bool, String, u64, ProbeOut) {
    let bytes = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let head = std::fs::read(path).unwrap_or_default();
    let container = container_of(path, &head);
    let boxes = scan_boxes(&head);
    let box_names: Vec<String> = boxes.iter()
        .map(|(k, off, size)| format!("{k}@{off}+{size}"))
        .collect();
    let mut issues = Vec::new();
    if bytes == 0 {
        issues.push("file is empty".into());
    }
    let is_mp4 = container.starts_with("mp4");
    if is_mp4 {
        let kinds: Vec<&str> = boxes.iter().map(|b| b.0.as_str()).collect();
        if !kinds.contains(&"moov") {
            issues.push("no moov box found in scan — index missing (truncated recording); ffmpeg alone cannot repair this (reference-file recovery would be needed)".into());
        }
        if !kinds.contains(&"mdat") {
            issues.push("no mdat box found — media data missing".into());
        }
        if let Some((k, off, size)) = boxes.last() {
            if off + size > bytes {
                issues.push(format!("last box {k} claims {} bytes past EOF — file truncated", off + size - bytes));
            }
        }
    }
    let probe = ffprobe_tolerant(path);
    let has_stream = probe.value.as_ref()
        .and_then(|v| v["streams"].as_array())
        .map(|s| !s.is_empty())
        .unwrap_or(false);
    if !probe.ok {
        issues.push(format!("ffprobe failed: {}", probe.err.trim()));
    } else if !has_stream {
        issues.push("ffprobe found no streams".into());
    }
    // Prep-lane proof: an MP4 whose moov is gone cannot be
    // repaired by ffmpeg alone (mdat is length-prefixed NALs
    // with no index; copy and re-encode both exit 183).
    // Reference-file (untrunc-style) recovery is a separate
    // feature; here it is honestly not recoverable.
    let moov_missing = is_mp4 && !boxes.iter().any(|b| b.0 == "moov");
    let recoverable = has_stream
        || container.starts_with("mpeg-ts")
        || (container.starts_with("matroska") && bytes > 1024);
    let _ = moov_missing;
    (box_names, issues, recoverable, container, bytes, probe)
}

fn out_path(req: &RepairRequest, src: &Path, action: &str) -> Result<PathBuf> {
    if req.output.trim().is_empty() {
        return Err(inp(format!("repair action {action:?} needs output")));
    }
    let out = PathBuf::from(req.output.trim());
    check_input_output(src, &out)?;
    if let Some(parent) = out.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .map_err(|e| inp(format!("create output dir {}: {e}", parent.display())))?;
    }
    Ok(out)
}

fn verify_out(out: &Path, r: &mut RepairResult) {
    if let Ok(info) = probe_media(out) {
        r.duration_ms = info.duration_ms;
        r.width = info.width;
        r.height = info.height;
        r.fps = info.fps;
        r.has_audio = info.has_audio;
        r.verified = info.duration_ms > 0 && info.width > 0;
    }
    let p = ffprobe_tolerant(out);
    if let Some(v) = &p.value {
        r.av_start_diff_ms = av_start_diff_ms(v);
    }
}

pub fn run_repair(req: &RepairRequest) -> Result<RepairResult> {
    let action = req.action.trim().to_ascii_lowercase();
    if !matches!(action.as_str(), "probe" | "remux" | "sync" | "deinterlace" | "fps" | "full") {
        return Err(inp(format!(
            "repair action {:?} unsupported (probe|remux|sync|deinterlace|fps|full)", req.action
        )));
    }
    let src_s = req.source.as_deref().filter(|s| !s.trim().is_empty())
        .ok_or_else(|| inp(format!("repair action {action:?} needs source")))?;
    let src = PathBuf::from(src_s.trim());
    if !src.is_file() {
        return Err(inp(format!("source not found: {}", src.display())));
    }
    let (boxes, issues, recoverable, container, bytes, probe) = diagnose(&src);
    let mut r = RepairResult {
        action: action.clone(),
        source: src.display().to_string(),
        container,
        file_bytes: bytes,
        boxes,
        issues,
        recoverable,
        ..Default::default()
    };
    if let Some(v) = &probe.value {
        r.av_start_diff_ms = av_start_diff_ms(v);
        if let Ok(info) = probe_media(&src) {
            r.duration_ms = info.duration_ms;
            r.width = info.width;
            r.height = info.height;
            r.fps = info.fps;
            r.has_audio = info.has_audio;
        }
    }
    if action == "probe" {
        r.verified = probe.ok;
        r.notes.push(if recoverable {
            "recoverable: streams or media data present — try remux".into()
        } else {
            "not recoverable by remux: no streams/media data found".into()
        });
        return Ok(r);
    }
    if !recoverable {
        return Err(DriverError::Unsupported(format!(
            "repair: {} has no recoverable streams/media data ({})",
            src.display(),
            if r.issues.is_empty() { "unknown damage".into() } else { r.issues.join("; ") }
        )));
    }
    let out = out_path(req, &src, &action)?;
    r.output = out.display().to_string();

    let deint = {
        let d = req.deinterlace.trim().to_ascii_lowercase();
        if d.is_empty() { "yadif".to_string() } else { d }
    };
    if !matches!(deint.as_str(), "yadif" | "bwdif" | "w3fdif") {
        return Err(inp(format!("deinterlace {:?} unsupported (yadif|bwdif|w3fdif)", req.deinterlace)));
    }
    let fps_method = {
        let m = req.fps_method.trim().to_ascii_lowercase();
        if m.is_empty() { "fps".to_string() } else { m }
    };
    if !matches!(fps_method.as_str(), "fps" | "minterpolate" | "blend") {
        return Err(inp(format!("fps_method {:?} unsupported (fps|minterpolate|blend)", req.fps_method)));
    }
    if req.target_fps != 0.0 && !(1.0..=240.0).contains(&req.target_fps) {
        return Err(inp(format!("target_fps {} outside 1..=240", req.target_fps)));
    }
    let drift = if req.drift_factor == 0.0 { 1.0 } else { req.drift_factor };
    if !(0.9..=1.1).contains(&drift) {
        return Err(inp(format!("drift_factor {drift} outside 0.9..=1.1 (use retime for speed changes)")));
    }
    if !(-60_000..=60_000).contains(&req.offset_ms) {
        return Err(inp(format!("offset_ms {} outside ±60000", req.offset_ms)));
    }

    let tolerant_in: Vec<String> = vec![
        "-y".into(), "-v".into(), "error".into(),
        "-err_detect".into(), "ignore_err".into(),
        "-fflags".into(), "+genpts+discardcorrupt".into(),
        "-i".into(), src.to_string_lossy().into_owned(),
    ];

    match action.as_str() {
        "remux" if !req.reencode => {
            let mut args = tolerant_in.clone();
            args.extend([
                "-map".into(), "0".into(),
                "-c".into(), "copy".into(),
                "-avoid_negative_ts".into(), "make_zero".into(),
            ]);
            if out.extension().and_then(|e| e.to_str()).unwrap_or_default().eq_ignore_ascii_case("mp4") {
                args.extend(["-movflags".into(), "+faststart".into()]);
            }
            args.push(out.to_string_lossy().into_owned());
            match run_ffmpeg(&args, "repair remux (stream copy)") {
                Ok(()) => {
                    r.method = "remux stream-copy (error-tolerant, genpts)".into();
                }
                Err(e) => {
                    r.notes.push(format!("stream-copy remux failed ({e:?}); fell back to re-encode"));
                    let mut args = tolerant_in.clone();
                    args.extend([
                        "-map".into(), "0:v:0".into(), "-map".into(), "0:a?".into(),
                        "-c:v".into(), "libx264".into(), "-preset".into(), "veryfast".into(),
                        "-crf".into(), "18".into(), "-pix_fmt".into(), "yuv420p".into(),
                        "-c:a".into(), "aac".into(), "-b:a".into(), "192k".into(),
                        "-avoid_negative_ts".into(), "make_zero".into(),
                        out.to_string_lossy().into_owned(),
                    ]);
                    run_ffmpeg(&args, "repair remux (re-encode fallback)")?;
                    r.method = "remux re-encode fallback (stream copy failed)".into();
                }
            }
        }
        _ => {
            // sync | deinterlace | fps | full | remux --reencode
            let mut vf: Vec<String> = Vec::new();
            let mut af: Vec<String> = Vec::new();
            let mut notes = Vec::new();
            if action == "deinterlace" || (action == "full" && !req.deinterlace.trim().is_empty()) {
                vf.push(format!("{deint}=mode=send_frame:parity=auto:deint=all"));
                notes.push(format!("deinterlaced with {deint} (all frames)"));
            }
            if (action == "fps" || action == "full") && req.target_fps > 0.0 {
                match fps_method.as_str() {
                    "minterpolate" => vf.push(format!(
                        "minterpolate=fps={}:mi_mode=mci:mc_mode=aobmc:me_mode=bidir:vsbmc=1",
                        req.target_fps
                    )),
                    "blend" => vf.push(format!("tblend=all_mode=average,fps={}", req.target_fps)),
                    _ => vf.push(format!("fps={}", req.target_fps)),
                }
                notes.push(format!("fps converted to {} via {fps_method}", req.target_fps));
            }
            if action == "fps" && req.target_fps <= 0.0 {
                return Err(inp("repair fps needs target_fps"));
            }
            // audio sync: offset + drift
            let mut audio_delay_ms = 0i64;
            let mut video_delay_ms = 0i64;
            if action == "sync" || action == "full" {
                if req.offset_ms > 0 {
                    audio_delay_ms = req.offset_ms;
                } else if req.offset_ms < 0 {
                    video_delay_ms = -req.offset_ms;
                }
                if (drift - 1.0).abs() > 1e-9 {
                    // Prep-lane proof: asetpts rescale + async
                    // fixes drift (10.199s -> 10.005s); async
                    // alone barely helps, atempo shifts pitch.
                    af.push(format!("asetpts=PTS/{drift:.6},aresample=48000:async=1000:first_pts=0"));
                    notes.push(format!("audio drift corrected by factor {drift} (asetpts rescale + aresample async, pitch preserved)"));
                } else {
                    af.push("aresample=48000:async=1000:first_pts=0".into());
                }
                if req.offset_ms != 0 {
                    notes.push(format!("A/V offset shifted by {} ms", req.offset_ms));
                }
            }
            if video_delay_ms > 0 {
                vf.push(format!("setpts=PTS+{:.3}/TB", video_delay_ms as f64 / 1000.0));
            }
            if audio_delay_ms > 0 {
                af.push(format!("adelay={audio_delay_ms}:all=1"));
            }
            let mut args = tolerant_in.clone();
            args.extend(["-map".into(), "0:v:0".into(), "-map".into(), "0:a?".into()]);
            if !vf.is_empty() {
                args.extend(["-vf".into(), vf.join(",")]);
            }
            args.extend([
                "-c:v".into(), "libx264".into(), "-preset".into(), "veryfast".into(),
                "-crf".into(), "18".into(), "-pix_fmt".into(), "yuv420p".into(),
            ]);
            if !af.is_empty() {
                args.extend(["-af".into(), af.join(",")]);
            }
            args.extend([
                "-c:a".into(), "aac".into(), "-b:a".into(), "192k".into(),
                "-avoid_negative_ts".into(), "make_zero".into(),
                out.to_string_lossy().into_owned(),
            ]);
            run_ffmpeg(&args, "repair re-encode")?;
            r.method = format!("re-encode ({action})");
            r.notes.extend(notes);
        }
    }
    verify_out(&out, &mut r);
    if !r.verified {
        return Err(DriverError::NotMeasured(format!(
            "repair wrote {} but re-probe could not verify a playable video", out.display()
        )));
    }
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn box_scan_and_truncation() {
        let mut data = Vec::new();
        data.extend(16u32.to_be_bytes());
        data.extend(b"ftypisom");
        data.extend([0u8; 4]);
        data.extend(100u32.to_be_bytes());
        data.extend(b"mdat");
        data.extend([0u8; 10]);
        let boxes = scan_boxes(&data);
        assert_eq!(boxes.len(), 2);
        assert_eq!(boxes[0].0, "ftyp");
        assert_eq!(boxes[1].0, "mdat");
        assert!(boxes[1].1 + boxes[1].2 > data.len() as u64);
        assert!(scan_boxes(&[0xFF; 32]).is_empty());
    }

    #[test]
    fn bad_action_and_missing_source() {
        let r = run_repair(&RepairRequest { action: "magic".into(), ..Default::default() });
        assert!(format!("{:?}", r.unwrap_err()).contains("unsupported"));
        let r = run_repair(&RepairRequest { action: "probe".into(), ..Default::default() });
        assert!(format!("{:?}", r.unwrap_err()).contains("needs source"));
    }
}
