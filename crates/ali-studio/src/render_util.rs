//! Shared media probing / ffmpeg execution for the multi-round-4
//! HDR, retime and scale modules. Colour metadata is parsed from
//! ffprobe JSON here because the older `MediaReport` deliberately
//! carries only dimensions/duration/codecs.

use crate::driver_common::{check_input_output, run_with_timeout, DriverError};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub type Result<T> = std::result::Result<T, DriverError>;

pub fn inp(m: impl Into<String>) -> DriverError {
    DriverError::Input(m.into())
}

pub const TIMEOUT: u64 = 1800;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MediaInfo {
    pub path: String,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u64,
    pub fps: f64,
    pub codec: String,
    pub profile: String,
    pub pix_fmt: String,
    pub bit_depth: u32,
    pub color_range: String,
    pub color_space: String,
    pub color_transfer: String,
    pub color_primaries: String,
    pub has_audio: bool,
    pub audio_codec: String,
    pub nb_frames: Option<u64>,
    pub mastering_display: bool,
    pub mastering_max_luminance: Option<f64>,
    pub mastering_min_luminance: Option<f64>,
    pub max_cll: Option<u64>,
    pub max_fall: Option<u64>,
}

impl MediaInfo {
    pub fn is_hdr(&self) -> bool {
        matches!(
            self.color_transfer.as_str(),
            "smpte2084" | "arib-std-b67"
        ) || self.mastering_display
            || self.max_cll.is_some()
    }
    pub fn hdr_kind(&self) -> &'static str {
        match self.color_transfer.as_str() {
            "smpte2084" => "HDR10/PQ",
            "arib-std-b67" => "HLG",
            _ if self.mastering_display || self.max_cll.is_some() => {
                "HDR metadata (transfer not PQ/HLG)"
            }
            _ => "SDR",
        }
    }
}

fn rational(v: Option<&serde_json::Value>) -> Option<f64> {
    // ffprobe rationals can be "0/0", negative, or (crafted)
    // "inf"/"NaN"/overflowing; only finite results are real.
    let s = v?.as_str()?;
    let value = if let Some((a, b)) = s.split_once('/') {
        let a: f64 = a.parse().ok()?;
        let b: f64 = b.parse().ok()?;
        if b == 0.0 || !a.is_finite() || !b.is_finite() {
            return None;
        }
        a / b
    } else {
        s.parse().ok()?
    };
    value.is_finite().then_some(value)
}

fn finite_nonnegative(v: Option<f64>) -> Option<f64> {
    v.filter(|x| x.is_finite() && *x >= 0.0)
}

fn bit_depth(pix_fmt: &str) -> u32 {
    // Depth digits must be a depth marker, not part of the format
    // name: nv12/nv16 are 8-bit (12/16 are chroma layout), while
    // yuv420p10le, gray12le and p010le/p016le carry real depth.
    if pix_fmt.is_empty() {
        return 0;
    }
    if matches!(pix_fmt, "rgb48le" | "rgb48be" | "bgr48le" | "bgr48be"
        | "rgba64le" | "rgba64be" | "bgra64le" | "bgra64be")
    {
        return 16;
    }
    for depth in [16u32, 14, 12, 10, 9] {
        let markers = [
            format!("p{depth}"),
            format!("{depth}le"),
            format!("{depth}be"),
        ];
        if markers.iter().any(|m| pix_fmt.contains(m.as_str())) {
            return depth;
        }
    }
    8
}

/// A bare leading-dash filename would be parsed by ffmpeg/ffprobe
/// as an option in positional position; `./-name` is the same file.
fn dash_safe(path: &Path) -> String {
    let s = path.to_string_lossy().into_owned();
    if s.starts_with('-') && !s.contains(['/', '\\']) {
        format!("./{s}")
    } else {
        s
    }
}

pub fn probe_media(path: &Path) -> Result<MediaInfo> {
    if !path.is_file() {
        return Err(inp(format!("source not found: {}", path.display())));
    }
    let args: Vec<String> = vec![
        "-v".into(),
        "error".into(),
        "-show_streams".into(),
        "-show_format".into(),
        "-of".into(),
        "json".into(),
        dash_safe(path),
    ];
    let (code, out, err) = run_with_timeout("ffprobe", &args, None, 120, None)?;
    if code != 0 {
        return Err(DriverError::FfmpegError(format!(
            "ffprobe {} exit {code}: {}",
            path.display(),
            tail(&err, 500)
        )));
    }
    let v: serde_json::Value = serde_json::from_str(&out)
        .map_err(|e| DriverError::FfmpegError(format!("ffprobe JSON: {e}")))?;
    let streams = v["streams"].as_array().cloned().unwrap_or_default();
    // Attached pictures (album art in audio files) are video-typed
    // streams but are not a video track.
    let video = streams
        .iter()
        .find(|s| {
            s["codec_type"].as_str() == Some("video")
                && s["disposition"]["attached_pic"].as_u64() != Some(1)
        })
        .ok_or_else(|| {
            DriverError::Unsupported(format!("no video stream in {}", path.display()))
        })?;
    let audio = streams
        .iter()
        .find(|s| s["codec_type"].as_str() == Some("audio"));
    let get = |k: &str| video[k].as_str().unwrap_or_default().to_string();
    let duration_s = finite_nonnegative(
        video["duration"].as_str().and_then(|s| s.parse::<f64>().ok()),
    )
    .or_else(|| {
        finite_nonnegative(
            v["format"]["duration"].as_str().and_then(|s| s.parse::<f64>().ok()),
        )
    })
    .unwrap_or(0.0);
    let fps = rational(video.get("avg_frame_rate"))
        .filter(|f| *f > 0.0)
        .or_else(|| rational(video.get("r_frame_rate")).filter(|f| *f > 0.0))
        .unwrap_or(0.0);
    let pix_fmt = get("pix_fmt");
    let mut info = MediaInfo {
        path: path.display().to_string(),
        // Saturate instead of truncating a crafted >u32 dimension.
        width: video["width"].as_u64().unwrap_or(0).min(u32::MAX as u64) as u32,
        height: video["height"].as_u64().unwrap_or(0).min(u32::MAX as u64) as u32,
        duration_ms: (duration_s * 1000.0).round() as u64,
        fps,
        codec: get("codec_name"),
        profile: get("profile"),
        bit_depth: bit_depth(&pix_fmt),
        pix_fmt,
        color_range: get("color_range"),
        color_space: get("color_space"),
        color_transfer: get("color_transfer"),
        color_primaries: get("color_primaries"),
        has_audio: audio.is_some(),
        audio_codec: audio
            .and_then(|a| a["codec_name"].as_str())
            .unwrap_or_default()
            .to_string(),
        nb_frames: video["nb_frames"]
            .as_str()
            .and_then(|s| s.parse::<u64>().ok()),
        ..Default::default()
    };
    // Mastering-display / content-light SEI lives in frame side
    // data, not stream entries. One frame is enough; failure to
    // read it leaves the fields empty rather than inventing them.
    let args: Vec<String> = vec![
        "-v".into(),
        "error".into(),
        "-select_streams".into(),
        "v:0".into(),
        "-show_frames".into(),
        "-read_intervals".into(),
        "%+#1".into(),
        "-of".into(),
        "json".into(),
        dash_safe(path),
    ];
    if let Ok((0, out, _)) = run_with_timeout("ffprobe", &args, None, 120, None) {
        if let Ok(fv) = serde_json::from_str::<serde_json::Value>(&out) {
            if let Some(list) = fv["frames"][0]["side_data_list"].as_array() {
                for item in list {
                    match item["side_data_type"].as_str().unwrap_or_default() {
                        "Mastering display metadata" => {
                            info.mastering_display = true;
                            info.mastering_max_luminance =
                                finite_nonnegative(rational(item.get("max_luminance")));
                            info.mastering_min_luminance =
                                finite_nonnegative(rational(item.get("min_luminance")));
                        }
                        "Content light level metadata" => {
                            // ffprobe emits these as numbers on some
                            // builds and strings on others.
                            let as_u64 = |v: &serde_json::Value| {
                                v.as_u64().or_else(|| {
                                    v.as_str().and_then(|t| t.parse::<u64>().ok())
                                })
                            };
                            info.max_cll = as_u64(&item["max_content"]);
                            info.max_fall = as_u64(&item["max_average"]);
                        }
                        _ => {}
                    }
                }
            }
        }
    }
    Ok(info)
}

pub fn tail(s: &str, n: usize) -> String {
    s.chars()
        .rev()
        .take(n)
        .collect::<String>()
        .chars()
        .rev()
        .collect()
}

pub fn require_filter(name: &str, feature: &str) -> Result<()> {
    if crate::decorate::ffmpeg_has_filter(name) {
        Ok(())
    } else {
        Err(DriverError::MissingTool(format!(
            "{feature}: this ffmpeg build has no {name} filter"
        )))
    }
}

pub fn source_path(source: &Option<String>, action: &str) -> Result<PathBuf> {
    let s = source
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| inp(format!("action {action:?} needs source")))?;
    let p = PathBuf::from(s);
    if !p.is_file() {
        return Err(inp(format!("source not found: {}", p.display())));
    }
    Ok(p)
}

pub fn output_path(source: &Path, output: &str, action: &str) -> Result<PathBuf> {
    if output.trim().is_empty() {
        return Err(inp(format!("action {action:?} needs output")));
    }
    let out = PathBuf::from(output);
    if out.is_dir() {
        return Err(inp(format!(
            "output {} is an existing directory", out.display())));
    }
    check_input_output(source, &out)?;
    if let Some(parent) = out.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .map_err(|e| inp(format!("create output dir {}: {e}", parent.display())))?;
    }
    Ok(out)
}

pub fn run_ffmpeg(args: &[String], what: &str) -> Result<()> {
    let (code, _out, err) = run_with_timeout("ffmpeg", args, None, TIMEOUT, None)?;
    if code != 0 {
        return Err(DriverError::FfmpegError(format!(
            "ffmpeg {what} exit {code}: {}",
            tail(&err, 800)
        )));
    }
    Ok(())
}

/// Standard encode tail: video codec/pix_fmt are caller-chosen;
/// audio is re-encoded AAC when present (optionally filtered),
/// dropped when `audio_filter` is None and `keep_audio` false.
pub fn encode_args(
    source: &Path,
    video_filter: &str,
    video_codec: &str,
    pix_fmt: &str,
    extra_video: &[String],
    has_audio: bool,
    audio_filter: Option<&str>,
    keep_audio: bool,
    output: &Path,
) -> Vec<String> {
    let mut args: Vec<String> = vec![
        "-y".into(),
        "-v".into(),
        "error".into(),
        "-i".into(),
        dash_safe(source),
    ];
    if !video_filter.is_empty() {
        args.extend(["-vf".into(), video_filter.to_string()]);
    }
    args.extend([
        "-c:v".into(),
        video_codec.into(),
        "-preset".into(),
        "veryfast".into(),
        "-pix_fmt".into(),
        pix_fmt.into(),
    ]);
    args.extend(extra_video.iter().cloned());
    if has_audio && keep_audio {
        if let Some(af) = audio_filter.filter(|s| !s.is_empty()) {
            args.extend(["-af".into(), af.to_string()]);
        }
        args.extend(["-c:a".into(), "aac".into(), "-b:a".into(), "192k".into()]);
    } else {
        args.push("-an".into());
    }
    args.push(dash_safe(output));
    args
}

/// `,setparams=...` suffix preserving SDR colour tags through
/// filters that drop them (tmix, split/overlay). HDR sources get
/// no suffix: retime/scale encode 8-bit yuv420p, so PQ tags
/// would lie — tonemap first via the hdr module.
pub fn preserve_color_suffix(src: &MediaInfo) -> String {
    if src.is_hdr() {
        return String::new();
    }
    let ok = |v: &str| {
        !v.is_empty()
            && v != "unknown"
            && v.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    };
    let primaries = if ok(&src.color_primaries) { &src.color_primaries } else { "bt709" };
    let transfer = if ok(&src.color_transfer) { &src.color_transfer } else { "bt709" };
    let matrix = if ok(&src.color_space) { &src.color_space } else { "bt709" };
    let range = if src.color_range == "pc" { "full" } else { "limited" };
    format!(
        ",setparams=range={range}:color_primaries={primaries}:color_trc={transfer}:colorspace={matrix}"
    )
}

pub fn even(v: u32) -> u32 {
    // Saturate at the top instead of overflowing (panic in debug,
    // wrap to 0 in release).
    if v >= u32::MAX - 1 {
        return u32::MAX - 1;
    }
    (v.max(2) + 1) & !1
}

/// Unquoted filter-option path escaping (vidstab result=/input=):
/// filter strings parse twice, so escapes are doubled — the same
/// proven rule as decorate/color_audio.
pub fn esc_filter_path(p: &Path) -> String {
    p.to_string_lossy()
        .replace('\\', "\\\\\\\\")
        .replace(':', "\\\\:")
        .replace('\'', "\\\\'")
        .replace(',', "\\\\,")
        .replace(';', "\\\\;")
        .replace('[', "\\\\[")
        .replace(']', "\\\\]")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hdr_classification_and_depth() {
        let mut i = MediaInfo {
            color_transfer: "smpte2084".into(),
            pix_fmt: "yuv420p10le".into(),
            bit_depth: bit_depth("yuv420p10le"),
            ..Default::default()
        };
        assert!(i.is_hdr() && i.hdr_kind() == "HDR10/PQ" && i.bit_depth == 10);
        i.color_transfer = "arib-std-b67".into();
        assert_eq!(i.hdr_kind(), "HLG");
        i.color_transfer = "bt709".into();
        assert!(!i.is_hdr());
        assert_eq!(bit_depth("yuv420p"), 8);
        assert_eq!(bit_depth("nv12"), 8);
        assert_eq!(bit_depth("nv16"), 8);
        assert_eq!(bit_depth("p010le"), 10);
        assert_eq!(bit_depth("gray12le"), 12);
        assert_eq!(even(321), 322);
    }
}
