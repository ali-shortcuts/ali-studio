//! Live capture via ffmpeg input devices (capture round,
//! 2026-12-15): screen / webcam / microphone, duration-limited,
//! consent-gated, measured verify. This is Ali Studio's own
//! ffmpeg capture — labelled as such everywhere; it is NOT OBS
//! Studio and never claims to be.
//!
//! Backends by OS (argv construction is pure and unit-tested for
//! all three; only Linux x11grab is measured in the VM, Xvfb):
//! - Linux: `x11grab` screen, `v4l2` webcam, `pulse` mic
//!   (Wayland native capture needs portal/PipeWire, not an ffmpeg
//!   indev — named, never silently faked via x11grab).
//! - Windows: `gdigrab` screen, `dshow` webcam/mic (untested in
//!   VM; owner desktop verification owed).
//! - macOS: `avfoundation` (untested in VM; TCC permissions apply).
//!
//! Consent: `run_capture` refuses without `consent: true` in the
//! request itself (core re-checks; GUI/CLI prompts are not
//! trusted), naming the exact argv — plugins precedent.
//! Cancellation kills ffmpeg (no graceful `q` over a null stdin),
//! so `.mkv` is the crash-safe default container; `.mp4` allowed
//! for bounded recordings that finish normally.

use crate::driver_common::{ffprobe_duration, run_with_timeout, DriverError};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

pub const MAX_CAPTURE_MS: u64 = 3_600_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Linux,
    Windows,
    MacOs,
}

impl Platform {
    pub fn current() -> Platform {
        if cfg!(target_os = "windows") {
            Platform::Windows
        } else if cfg!(target_os = "macos") {
            Platform::MacOs
        } else {
            Platform::Linux
        }
    }
    pub fn as_str(&self) -> &'static str {
        match self {
            Platform::Linux => "linux",
            Platform::Windows => "windows",
            Platform::MacOs => "macos",
        }
    }
}

fn default_fps() -> u32 {
    30
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct CaptureRequest {
    /// screen | webcam | mic | screen_mic | webcam_mic
    pub kind: String,
    /// Display / video device (":0", "/dev/video0", dshow name,
    /// avfoundation "video:audio"). None = platform default, labelled.
    #[serde(default)]
    pub device: Option<String>,
    /// Microphone device for mic / *_mic kinds.
    #[serde(default)]
    pub audio_device: Option<String>,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
    #[serde(default = "default_fps")]
    pub fps: u32,
    /// Required, 100..=3_600_000.
    pub duration_ms: u64,
    pub output: String,
    /// Mandatory explicit consent, re-checked in core.
    #[serde(default)]
    pub consent: bool,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct CaptureResult {
    pub path: String,
    pub kind: String,
    /// ffmpeg indev(s) actually used, labelled (not OBS).
    pub backend: String,
    pub duration_ms: u64,
    pub requested_ms: u64,
    pub width: u32,
    pub height: u32,
    pub verified: bool,
    pub argv: Vec<String>,
    pub label: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct CaptureDevice {
    pub kind: String, // screen | webcam | mic
    pub name: String,
    pub backend: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct DeviceProbe {
    pub platform: String,
    /// Capture indevs present in this ffmpeg build (`-devices`).
    pub backends: Vec<String>,
    pub devices: Vec<CaptureDevice>,
    pub notes: Vec<String>,
}

fn validate(req: &CaptureRequest) -> Result<(), DriverError> {
    match req.kind.as_str() {
        "screen" | "webcam" | "mic" | "screen_mic" | "webcam_mic" => {}
        other => {
            return Err(DriverError::Input(format!(
                "capture kind {other:?} unknown (want screen|webcam|mic|screen_mic|webcam_mic)"
            )))
        }
    }
    if !(100..=MAX_CAPTURE_MS).contains(&req.duration_ms) {
        return Err(DriverError::Input(format!(
            "capture duration_ms {} outside 100..={MAX_CAPTURE_MS}",
            req.duration_ms
        )));
    }
    if req.fps == 0 || req.fps > 120 {
        return Err(DriverError::Input(format!(
            "capture fps {} outside 1..=120",
            req.fps
        )));
    }
    match (req.width, req.height) {
        (Some(w), Some(h)) => {
            if w == 0 || h == 0 || w % 2 == 1 || h % 2 == 1 {
                return Err(DriverError::Input(format!(
                    "capture size {w}x{h} must be non-zero and even (yuv420p)"
                )));
            }
        }
        (None, None) => {}
        _ => {
            return Err(DriverError::Input(
                "capture width and height must be given together".into(),
            ))
        }
    }
    let out = Path::new(&req.output);
    let ext = out
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let allowed: &[&str] = if req.kind == "mic" {
        &["mp4", "mkv", "m4a", "wav"]
    } else {
        &["mp4", "mkv"]
    };
    if !allowed.contains(&ext.as_str()) {
        return Err(DriverError::Input(format!(
            "capture output {:?} extension .{ext} not in {} — a mislabelled file is never written",
            req.output,
            allowed.join("/")
        )));
    }
    if let Some(parent) = out.parent() {
        if !parent.as_os_str().is_empty() && !parent.is_dir() {
            return Err(DriverError::Input(format!(
                "capture output directory {} does not exist",
                parent.display()
            )));
        }
    }
    Ok(())
}

fn backend_label(platform: Platform, kind: &str) -> &'static str {
    match (platform, kind) {
        (Platform::Linux, "screen") => "x11grab",
        (Platform::Linux, "webcam") => "v4l2",
        (Platform::Linux, "mic") => "pulse",
        (Platform::Linux, "screen_mic") => "x11grab+pulse",
        (Platform::Linux, _) => "v4l2+pulse",
        (Platform::Windows, "screen") => "gdigrab",
        (Platform::Windows, "screen_mic") => "gdigrab+dshow",
        (Platform::Windows, _) => "dshow",
        (Platform::MacOs, _) => "avfoundation",
    }
}

/// Pure argv construction (incl. leading "ffmpeg"), testable for
/// every OS. Does not check consent — `run_capture` does.
pub fn capture_plan_for(
    platform: Platform,
    req: &CaptureRequest,
) -> Result<Vec<String>, DriverError> {
    validate(req)?;
    let fps = req.fps.to_string();
    let size = match (req.width, req.height) {
        (Some(w), Some(h)) => Some(format!("{w}x{h}")),
        _ => None,
    };
    let mut a: Vec<String> = vec![
        "ffmpeg".into(),
        "-y".into(),
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
    ];
    let video = req.kind != "mic";
    let audio = req.kind.contains("mic");
    match platform {
        Platform::Linux => {
            if req.kind.starts_with("screen") {
                a.extend(["-f".into(), "x11grab".into(), "-framerate".into(), fps.clone()]);
                if let Some(s) = &size {
                    a.extend(["-video_size".into(), s.clone()]);
                }
                a.extend(["-draw_mouse".into(), "1".into(), "-i".into()]);
                a.push(req.device.clone().unwrap_or_else(|| {
                    std::env::var("DISPLAY").unwrap_or_else(|_| ":0".into())
                }));
            } else if req.kind.starts_with("webcam") {
                a.extend(["-f".into(), "v4l2".into()]);
                if let Some(s) = &size {
                    a.extend(["-video_size".into(), s.clone()]);
                }
                a.extend(["-framerate".into(), fps.clone(), "-i".into()]);
                a.push(req.device.clone().unwrap_or_else(|| "/dev/video0".into()));
            }
            if audio {
                a.extend([
                    "-f".into(),
                    "pulse".into(),
                    "-channels".into(),
                    "2".into(),
                    "-sample_rate".into(),
                    "48000".into(),
                    "-i".into(),
                ]);
                a.push(req.audio_device.clone().unwrap_or_else(|| "default".into()));
            }
        }
        Platform::Windows => {
            if req.kind.starts_with("screen") {
                a.extend(["-f".into(), "gdigrab".into(), "-framerate".into(), fps.clone()]);
                if let Some(s) = &size {
                    a.extend(["-video_size".into(), s.clone()]);
                }
                a.extend(["-draw_mouse".into(), "1".into(), "-i".into()]);
                a.push(req.device.clone().unwrap_or_else(|| "desktop".into()));
                if audio {
                    a.extend(["-f".into(), "dshow".into(), "-i".into()]);
                    a.push(format!(
                        "audio={}",
                        req.audio_device.as_deref().unwrap_or("Microphone")
                    ));
                }
            } else if req.kind == "mic" {
                a.extend(["-f".into(), "dshow".into(), "-i".into()]);
                a.push(format!(
                    "audio={}",
                    req.audio_device
                        .as_deref()
                        .or(req.device.as_deref())
                        .unwrap_or("Microphone")
                ));
            } else {
                // webcam / webcam_mic: one dshow input.
                a.extend(["-f".into(), "dshow".into()]);
                if let Some(s) = &size {
                    a.extend(["-video_size".into(), s.clone()]);
                }
                a.extend(["-framerate".into(), fps.clone(), "-i".into()]);
                let cam = req.device.as_deref().unwrap_or("Integrated Camera");
                if audio {
                    a.push(format!(
                        "video={cam}:audio={}",
                        req.audio_device.as_deref().unwrap_or("Microphone")
                    ));
                } else {
                    a.push(format!("video={cam}"));
                }
            }
        }
        Platform::MacOs => {
            a.extend(["-f".into(), "avfoundation".into(), "-framerate".into(), fps.clone()]);
            if let Some(s) = &size {
                if video {
                    a.extend(["-video_size".into(), s.clone()]);
                }
            }
            a.push("-i".into());
            let default_dev = match req.kind.as_str() {
                "screen" => "1:none",
                "webcam" => "0:none",
                "mic" => "none:0",
                "screen_mic" => "1:0",
                _ => "0:0",
            };
            a.push(req.device.clone().unwrap_or_else(|| default_dev.into()));
        }
    }
    // Maps: video input 0 when present; audio is input 1 on
    // Linux/Windows screen_mic, input 0 otherwise (dshow/avfoundation
    // combined, pulse/dshow mic-only).
    if video {
        a.extend(["-map".into(), "0:v".into()]);
    }
    if audio {
        let idx = if platform != Platform::MacOs && req.kind == "screen_mic" {
            1
        } else if platform == Platform::Linux && req.kind == "webcam_mic" {
            1
        } else {
            0
        };
        a.extend(["-map".into(), format!("{idx}:a")]);
    }
    a.extend(["-t".into(), format!("{:.3}", req.duration_ms as f64 / 1000.0)]);
    if video {
        a.extend([
            "-c:v".into(),
            "libx264".into(),
            "-pix_fmt".into(),
            "yuv420p".into(),
            "-preset".into(),
            "veryfast".into(),
            "-r".into(),
            fps,
        ]);
    } else {
        a.push("-vn".into());
    }
    if audio {
        let ext = Path::new(&req.output)
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        if ext == "wav" {
            a.extend(["-c:a".into(), "pcm_s16le".into(), "-ar".into(), "48000".into()]);
        } else {
            a.extend(["-c:a".into(), "aac".into(), "-b:a".into(), "160k".into()]);
        }
    }
    if req.output.to_ascii_lowercase().ends_with(".mp4") {
        a.extend(["-movflags".into(), "+faststart".into()]);
    }
    a.push(req.output.clone());
    Ok(a)
}

pub fn capture_plan(req: &CaptureRequest) -> Result<Vec<String>, DriverError> {
    capture_plan_for(Platform::current(), req)
}

/// Record for `duration_ms`. Refuses without explicit consent.
pub fn run_capture(
    req: &CaptureRequest,
    cancel: Option<&AtomicBool>,
) -> Result<CaptureResult, DriverError> {
    let platform = Platform::current();
    let argv = capture_plan_for(platform, req)?;
    if !req.consent {
        return Err(DriverError::Input(format!(
            "capture needs explicit consent after showing the exact command; nothing ran. argv: {argv:?}"
        )));
    }
    if platform == Platform::Linux
        && req.kind.starts_with("screen")
        && std::env::var_os("WAYLAND_DISPLAY").is_some()
        && req.device.is_none()
    {
        return Err(DriverError::Unsupported(
            "Wayland screen capture needs xdg-desktop-portal/PipeWire, which is not an ffmpeg input device; x11grab would capture only XWayland. Log into an X11 session or pass an explicit X display device".into(),
        ));
    }
    let timeout = (req.duration_ms / 1000) + 30;
    let (code, _out, stderr) =
        run_with_timeout("ffmpeg", &argv[1..], None, timeout, cancel)?;
    if code != 0 {
        let tail: String = stderr
            .chars()
            .rev()
            .take(1200)
            .collect::<String>()
            .chars()
            .rev()
            .collect();
        return Err(DriverError::FfmpegError(format!(
            "ffmpeg capture ({}) exited {code}: {tail}",
            backend_label(platform, &req.kind)
        )));
    }
    let out = PathBuf::from(&req.output);
    let measured_s = ffprobe_duration(&out, 30)?;
    let measured_ms = (measured_s * 1000.0).round() as u64;
    let (w, h) = if req.kind == "mic" {
        (0, 0)
    } else {
        crate::tools::export::probe_frame(&out, 30)?
    };
    let tol = 750u64.max(req.duration_ms / 10);
    let verified = measured_ms.abs_diff(req.duration_ms) <= tol
        && (req.kind == "mic" || (w > 0 && h > 0));
    if !verified {
        return Err(DriverError::NotMeasured(format!(
            "capture {} measured {measured_ms}ms {w}x{h}, requested {}ms (±{tol}) — not claiming a verified recording",
            req.output, req.duration_ms
        )));
    }
    Ok(CaptureResult {
        path: req.output.clone(),
        kind: req.kind.clone(),
        backend: backend_label(platform, &req.kind).to_string(),
        duration_ms: measured_ms,
        requested_ms: req.duration_ms,
        width: w,
        height: h,
        verified,
        argv,
        label: "Ali Studio ffmpeg capture (not OBS)".into(),
    })
}

/// One preview still (RGBA) from a capture device. Preview is
/// capture too: consent required, same gate.
pub fn capture_preview_rgba(
    kind: &str,
    device: Option<&str>,
    consent: bool,
    width: u32,
) -> Result<(u32, u32, Vec<u8>), DriverError> {
    let req = CaptureRequest {
        kind: kind.to_string(),
        device: device.map(|s| s.to_string()),
        audio_device: None,
        width: None,
        height: None,
        fps: 30,
        duration_ms: 1000,
        output: "preview.mp4".into(),
        consent,
    };
    if kind == "mic" {
        return Err(DriverError::Unsupported(
            "microphone has no video preview".into(),
        ));
    }
    let platform = Platform::current();
    let mut argv = capture_plan_for(platform, &req)?;
    if !consent {
        return Err(DriverError::Input(format!(
            "capture preview needs explicit consent; nothing ran. argv: {argv:?}"
        )));
    }
    // Replace output tail (-t ... file) with one RGBA frame to pipe.
    let t_pos = argv.iter().position(|x| x == "-t").unwrap_or(argv.len());
    argv.truncate(t_pos);
    // Drop audio map if present (preview is video stills, no audio).
    let mut cleaned: Vec<String> = Vec::new();
    let mut skip = false;
    for x in argv.into_iter().skip(1) {
        if skip {
            skip = false;
            continue;
        }
        if x == "-map" {
            skip = true;
            continue;
        }
        cleaned.push(x);
    }
    cleaned.extend([
        "-frames:v".into(),
        "1".into(),
        "-vf".into(),
        format!("scale={width}:-2"),
        "-f".into(),
        "rawvideo".into(),
        "-pix_fmt".into(),
        "rgba".into(),
        "pipe:1".into(),
    ]);
    let out = std::process::Command::new("ffmpeg")
        .args(&cleaned)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                DriverError::MissingTool(format!("failed to spawn ffmpeg: {e}"))
            } else {
                DriverError::Input(format!("failed to spawn ffmpeg: {e}"))
            }
        })?;
    if !out.status.success() || out.stdout.is_empty() {
        return Err(DriverError::FfmpegError(format!(
            "capture preview ({}) failed: {}",
            backend_label(platform, kind),
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    // Height from byte count: width known, RGBA 4 bytes/px.
    let px = out.stdout.len() / 4;
    if px % width as usize != 0 {
        return Err(DriverError::NotMeasured(format!(
            "capture preview returned {} bytes, not a {width}-wide RGBA frame",
            out.stdout.len()
        )));
    }
    Ok((width, (px / width as usize) as u32, out.stdout))
}

/// Parse `ffmpeg -devices` output into indev names (aliases split).
pub fn parse_ffmpeg_devices(text: &str) -> Vec<String> {
    let mut names = Vec::new();
    for line in text.lines() {
        let t = line.trim_start();
        // Lines look like "DE alsa  ALSA ..." / "D  x11grab ...".
        let mut parts = t.split_whitespace();
        let flags = parts.next().unwrap_or("");
        if flags.is_empty()
            || flags.len() > 3
            || !flags.chars().all(|c| "DE.".contains(c))
            || !flags.contains('D')
        {
            continue;
        }
        if let Some(name) = parts.next() {
            for alias in name.split(',') {
                names.push(alias.to_string());
            }
        }
    }
    names
}

/// Parse DirectShow `-list_devices` stderr (Windows).
pub fn parse_dshow_devices(text: &str) -> Vec<CaptureDevice> {
    let mut devices = Vec::new();
    let mut kind = "";
    for line in text.lines() {
        if line.contains("DirectShow video devices") {
            kind = "webcam";
            continue;
        }
        if line.contains("DirectShow audio devices") {
            kind = "mic";
            continue;
        }
        if kind.is_empty() {
            continue;
        }
        if let Some(start) = line.find('"') {
            if let Some(end) = line[start + 1..].find('"') {
                let name = &line[start + 1..start + 1 + end];
                if !name.starts_with('@') {
                    devices.push(CaptureDevice {
                        kind: kind.into(),
                        name: name.to_string(),
                        backend: "dshow".into(),
                    });
                }
            }
        }
    }
    devices
}

/// Parse avfoundation `-list_devices` stderr (macOS).
pub fn parse_avfoundation_devices(text: &str) -> Vec<CaptureDevice> {
    let mut devices = Vec::new();
    let mut kind = "";
    for line in text.lines() {
        if line.contains("AVFoundation video devices") {
            kind = "webcam";
            continue;
        }
        if line.contains("AVFoundation audio devices") {
            kind = "mic";
            continue;
        }
        if kind.is_empty() {
            continue;
        }
        // "[AVFoundation indev @ ..] [0] FaceTime HD Camera"
        if let Some(open) = line.rfind('[') {
            if let Some(close) = line[open..].find(']') {
                let idx = &line[open + 1..open + close];
                if idx.chars().all(|c| c.is_ascii_digit()) && !idx.is_empty() {
                    let name = line[open + close + 1..].trim().to_string();
                    let k = if name.to_ascii_lowercase().contains("capture screen") {
                        "screen"
                    } else {
                        kind
                    };
                    devices.push(CaptureDevice {
                        kind: k.into(),
                        name: format!("[{idx}] {name}"),
                        backend: "avfoundation".into(),
                    });
                }
            }
        }
    }
    devices
}

/// Probe capture backends + devices on this machine. Listing
/// probes exit non-zero by design; parsed devices are the success
/// signal, never the exit code alone.
pub fn list_capture_devices() -> Result<DeviceProbe, DriverError> {
    let platform = Platform::current();
    let (_code, stdout, stderr) =
        run_with_timeout("ffmpeg", &["-hide_banner".into(), "-devices".into()], None, 15, None)?;
    let all = parse_ffmpeg_devices(&format!("{stdout}\n{stderr}"));
    let wanted = [
        "x11grab", "v4l2", "pulse", "alsa", "gdigrab", "dshow", "avfoundation", "kmsgrab",
    ];
    let backends: Vec<String> = wanted
        .iter()
        .filter(|w| all.iter().any(|n| n == *w))
        .map(|s| s.to_string())
        .collect();
    let mut devices = Vec::new();
    let mut notes = Vec::new();
    match platform {
        Platform::Linux => {
            let display = std::env::var("DISPLAY").unwrap_or_else(|_| ":0".into());
            devices.push(CaptureDevice {
                kind: "screen".into(),
                name: display,
                backend: "x11grab".into(),
            });
            if std::env::var_os("WAYLAND_DISPLAY").is_some() {
                notes.push(
                    "Wayland session: native screen capture needs portal/PipeWire (not ffmpeg); x11grab sees XWayland only"
                        .into(),
                );
            }
            if let Ok(entries) = std::fs::read_dir("/dev") {
                let mut cams: Vec<String> = entries
                    .flatten()
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .filter(|n| n.starts_with("video"))
                    .map(|n| format!("/dev/{n}"))
                    .collect();
                cams.sort();
                for c in cams {
                    devices.push(CaptureDevice {
                        kind: "webcam".into(),
                        name: c,
                        backend: "v4l2".into(),
                    });
                }
            }
            devices.push(CaptureDevice {
                kind: "mic".into(),
                name: "default".into(),
                backend: "pulse".into(),
            });
            notes.push("pulse 'default' is the default source; '<sink>.monitor' captures system audio".into());
        }
        Platform::Windows => {
            devices.push(CaptureDevice {
                kind: "screen".into(),
                name: "desktop".into(),
                backend: "gdigrab".into(),
            });
            let (_c, out, err) = run_with_timeout(
                "ffmpeg",
                &[
                    "-hide_banner".into(),
                    "-list_devices".into(),
                    "true".into(),
                    "-f".into(),
                    "dshow".into(),
                    "-i".into(),
                    "dummy".into(),
                ],
                None,
                15,
                None,
            )?;
            devices.extend(parse_dshow_devices(&format!("{out}\n{err}")));
            notes.push("dshow names are driver strings; use verbatim. No WASAPI loopback in stock ffmpeg".into());
        }
        Platform::MacOs => {
            let (_c, out, err) = run_with_timeout(
                "ffmpeg",
                &[
                    "-hide_banner".into(),
                    "-f".into(),
                    "avfoundation".into(),
                    "-list_devices".into(),
                    "true".into(),
                    "-i".into(),
                    "".into(),
                ],
                None,
                15,
                None,
            )?;
            devices.extend(parse_avfoundation_devices(&format!("{out}\n{err}")));
            notes.push("avfoundation indices are not stable across reboots; TCC Screen/Camera/Mic permissions apply".into());
        }
    }
    Ok(DeviceProbe {
        platform: platform.as_str().into(),
        backends,
        devices,
        notes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(kind: &str) -> CaptureRequest {
        CaptureRequest {
            kind: kind.into(),
            device: None,
            audio_device: None,
            width: Some(1280),
            height: Some(720),
            fps: 30,
            duration_ms: 2000,
            output: "rec.mp4".into(),
            consent: false,
        }
    }

    #[test]
    fn linux_argv_templates() {
        let a = capture_plan_for(Platform::Linux, &req("screen")).unwrap();
        assert!(a.windows(2).any(|w| w == ["-f", "x11grab"]));
        assert!(a.contains(&"1280x720".to_string()));
        let a = capture_plan_for(Platform::Linux, &req("webcam_mic")).unwrap();
        assert!(a.windows(2).any(|w| w == ["-f", "v4l2"]));
        assert!(a.windows(2).any(|w| w == ["-f", "pulse"]));
        assert!(a.windows(2).any(|w| w == ["-map", "1:a"]));
        let a = capture_plan_for(Platform::Linux, &req("mic")).unwrap();
        assert!(a.contains(&"-vn".to_string()));
    }

    #[test]
    fn windows_and_mac_argv_templates() {
        let a = capture_plan_for(Platform::Windows, &req("screen")).unwrap();
        assert!(a.windows(2).any(|w| w == ["-f", "gdigrab"]));
        assert!(a.contains(&"desktop".to_string()));
        let mut r = req("webcam_mic");
        r.device = Some("Integrated Camera".into());
        r.audio_device = Some("Microphone (Realtek(R) Audio)".into());
        let a = capture_plan_for(Platform::Windows, &r).unwrap();
        assert!(a.contains(
            &"video=Integrated Camera:audio=Microphone (Realtek(R) Audio)".to_string()
        ));
        let a = capture_plan_for(Platform::MacOs, &req("screen_mic")).unwrap();
        assert!(a.windows(2).any(|w| w == ["-f", "avfoundation"]));
        assert!(a.contains(&"1:0".to_string()));
    }

    #[test]
    fn consent_and_validation_refusals() {
        // No consent: refuses, naming argv, nothing runs.
        let e = run_capture(&req("screen"), None).unwrap_err();
        assert_eq!(e.mcp_kind(), "input");
        assert!(e.message().contains("consent"));
        let mut r = req("screen");
        r.duration_ms = 0;
        assert_eq!(capture_plan(&r).unwrap_err().mcp_kind(), "input");
        let mut r = req("screen");
        r.output = "rec.avi".into();
        assert_eq!(capture_plan(&r).unwrap_err().mcp_kind(), "input");
        let mut r = req("hologram");
        r.consent = true;
        assert_eq!(capture_plan(&r).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn device_list_parsers() {
        let devs = parse_ffmpeg_devices(
            "Devices:\n D  x11grab  X11\n DE video4linux2,v4l2  V4L2\n DE alsa  ALSA\n",
        );
        assert!(devs.contains(&"x11grab".to_string()));
        assert!(devs.contains(&"v4l2".to_string()));
        let d = parse_dshow_devices(
            "DirectShow video devices\n \"Integrated Camera\"\n  Alternative name \"@device_pnp\"\nDirectShow audio devices\n \"Microphone (Realtek(R) Audio)\"\n",
        );
        assert_eq!(d.len(), 2);
        assert_eq!(d[0].kind, "webcam");
        assert_eq!(d[1].kind, "mic");
        let m = parse_avfoundation_devices(
            "AVFoundation video devices:\n[AVFoundation indev @ 0x1] [0] FaceTime HD Camera\n[AVFoundation indev @ 0x1] [1] Capture screen 0\nAVFoundation audio devices:\n[AVFoundation indev @ 0x1] [0] Built-in Microphone\n",
        );
        assert_eq!(m.len(), 3);
        assert_eq!(m[1].kind, "screen");
    }
}
