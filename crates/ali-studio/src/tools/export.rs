//! `ali-studio/export` — delivery presets, native ffmpeg (polish
//! round, 2026-12-14). Previously delegated to ffmpeg-skill
//! `export.py`; now the Rust driver runs ffmpeg directly, so export
//! works wherever ffmpeg/ffprobe are on PATH (incl. the Windows
//! package, which never bundled the Python skill).
//!
//! Presets: reels 1080x1920 cap 90s; shorts cap 180s; tiktok cap
//! 600s; youtube 1920x1080 16:9 cap 3600s; square 1080x1080 1:1
//! cap 600s; portrait 1080x1350 4:5 cap 600s; gif 640x360 15fps
//! palettegen/paletteuse cap 30s; webp 640x360 15fps animated
//! libwebp_anim cap 30s (verified by RIFF/ANIM/ANMF container
//! parse — ffprobe cannot decode animated WebP, measured);
//! mp3 audio libmp3lame 192k cap
//! 3600s; wav audio pcm_s16le 48kHz cap 3600s. Aliases:
//! youtube-16x9, square-1x1, portrait-4x5/4x5, audio-mp3/wav.
//! Unknown names refuse `unsupported`. Over-cap input refuses
//! `input` unless allow_long (never silently trimmed). Output
//! extension must match preset kind. Audio preset on silent source
//! refuses `input`. Verified only when ffprobe measures the preset
//! frame and duration within 0.15s (gif 0.5s) of input.
//!
//! Overwrite policy (wave 21 B8): `overwrite:false` (the schema
//! default) refuses when the output already exists — including a
//! dangling symlink — and never touches it. Rendering always goes
//! to a fresh temp sibling first and is verified there; only a
//! verified render is published (atomic rename for overwrite:true,
//! atomic no-clobber link/create for overwrite:false), so a failed
//! or unverified export cannot destroy the previous file either.

use crate::driver_common::{
    check_input_output, ffprobe_duration, json_string, run_with_timeout, DriverError,
};
use std::path::{Path, PathBuf};

/// Kept for compatibility; export no longer calls the Python skill.
pub const EXPORT_SCRIPT: &str = "scripts/export.py";

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
pub struct Preset {
    pub name: &'static str,
    pub width: u32,
    pub height: u32,
    pub duration_cap_s: f64,
    /// "video" | "gif" | "webp" | "audio"
    pub kind: &'static str,
    pub fps: u32,
    pub extension: &'static str,
}

impl Preset {
    pub fn is_audio(&self) -> bool { self.kind == "audio" }
    pub fn is_gif(&self) -> bool { self.kind == "gif" }
    pub fn is_webp(&self) -> bool { self.kind == "webp" }
    pub fn frame_label(&self) -> String {
        if self.is_audio() { "audio".to_string() }
        else { format!("{}x{}", self.width, self.height) }
    }
}

const fn video(name: &'static str, w: u32, h: u32, cap: f64) -> Preset {
    Preset { name, width: w, height: h, duration_cap_s: cap, kind: "video", fps: 30, extension: "mp4" }
}

pub const PRESETS: &[Preset] = &[
    video("reels", 1080, 1920, 90.0),
    video("shorts", 1080, 1920, 180.0),
    video("tiktok", 1080, 1920, 600.0),
    video("youtube", 1920, 1080, 3600.0),
    // Multi-round-10 AD: platform defaults, caller-editable
    // in the farm manifest (not platform guarantees).
    video("x", 1920, 1080, 3600.0),
    video("square", 1080, 1080, 600.0),
    video("portrait", 1080, 1350, 600.0),
    Preset { name: "gif", width: 640, height: 360, duration_cap_s: 30.0, kind: "gif", fps: 15, extension: "gif" },
    Preset { name: "webp", width: 640, height: 360, duration_cap_s: 30.0, kind: "webp", fps: 15, extension: "webp" },
    Preset { name: "mp3", width: 0, height: 0, duration_cap_s: 3600.0, kind: "audio", fps: 0, extension: "mp3" },
    Preset { name: "podcast", width: 0, height: 0, duration_cap_s: 14400.0, kind: "audio", fps: 0, extension: "mp3" },
    Preset { name: "wav", width: 0, height: 0, duration_cap_s: 3600.0, kind: "audio", fps: 0, extension: "wav" },
];

pub fn preset_names() -> Vec<&'static str> {
    PRESETS.iter().map(|p| p.name).collect()
}

pub fn lookup_preset(name: &str) -> Result<Preset, DriverError> {
    let lowered = name.trim().to_ascii_lowercase();
    let canonical = match lowered.as_str() {
        "youtube-16x9" | "16x9" => "youtube",
        "square-1x1" | "1x1" => "square",
        "portrait-4x5" | "4x5" => "portrait",
        "animated-webp" => "webp",
        "audio-mp3" => "mp3",
        "audio-wav" => "wav",
        other => other,
    };
    PRESETS.iter().copied().find(|p| p.name == canonical).ok_or_else(|| {
        DriverError::Unsupported(format!(
            "export preset {name:?} is not implemented — implemented: {}",
            preset_names().join(", ")
        ))
    })
}

#[derive(Debug, Clone)]
pub struct ExportRequest {
    pub input: PathBuf,
    pub output: PathBuf,
    pub preset: String,
    pub fit: String,
    pub allow_long: bool,
    /// False = refuse if the output already exists (schema
    /// default); true = replace it, but only with a verified
    /// render (the old file survives any failure).
    pub overwrite: bool,
    pub timeout_secs: u64,
    /// Kept for API compatibility; native export does not use it.
    pub ffmpeg_skill_dir: PathBuf,
}

#[derive(Debug)]
pub struct ExportResult {
    pub output: PathBuf,
    pub preset: Preset,
    pub output_duration_s: f64,
    pub width: u32,
    pub height: u32,
    pub capped: bool,
    pub verified: bool,
    /// Encoder actually used, labelled (hardware probe-verified
    /// or software fallback with reason). Empty for gif/audio.
    pub encoder: String,
}

impl ExportResult {
    pub fn to_json(&self) -> String {
        format!(
            "{{\"tool\":\"ali-studio/export\",\"status\":\"ok\",\"preset\":{},\"output\":{},\"verified\":{},\"probe\":{{\"duration_s\":{:.3},\"width\":{},\"height\":{}}},\"applied\":{{\"frame\":{},\"kind\":{},\"codec\":{},\"duration_cap_s\":{},\"capped\":{},\"encoder\":{}}}}}",
            json_string(self.preset.name),
            json_string(&self.output.to_string_lossy()),
            self.verified,
            self.output_duration_s,
            self.width,
            self.height,
            json_string(&self.preset.frame_label()),
            json_string(self.preset.kind),
            json_string(match self.preset.kind {
                "gif" => "gif",
                "webp" => "libwebp_anim",
                "audio" if self.preset.name == "mp3" => "mp3",
                "audio" => "pcm_s16le",
                _ => "h264",
            }),
            self.preset.duration_cap_s,
            self.capped,
            json_string(&self.encoder)
        )
    }
}

pub fn probe_frame(path: &Path, timeout_secs: u64) -> Result<(u32, u32), DriverError> {
    let (code, stdout, stderr) = run_with_timeout(
        "ffprobe",
        &[
            "-v".into(), "error".into(), "-select_streams".into(), "v:0".into(),
            "-show_entries".into(), "stream=width,height".into(),
            "-of".into(), "csv=p=0".into(), path.to_string_lossy().into_owned(),
        ],
        None, timeout_secs, None,
    )?;
    if code != 0 {
        return Err(DriverError::FfmpegError(format!(
            "ffprobe frame check exited {code}: {}", stderr.trim()
        )));
    }
    let mut it = stdout.trim().split(',');
    let w: u32 = it.next().unwrap_or("").parse().map_err(|_| {
        DriverError::FfmpegError(format!("ffprobe returned unparsable frame {:?}", stdout.trim()))
    })?;
    let h: u32 = it.next().unwrap_or("").parse().map_err(|_| {
        DriverError::FfmpegError(format!("ffprobe returned unparsable frame {:?}", stdout.trim()))
    })?;
    Ok((w, h))
}

fn has_stream(path: &Path, selector: &str, timeout_secs: u64) -> bool {
    run_with_timeout(
        "ffprobe",
        &[
            "-v".into(), "error".into(), "-select_streams".into(), selector.into(),
            "-show_entries".into(), "stream=codec_type".into(), "-of".into(), "csv=p=0".into(),
            path.to_string_lossy().into_owned(),
        ],
        None, timeout_secs, None,
    )
    .map(|(code, stdout, _)| code == 0 && !stdout.trim().is_empty())
    .unwrap_or(false)
}

/// Fresh temp sibling of `output` with the same extension (ffmpeg
/// picks the muxer from it), pre-created with `create_new` so a
/// planted file/symlink at that name is never followed.
fn temp_output_path(output: &Path, extension: &str) -> Result<PathBuf, DriverError> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let parent = output.parent().filter(|p| !p.as_os_str().is_empty())
        .map(|p| p.to_path_buf()).unwrap_or_else(|| PathBuf::from("."));
    let stem = output.file_stem().map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "export".into());
    for _ in 0..64 {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos()).unwrap_or(0);
        let cand = parent.join(format!(
            ".{stem}.ali-export-{}-{n}-{nanos}.{extension}", std::process::id()));
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&cand) {
            Ok(_) => return Ok(cand),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(DriverError::Input(format!(
                "cannot create temporary export file in {}: {e}", parent.display()))),
        }
    }
    Err(DriverError::Input("could not create a unique temporary export file".into()))
}

/// Publish a verified temp render onto `output`.
/// overwrite:true — atomic rename (replaces a file or the symlink
/// itself, never a symlink's target).
/// overwrite:false — atomic no-clobber: hard-link, falling back to
/// an O_EXCL copy on filesystems without hard links; if the output
/// appeared meanwhile this refuses and leaves it untouched.
fn publish_export(temp: &Path, output: &Path, overwrite: bool) -> Result<(), DriverError> {
    if overwrite {
        return std::fs::rename(temp, output).map_err(|e| DriverError::Input(format!(
            "cannot publish export to {}: {e}", output.display())));
    }
    match std::fs::hard_link(temp, output) {
        Ok(()) => {
            let _ = std::fs::remove_file(temp);
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Err(DriverError::Input(format!(
            "output already exists (set overwrite:true to replace): {}", output.display()))),
        Err(_) => {
            // No hard links here (e.g. FAT): O_EXCL copy is still
            // atomic no-clobber; a partial copy we created is removed.
            let mut dst = std::fs::OpenOptions::new().write(true).create_new(true)
                .open(output).map_err(|e| {
                    if e.kind() == std::io::ErrorKind::AlreadyExists {
                        DriverError::Input(format!(
                            "output already exists (set overwrite:true to replace): {}",
                            output.display()))
                    } else {
                        DriverError::Input(format!("cannot create {}: {e}", output.display()))
                    }
                })?;
            let copied = std::fs::File::open(temp)
                .and_then(|mut src| std::io::copy(&mut src, &mut dst))
                .and_then(|_| dst.sync_all());
            match copied {
                Ok(()) => {
                    drop(dst);
                    let _ = std::fs::remove_file(temp);
                    Ok(())
                }
                Err(e) => {
                    drop(dst);
                    let _ = std::fs::remove_file(output);
                    Err(DriverError::Input(format!(
                        "cannot publish export to {}: {e}", output.display())))
                }
            }
        }
    }
}

pub fn run_export(req: &ExportRequest) -> Result<ExportResult, DriverError> {
    let preset = lookup_preset(&req.preset)?;
    if req.fit != "pad" && req.fit != "crop" {
        return Err(DriverError::Input(format!(
            "fit must be 'pad' or 'crop', got {:?}", req.fit
        )));
    }
    check_input_output(&req.input, &req.output)?;
    let ext = req.output.extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    if ext != preset.extension {
        return Err(DriverError::Input(format!(
            "export preset {} writes .{} files; output {:?} has extension {:?} — rename the output, a mislabelled file is never written",
            preset.name, preset.extension, req.output.display(), ext
        )));
    }
    // overwrite:false is honoured before anything is probed or
    // rendered (wave 21 B8: it used to be ignored and ffmpeg -y
    // replaced the existing file). symlink_metadata also catches
    // a dangling symlink, which exists() would miss.
    if std::fs::symlink_metadata(&req.output).is_ok() {
        if req.output.is_dir() {
            return Err(DriverError::Input(format!(
                "export output is a directory: {}", req.output.display())));
        }
        if !req.overwrite {
            return Err(DriverError::Input(format!(
                "output already exists (set overwrite:true to replace): {}",
                req.output.display())));
        }
    }
    let in_dur = ffprobe_duration(&req.input, 30)?;
    let capped = in_dur <= preset.duration_cap_s;
    if !capped && !req.allow_long {
        return Err(DriverError::Input(format!(
            "input is {in_dur}s long, longer than the {} cap of {}s — trim it first, or pass allow_long",
            preset.name, preset.duration_cap_s
        )));
    }
    if preset.is_audio() && !has_stream(&req.input, "a:0", 30) {
        return Err(DriverError::Input(format!(
            "export preset {} needs an audio stream; {} has none",
            preset.name, req.input.display()
        )));
    }
    if !preset.is_audio() && !has_stream(&req.input, "v:0", 30) {
        return Err(DriverError::Input(format!(
            "export preset {} needs a video stream; {} has none",
            preset.name, req.input.display()
        )));
    }
    let mut encoder_label = String::new();
    let mut args: Vec<String> = vec![
        "-y".into(), "-hide_banner".into(), "-loglevel".into(), "error".into(),
        "-i".into(), req.input.to_string_lossy().into_owned(),
    ];
    if preset.is_audio() {
        args.extend(["-vn".into(), "-map".into(), "0:a:0".into()]);
        if preset.extension == "mp3" {
            args.extend(["-c:a".into(), "libmp3lame".into(), "-b:a".into(), "192k".into()]);
        } else {
            args.extend(["-c:a".into(), "pcm_s16le".into(), "-ar".into(), "48000".into()]);
        }
    } else if preset.is_gif() {
        let (w, h) = (preset.width, preset.height);
        let fit = if req.fit == "crop" {
            format!("scale={w}:{h}:force_original_aspect_ratio=increase,crop={w}:{h}")
        } else {
            format!("scale={w}:{h}:force_original_aspect_ratio=decrease,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2")
        };
        args.extend([
            "-filter_complex".into(),
            format!("[0:v]fps={},{fit},setsar=1,split[a][b];[a]palettegen=stats_mode=diff[p];[b][p]paletteuse=dither=bayer:bayer_scale=5[v]", preset.fps),
            "-map".into(), "[v]".into(), "-loop".into(), "0".into(),
        ]);
    } else if preset.is_webp() {
        let (w, h) = (preset.width, preset.height);
        let fit = if req.fit == "crop" {
            format!("scale={w}:{h}:force_original_aspect_ratio=increase,crop={w}:{h}")
        } else {
            format!("scale={w}:{h}:force_original_aspect_ratio=decrease,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2")
        };
        encoder_label = "libwebp_anim".to_string();
        args.extend([
            "-vf".into(),
            format!("fps={},{fit},setsar=1,format=yuva420p", preset.fps),
            "-map".into(), "0:v:0".into(), "-an".into(),
            "-c:v".into(), "libwebp_anim".into(),
            "-loop".into(), "0".into(), "-quality".into(), "80".into(),
            "-lossless".into(), "0".into(), "-preset".into(), "default".into(),
        ]);
    } else {
        let (w, h) = (preset.width, preset.height);
        let vf = if req.fit == "crop" {
            format!("scale={w}:{h}:force_original_aspect_ratio=increase,crop={w}:{h},setsar=1,fps={}", preset.fps)
        } else {
            format!("scale={w}:{h}:force_original_aspect_ratio=decrease,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2,setsar=1,fps={}", preset.fps)
        };
        args.extend([
            "-vf".into(), vf,
            "-map".into(), "0:v:0".into(), "-map".into(), "0:a?".into(),
        ]);
        // Hardware encoder when preferred+probe-verified, else
        // labelled libx264 fallback (hwaccel module).
        let choice = crate::hwaccel::choose_encoder();
        encoder_label = choice.label.clone();
        args.extend(crate::hwaccel::video_encoder_args(&choice, true));
        args.extend([
            "-c:a".into(), "aac".into(), "-b:a".into(), "128k".into(),
            "-movflags".into(), "+faststart".into(),
        ]);
    }
    // Render into a fresh temp sibling; the real output is only
    // replaced by a verified render (publish_export below), so a
    // failed export leaves any previous file byte-identical.
    let temp_output = temp_output_path(&req.output, preset.extension)?;
    struct TempGuard(Option<PathBuf>);
    impl Drop for TempGuard {
        fn drop(&mut self) {
            if let Some(p) = &self.0 {
                let _ = std::fs::remove_file(p);
            }
        }
    }
    let mut temp_guard = TempGuard(Some(temp_output.clone()));
    args.push(temp_output.to_string_lossy().into_owned());
    let (code, _, stderr) = run_with_timeout("ffmpeg", &args, None, req.timeout_secs, None)?;
    if code != 0 {
        let tail: String = stderr.chars().rev().take(1200).collect::<String>().chars().rev().collect();
        return Err(DriverError::FfmpegError(format!(
            "ffmpeg export {} exited {code}: {tail}", preset.name
        )));
    }
    // Animated WebP: ffprobe cannot decode it (measured: width=0,
    // ANIM chunks skipped) — verify by RIFF container parse.
    let (out_dur, w, h) = if preset.is_webp() {
        let bytes = std::fs::read(&temp_output).map_err(|e| {
            DriverError::NotMeasured(format!("cannot read webp output {}: {e}", req.output.display()))
        })?;
        let info = parse_webp_animation(&bytes).ok_or_else(|| {
            DriverError::NotMeasured(format!(
                "webp output {} is not a parseable animated WebP (RIFF/VP8X/ANIM/ANMF)",
                req.output.display()
            ))
        })?;
        (info.duration_ms as f64 / 1000.0, info.width, info.height)
    } else {
        let d = ffprobe_duration(&temp_output, 30)?;
        let (w, h) = if preset.is_audio() { (0, 0) } else { probe_frame(&temp_output, 30)? };
        (d, w, h)
    };
    let tol = if preset.is_gif() || preset.is_webp() { 0.5 } else { 0.15 };
    let verified = (preset.is_audio() || (w == preset.width && h == preset.height))
        && (out_dur - in_dur).abs() <= tol;
    if !verified {
        return Err(DriverError::NotMeasured(format!(
            "export output is {w}x{h}, {out_dur}s — expected {} and {in_dur}s (±{tol})",
            preset.frame_label()
        )));
    }
    publish_export(&temp_output, &req.output, req.overwrite)?;
    temp_guard.0 = None; // published; nothing left to clean up
    Ok(ExportResult {
        output: req.output.clone(), preset, output_duration_s: out_dur,
        width: w, height: h, capped, verified, encoder: encoder_label,
    })
}


/// Parsed animated-WebP container facts (RIFF chunk walk).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WebpAnimInfo {
    pub width: u32,
    pub height: u32,
    pub frames: u32,
    pub duration_ms: u64,
    pub loop_count: u16,
}

/// Parse RIFF/WEBP + VP8X (anim flag + canvas) + ANIM (loop) +
/// ANMF (per-frame durations). None = not animated WebP.
pub fn parse_webp_animation(bytes: &[u8]) -> Option<WebpAnimInfo> {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WEBP" {
        return None;
    }
    let u24 = |b: &[u8]| -> u32 { b[0] as u32 | (b[1] as u32) << 8 | (b[2] as u32) << 16 };
    let mut pos = 12usize;
    let (mut w, mut h, mut frames, mut duration_ms, mut loop_count) = (0u32, 0u32, 0u32, 0u64, 0u16);
    let mut animated = false;
    while pos + 8 <= bytes.len() {
        let fourcc = &bytes[pos..pos + 4];
        let size = u32::from_le_bytes(bytes[pos + 4..pos + 8].try_into().ok()?) as usize;
        let data = bytes.get(pos + 8..pos + 8 + size)?;
        match fourcc {
            b"VP8X" if data.len() >= 10 => {
                animated = data[0] & 0x02 != 0;
                w = u24(&data[4..7]) + 1;
                h = u24(&data[7..10]) + 1;
            }
            b"ANIM" if data.len() >= 6 => {
                loop_count = u16::from_le_bytes(data[4..6].try_into().ok()?);
            }
            b"ANMF" if data.len() >= 16 => {
                frames += 1;
                duration_ms += u24(&data[12..15]) as u64;
            }
            _ => {}
        }
        pos += 8 + size + (size % 2);
    }
    if animated && frames > 0 && w > 0 && h > 0 {
        Some(WebpAnimInfo { width: w, height: h, frames, duration_ms, loop_count })
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn presets_have_the_documented_caps() {
        assert_eq!(lookup_preset("reels").unwrap().duration_cap_s, 90.0);
        assert_eq!(lookup_preset("shorts").unwrap().duration_cap_s, 180.0);
        assert_eq!(lookup_preset("tiktok").unwrap().duration_cap_s, 600.0);
        assert_eq!(lookup_preset("reels").unwrap().width, 1080);
        assert_eq!(lookup_preset("reels").unwrap().height, 1920);
    }
    #[test]
    fn polish_presets_and_aliases() {
        let yt = lookup_preset("youtube").unwrap();
        assert_eq!((yt.width, yt.height, yt.kind), (1920, 1080, "video"));
        assert_eq!(lookup_preset("youtube-16x9").unwrap().name, "youtube");
        assert_eq!(lookup_preset("square-1x1").unwrap().width, 1080);
        let p = lookup_preset("4x5").unwrap();
        assert_eq!((p.name, p.width, p.height), ("portrait", 1080, 1350));
        let gif = lookup_preset("gif").unwrap();
        assert_eq!((gif.kind, gif.fps, gif.extension), ("gif", 15, "gif"));
        let webp = lookup_preset("animated-webp").unwrap();
        assert_eq!((webp.name, webp.kind, webp.extension), ("webp", "webp", "webp"));
        assert!(lookup_preset("mp3").unwrap().is_audio());
        assert_eq!(lookup_preset("audio-wav").unwrap().name, "wav");
        assert_eq!(lookup_preset("x").unwrap().width, 1920);
        assert!(lookup_preset("podcast").unwrap().is_audio());
        assert_eq!(PRESETS.len(), 12);
    }
    #[test]
    fn webp_container_parser() {
        // Minimal synthetic animated WebP: VP8X(anim,320x240)+ANIM+2xANMF(66ms).
        let mut b: Vec<u8> = Vec::new();
        let chunk = |b: &mut Vec<u8>, cc: &[u8; 4], data: &[u8]| {
            b.extend_from_slice(cc);
            b.extend_from_slice(&(data.len() as u32).to_le_bytes());
            b.extend_from_slice(data);
            if data.len() % 2 == 1 { b.push(0); }
        };
        let mut body: Vec<u8> = b"WEBP".to_vec();
        let mut vp8x = vec![0x12u8, 0, 0, 0];
        vp8x.extend_from_slice(&319u32.to_le_bytes()[..3]);
        vp8x.extend_from_slice(&239u32.to_le_bytes()[..3]);
        chunk(&mut body, b"VP8X", &vp8x);
        chunk(&mut body, b"ANIM", &[0, 0, 0, 0, 0, 0]);
        for _ in 0..2 {
            let mut anmf = vec![0u8; 16];
            anmf[12..15].copy_from_slice(&66u32.to_le_bytes()[..3]);
            chunk(&mut body, b"ANMF", &anmf);
        }
        b.extend_from_slice(b"RIFF");
        b.extend_from_slice(&(body.len() as u32).to_le_bytes());
        b.extend_from_slice(&body);
        let info = parse_webp_animation(&b).unwrap();
        assert_eq!((info.width, info.height, info.frames, info.duration_ms), (320, 240, 2, 132));
        assert!(parse_webp_animation(b"not webp at all").is_none());
    }
    #[test]
    fn unimplemented_preset_is_unsupported() {
        assert_eq!(lookup_preset("prores").unwrap_err().mcp_kind(), "unsupported");
    }
    #[test]
    fn overwrite_false_refuses_and_preserves_existing_output() {
        // Wave 21 B8 sentinel: existing output + overwrite:false
        // must refuse before rendering and leave the bytes intact.
        // The input is deliberately not media: refusal must come
        // from the overwrite check, not a probe failure.
        let dir = std::env::temp_dir().join(format!(
            "ali-export-overwrite-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let input = dir.join("in.mp4");
        let output = dir.join("sentinel.gif");
        std::fs::write(&input, b"not media").unwrap();
        std::fs::write(&output, b"SENTINEL-DO-NOT-OVERWRITE").unwrap();
        let req = ExportRequest {
            input: input.clone(), output: output.clone(),
            preset: "gif".into(), fit: "pad".into(), allow_long: false,
            overwrite: false, timeout_secs: 30,
            ffmpeg_skill_dir: PathBuf::from("/nonexistent"),
        };
        let e = run_export(&req).unwrap_err();
        assert_eq!(e.mcp_kind(), "input", "{e}");
        assert!(e.to_string().contains("overwrite:true"), "{e}");
        assert_eq!(std::fs::read(&output).unwrap(), b"SENTINEL-DO-NOT-OVERWRITE");
        // No temp render left behind either.
        let leftovers: Vec<_> = std::fs::read_dir(&dir).unwrap()
            .filter_map(|en| en.ok())
            .filter(|en| en.file_name().to_string_lossy().contains("ali-export"))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn publish_export_no_clobber_and_replace() {
        let dir = std::env::temp_dir().join(format!(
            "ali-export-publish-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let temp = dir.join(".tmp.gif");
        let output = dir.join("out.gif");
        std::fs::write(&output, b"old").unwrap();
        std::fs::write(&temp, b"new").unwrap();
        // overwrite:false onto an existing file: refuse, both intact.
        assert!(publish_export(&temp, &output, false).is_err());
        assert_eq!(std::fs::read(&output).unwrap(), b"old");
        assert_eq!(std::fs::read(&temp).unwrap(), b"new");
        // overwrite:true: atomic replace.
        publish_export(&temp, &output, true).unwrap();
        assert_eq!(std::fs::read(&output).unwrap(), b"new");
        assert!(!temp.exists());
        // overwrite:false onto a fresh path: publishes.
        let temp2 = dir.join(".tmp2.gif");
        let output2 = dir.join("out2.gif");
        std::fs::write(&temp2, b"fresh").unwrap();
        publish_export(&temp2, &output2, false).unwrap();
        assert_eq!(std::fs::read(&output2).unwrap(), b"fresh");
        assert!(!temp2.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn publish_export_symlink_semantics() {
        let dir = std::env::temp_dir().join(format!(
            "ali-export-symlink-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("target.gif");
        let output = dir.join("link.gif");
        let temp = dir.join(".tmp.gif");
        std::fs::write(&target, b"target-bytes").unwrap();
        std::os::unix::fs::symlink(&target, &output).unwrap();
        std::fs::write(&temp, b"rendered").unwrap();
        // overwrite:false refuses (the link exists); target intact.
        assert!(publish_export(&temp, &output, false).is_err());
        assert_eq!(std::fs::read(&target).unwrap(), b"target-bytes");
        // overwrite:true replaces the link itself, not its target.
        publish_export(&temp, &output, true).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"target-bytes");
        assert_eq!(std::fs::read(&output).unwrap(), b"rendered");
        assert!(!output.symlink_metadata().unwrap().file_type().is_symlink());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bad_fit_is_input_error() {
        let req = ExportRequest {
            input: PathBuf::from("nope.mp4"), output: PathBuf::from("out.mp4"),
            preset: "reels".into(), fit: "stretch".into(), allow_long: false,
            overwrite: false,
            timeout_secs: 30, ffmpeg_skill_dir: PathBuf::from("/nonexistent"),
        };
        assert_eq!(run_export(&req).unwrap_err().mcp_kind(), "input");
    }
}
