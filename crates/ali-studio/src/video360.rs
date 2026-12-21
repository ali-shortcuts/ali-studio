//! Multi-round-2 Round F: 360 video.
//!
//! Equirectangular reframe to flat video with yaw/pitch/roll/
//! h_fov keyframes (interpolated in Rust, emitted as per-frame
//! ffmpeg `sendcmd` commands to the timeline-enabled `v360`
//! filter — smooth, not segment-stepped), little-planet
//! (stereographic, pitch -90; pitch +90 = tunnel), VR180
//! (equirect -> half-equirect and half-equirect -> flat
//! reframe), and horizon stabilisation by counter-rotating a
//! caller-supplied roll track (gyro/camera data — no horizon
//! estimation model, labelled). `info` probes dimensions and
//! spherical metadata presence.
//!
//! Honest limits: mono only (no stereo sbs/tb handling),
//! stabilise needs the caller's roll track, reframe quality
//! is ffmpeg v360 bilinear, and spherical metadata is reported
//! but not written (outputs are flat/VR180 files).

use crate::driver_common::{check_input_output, run_with_timeout, DriverError};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

type Result<T> = std::result::Result<T, DriverError>;

fn inp(m: impl Into<String>) -> DriverError {
    DriverError::Input(m.into())
}

const TIMEOUT: u64 = 1800;

// ------------------------------------------------------------------ request

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ViewKeyframe {
    pub at_ms: u64,
    #[serde(default)]
    pub yaw: f64,
    #[serde(default)]
    pub pitch: f64,
    #[serde(default)]
    pub roll: f64,
    /// Horizontal FOV degrees (0 = keep request/default).
    #[serde(default)]
    pub h_fov: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RollPoint {
    pub at_ms: u64,
    /// Camera roll degrees at that time (counter-rotated).
    pub roll_deg: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Video360Request {
    /// reframe | planet | vr180 | stabilise | info
    pub action: String,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub output: String,
    /// equirect | hequirect (input projection, default equirect;
    /// vr180 action with hequirect input reframes to flat).
    #[serde(default)]
    pub input_projection: String,
    #[serde(default)]
    pub yaw: f64,
    #[serde(default)]
    pub pitch: f64,
    #[serde(default)]
    pub roll: f64,
    /// Horizontal FOV degrees (0 = 90 reframe / 180 vr180-flat).
    #[serde(default)]
    pub h_fov: f64,
    /// Output size (0 = defaults per action).
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    /// reframe/planet view keyframes (sorted by at_ms).
    #[serde(default)]
    pub keyframes: Vec<ViewKeyframe>,
    /// stabilise: caller roll track.
    #[serde(default)]
    pub roll_track: Vec<RollPoint>,
    /// stabilise output: equirect (default) | flat.
    #[serde(default)]
    pub output_projection: String,
    /// planet: false = little planet (pitch -90),
    /// true = tunnel (pitch +90). Explicit pitch/keyframes win.
    #[serde(default)]
    pub tunnel: bool,
}

impl Default for Video360Request {
    fn default() -> Self {
        Self {
            action: "info".into(),
            source: None,
            output: String::new(),
            input_projection: String::new(),
            yaw: 0.0,
            pitch: 0.0,
            roll: 0.0,
            h_fov: 0.0,
            width: 0,
            height: 0,
            keyframes: Vec::new(),
            roll_track: Vec::new(),
            output_projection: String::new(),
            tunnel: false,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Video360Result {
    pub action: String,
    pub output: String,
    pub source_width: u32,
    pub source_height: u32,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u64,
    pub verified: bool,
    pub input_projection: String,
    pub output_projection: String,
    /// Spherical video metadata found in source (info).
    pub spherical_metadata: bool,
    pub keyframes_applied: usize,
    pub notes: Vec<String>,
}

// ------------------------------------------------------------------ helpers

fn probe(path: &Path) -> Result<(u32, u32, u64, f64, bool)> {
    let r = crate::probe_sync(&path.to_path_buf())
        .map_err(|e| DriverError::FfmpegError(format!("probe {}: {e}", path.display())))?;
    Ok((
        r.width.unwrap_or(0),
        r.height.unwrap_or(0),
        (r.duration_s * 1000.0).round() as u64,
        r.fps.unwrap_or(30.0),
        r.audio_codec.is_some(),
    ))
}

fn esc_filter_path_unquoted(p: &Path) -> String {
    p.to_string_lossy()
        .replace('\\', "\\\\\\\\")
        .replace(':', "\\\\:")
        .replace('\'', "\\\\'")
        .replace(',', "\\\\,")
        .replace(';', "\\\\;")
        .replace('[', "\\\\[")
        .replace(']', "\\\\]")
}

fn wrap_yaw(y: f64) -> f64 {
    let mut y = y % 360.0;
    if y > 180.0 {
        y -= 360.0;
    } else if y < -180.0 {
        y += 360.0;
    }
    y
}

/// Shortest-path yaw interpolation (170 -> -170 goes via 180).
fn lerp_yaw(a: f64, b: f64, t: f64) -> f64 {
    let mut d = (b - a) % 360.0;
    if d > 180.0 {
        d -= 360.0;
    } else if d < -180.0 {
        d += 360.0;
    }
    wrap_yaw(a + d * t)
}

fn smooth(t: f64) -> f64 {
    t * t * (3.0 - 2.0 * t)
}

/// Interpolated view at time t_ms. Keyframes hold outside the
/// ends; h_fov 0 in a keyframe inherits the previous value.
pub fn view_at(keys: &[ViewKeyframe], base: &ViewKeyframe, t_ms: u64) -> ViewKeyframe {
    if keys.is_empty() {
        return base.clone();
    }
    let fov_of = |k: &ViewKeyframe, prev: f64| if k.h_fov > 0.0 { k.h_fov } else { prev };
    if t_ms <= keys[0].at_ms {
        let mut k = keys[0].clone();
        k.h_fov = fov_of(&k, base.h_fov);
        return k;
    }
    let mut prev_fov = fov_of(&keys[0], base.h_fov);
    for i in 0..keys.len() - 1 {
        let (a, b) = (&keys[i], &keys[i + 1]);
        let a_fov = prev_fov;
        let b_fov = fov_of(b, a_fov);
        if t_ms <= b.at_ms {
            let span = (b.at_ms - a.at_ms).max(1) as f64;
            let t = smooth((t_ms - a.at_ms) as f64 / span);
            return ViewKeyframe {
                at_ms: t_ms,
                yaw: lerp_yaw(a.yaw, b.yaw, t),
                pitch: a.pitch + (b.pitch - a.pitch) * t,
                roll: a.roll + (b.roll - a.roll) * t,
                h_fov: a_fov + (b_fov - a_fov) * t,
            };
        }
        prev_fov = b_fov;
    }
    let mut k = keys[keys.len() - 1].clone();
    k.h_fov = prev_fov;
    k
}

fn validate(req: &Video360Request) -> Result<()> {
    for (n, v, lo, hi) in [
        ("yaw", req.yaw, -180.0, 180.0),
        ("pitch", req.pitch, -180.0, 180.0),
        ("roll", req.roll, -180.0, 180.0),
    ] {
        if !v.is_finite() || !(lo..=hi).contains(&v) {
            return Err(inp(format!("{n} {v} outside {lo}..={hi}")));
        }
    }
    if req.h_fov != 0.0 && !(10.0..=360.0).contains(&req.h_fov) {
        return Err(inp(format!("h_fov {} outside 10..=360", req.h_fov)));
    }
    if req.width > 7680 || req.height > 4320 {
        return Err(inp(format!("output {}x{} too large (max 7680x4320)", req.width, req.height)));
    }
    if req.keyframes.len() > 256 {
        return Err(inp(format!("{} keyframes (max 256)", req.keyframes.len())));
    }
    let mut prev: Option<u64> = None;
    for k in &req.keyframes {
        if let Some(p) = prev {
            if k.at_ms <= p {
                return Err(inp("keyframes must strictly increase in at_ms"));
            }
        }
        prev = Some(k.at_ms);
        for (n, v) in [("yaw", k.yaw), ("pitch", k.pitch), ("roll", k.roll)] {
            if !v.is_finite() || !(-180.0..=180.0).contains(&v) {
                return Err(inp(format!("keyframe {n} {v} outside -180..=180")));
            }
        }
        if k.h_fov != 0.0 && !(10.0..=360.0).contains(&k.h_fov) {
            return Err(inp(format!("keyframe h_fov {} outside 10..=360", k.h_fov)));
        }
    }
    if req.roll_track.len() > 4096 {
        return Err(inp(format!("roll_track {} points (max 4096)", req.roll_track.len())));
    }
    let mut prev: Option<u64> = None;
    for p in &req.roll_track {
        if let Some(pr) = prev {
            if p.at_ms <= pr {
                return Err(inp("roll_track must strictly increase in at_ms"));
            }
        }
        prev = Some(p.at_ms);
        if !p.roll_deg.is_finite() || !(-180.0..=180.0).contains(&p.roll_deg) {
            return Err(inp(format!("roll_deg {} outside -180..=180", p.roll_deg)));
        }
    }
    Ok(())
}

fn input_projection(req: &Video360Request) -> Result<&'static str> {
    match req.input_projection.trim().to_ascii_lowercase().as_str() {
        "" | "equirect" | "e" | "360" => Ok("equirect"),
        "hequirect" | "he" | "vr180" | "half-equirect" => Ok("hequirect"),
        other => Err(inp(format!(
            "unknown input_projection {other:?} (equirect|hequirect)"
        ))),
    }
}

/// Build the sendcmd file body: one command set per frame.
/// Prep-lane proof (work/multi-round-2/prep-ffmpeg): v360
/// yaw/pitch/roll sendcmd commands are ADDITIVE deltas, h_fov
/// is an absolute set, and the [expr] flag re-evaluates — so
/// emit plain per-frame deltas from the previously emitted
/// view, starting from the filter's initial (t=0) view.
fn sendcmd_body(
    keys: &[ViewKeyframe],
    base: &ViewKeyframe,
    duration_ms: u64,
    fps: f64,
) -> String {
    let fps = if fps > 0.0 && fps <= 120.0 { fps } else { 30.0 };
    let frames = ((duration_ms as f64 / 1000.0) * fps).ceil() as u64;
    let frames = frames.clamp(1, 200_000);
    let start = view_at(keys, base, 0);
    let (mut cur_yaw, mut cur_pitch, mut cur_roll, mut cur_fov) =
        (start.yaw, start.pitch, start.roll, start.h_fov);
    let mut s = String::new();
    for f in 0..frames {
        let t_ms = (f as f64 * 1000.0 / fps).round() as u64;
        let v = view_at(keys, base, t_ms);
        // Yaw delta on the shortest path from the cumulative yaw.
        let mut dyaw = (v.yaw - cur_yaw) % 360.0;
        if dyaw > 180.0 { dyaw -= 360.0; } else if dyaw < -180.0 { dyaw += 360.0; }
        let dpitch = v.pitch.clamp(-180.0, 180.0) - cur_pitch;
        let droll = v.roll.clamp(-180.0, 180.0) - cur_roll;
        let fov = v.h_fov.clamp(10.0, 360.0);
        if dyaw.abs() > 0.0005 || dpitch.abs() > 0.0005 || droll.abs() > 0.0005
            || (fov - cur_fov).abs() > 0.0005 {
            s.push_str(&format!(
                "{:.3} v360@as yaw {:.4}, v360@as pitch {:.4}, v360@as roll {:.4}, v360@as h_fov {:.3};\n",
                f as f64 / fps, dyaw, dpitch, droll, fov
            ));
            cur_yaw += dyaw;
            cur_pitch += dpitch;
            cur_roll += droll;
            cur_fov = fov;
        }
    }
    s
}

fn render_v360(
    source: &Path,
    output: &Path,
    in_proj: &str,
    out_proj: &str,
    base: &ViewKeyframe,
    keys: &[ViewKeyframe],
    width: u32,
    height: u32,
) -> Result<usize> {
    let (_, _, dur_ms, fps, has_audio) = probe(source)?;
    let mut filter = String::new();
    let mut cmd_file: Option<PathBuf> = None;
    if !keys.is_empty() {
        let body = sendcmd_body(keys, base, dur_ms, fps);
        let path = std::env::temp_dir().join(format!("ali-studio-v360-{}.cmd", std::process::id()));
        std::fs::write(&path, body).map_err(|e| inp(format!("write sendcmd file: {e}")))?;
        filter.push_str(&format!("sendcmd=f={},", esc_filter_path_unquoted(&path)));
        cmd_file = Some(path);
    }
    let start = view_at(keys, base, 0);
    filter.push_str(&format!(
        "v360@as=input={in_proj}:output={out_proj}:yaw={:.3}:pitch={:.3}:roll={:.3}:h_fov={:.3}:w={width}:h={height}:interp=linear",
        wrap_yaw(start.yaw),
        start.pitch.clamp(-180.0, 180.0),
        start.roll.clamp(-180.0, 180.0),
        start.h_fov.clamp(10.0, 360.0)
    ));
    let mut args: Vec<String> = vec![
        "-y".into(), "-v".into(), "error".into(),
        "-i".into(), source.to_string_lossy().into_owned(),
        "-vf".into(), filter,
        "-c:v".into(), "libx264".into(), "-preset".into(), "veryfast".into(),
        "-pix_fmt".into(), "yuv420p".into(),
    ];
    if has_audio {
        args.extend(["-c:a".into(), "aac".into(), "-b:a".into(), "192k".into()]);
    } else {
        args.push("-an".into());
    }
    args.push(output.to_string_lossy().into_owned());
    let (code, _out, err) = run_with_timeout("ffmpeg", &args, None, TIMEOUT, None)?;
    if let Some(p) = cmd_file {
        let _ = std::fs::remove_file(p);
    }
    if code != 0 {
        let tail: String = err.chars().rev().take(700).collect::<String>().chars().rev().collect();
        return Err(DriverError::FfmpegError(format!("ffmpeg v360 exit {code}: {tail}")));
    }
    Ok(keys.len())
}

fn finish(
    req: &Video360Request,
    source: &Path,
    output: &Path,
    in_proj: &str,
    out_proj: &str,
    keys_applied: usize,
    mut notes: Vec<String>,
) -> Result<Video360Result> {
    let (sw, sh, sdur, _, _) = probe(source)?;
    let (w, h, dur, _, _) = probe(output)?;
    let verified = w > 0 && h > 0 && (dur as i64 - sdur as i64).abs() <= 350;
    notes.push("mono only (no stereo sbs/tb); v360 bilinear interpolation".into());
    Ok(Video360Result {
        action: req.action.clone(),
        output: output.display().to_string(),
        source_width: sw,
        source_height: sh,
        width: w,
        height: h,
        duration_ms: dur,
        verified,
        input_projection: in_proj.into(),
        output_projection: out_proj.into(),
        spherical_metadata: false,
        keyframes_applied: keys_applied,
        notes,
    })
}

fn spherical_metadata(source: &Path) -> bool {
    // ffprobe stream side_data / tags mention spherical projection.
    let args: Vec<String> = vec![
        "-v".into(), "error".into(),
        "-show_streams".into(), "-show_format".into(),
        "-of".into(), "json".into(),
        source.to_string_lossy().into_owned(),
    ];
    match run_with_timeout("ffprobe", &args, None, 60, None) {
        Ok((0, out, _)) => {
            let low = out.to_ascii_lowercase();
            low.contains("spherical") || low.contains("projection") && low.contains("equirect")
        }
        _ => false,
    }
}

pub fn run_video360(req: &Video360Request) -> Result<Video360Result> {
    validate(req)?;
    let source = req
        .source
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| inp(format!("video360 action {:?} needs source", req.action)))?;
    if !source.is_file() {
        return Err(inp(format!("source not found: {}", source.display())));
    }
    let in_proj = input_projection(req)?;
    let (sw, sh, sdur, _fps, _) = probe(&source)?;
    if sw == 0 || sh == 0 {
        return Err(DriverError::Unsupported(format!(
            "no video stream in {}",
            source.display()
        )));
    }

    if req.action == "info" {
        let mut notes = vec![];
        if in_proj == "equirect" && sw != sh * 2 {
            notes.push(format!(
                "source is {sw}x{sh}, not 2:1 — equirectangular 360 is normally 2:1 (labelled, not refused)"
            ));
        }
        return Ok(Video360Result {
            action: req.action.clone(),
            source_width: sw,
            source_height: sh,
            width: sw,
            height: sh,
            duration_ms: sdur,
            verified: true,
            input_projection: in_proj.into(),
            output_projection: in_proj.into(),
            spherical_metadata: spherical_metadata(&source),
            notes,
            ..Default::default()
        });
    }

    if req.output.trim().is_empty() {
        return Err(inp(format!("video360 action {:?} needs output", req.action)));
    }
    let output = PathBuf::from(&req.output);
    check_input_output(&source, &output)?;

    match req.action.as_str() {
        "reframe" => {
            let base = ViewKeyframe {
                at_ms: 0,
                yaw: req.yaw,
                pitch: req.pitch,
                roll: req.roll,
                h_fov: if req.h_fov == 0.0 { 90.0 } else { req.h_fov },
            };
            let (w, h) = (
                if req.width == 0 { 1920 } else { req.width },
                if req.height == 0 { 1080 } else { req.height },
            );
            let n = render_v360(&source, &output, in_proj, "flat", &base, &req.keyframes, w, h)?;
            finish(req, &source, &output, in_proj, "flat", n, vec![
                if n > 0 {
                    "yaw/pitch/roll/h_fov keyframes interpolated in Rust (smoothstep, shortest-path yaw), sent per-frame via sendcmd".into()
                } else {
                    "static reframe view".into()
                },
            ])
        }
        "planet" => {
            if in_proj != "equirect" {
                return Err(inp("planet needs equirect input"));
            }
            let default_pitch = if req.tunnel { 90.0 } else { -90.0 };
            let base = ViewKeyframe {
                at_ms: 0,
                yaw: req.yaw,
                pitch: if req.pitch == 0.0 && req.keyframes.is_empty() { default_pitch } else { req.pitch },
                roll: req.roll,
                h_fov: if req.h_fov == 0.0 { 180.0 } else { req.h_fov },
            };
            let side = if req.width == 0 { 1080 } else { req.width };
            let h = if req.height == 0 { side } else { req.height };
            let n = render_v360(&source, &output, in_proj, "sg", &base, &req.keyframes, side, h)?;
            finish(req, &source, &output, in_proj, "stereographic", n, vec![
                if req.tunnel {
                    "tunnel: stereographic pitch +90 (sky/zenith centre)".into()
                } else {
                    "little planet: stereographic pitch -90 (ground/nadir centre), h_fov 180".into()
                },
            ])
        }
        "vr180" => {
            if in_proj == "equirect" {
                // 360 -> VR180 half-equirect (front hemisphere).
                let base = ViewKeyframe {
                    at_ms: 0,
                    yaw: req.yaw,
                    pitch: req.pitch,
                    roll: req.roll,
                    h_fov: 180.0,
                };
                let (w, h) = (
                    if req.width == 0 { (sw / 2).max(2) & !1 } else { req.width },
                    if req.height == 0 { sh } else { req.height },
                );
                let n = render_v360(&source, &output, in_proj, "hequirect", &base, &req.keyframes, w, h)?;
                finish(req, &source, &output, in_proj, "hequirect", n, vec![
                    "VR180 half-equirectangular (front hemisphere; yaw selects the centre)".into(),
                    "spherical metadata not written — players may need manual VR180 flagging (labelled)".into(),
                ])
            } else {
                // VR180 -> flat reframe.
                let base = ViewKeyframe {
                    at_ms: 0,
                    yaw: req.yaw,
                    pitch: req.pitch,
                    roll: req.roll,
                    h_fov: if req.h_fov == 0.0 { 90.0 } else { req.h_fov },
                };
                let (w, h) = (
                    if req.width == 0 { 1920 } else { req.width },
                    if req.height == 0 { 1080 } else { req.height },
                );
                let n = render_v360(&source, &output, in_proj, "flat", &base, &req.keyframes, w, h)?;
                finish(req, &source, &output, in_proj, "flat", n, vec![
                    "VR180 half-equirect reframed to flat".into(),
                ])
            }
        }
        "stabilise" | "stabilize" => {
            if req.roll_track.is_empty() {
                return Err(inp(
                    "stabilise needs roll_track [{at_ms, roll_deg}] from camera/gyro data — no horizon estimation model is bundled (labelled)",
                ));
            }
            let out_proj = match req.output_projection.trim().to_ascii_lowercase().as_str() {
                "" | "equirect" => "equirect",
                "flat" => "flat",
                other => {
                    return Err(inp(format!(
                        "unknown output_projection {other:?} (equirect|flat)"
                    )))
                }
            };
            // Counter-rotate: keyframes with roll = -camera roll.
            let keys: Vec<ViewKeyframe> = req
                .roll_track
                .iter()
                .map(|p| ViewKeyframe {
                    at_ms: p.at_ms,
                    yaw: req.yaw,
                    pitch: req.pitch,
                    roll: -p.roll_deg,
                    h_fov: if req.h_fov == 0.0 {
                        if out_proj == "flat" { 90.0 } else { 360.0 }
                    } else {
                        req.h_fov
                    },
                })
                .collect();
            let base = keys[0].clone();
            let (w, h) = if out_proj == "flat" {
                (
                    if req.width == 0 { 1920 } else { req.width },
                    if req.height == 0 { 1080 } else { req.height },
                )
            } else {
                (
                    if req.width == 0 { sw } else { req.width },
                    if req.height == 0 { sh } else { req.height },
                )
            };
            let n = render_v360(&source, &output, in_proj, out_proj, &base, &keys, w, h)?;
            finish(req, &source, &output, in_proj, out_proj, n, vec![
                "horizon stabilised by counter-rotating the caller roll track (no estimation model)".into(),
            ])
        }
        other => Err(inp(format!(
            "unknown video360 action {other:?} (reframe|planet|vr180|stabilise|info)"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(at: u64, yaw: f64) -> ViewKeyframe {
        ViewKeyframe { at_ms: at, yaw, pitch: 0.0, roll: 0.0, h_fov: 90.0 }
    }

    #[test]
    fn yaw_shortest_path_and_hold() {
        let keys = vec![key(0, 170.0), key(1000, -170.0)];
        let base = key(0, 0.0);
        let mid = view_at(&keys, &base, 500);
        assert!(mid.yaw.abs() > 179.0, "mid yaw {} should pass 180", mid.yaw);
        assert_eq!(view_at(&keys, &base, 5000).yaw, -170.0);
        assert_eq!(view_at(&[], &base, 123).yaw, 0.0);
    }

    #[test]
    fn sendcmd_deltas_sum_to_target() {
        // Static view: no commands at all (deltas are zero).
        let base = key(0, 10.0);
        assert_eq!(sendcmd_body(&[key(0, 10.0)], &base, 2000, 30.0).lines().count(), 0);
        // Sweep 0 -> 90: per-frame additive deltas sum to ~90
        // (sendcmd yaw is a delta, prep-lane proof), no [expr].
        let body = sendcmd_body(&[key(0, 0.0), key(1000, 90.0)], &base, 1000, 30.0);
        assert!(body.lines().count() > 10);
        assert!(!body.contains("[expr]"));
        let sum: f64 = body.lines().map(|l| {
            l.split("v360@as yaw ").nth(1).unwrap()
                .split(',').next().unwrap().parse::<f64>().unwrap()
        }).sum();
        assert!((sum - 90.0).abs() < 1.0, "delta sum {sum}");
    }

    #[test]
    fn validation_refusals() {
        let mut r = Video360Request::default();
        r.action = "reframe".into();
        r.yaw = 999.0;
        assert_eq!(run_video360(&r).unwrap_err().mcp_kind(), "input");
        let mut r = Video360Request::default();
        r.action = "stabilise".into();
        r.source = Some("/nonexistent.mp4".into());
        assert!(run_video360(&r).is_err());
    }
}
