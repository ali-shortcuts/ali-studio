//! Photo round: slideshow / collage / before-after / beat-sync /
//! parallax / EXIF orientation. No model weights anywhere:
//! - Ken Burns pan/zoom per photo (ffmpeg zoompan on a 2x
//!   supersampled cover/contain canvas) with xfade transitions,
//! - collage grids (xstack, gaps, background, optional per-cell
//!   Ken Burns), still PNG or video,
//! - before/after slider (animated divider, ping-pong or sweep,
//!   optional labels),
//! - photo beat-sync: cuts on measured music beats (deterministic
//!   onset-flux detection from color_audio, labelled as such),
//! - parallax from a caller-supplied grayscale depth map,
//!   rendered pixel-by-pixel in native Rust (depth displacement,
//!   bilinear sampling, clamp edge fill — smearing at depth
//!   discontinuities is named, not hidden),
//! - EXIF orientation parsed in Rust (JPEG APP1 / PNG eXIf /
//!   TIFF IFD0 tag 0x0112) and applied with explicit
//!   transpose/flip filters on `-noautorotate` decode, so the
//!   correction is ours and reported per photo, never silently
//!   delegated to ffmpeg's autorotate.
//!
//! Every output is ffprobe-verified (duration + dimensions);
//! music loudness is measured on the written file when present.

use crate::driver_common::{check_input_output, run_with_timeout, DriverError};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

type Result<T> = std::result::Result<T, DriverError>;

fn inp(m: impl Into<String>) -> DriverError {
    DriverError::Input(m.into())
}

fn s(v: &str) -> String {
    v.to_string()
}

// ---------------------------------------------------------------- request

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PhotoRequest {
    /// slideshow | collage | before-after | beat-sync |
    /// parallax | orient
    pub action: String,
    pub output: String,
    /// slideshow / collage / beat-sync photos (in order).
    #[serde(default)]
    pub photos: Vec<String>,
    /// before-after: the two stills.
    #[serde(default)]
    pub before: Option<String>,
    #[serde(default)]
    pub after: Option<String>,
    /// parallax / orient single photo (or photos[0]).
    #[serde(default)]
    pub source: Option<String>,
    /// parallax grayscale depth map (bright = near).
    #[serde(default)]
    pub depth_map: Option<String>,
    /// Optional music track (required for beat-sync).
    #[serde(default)]
    pub music: Option<String>,
    #[serde(default = "default_width")]
    pub width: u32,
    #[serde(default = "default_height")]
    pub height: u32,
    #[serde(default = "default_fps")]
    pub fps: u32,
    /// slideshow/beat-sync: ms per photo (0 = 3000 slideshow;
    /// beat-sync derives from beats). Others: total ms
    /// (0 = action default).
    #[serde(default)]
    pub duration_ms: u64,
    /// xfade transition ms between photos (0 = hard cuts).
    /// Slideshow default 500 when unset via CLI; here 0 means
    /// the caller chose cuts — CLI/GUI pass 500.
    #[serde(default)]
    pub transition_ms: u64,
    /// xfade transition kind (fade, wipeleft, slideleft,
    /// circleopen, dissolve, ...). Validated against a list.
    #[serde(default = "default_transition")]
    pub transition: String,
    #[serde(default = "default_true")]
    pub ken_burns: bool,
    /// auto | zoom-in | zoom-out | pan-left | pan-right |
    /// pan-up | pan-down | none
    #[serde(default = "default_motion")]
    pub motion: String,
    /// End/start zoom factor for Ken Burns, 1.0..=2.0.
    #[serde(default = "default_zoom")]
    pub zoom: f32,
    /// cover | contain
    #[serde(default = "default_fit")]
    pub fit: String,
    /// Background RRGGBB for contain / collage gaps.
    #[serde(default = "default_bg")]
    pub background: String,
    /// Collage grid (0 = auto from photo count).
    #[serde(default)]
    pub cols: u32,
    #[serde(default)]
    pub rows: u32,
    #[serde(default = "default_gap")]
    pub gap_px: u32,
    /// before-after: horizontal | vertical
    #[serde(default = "default_slider_dir")]
    pub slider_direction: String,
    /// before-after: ping-pong | forward | reverse
    #[serde(default = "default_sweep")]
    pub sweep: String,
    #[serde(default)]
    pub before_label: String,
    #[serde(default)]
    pub after_label: String,
    #[serde(default)]
    pub font_path: Option<String>,
    /// beat-sync: beats per photo.
    #[serde(default = "default_beats_per_photo")]
    pub beats_per_photo: u32,
    /// beat-sync: cycle photos when beats outnumber them.
    #[serde(default = "default_true")]
    pub cycle: bool,
    /// parallax displacement strength in px at canvas scale.
    #[serde(default = "default_strength")]
    pub strength_px: f32,
    /// parallax: horizontal | vertical | diagonal
    #[serde(default = "default_parallax_dir")]
    pub parallax_direction: String,
    /// Apply EXIF orientation (default true). False keeps the
    /// stored pixel order, labelled in the result.
    #[serde(default = "default_true")]
    pub apply_exif: bool,
}
fn default_width() -> u32 { 1280 }
fn default_height() -> u32 { 720 }
fn default_fps() -> u32 { 30 }
fn default_transition() -> String { "fade".into() }
fn default_true() -> bool { true }
fn default_motion() -> String { "auto".into() }
fn default_zoom() -> f32 { 1.15 }
fn default_fit() -> String { "cover".into() }
fn default_bg() -> String { "101018".into() }
fn default_gap() -> u32 { 8 }
fn default_slider_dir() -> String { "horizontal".into() }
fn default_sweep() -> String { "ping-pong".into() }
fn default_beats_per_photo() -> u32 { 2 }
fn default_strength() -> f32 { 24.0 }
fn default_parallax_dir() -> String { "horizontal".into() }

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PhotoInfo {
    pub path: String,
    pub stored_width: u32,
    pub stored_height: u32,
    /// EXIF orientation 1..=8 when present in the file.
    pub exif_orientation: Option<u16>,
    /// Dimensions after orientation correction.
    pub display_width: u32,
    pub display_height: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PhotoResult {
    pub action: String,
    pub output: String,
    pub photos: Vec<PhotoInfo>,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub planned_ms: u64,
    pub measured_ms: Option<u64>,
    /// Photo cut/start times on the output timeline (slideshow
    /// and beat-sync; xfade starts when transitions are on).
    pub cuts_ms: Vec<u64>,
    /// Detected music beats (beat-sync only).
    pub beats_ms: Vec<u64>,
    pub bpm: Option<f64>,
    pub lufs_measured: Option<f64>,
    pub verified: bool,
    pub renderer: String,
    pub notes: Vec<String>,
}

// ---------------------------------------------------------------- EXIF

/// Parse EXIF orientation (tag 0x0112) from JPEG APP1, PNG eXIf
/// or a raw TIFF header. Bounded read (first 1 MiB — EXIF lives
/// in the header segments; a file that hides it deeper simply
/// reports None, labelled by the caller). Returns 1..=8.
pub fn exif_orientation(path: &Path) -> Option<u16> {
    let mut f = std::fs::File::open(path).ok()?;
    let mut buf = vec![0u8; 1024 * 1024];
    let n = f.read(&mut buf).ok()?;
    buf.truncate(n);
    exif_orientation_bytes(&buf)
}

pub fn exif_orientation_bytes(buf: &[u8]) -> Option<u16> {
    // JPEG: FFD8 then segments; APP1 (FFE1) "Exif\0\0" + TIFF.
    if buf.len() > 4 && buf[0] == 0xFF && buf[1] == 0xD8 {
        let mut i = 2usize;
        while i + 4 <= buf.len() {
            if buf[i] != 0xFF {
                break;
            }
            let marker = buf[i + 1];
            if marker == 0xDA || marker == 0xD9 {
                break; // SOS / EOI: metadata ended
            }
            let len = u16::from_be_bytes([buf[i + 2], buf[i + 3]]) as usize;
            if len < 2 || i + 2 + len > buf.len() {
                break;
            }
            let seg = &buf[i + 4..i + 2 + len];
            if marker == 0xE1 && seg.len() > 6 && &seg[..6] == b"Exif\0\0" {
                return tiff_orientation(&seg[6..]);
            }
            i += 2 + len;
        }
        return None;
    }
    // PNG: 8-byte signature, chunks; eXIf payload is raw TIFF.
    if buf.len() > 8 && &buf[..8] == b"\x89PNG\r\n\x1a\n" {
        let mut i = 8usize;
        while i + 12 <= buf.len() {
            let len = u32::from_be_bytes([buf[i], buf[i + 1], buf[i + 2], buf[i + 3]]) as usize;
            let kind = &buf[i + 4..i + 8];
            if i + 12 + len > buf.len() {
                break;
            }
            if kind == b"eXIf" {
                return tiff_orientation(&buf[i + 8..i + 8 + len]);
            }
            if kind == b"IEND" {
                break;
            }
            i += 12 + len;
        }
        return None;
    }
    // Raw TIFF.
    if buf.len() > 8 && (&buf[..2] == b"II" || &buf[..2] == b"MM") {
        return tiff_orientation(buf);
    }
    None
}

fn tiff_orientation(t: &[u8]) -> Option<u16> {
    if t.len() < 8 {
        return None;
    }
    let le = match &t[..2] {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let u16_at = |o: usize| -> Option<u16> {
        let b = t.get(o..o + 2)?;
        Some(if le {
            u16::from_le_bytes([b[0], b[1]])
        } else {
            u16::from_be_bytes([b[0], b[1]])
        })
    };
    let u32_at = |o: usize| -> Option<u32> {
        let b = t.get(o..o + 4)?;
        Some(if le {
            u32::from_le_bytes([b[0], b[1], b[2], b[3]])
        } else {
            u32::from_be_bytes([b[0], b[1], b[2], b[3]])
        })
    };
    if u16_at(2)? != 42 {
        return None;
    }
    let ifd = u32_at(4)? as usize;
    let count = u16_at(ifd)? as usize;
    if count > 512 {
        return None;
    }
    for k in 0..count {
        let e = ifd + 2 + k * 12;
        if u16_at(e)? == 0x0112 {
            // SHORT value lives in the first 2 bytes of the
            // 4-byte value field (endian-aware via u16_at).
            let v = u16_at(e + 8)?;
            return (1..=8).contains(&v).then_some(v);
        }
    }
    None
}

/// ffmpeg filter that turns stored pixels into display order
/// for an EXIF orientation (empty for 1 / none). Derived from
/// the EXIF row/column definitions; 5 = transpose main
/// diagonal, 7 = transverse anti-diagonal.
pub fn orientation_filter(orientation: Option<u16>) -> &'static str {
    match orientation {
        Some(2) => "hflip",
        Some(3) => "hflip,vflip",
        Some(4) => "vflip",
        Some(5) => "transpose=0",
        Some(6) => "transpose=1",
        Some(7) => "transpose=3",
        Some(8) => "transpose=2",
        _ => "",
    }
}

pub fn display_dims(w: u32, h: u32, orientation: Option<u16>) -> (u32, u32) {
    match orientation {
        Some(5..=8) => (h, w),
        _ => (w, h),
    }
}

// ---------------------------------------------------------------- helpers

fn probe_dims(path: &Path) -> Result<(u32, u32)> {
    let report = crate::probe_sync(&path.to_path_buf())
        .map_err(|e| DriverError::FfmpegError(format!("probe {}: {e}", path.display())))?;
    match (report.width, report.height) {
        (Some(w), Some(h)) if w > 0 && h > 0 => Ok((w, h)),
        _ => Err(inp(format!(
            "{}: no image/video stream with dimensions",
            path.display()
        ))),
    }
}

fn photo_info(path: &Path) -> Result<PhotoInfo> {
    if !path.is_file() {
        return Err(inp(format!("photo not found: {}", path.display())));
    }
    let (w, h) = probe_dims(path)?;
    let ori = exif_orientation(path);
    let (dw, dh) = display_dims(w, h, ori);
    Ok(PhotoInfo {
        path: path.to_string_lossy().into_owned(),
        stored_width: w,
        stored_height: h,
        exif_orientation: ori,
        display_width: dw,
        display_height: dh,
    })
}

fn hex_color(v: &str, what: &str) -> Result<String> {
    let raw = v.trim().trim_start_matches('#');
    if raw.len() != 6 || !raw.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(inp(format!("{what}: color {v:?} is not RRGGBB hex")));
    }
    Ok(raw.to_ascii_uppercase())
}

fn run_ffmpeg(args: &[String], what: &str) -> Result<()> {
    let (code, _out, stderr) = run_with_timeout("ffmpeg", args, None, 0, None)?;
    if code != 0 {
        let tail: String = stderr
            .chars()
            .rev()
            .take(700)
            .collect::<String>()
            .chars()
            .rev()
            .collect();
        return Err(DriverError::FfmpegError(format!(
            "ffmpeg {what} exit {code}: {tail}"
        )));
    }
    Ok(())
}

fn verify_output(path: &Path, want_w: u32, want_h: u32) -> Result<(Option<u64>, u32, u32)> {
    let report = crate::probe_sync(&path.to_path_buf())
        .map_err(|e| DriverError::FfmpegError(format!("probe output {}: {e}", path.display())))?;
    let (w, h) = (report.width.unwrap_or(0), report.height.unwrap_or(0));
    if w != want_w || h != want_h {
        return Err(DriverError::FfmpegError(format!(
            "output {} measured {w}x{h}, planned {want_w}x{want_h}",
            path.display()
        )));
    }
    let ms = if report.duration_s > 0.0 {
        Some((report.duration_s * 1000.0).round() as u64)
    } else {
        None
    };
    Ok((ms, w, h))
}

const XFADE_KINDS: &[&str] = &[
    "fade", "fadeblack", "fadewhite", "dissolve", "wipeleft", "wiperight",
    "wipeup", "wipedown", "slideleft", "slideright", "slideup", "slidedown",
    "circleopen", "circleclose", "radial", "smoothleft", "smoothright",
    "smoothup", "smoothdown", "pixelize", "diagtl", "diagtr", "diagbl",
    "diagbr",
];

/// Ken Burns motion for photo `idx`: (z0, z1, fx0, fx1, fy0, fy1)
/// where f is the crop-centre fraction 0..1 across the slack.
pub fn motion_params(motion: &str, zoom: f32, idx: usize) -> (f32, f32, f32, f32, f32, f32) {
    let z = zoom.clamp(1.0, 2.0);
    let m = if motion == "auto" {
        ["zoom-in", "pan-right", "zoom-out", "pan-left", "pan-down", "pan-up"][idx % 6]
    } else {
        motion
    };
    match m {
        "zoom-out" => (z, 1.0, 0.5, 0.5, 0.5, 0.5),
        "pan-left" => (z, z, 0.85, 0.15, 0.5, 0.5),
        "pan-right" => (z, z, 0.15, 0.85, 0.5, 0.5),
        "pan-up" => (z, z, 0.5, 0.5, 0.85, 0.15),
        "pan-down" => (z, z, 0.5, 0.5, 0.15, 0.85),
        "none" => (1.0, 1.0, 0.5, 0.5, 0.5, 0.5),
        _ => (1.0, z, 0.5, 0.5, 0.5, 0.5), // zoom-in
    }
}

/// Filter chain turning input `idx` into a WxH segment of
/// `frames` frames with orientation + fit + Ken Burns applied.
#[allow(clippy::too_many_arguments)]
fn segment_filter(
    idx: usize,
    info: &PhotoInfo,
    req: &PhotoRequest,
    w: u32,
    h: u32,
    frames: u64,
    motion_idx: usize,
) -> String {
    let mut parts: Vec<String> = Vec::new();
    if req.apply_exif {
        let f = orientation_filter(info.exif_orientation);
        if !f.is_empty() {
            parts.push(f.to_string());
        }
    }
    // 2x supersample canvas so zoompan crops stay smooth.
    let (sw, sh) = (w * 2, h * 2);
    if req.fit == "contain" {
        parts.push(format!(
            "scale={sw}:{sh}:force_original_aspect_ratio=decrease,\
             pad={sw}:{sh}:(ow-iw)/2:(oh-ih)/2:color=0x{}",
            req.background
        ));
    } else {
        parts.push(format!(
            "scale={sw}:{sh}:force_original_aspect_ratio=increase,crop={sw}:{sh}"
        ));
    }
    parts.push("setsar=1".into());
    if req.ken_burns && frames > 1 {
        let (z0, z1, fx0, fx1, fy0, fy1) =
            motion_params(&req.motion, req.zoom, motion_idx);
        let n = (frames - 1) as f32;
        // progress p = on/n; commas inside exprs escaped for
        // the filter parser.
        parts.push(format!(
            "zoompan=z='{z0:.4}+({z1:.4}-{z0:.4})*on/{n:.1}':\
             x='(in_w-in_w/zoom)*({fx0:.3}+({fx1:.3}-{fx0:.3})*on/{n:.1})':\
             y='(in_h-in_h/zoom)*({fy0:.3}+({fy1:.3}-{fy0:.3})*on/{n:.1})':\
             d=1:s={w}x{h}:fps={fps}",
            fps = req.fps
        ));
    } else {
        parts.push(format!("scale={w}:{h}"));
    }
    parts.push("format=yuv420p".into());
    format!("[{idx}:v]{}[seg{idx}]", parts.join(","))
}

/// Build slideshow/beat-sync: segments joined by xfade (or
/// concat cuts), optional music trimmed/faded to total.
/// `intervals_ms[i]` = screen time of photo i; segment i is
/// rendered interval+transition long (except last) so xfade
/// starts land exactly on cumulative interval boundaries.
fn render_sequence(
    req: &PhotoRequest,
    infos: &[PhotoInfo],
    intervals_ms: &[u64],
    out: &Path,
) -> Result<(u64, Vec<u64>)> {
    let n = infos.len();
    let trans = if n > 1 { req.transition_ms } else { 0 };
    if trans > 0 {
        if !XFADE_KINDS.contains(&req.transition.as_str()) {
            return Err(inp(format!(
                "unknown transition {:?} (one of {})",
                req.transition,
                XFADE_KINDS.join("|")
            )));
        }
        let min_interval = intervals_ms.iter().min().copied().unwrap_or(0);
        if trans >= min_interval {
            return Err(inp(format!(
                "transition_ms {trans} must be shorter than the shortest photo interval {min_interval} ms"
            )));
        }
    }
    let total_ms: u64 = intervals_ms.iter().sum();
    let mut cuts = Vec::with_capacity(n);
    let mut acc = 0u64;
    for iv in intervals_ms {
        cuts.push(acc);
        acc += iv;
    }

    let mut args: Vec<String> = vec![s("-y"), s("-v"), s("error")];
    let mut filters: Vec<String> = Vec::new();
    for (i, info) in infos.iter().enumerate() {
        let seg_ms = intervals_ms[i] + if i + 1 < n { trans } else { 0 };
        args.extend([
            s("-noautorotate"),
            s("-loop"), s("1"),
            s("-framerate"), req.fps.to_string(),
            s("-t"), format!("{:.3}", seg_ms as f64 / 1000.0),
            s("-i"), info.path.clone(),
        ]);
        let frames = (seg_ms * req.fps as u64 / 1000).max(1);
        filters.push(segment_filter(i, info, req, req.width, req.height, frames, i));
    }
    let music_idx = if let Some(music) = &req.music {
        args.extend([
            s("-stream_loop"), s("-1"),
            s("-i"), music.clone(),
        ]);
        Some(n)
    } else {
        None
    };

    // Join segments.
    let mut cur = "seg0".to_string();
    if n == 1 {
        filters.push(format!("[seg0]null[vout]"));
    } else if trans == 0 {
        let labels: String = (0..n).map(|i| format!("[seg{i}]")).collect();
        filters.push(format!("{labels}concat=n={n}:v=1:a=0[vout]"));
    } else {
        for i in 1..n {
            let offset = cuts[i] as f64 / 1000.0;
            let label = if i + 1 == n { "vout".into() } else { format!("xf{i}") };
            filters.push(format!(
                "[{cur}][seg{i}]xfade=transition={}:duration={:.3}:offset={offset:.3}[{label}]",
                req.transition,
                trans as f64 / 1000.0
            ));
            cur = label;
        }
    }
    if let Some(mi) = music_idx {
        let fade_start = (total_ms.saturating_sub(600)) as f64 / 1000.0;
        filters.push(format!(
            "[{mi}:a]atrim=0:{:.3},asetpts=PTS-STARTPTS,\
             afade=t=out:st={fade_start:.3}:d=0.6[aout]",
            total_ms as f64 / 1000.0
        ));
    }
    args.extend([
        s("-filter_complex"), filters.join(";"),
        s("-map"), s("[vout]"),
    ]);
    if music_idx.is_some() {
        args.extend([s("-map"), s("[aout]"), s("-c:a"), s("aac"), s("-b:a"), s("160k")]);
    }
    args.extend([
        s("-c:v"), s("libx264"), s("-preset"), s("medium"),
        s("-crf"), s("18"), s("-r"), req.fps.to_string(),
        s("-t"), format!("{:.3}", total_ms as f64 / 1000.0),
        out.to_string_lossy().into_owned(),
    ]);
    run_ffmpeg(&args, "photo sequence")?;
    Ok((total_ms, cuts))
}

fn validate_common(req: &PhotoRequest) -> Result<PathBuf> {
    if !(16..=7680).contains(&req.width) || !(16..=4320).contains(&req.height) {
        return Err(inp(format!(
            "canvas {}x{} out of range (16..=7680 x 16..=4320)",
            req.width, req.height
        )));
    }
    if !(1..=120).contains(&req.fps) {
        return Err(inp(format!("fps {} out of range 1..=120", req.fps)));
    }
    if !(1.0..=2.0).contains(&req.zoom) {
        return Err(inp(format!("zoom {} out of range 1.0..=2.0", req.zoom)));
    }
    if !["auto", "zoom-in", "zoom-out", "pan-left", "pan-right", "pan-up", "pan-down", "none"]
        .contains(&req.motion.as_str())
    {
        return Err(inp(format!("unknown motion {:?}", req.motion)));
    }
    if !["cover", "contain"].contains(&req.fit.as_str()) {
        return Err(inp(format!("unknown fit {:?} (cover|contain)", req.fit)));
    }
    let out = PathBuf::from(&req.output);
    if let Some(parent) = out.parent() {
        if !parent.as_os_str().is_empty() && !parent.is_dir() {
            return Err(inp(format!(
                "output directory does not exist: {}",
                parent.display()
            )));
        }
    }
    if let Some(music) = &req.music {
        if !Path::new(music).is_file() {
            return Err(inp(format!("music not found: {music}")));
        }
        check_input_output(Path::new(music), &out)?;
    }
    Ok(out)
}

fn check_video_ext(out: &Path, action: &str) -> Result<()> {
    let ext = out
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if !["mp4", "mov", "mkv"].contains(&ext.as_str()) {
        return Err(inp(format!(
            "{action} output must be .mp4/.mov/.mkv, got {}",
            out.display()
        )));
    }
    Ok(())
}

fn infos_for(paths: &[String], out: &Path) -> Result<Vec<PhotoInfo>> {
    let mut infos = Vec::with_capacity(paths.len());
    for p in paths {
        check_input_output(Path::new(p), out)?;
        infos.push(photo_info(Path::new(p))?);
    }
    Ok(infos)
}

fn exif_notes(infos: &[PhotoInfo], apply: bool) -> Vec<String> {
    let mut notes = Vec::new();
    for info in infos {
        match info.exif_orientation {
            Some(o) if o != 1 && apply => notes.push(format!(
                "{}: EXIF orientation {o} applied ({}x{} stored -> {}x{} display)",
                info.path, info.stored_width, info.stored_height,
                info.display_width, info.display_height
            )),
            Some(o) if o != 1 => notes.push(format!(
                "{}: EXIF orientation {o} present but apply_exif=false — stored pixel order kept",
                info.path
            )),
            _ => {}
        }
    }
    notes
}

fn finish(
    req: &PhotoRequest,
    infos: Vec<PhotoInfo>,
    planned_ms: u64,
    cuts_ms: Vec<u64>,
    beats_ms: Vec<u64>,
    bpm: Option<f64>,
    mut notes: Vec<String>,
    renderer: &str,
) -> Result<PhotoResult> {
    let out = Path::new(&req.output);
    let still = matches!(
        out.extension().map(|e| e.to_string_lossy().to_lowercase()).as_deref(),
        Some("png") | Some("jpg") | Some("jpeg")
    );
    let (want_w, want_h) = if req.action == "orient" {
        infos
            .first()
            .map(|i| {
                if req.apply_exif {
                    (i.display_width, i.display_height)
                } else {
                    (i.stored_width, i.stored_height)
                }
            })
            .unwrap_or((req.width, req.height))
    } else {
        (req.width, req.height)
    };
    let (measured_ms, w, h) = verify_output(out, want_w, want_h)?;
    if !still {
        if let Some(m) = measured_ms {
            let tol = 1000 / req.fps.max(1) as u64 + 120;
            if m.abs_diff(planned_ms) > tol {
                return Err(DriverError::FfmpegError(format!(
                    "output measured {m} ms, planned {planned_ms} ms (tolerance {tol} ms)"
                )));
            }
        }
    }
    notes.extend(exif_notes(&infos, req.apply_exif));
    let lufs = if req.music.is_some() && !still {
        crate::color_audio::measure_lufs(out)
    } else {
        None
    };
    Ok(PhotoResult {
        action: req.action.clone(),
        output: req.output.clone(),
        photos: infos,
        width: w,
        height: h,
        fps: req.fps,
        planned_ms,
        measured_ms,
        cuts_ms,
        beats_ms,
        bpm,
        lufs_measured: lufs,
        verified: true,
        renderer: renderer.into(),
        notes,
    })
}

// ---------------------------------------------------------------- actions

fn slideshow(req: &PhotoRequest, out: &Path) -> Result<PhotoResult> {
    check_video_ext(out, "slideshow")?;
    if req.photos.is_empty() || req.photos.len() > 64 {
        return Err(inp(format!(
            "slideshow needs 1..=64 photos, got {}",
            req.photos.len()
        )));
    }
    let infos = infos_for(&req.photos, out)?;
    let per = if req.duration_ms == 0 { 3000 } else { req.duration_ms };
    if !(400..=60_000).contains(&per) {
        return Err(inp(format!(
            "duration_ms per photo {per} out of range 400..=60000"
        )));
    }
    let intervals = vec![per; infos.len()];
    let (total, cuts) = render_sequence(req, &infos, &intervals, out)?;
    let notes = vec![format!(
        "{} photo(s) x {per} ms, transition {} ms ({}), ken_burns={} motion={} zoom={:.2}, fit={}",
        infos.len(), req.transition_ms, req.transition, req.ken_burns,
        req.motion, req.zoom, req.fit
    )];
    finish(req, infos, total, cuts, Vec::new(), None, notes,
           "ffmpeg zoompan Ken Burns + xfade (EXIF parsed in Rust)")
}

/// Auto grid: near-square cells for the canvas aspect.
pub fn auto_grid(n: usize, w: u32, h: u32) -> (u32, u32) {
    let mut best = (1u32, n as u32);
    let mut best_err = f64::MAX;
    for cols in 1..=(n as u32) {
        let rows = (n as u32).div_ceil(cols);
        let cell_aspect = (w as f64 / cols as f64) / (h as f64 / rows as f64);
        let err = (cell_aspect.ln()).abs() + (cols * rows - n as u32) as f64 * 0.35;
        if err < best_err {
            best_err = err;
            best = (cols, rows);
        }
    }
    best
}

fn collage(req: &PhotoRequest, out: &Path) -> Result<PhotoResult> {
    let ext = out
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let still = ["png", "jpg", "jpeg"].contains(&ext.as_str());
    if !still {
        check_video_ext(out, "collage")?;
    }
    if req.photos.len() < 2 || req.photos.len() > 36 {
        return Err(inp(format!(
            "collage needs 2..=36 photos, got {}",
            req.photos.len()
        )));
    }
    let infos = infos_for(&req.photos, out)?;
    let n = infos.len() as u32;
    let (cols, rows) = match (req.cols, req.rows) {
        (0, 0) => auto_grid(infos.len(), req.width, req.height),
        (c, 0) => (c, n.div_ceil(c)),
        (0, r) => (n.div_ceil(r), r),
        (c, r) => (c, r),
    };
    if cols == 0 || rows == 0 || cols > 12 || rows > 12 {
        return Err(inp(format!("collage grid {cols}x{rows} out of range")));
    }
    if cols * rows < n {
        return Err(inp(format!(
            "collage grid {cols}x{rows} has {} cells for {n} photos — increase cols/rows",
            cols * rows
        )));
    }
    let gap = req.gap_px.min(128);
    let cell_w = (req.width.saturating_sub(gap * (cols + 1))) / cols;
    let cell_h = (req.height.saturating_sub(gap * (rows + 1))) / rows;
    if cell_w < 16 || cell_h < 16 {
        return Err(inp(format!(
            "collage cells {cell_w}x{cell_h} too small for canvas {}x{} grid {cols}x{rows} gap {gap}",
            req.width, req.height
        )));
    }
    let total_ms = if still {
        0
    } else if req.duration_ms == 0 {
        4000
    } else {
        req.duration_ms
    };
    if !still && !(400..=120_000).contains(&total_ms) {
        return Err(inp(format!("collage duration_ms {total_ms} out of range")));
    }
    let cells = (cols * rows) as usize;
    let mut args: Vec<String> = vec![s("-y"), s("-v"), s("error")];
    let mut filters: Vec<String> = Vec::new();
    let frames = (total_ms * req.fps as u64 / 1000).max(1);
    for cell in 0..cells {
        let info = &infos[cell % infos.len()];
        args.extend([
            s("-noautorotate"),
            s("-loop"), s("1"),
            s("-framerate"), req.fps.to_string(),
            s("-t"), format!("{:.3}", (total_ms.max(100)) as f64 / 1000.0),
            s("-i"), info.path.clone(),
        ]);
        let mut cell_req = req.clone();
        if still {
            cell_req.ken_burns = false;
        }
        // segment_filter labels [seg{idx}]; rename to cell label.
        let f = segment_filter(cell, info, &cell_req, cell_w, cell_h, frames, cell);
        filters.push(f.replace(&format!("[seg{cell}]"), &format!("[cell{cell}]")));
    }
    let music_idx = if !still {
        if let Some(music) = &req.music {
            args.extend([s("-stream_loop"), s("-1"), s("-i"), music.clone()]);
            Some(cells)
        } else {
            None
        }
    } else {
        None
    };
    let labels: String = (0..cells).map(|i| format!("[cell{i}]")).collect();
    let layout: Vec<String> = (0..cells)
        .map(|i| {
            let (c, r) = ((i as u32 % cols), (i as u32 / cols));
            format!("{}_{}", gap + c * (cell_w + gap), gap + r * (cell_h + gap))
        })
        .collect();
    filters.push(format!(
        "{labels}xstack=inputs={cells}:layout={}:fill=0x{}[grid]",
        layout.join("|"),
        req.background
    ));
    filters.push(format!(
        "[grid]pad={}:{}:0:0:color=0x{},format=yuv420p[vout]",
        req.width, req.height, req.background
    ));
    if let Some(mi) = music_idx {
        let fade_start = (total_ms.saturating_sub(600)) as f64 / 1000.0;
        filters.push(format!(
            "[{mi}:a]atrim=0:{:.3},asetpts=PTS-STARTPTS,afade=t=out:st={fade_start:.3}:d=0.6[aout]",
            total_ms as f64 / 1000.0
        ));
    }
    args.extend([s("-filter_complex"), filters.join(";"), s("-map"), s("[vout]")]);
    if music_idx.is_some() {
        args.extend([s("-map"), s("[aout]"), s("-c:a"), s("aac"), s("-b:a"), s("160k")]);
    }
    if still {
        args.extend([s("-frames:v"), s("1")]);
    } else {
        args.extend([
            s("-c:v"), s("libx264"), s("-preset"), s("medium"),
            s("-crf"), s("18"), s("-r"), req.fps.to_string(),
            s("-t"), format!("{:.3}", total_ms as f64 / 1000.0),
        ]);
    }
    args.push(out.to_string_lossy().into_owned());
    run_ffmpeg(&args, "photo collage")?;
    let mut notes = vec![format!(
        "collage {cols}x{rows} cells {cell_w}x{cell_h} gap {gap}px bg #{}",
        req.background
    )];
    if cells > infos.len() {
        notes.push(format!(
            "{} cell(s) filled by cycling photos ({} photos, {cells} cells)",
            cells - infos.len(),
            infos.len()
        ));
    }
    finish(req, infos, total_ms, Vec::new(), Vec::new(), None, notes,
           "ffmpeg xstack collage (EXIF parsed in Rust)")
}

/// Slider position expression p(t) in 0..1 for geq/drawbox.
pub fn slider_expr(sweep: &str, dur_s: f64) -> String {
    match sweep {
        "forward" => format!("(0.05+0.90*min(T/{dur_s:.3}\\,1))"),
        "reverse" => format!("(0.95-0.90*min(T/{dur_s:.3}\\,1))"),
        // ping-pong: 0.15 -> 0.85 -> 0.15, smooth cosine.
        _ => format!("(0.5-0.35*cos(2*PI*T/{dur_s:.3}))"),
    }
}

fn esc_drawtext_path(p: &Path) -> String {
    p.to_string_lossy()
        .replace('\\', "\\\\")
        .replace(':', "\\:")
        .replace('\'', "\\'")
}

fn before_after(req: &PhotoRequest, out: &Path) -> Result<PhotoResult> {
    check_video_ext(out, "before-after")?;
    let (Some(before), Some(after)) = (&req.before, &req.after) else {
        return Err(inp("before-after needs before and after photo paths"));
    };
    if !["horizontal", "vertical"].contains(&req.slider_direction.as_str()) {
        return Err(inp(format!(
            "unknown slider_direction {:?} (horizontal|vertical)",
            req.slider_direction
        )));
    }
    if !["ping-pong", "forward", "reverse"].contains(&req.sweep.as_str()) {
        return Err(inp(format!(
            "unknown sweep {:?} (ping-pong|forward|reverse)",
            req.sweep
        )));
    }
    let infos = infos_for(&[before.clone(), after.clone()], out)?;
    let total_ms = if req.duration_ms == 0 { 4000 } else { req.duration_ms };
    if !(800..=120_000).contains(&total_ms) {
        return Err(inp(format!("before-after duration_ms {total_ms} out of range")));
    }
    let dur_s = total_ms as f64 / 1000.0;
    let p = slider_expr(&req.sweep, dur_s);
    let horiz = req.slider_direction == "horizontal";
    // After image masked to the slider side via geq alpha;
    // divider painted in the same pass (white band at p).
    let (axis, dim) = if horiz { ("X", "W") } else { ("Y", "H") };
    let alpha = format!(
        "if(lt(abs({axis}-{dim}*{p})\\,2)\\,255\\,if(lt({axis}\\,{dim}*{p})\\,255\\,0))"
    );
    let white = format!("if(lt(abs({axis}-{dim}*{p})\\,2)\\,255\\,r(X\\,Y))");
    let white_g = format!("if(lt(abs({axis}-{dim}*{p})\\,2)\\,255\\,g(X\\,Y))");
    let white_b = format!("if(lt(abs({axis}-{dim}*{p})\\,2)\\,255\\,b(X\\,Y))");

    let mut args: Vec<String> = vec![s("-y"), s("-v"), s("error")];
    let mut filters: Vec<String> = Vec::new();
    for (i, info) in infos.iter().enumerate() {
        args.extend([
            s("-noautorotate"),
            s("-loop"), s("1"),
            s("-framerate"), req.fps.to_string(),
            s("-t"), format!("{dur_s:.3}"),
            s("-i"), info.path.clone(),
        ]);
        let mut parts: Vec<String> = Vec::new();
        if req.apply_exif {
            let f = orientation_filter(info.exif_orientation);
            if !f.is_empty() {
                parts.push(f.to_string());
            }
        }
        if req.fit == "contain" {
            parts.push(format!(
                "scale={}:{}:force_original_aspect_ratio=decrease,\
                 pad={}:{}:(ow-iw)/2:(oh-ih)/2:color=0x{}",
                req.width, req.height, req.width, req.height, req.background
            ));
        } else {
            parts.push(format!(
                "scale={}:{}:force_original_aspect_ratio=increase,crop={}:{}",
                req.width, req.height, req.width, req.height
            ));
        }
        parts.push("setsar=1".into());
        if i == 1 {
            parts.push("format=rgba".into());
            parts.push(format!(
                "geq=r='{white}':g='{white_g}':b='{white_b}':a='{alpha}'"
            ));
        } else {
            parts.push("format=yuv420p".into());
        }
        filters.push(format!("[{i}:v]{}[ba{i}]", parts.join(",")));
    }
    let music_idx = if let Some(music) = &req.music {
        args.extend([s("-stream_loop"), s("-1"), s("-i"), music.clone()]);
        Some(2)
    } else {
        None
    };
    let mut comp = "[ba0][ba1]overlay=0:0".to_string();
    // Optional labels via textfiles (expansion=none: caller text
    // can never inject drawtext expressions).
    let mut label_files: Vec<PathBuf> = Vec::new();
    let font = match &req.font_path {
        Some(fp) => {
            if !Path::new(fp).is_file() {
                return Err(inp(format!("font not found: {fp}")));
            }
            format!("fontfile='{}':", esc_drawtext_path(Path::new(fp)))
        }
        None => String::new(),
    };
    for (label, x, y) in [
        (&req.before_label, "w-text_w-24", "24"),
        (&req.after_label, "24", "24"),
    ] {
        if label.trim().is_empty() {
            continue;
        }
        let tf = std::env::temp_dir().join(format!(
            "ali-studio-photo-label-{}-{}.txt",
            std::process::id(),
            label_files.len()
        ));
        std::fs::write(&tf, label)
            .map_err(|e| inp(format!("label textfile: {e}")))?;
        comp.push_str(&format!(
            ",drawtext=textfile='{}':expansion=none:{font}fontcolor=white:\
             fontsize=36:box=1:boxcolor=black@0.55:boxborderw=12:x={x}:y={y}",
            esc_drawtext_path(&tf)
        ));
        label_files.push(tf);
    }
    comp.push_str(",format=yuv420p[vout]");
    filters.push(comp);
    if let Some(mi) = music_idx {
        let fade_start = (total_ms.saturating_sub(600)) as f64 / 1000.0;
        filters.push(format!(
            "[{mi}:a]atrim=0:{dur_s:.3},asetpts=PTS-STARTPTS,afade=t=out:st={fade_start:.3}:d=0.6[aout]"
        ));
    }
    args.extend([s("-filter_complex"), filters.join(";"), s("-map"), s("[vout]")]);
    if music_idx.is_some() {
        args.extend([s("-map"), s("[aout]"), s("-c:a"), s("aac"), s("-b:a"), s("160k")]);
    }
    args.extend([
        s("-c:v"), s("libx264"), s("-preset"), s("medium"),
        s("-crf"), s("18"), s("-r"), req.fps.to_string(),
        s("-t"), format!("{dur_s:.3}"),
        out.to_string_lossy().into_owned(),
    ]);
    let r = run_ffmpeg(&args, "photo before-after");
    for tf in label_files {
        let _ = std::fs::remove_file(tf);
    }
    r?;
    let notes = vec![format!(
        "before/after slider {} sweep={} (after revealed left/top of divider)",
        req.slider_direction, req.sweep
    )];
    finish(req, infos, total_ms, Vec::new(), Vec::new(), None, notes,
           "ffmpeg geq slider mask + overlay (EXIF parsed in Rust)")
}

/// Cut intervals for beat-sync from detected beats: photo changes
/// every `beats_per_photo` beats; first photo starts at 0 (or at
/// the first beat when it lands after 400 ms — labelled by the
/// caller via cuts). Returns (intervals, cut_times_used).
pub fn beat_intervals(
    beats_ms: &[u64],
    beats_per_photo: u32,
    music_ms: u64,
    cap_ms: u64,
) -> Vec<u64> {
    let bpp = beats_per_photo.max(1) as usize;
    let end = if cap_ms > 0 { cap_ms.min(music_ms) } else { music_ms };
    let mut cuts: Vec<u64> = vec![0];
    let mut i = 0usize;
    while i + bpp < beats_ms.len() {
        let t = beats_ms[i + bpp];
        if t >= end {
            break;
        }
        if t > *cuts.last().unwrap() {
            cuts.push(t);
        }
        i += bpp;
    }
    // If beats run out before the music ends, keep cutting at the
    // last measured beat interval (labelled extrapolation).
    if cuts.len() >= 2 {
        let last_interval = cuts[cuts.len() - 1] - cuts[cuts.len() - 2];
        while *cuts.last().unwrap() + last_interval < end && last_interval >= 200 {
            let nxt = cuts.last().unwrap() + last_interval;
            cuts.push(nxt);
        }
    }
    let mut intervals: Vec<u64> = cuts
        .windows(2)
        .map(|w| w[1] - w[0])
        .collect();
    if let Some(last) = cuts.last() {
        if end > *last {
            intervals.push(end - last);
        }
    }
    intervals.retain(|iv| *iv >= 120);
    intervals
}

fn beat_sync(req: &PhotoRequest, out: &Path) -> Result<PhotoResult> {
    check_video_ext(out, "beat-sync")?;
    if req.photos.is_empty() || req.photos.len() > 64 {
        return Err(inp(format!(
            "beat-sync needs 1..=64 photos, got {}",
            req.photos.len()
        )));
    }
    let Some(music) = &req.music else {
        return Err(inp("beat-sync needs music (beats are measured from it)"));
    };
    if !(1..=16).contains(&req.beats_per_photo) {
        return Err(inp(format!(
            "beats_per_photo {} out of range 1..=16",
            req.beats_per_photo
        )));
    }
    let infos = infos_for(&req.photos, out)?;
    let beats = crate::color_audio::detect_beats(Path::new(music), 250, 6.0)
        .map_err(|e| match e {
            crate::VideoError::NotMeasured(m) => DriverError::NotMeasured(m),
            crate::VideoError::MissingTool(m) => DriverError::MissingTool(m),
            crate::VideoError::InvalidInput(m) => DriverError::Input(m),
            other => DriverError::FfmpegError(other.to_string()),
        })?;
    if beats.beats_ms.len() < 2 {
        return Err(DriverError::NotMeasured(format!(
            "only {} beat(s) measured in {music} — beat-sync needs a clearer rhythm",
            beats.beats_ms.len()
        )));
    }
    let music_ms = crate::driver_common::ffprobe_duration(Path::new(music), 30)
        .map(|d| (d * 1000.0).round() as u64)?;
    let intervals = beat_intervals(
        &beats.beats_ms,
        req.beats_per_photo,
        music_ms,
        req.duration_ms,
    );
    if intervals.is_empty() {
        return Err(DriverError::NotMeasured(
            "no usable beat intervals measured".into(),
        ));
    }
    if intervals.len() > 128 {
        return Err(inp(format!(
            "beat-sync would need {} photo slots (cap 128) — raise beats_per_photo or cap duration_ms",
            intervals.len()
        )));
    }
    if !req.cycle && intervals.len() > infos.len() {
        return Err(inp(format!(
            "{} beat slots but {} photos and cycle=false",
            intervals.len(),
            infos.len()
        )));
    }
    // Expand infos by cycling so render_sequence sees one segment
    // per interval; result photos stay the caller's list.
    let seg_infos: Vec<PhotoInfo> = (0..intervals.len())
        .map(|i| infos[i % infos.len()].clone())
        .collect();
    let mut seq_req = req.clone();
    // Transitions must fit the shortest interval; clamp with a
    // note instead of refusing a musical render.
    let min_iv = intervals.iter().min().copied().unwrap_or(0);
    let mut notes = vec![format!(
        "beats measured by {} ({} beats, bpm {:?}); {} photo slot(s), {} beat(s)/photo",
        beats.method,
        beats.beats_ms.len(),
        beats.bpm.map(|b| (b * 10.0).round() / 10.0),
        intervals.len(),
        req.beats_per_photo
    )];
    if seq_req.transition_ms >= min_iv && min_iv > 0 {
        let clamped = (min_iv / 3).max(0);
        notes.push(format!(
            "transition_ms {} clamped to {clamped} (shortest beat interval {min_iv} ms)",
            seq_req.transition_ms
        ));
        seq_req.transition_ms = clamped;
    }
    if intervals.len() > infos.len() {
        notes.push(format!(
            "photos cycled {}x to fill beat slots",
            intervals.len().div_ceil(infos.len())
        ));
    }
    let (total, cuts) = render_sequence(&seq_req, &seg_infos, &intervals, out)?;
    finish(req, infos, total, cuts, beats.beats_ms, beats.bpm, notes,
           "ffmpeg zoompan/xfade on measured beats (onset-flux, deterministic)")
}

// ---------------------------------------------------------------- parallax

/// Raw pixel decode with a binary-safe pipe (the shared runner
/// captures text; pixels need bytes).
fn decode_raw(
    path: &Path,
    orientation: Option<u16>,
    apply_exif: bool,
    w: u32,
    h: u32,
    gray: bool,
) -> Result<Vec<u8>> {
    let mut parts: Vec<String> = Vec::new();
    if apply_exif {
        let f = orientation_filter(orientation);
        if !f.is_empty() {
            parts.push(f.to_string());
        }
    }
    parts.push(format!(
        "scale={w}:{h}:force_original_aspect_ratio=increase,crop={w}:{h},setsar=1"
    ));
    parts.push(if gray { s("format=gray") } else { s("format=rgb24") });
    let out = Command::new("ffmpeg")
        .args([
            "-v", "error", "-noautorotate",
            "-i", &path.to_string_lossy(),
            "-frames:v", "1",
            "-vf", &parts.join(","),
            "-f", "rawvideo", "pipe:1",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| DriverError::MissingTool(format!("failed to spawn ffmpeg: {e}")))?;
    if !out.status.success() {
        return Err(DriverError::FfmpegError(format!(
            "ffmpeg decode {} exit {}: {}",
            path.display(),
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    let expect = (w * h * if gray { 1 } else { 3 }) as usize;
    if out.stdout.len() < expect {
        return Err(DriverError::FfmpegError(format!(
            "decode {} produced {} bytes, expected {expect}",
            path.display(),
            out.stdout.len()
        )));
    }
    Ok(out.stdout[..expect].to_vec())
}

/// One parallax frame: sample the (canvas+margin) photo with a
/// depth-scaled offset. Bright depth = near = moves most.
/// Bilinear, clamp-to-edge (depth edges smear — named limit).
#[allow(clippy::too_many_arguments)]
pub fn parallax_frame(
    photo: &[u8],
    depth: &[u8],
    src_w: u32,
    src_h: u32,
    w: u32,
    h: u32,
    margin: u32,
    phase: f32,
    strength: f32,
    direction: &str,
) -> Vec<u8> {
    let (dx, dy) = match direction {
        "vertical" => (0.0, 1.0),
        "diagonal" => (0.7071, 0.7071),
        _ => (1.0, 0.0),
    };
    let mut out = vec![0u8; (w * h * 3) as usize];
    let sample = |sx: f32, sy: f32, c: usize| -> u8 {
        let x0 = sx.floor().clamp(0.0, (src_w - 1) as f32);
        let y0 = sy.floor().clamp(0.0, (src_h - 1) as f32);
        let x1 = (x0 + 1.0).min((src_w - 1) as f32);
        let y1 = (y0 + 1.0).min((src_h - 1) as f32);
        let fx = (sx - x0).clamp(0.0, 1.0);
        let fy = (sy - y0).clamp(0.0, 1.0);
        let at = |x: f32, y: f32| -> f32 {
            photo[((y as u32 * src_w + x as u32) * 3) as usize + c] as f32
        };
        let v = at(x0, y0) * (1.0 - fx) * (1.0 - fy)
            + at(x1, y0) * fx * (1.0 - fy)
            + at(x0, y1) * (1.0 - fx) * fy
            + at(x1, y1) * fx * fy;
        v.round().clamp(0.0, 255.0) as u8
    };
    for y in 0..h {
        for x in 0..w {
            let d = depth[((y + margin) * src_w + (x + margin)) as usize] as f32 / 255.0;
            // Near (bright) shifts against the camera move;
            // far (dark) shifts with it, half strength each way.
            let shift = (d - 0.5) * 2.0 * strength * phase;
            let sx = x as f32 + margin as f32 - shift * dx;
            let sy = y as f32 + margin as f32 - shift * dy;
            let o = ((y * w + x) * 3) as usize;
            for c in 0..3 {
                out[o + c] = sample(sx, sy, c);
            }
        }
    }
    out
}

fn parallax(req: &PhotoRequest, out: &Path) -> Result<PhotoResult> {
    check_video_ext(out, "parallax")?;
    let src = req
        .source
        .clone()
        .or_else(|| req.photos.first().cloned())
        .ok_or_else(|| inp("parallax needs source photo"))?;
    let Some(depth_path) = &req.depth_map else {
        return Err(inp(
            "parallax needs depth_map (caller grayscale image, bright = near; no depth model is bundled)",
        ));
    };
    if !["horizontal", "vertical", "diagonal"].contains(&req.parallax_direction.as_str()) {
        return Err(inp(format!(
            "unknown parallax_direction {:?}",
            req.parallax_direction
        )));
    }
    if !(1.0..=120.0).contains(&req.strength_px) {
        return Err(inp(format!(
            "strength_px {} out of range 1..=120",
            req.strength_px
        )));
    }
    check_input_output(Path::new(&src), out)?;
    check_input_output(Path::new(depth_path), out)?;
    let info = photo_info(Path::new(&src))?;
    let depth_info = photo_info(Path::new(depth_path))?;
    let total_ms = if req.duration_ms == 0 { 5000 } else { req.duration_ms };
    if !(800..=60_000).contains(&total_ms) {
        return Err(inp(format!("parallax duration_ms {total_ms} out of range")));
    }
    let margin = (req.strength_px.ceil() as u32 + 2).min(160);
    let (sw, sh) = (req.width + margin * 2, req.height + margin * 2);
    let photo = decode_raw(
        Path::new(&src), info.exif_orientation, req.apply_exif, sw, sh, false,
    )?;
    let depth = decode_raw(
        Path::new(depth_path), depth_info.exif_orientation, req.apply_exif, sw, sh, true,
    )?;
    let frames = ((total_ms * req.fps as u64) / 1000).max(2);

    let mut cmd = Command::new("ffmpeg");
    cmd.args([
        "-y", "-v", "error",
        "-f", "rawvideo", "-pix_fmt", "rgb24",
        "-s", &format!("{}x{}", req.width, req.height),
        "-r", &req.fps.to_string(),
        "-i", "pipe:0",
    ]);
    if let Some(music) = &req.music {
        cmd.args(["-stream_loop", "-1", "-i", music]);
    }
    cmd.args(["-map", "0:v"]);
    if req.music.is_some() {
        cmd.args(["-map", "1:a", "-c:a", "aac", "-b:a", "160k"]);
    }
    cmd.args([
        "-c:v", "libx264", "-preset", "medium", "-crf", "18",
        "-pix_fmt", "yuv420p", "-r", &req.fps.to_string(),
    ]);
    if req.music.is_some() {
        // Trim + fade music to the render length.
        cmd.args([
            "-af",
            &format!(
                "atrim=0:{:.3},afade=t=out:st={:.3}:d=0.6",
                total_ms as f64 / 1000.0,
                total_ms.saturating_sub(600) as f64 / 1000.0
            ),
        ]);
    }
    cmd.arg(out.to_string_lossy().into_owned());
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    let mut child = cmd
        .spawn()
        .map_err(|e| DriverError::MissingTool(format!("failed to spawn ffmpeg: {e}")))?;
    let mut stdin = child.stdin.take().ok_or_else(|| inp("ffmpeg stdin closed"))?;
    let mut write_err: Option<std::io::Error> = None;
    for f in 0..frames {
        // Smooth ping-pong camera: phase -1 -> 1 -> -1.
        let phase = if frames > 1 {
            -(std::f32::consts::TAU * f as f32 / (frames - 1) as f32).cos()
        } else {
            0.0
        };
        let frame = parallax_frame(
            &photo, &depth, sw, sh, req.width, req.height, margin,
            phase, req.strength_px, &req.parallax_direction,
        );
        if let Err(e) = stdin.write_all(&frame) {
            write_err = Some(e);
            break;
        }
    }
    drop(stdin);
    let output = child
        .wait_with_output()
        .map_err(|e| inp(format!("ffmpeg wait: {e}")))?;
    if let Some(e) = write_err {
        return Err(DriverError::FfmpegError(format!(
            "parallax frame pipe: {e}; ffmpeg: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    if !output.status.success() {
        return Err(DriverError::FfmpegError(format!(
            "ffmpeg parallax encode exit {}: {}",
            output.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    let notes = vec![
        format!(
            "parallax depth-displacement in native Rust: strength {:.0}px direction={} margin {margin}px, {frames} frames; bright depth = near",
            req.strength_px, req.parallax_direction
        ),
        "depth edges smear (clamp sampling, no inpainting) — named limit".into(),
    ];
    finish(req, vec![info], total_ms, Vec::new(), Vec::new(), None, notes,
           "native Rust depth-displacement renderer (caller depth map, no model)")
}

fn orient(req: &PhotoRequest, out: &Path) -> Result<PhotoResult> {
    let ext = out
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if !["png", "jpg", "jpeg"].contains(&ext.as_str()) {
        return Err(inp(format!(
            "orient output must be .png/.jpg, got {}",
            out.display()
        )));
    }
    let src = req
        .source
        .clone()
        .or_else(|| req.photos.first().cloned())
        .ok_or_else(|| inp("orient needs source photo"))?;
    check_input_output(Path::new(&src), out)?;
    let info = photo_info(Path::new(&src))?;
    let mut args: Vec<String> = vec![
        s("-y"), s("-v"), s("error"),
        s("-noautorotate"),
        s("-i"), src.clone(),
        s("-frames:v"), s("1"),
    ];
    if req.apply_exif {
        let f = orientation_filter(info.exif_orientation);
        if !f.is_empty() {
            args.extend([s("-vf"), s(f)]);
        }
    }
    args.push(out.to_string_lossy().into_owned());
    run_ffmpeg(&args, "photo orient")?;
    let notes = vec![match info.exif_orientation {
        Some(o) => format!(
            "EXIF orientation {o} {} ({}x{} stored -> {}x{} out)",
            if req.apply_exif { "applied" } else { "kept stored (apply_exif=false)" },
            info.stored_width, info.stored_height,
            if req.apply_exif { info.display_width } else { info.stored_width },
            if req.apply_exif { info.display_height } else { info.stored_height },
        ),
        None => "no EXIF orientation tag found (JPEG APP1/PNG eXIf/TIFF searched); pixels copied as stored".into(),
    }];
    finish(req, vec![info], 0, Vec::new(), Vec::new(), None, notes,
           "EXIF parsed in Rust + ffmpeg transpose/flip")
}

pub fn render_photo(req: &PhotoRequest) -> Result<PhotoResult> {
    let mut req = req.clone();
    req.background = hex_color(&req.background, "background")?;
    let out = validate_common(&req)?;
    match req.action.as_str() {
        "slideshow" => slideshow(&req, &out),
        "collage" => collage(&req, &out),
        "before-after" => before_after(&req, &out),
        "beat-sync" => beat_sync(&req, &out),
        "parallax" => parallax(&req, &out),
        "orient" => orient(&req, &out),
        other => Err(inp(format!(
            "unknown photo action {other:?} (slideshow|collage|before-after|beat-sync|parallax|orient)"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn jpeg_with_orientation(ori: u16, big_endian: bool) -> Vec<u8> {
        // Minimal JPEG: SOI + APP1 Exif + EOI (parser only).
        let mut tiff: Vec<u8> = Vec::new();
        if big_endian {
            tiff.extend(b"MM");
            tiff.extend(42u16.to_be_bytes());
            tiff.extend(8u32.to_be_bytes());
            tiff.extend(1u16.to_be_bytes());
            tiff.extend(0x0112u16.to_be_bytes());
            tiff.extend(3u16.to_be_bytes());
            tiff.extend(1u32.to_be_bytes());
            tiff.extend(ori.to_be_bytes());
            tiff.extend([0, 0]);
            tiff.extend(0u32.to_be_bytes());
        } else {
            tiff.extend(b"II");
            tiff.extend(42u16.to_le_bytes());
            tiff.extend(8u32.to_le_bytes());
            tiff.extend(1u16.to_le_bytes());
            tiff.extend(0x0112u16.to_le_bytes());
            tiff.extend(3u16.to_le_bytes());
            tiff.extend(1u32.to_le_bytes());
            tiff.extend(ori.to_le_bytes());
            tiff.extend([0, 0]);
            tiff.extend(0u32.to_le_bytes());
        }
        let mut app1 = b"Exif\0\0".to_vec();
        app1.extend(&tiff);
        let mut jpg = vec![0xFF, 0xD8, 0xFF, 0xE1];
        jpg.extend(((app1.len() + 2) as u16).to_be_bytes());
        jpg.extend(app1);
        jpg.extend([0xFF, 0xD9]);
        jpg
    }

    #[test]
    fn exif_jpeg_both_endians() {
        for ori in 1..=8u16 {
            assert_eq!(
                exif_orientation_bytes(&jpeg_with_orientation(ori, false)),
                Some(ori)
            );
            assert_eq!(
                exif_orientation_bytes(&jpeg_with_orientation(ori, true)),
                Some(ori)
            );
        }
        assert_eq!(exif_orientation_bytes(&[0xFF, 0xD8, 0xFF, 0xD9]), None);
        assert_eq!(exif_orientation_bytes(b"not an image"), None);
        // Out-of-range orientation refused, not clamped.
        assert_eq!(exif_orientation_bytes(&jpeg_with_orientation(9, false)), None);
    }

    #[test]
    fn exif_png_chunk() {
        let tiff = &jpeg_with_orientation(6, false)[12..];
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        png.extend((tiff.len() as u32).to_be_bytes());
        png.extend(b"eXIf");
        png.extend(tiff);
        png.extend([0, 0, 0, 0]); // CRC ignored by parser
        assert_eq!(exif_orientation_bytes(&png), Some(6));
    }

    #[test]
    fn orientation_filters_and_dims() {
        assert_eq!(orientation_filter(Some(1)), "");
        assert_eq!(orientation_filter(None), "");
        assert_eq!(orientation_filter(Some(6)), "transpose=1");
        assert_eq!(orientation_filter(Some(8)), "transpose=2");
        assert_eq!(display_dims(40, 20, Some(6)), (20, 40));
        assert_eq!(display_dims(40, 20, Some(3)), (40, 20));
    }

    #[test]
    fn motion_auto_cycles() {
        let (z0, z1, ..) = motion_params("auto", 1.2, 0);
        assert!((z0 - 1.0).abs() < 1e-6 && (z1 - 1.2).abs() < 1e-6);
        let (_, _, fx0, fx1, ..) = motion_params("auto", 1.2, 1);
        assert!(fx1 > fx0); // pan-right
        let (z0, z1, ..) = motion_params("zoom-out", 1.5, 0);
        assert!(z0 > z1);
    }

    #[test]
    fn auto_grid_shapes() {
        assert_eq!(auto_grid(4, 1280, 720), (2, 2));
        let (c, r) = auto_grid(6, 1280, 720);
        assert!(c * r >= 6 && c >= r);
        let (c, r) = auto_grid(9, 720, 1280);
        assert!(c * r >= 9 && r >= c);
    }

    #[test]
    fn beat_intervals_cut_on_beats() {
        let beats: Vec<u64> = (0..=16).map(|i| i * 500).collect();
        let iv = beat_intervals(&beats, 2, 8000, 0);
        assert_eq!(iv, vec![1000; 8]);
        let iv = beat_intervals(&beats, 1, 8000, 3000);
        assert_eq!(iv.iter().sum::<u64>(), 3000);
        // Beats stop early: extrapolate last interval.
        let iv = beat_intervals(&[0, 500, 1000, 1500], 1, 4000, 0);
        assert_eq!(iv.iter().sum::<u64>(), 4000);
    }

    #[test]
    fn parallax_near_moves_more_than_far() {
        // 8x4 canvas, margin 4: src 16x12. Left half red with
        // bright depth, right half blue with dark depth; a
        // vertical boundary should shift between phases.
        let (w, h, m) = (8u32, 4u32, 4u32);
        let (sw, sh) = (w + 2 * m, h + 2 * m);
        let mut photo = vec![0u8; (sw * sh * 3) as usize];
        let mut depth = vec![0u8; (sw * sh) as usize];
        for y in 0..sh {
            for x in 0..sw {
                let o = ((y * sw + x) * 3) as usize;
                if x < sw / 2 {
                    photo[o] = 255;
                    depth[(y * sw + x) as usize] = 255;
                } else {
                    photo[o + 2] = 255;
                    depth[(y * sw + x) as usize] = 0;
                }
            }
        }
        let frame = |phase: f32| {
            parallax_frame(&photo, &depth, sw, sh, w, h, m, phase, 3.0, "horizontal")
        };
        let red_count = |f: &[u8]| f.chunks(3).filter(|p| p[0] > 200).count();
        let (a, b) = (frame(-1.0), frame(1.0));
        // Near (red, bright depth) boundary moves with phase:
        // pixel x=1 is red at phase +1, blue at phase -1.
        let px = |f: &[u8], x: usize| f[x * 3];
        assert!(px(&b, 1) > 200, "phase +1 x=1 should be red");
        assert!(px(&a, 1) < 60, "phase -1 x=1 should be blue");
        // Phase 0 = identity crop.
        let id = frame(0.0);
        assert_eq!(red_count(&id), (w / 2 * h) as usize);
    }

    #[test]
    fn slider_expr_modes() {
        assert!(slider_expr("ping-pong", 4.0).contains("cos"));
        assert!(slider_expr("forward", 4.0).contains("0.05+0.90"));
        assert!(slider_expr("reverse", 4.0).contains("0.95-0.90"));
    }
}
