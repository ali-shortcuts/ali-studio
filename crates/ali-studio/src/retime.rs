//! Multi-round-4 Round K: retiming — motion-interpolated
//! slow motion, frame-rate conversion, frame blending,
//! timelapse and hyperlapse.
//!
//! This is distinct from the timeline clip-speed path
//! (`retime_sync` in lib.rs, setpts/atempo on timeline clips):
//! here whole files are retimed with ffmpeg `minterpolate`
//! (dup/blend/mci motion-compensated modes), the `framerate`
//! linear interpolator, or `tmix`/`tblend` frame blending, and
//! the result is measured (duration + fps re-probed, frame count
//! from the container when present).
//!
//! Honest limits: minterpolate is classic block motion
//! estimation — fast/occluding motion warps and ghosts; it is
//! not an AI frame generator and no weights are used.
//! Hyperlapse stabilisation is vidstab/deshake on the sped-up
//! stream, labelled with the method actually used.

use crate::driver_common::DriverError;
use crate::render_util::{
    encode_args, esc_filter_path, inp, output_path, preserve_color_suffix, probe_media,
    require_filter, run_ffmpeg, source_path, MediaInfo, Result,
};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RetimeRequest {
    /// slowmo | interpolate | blend | timelapse | hyperlapse
    pub action: String,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub output: String,
    /// Playback speed multiplier. slowmo: 0.05..1 (default 0.25);
    /// timelapse/hyperlapse: 1..100 (default 8); blend: 0.05..1
    /// when stretching, else 1.
    #[serde(default)]
    pub speed: f64,
    /// Output fps (0 = source fps for slowmo/timelapse, 60 for
    /// interpolate, 30 for blend).
    #[serde(default)]
    pub target_fps: f64,
    /// Interpolation mode: mci | blend | dup | framerate
    /// (default mci; blend action defaults to tmix blending).
    #[serde(default)]
    pub mode: String,
    /// minterpolate motion-compensation mode: obmc | aobmc.
    #[serde(default)]
    pub mc_mode: String,
    /// minterpolate motion-estimation mode: bidir | bilat.
    #[serde(default)]
    pub me_mode: String,
    /// minterpolate search parameter 4..=256 (0 = 32).
    #[serde(default)]
    pub search_param: u32,
    /// Scene-change detection in minterpolate (default on;
    /// disable only for continuous motion).
    #[serde(default)]
    pub scene_detect: Option<bool>,
    /// blend: number of successive frames mixed 2..=16 (0 = 4).
    #[serde(default)]
    pub blend_frames: u32,
    /// timelapse: keep every Nth frame instead of speed
    /// (0 = use speed). Mutually exclusive-ish: interval wins.
    #[serde(default)]
    pub interval: u32,
    /// timelapse/hyperlapse stabilisation: auto | vidstab |
    /// deshake | none. Hyperlapse defaults auto, timelapse none.
    #[serde(default)]
    pub stabilise: String,
    /// hyperlapse crop zoom 1..=2 to hide stabilise borders
    /// (0 = 1.1).
    #[serde(default)]
    pub zoom: f64,
    /// Audio: keep (atempo-stretched, pitch preserved) | drop.
    /// Timelapse/hyperlapse default drop (labelled); slowmo and
    /// interpolate default keep.
    #[serde(default)]
    pub audio: String,
}

impl Default for RetimeRequest {
    fn default() -> Self {
        Self {
            action: "slowmo".into(),
            source: None,
            output: String::new(),
            speed: 0.0,
            target_fps: 0.0,
            mode: String::new(),
            mc_mode: String::new(),
            me_mode: String::new(),
            search_param: 0,
            scene_detect: None,
            blend_frames: 0,
            interval: 0,
            stabilise: String::new(),
            zoom: 0.0,
            audio: String::new(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RetimeResult {
    pub action: String,
    pub output: String,
    pub source_width: u32,
    pub source_height: u32,
    pub width: u32,
    pub height: u32,
    pub source_duration_ms: u64,
    pub duration_ms: u64,
    pub expected_duration_ms: u64,
    pub source_fps: f64,
    pub fps: f64,
    pub speed: f64,
    pub mode: String,
    pub frames: Option<u64>,
    pub verified: bool,
    pub notes: Vec<String>,
}

fn mode(req: &RetimeRequest) -> Result<&'static str> {
    match req.mode.trim().to_ascii_lowercase().as_str() {
        "" | "mci" => Ok("mci"),
        "blend" => Ok("blend"),
        "dup" => Ok("dup"),
        "framerate" => Ok("framerate"),
        other => Err(inp(format!(
            "unknown interpolation mode {other:?} (mci|blend|dup|framerate)"
        ))),
    }
}

fn validate(req: &RetimeRequest) -> Result<()> {
    if req.speed != 0.0 && (!req.speed.is_finite() || !(0.05..=100.0).contains(&req.speed)) {
        return Err(inp(format!("speed {} outside 0.05..=100", req.speed)));
    }
    if req.target_fps != 0.0
        && (!req.target_fps.is_finite() || !(1.0..=240.0).contains(&req.target_fps))
    {
        return Err(inp(format!("target_fps {} outside 1..=240", req.target_fps)));
    }
    if req.search_param != 0 && !(4..=256).contains(&req.search_param) {
        return Err(inp(format!("search_param {} outside 4..=256", req.search_param)));
    }
    if req.blend_frames != 0 && !(2..=16).contains(&req.blend_frames) {
        return Err(inp(format!("blend_frames {} outside 2..=16", req.blend_frames)));
    }
    if req.interval > 1000 {
        return Err(inp(format!("interval {} over 1000", req.interval)));
    }
    if req.zoom != 0.0 && !(1.0..=2.0).contains(&req.zoom) {
        return Err(inp(format!("zoom {} outside 1..=2", req.zoom)));
    }
    match req.mc_mode.trim().to_ascii_lowercase().as_str() {
        "" | "obmc" | "aobmc" => {}
        other => return Err(inp(format!("unknown mc_mode {other:?} (obmc|aobmc)"))),
    }
    match req.me_mode.trim().to_ascii_lowercase().as_str() {
        "" | "bidir" | "bilat" => {}
        other => return Err(inp(format!("unknown me_mode {other:?} (bidir|bilat)"))),
    }
    match req.audio.trim().to_ascii_lowercase().as_str() {
        "" | "keep" | "drop" => {}
        other => return Err(inp(format!("unknown audio {other:?} (keep|drop)"))),
    }
    Ok(())
}

/// atempo accepts 0.5..=100 per instance; chain for slow speeds.
fn atempo_chain(speed: f64) -> String {
    let mut parts = Vec::new();
    let mut s = speed;
    while s < 0.5 {
        parts.push("atempo=0.5".to_string());
        s /= 0.5;
    }
    while s > 100.0 {
        parts.push("atempo=100".to_string());
        s /= 100.0;
    }
    parts.push(format!("atempo={s:.6}"));
    parts.join(",")
}

/// Which interpolator this ffmpeg build can actually run.
/// minterpolate needs ffmpeg >= 4.3; older builds (e.g. 4.1 on
/// some CI images) degrade honestly: framerate (linear blend)
/// next, then the fps dup/drop filter. The caller labels the
/// degradation in the result notes — never silently claimed as
/// motion interpolation.
fn choose_interpolator(
    want: &str,
    has_minterpolate: bool,
    has_framerate: bool,
) -> &'static str {
    match want {
        "framerate" if has_framerate => "framerate",
        "framerate" => "fps",
        _ if has_minterpolate => "minterpolate",
        _ if has_framerate => "framerate",
        _ => "fps",
    }
}

/// Returns (filter, effective label, degradation note).
fn interpolate_filter(req: &RetimeRequest, fps: f64) -> Result<(String, &'static str, Option<String>)> {
    let want = mode(req)?;
    let chosen = choose_interpolator(
        want,
        crate::decorate::ffmpeg_has_filter("minterpolate"),
        crate::decorate::ffmpeg_has_filter("framerate"),
    );
    let note = if chosen == "minterpolate" || (want == "framerate" && chosen == "framerate") {
        None
    } else {
        Some(format!(
            "degraded: this ffmpeg build has no {} filter (minterpolate needs ffmpeg >= 4.3); used {chosen} instead — frame duplication/blending, not motion interpolation",
            if want == "framerate" { "framerate" } else { "minterpolate" }
        ))
    };
    let filter = match chosen {
        "framerate" => format!("framerate=fps={fps:.3}"),
        "fps" => format!("fps={fps:.3}"),
        _ => {
            let mc = if req.mc_mode.trim().is_empty() { "obmc" } else { req.mc_mode.trim() };
            let me = if req.me_mode.trim().is_empty() { "bilat" } else { req.me_mode.trim() };
            let search = if req.search_param == 0 { 32 } else { req.search_param };
            let scd = if req.scene_detect.unwrap_or(true) { "fdiff" } else { "none" };
            format!(
                "minterpolate=fps={fps:.3}:mi_mode={want}:mc_mode={mc}:me_mode={me}:me=epzs:search_param={search}:scd={scd}"
            )
        }
    };
    Ok((filter, chosen, note))
}

struct Plan {
    filter: String,
    speed: f64,
    fps: f64,
    mode_label: String,
    keep_audio: bool,
    audio_filter: Option<String>,
    notes: Vec<String>,
    /// vidstab detect pre-pass (filter, trf path) when chosen.
    vidstab_trf: Option<PathBuf>,
    /// Trim output to this duration (minterpolate tail-loss fix:
    /// tpad clone + -t, prep-proven).
    trim_ms: Option<u64>,
}

fn stabilise_filter(
    req: &RetimeRequest,
    default_on: bool,
    notes: &mut Vec<String>,
) -> Result<(Option<String>, Option<PathBuf>)> {
    let want = match req.stabilise.trim().to_ascii_lowercase().as_str() {
        "" => {
            if default_on {
                "auto"
            } else {
                "none"
            }
        }
        "auto" => "auto",
        "vidstab" => "vidstab",
        "deshake" => "deshake",
        "none" | "off" => "none",
        other => {
            return Err(inp(format!(
                "unknown stabilise {other:?} (auto|vidstab|deshake|none)"
            )))
        }
    };
    if want == "none" {
        return Ok((None, None));
    }
    let has_vidstab = crate::decorate::ffmpeg_has_filter("vidstabdetect")
        && crate::decorate::ffmpeg_has_filter("vidstabtransform");
    match want {
        "vidstab" if !has_vidstab => Err(DriverError::MissingTool(
            "stabilise: this ffmpeg build has no vidstab (libvidstab); use stabilise=deshake or auto".into(),
        )),
        "vidstab" | "auto" if has_vidstab => {
            let trf = std::env::temp_dir()
                .join(format!("ali-studio-retime-{}.trf", std::process::id()));
            notes.push("stabilise: vidstab two-pass at full rate before speed-up".into());
            Ok((
                Some(format!(
                    "vidstabtransform=input={}:smoothing=10:zoom=0",
                    esc_filter_path(&trf)
                )),
                Some(trf),
            ))
        }
        _ => {
            require_filter("deshake", "stabilise")?;
            notes.push(
                "stabilise: deshake single-pass (vidstab unavailable in this ffmpeg build)"
                    .into(),
            );
            Ok((Some("deshake".into()), None))
        }
    }
}

fn plan(req: &RetimeRequest, src: &MediaInfo) -> Result<Plan> {
    let src_fps = if src.fps > 0.0 { src.fps } else { 30.0 };
    let mut notes = Vec::new();
    let keep_audio = match req.audio.trim().to_ascii_lowercase().as_str() {
        "keep" => true,
        "drop" => false,
        _ => matches!(req.action.as_str(), "slowmo" | "interpolate" | "blend"),
    };
    match req.action.as_str() {
        "slowmo" => {
            let speed = if req.speed == 0.0 { 0.25 } else { req.speed };
            if speed >= 1.0 {
                return Err(inp(format!(
                    "slowmo speed {speed} must be < 1 (use timelapse for speed-up)"
                )));
            }
            let fps = if req.target_fps == 0.0 { src_fps } else { req.target_fps };
            // Interpolate first at the stretched rate, then stretch
            // timestamps: minterpolate to fps/speed, setpts, fps cap.
            let interp_fps = (fps / speed).min(480.0);
            let (interp, interp_label, degrade) = interpolate_filter(req, interp_fps)?;
            if let Some(note) = degrade {
                notes.push(note);
            }
            let filter = format!(
                "tpad=stop_mode=clone:stop_duration=1,{interp},setpts=PTS/{speed:.6},fps={fps:.3}"
            );
            notes.push(format!(
                "slow motion {speed}x: {interp_label} interpolation to {interp_fps:.1} fps then timestamp stretch; classic block motion estimation, occlusions can warp (labelled, no AI)"
            ));
            Ok(Plan {
                filter,
                speed,
                fps,
                mode_label: interp_label.into(),
                keep_audio,
                audio_filter: keep_audio.then(|| atempo_chain(speed)),
                notes,
                vidstab_trf: None,
                trim_ms: Some((src.duration_ms as f64 / speed).round() as u64),
            })
        }
        "interpolate" => {
            let fps = if req.target_fps == 0.0 { 60.0 } else { req.target_fps };
            if (fps - src_fps).abs() < 0.01 {
                notes.push("target fps equals source fps — frames pass through interpolation unchanged in count".into());
            }
            let (interp, interp_label, degrade) = interpolate_filter(req, fps)?;
            if let Some(note) = degrade {
                notes.push(note);
            }
            let filter = format!("tpad=stop_mode=clone:stop_duration=1,{interp}");
            notes.push(format!(
                "frame-rate conversion {src_fps:.3} -> {fps:.3} fps via {interp_label} (duration preserved)"
            ));
            Ok(Plan {
                filter,
                speed: 1.0,
                fps,
                mode_label: interp_label.into(),
                keep_audio,
                audio_filter: None,
                notes,
                vidstab_trf: None,
                trim_ms: Some(src.duration_ms),
            })
        }
        "blend" => {
            require_filter("tmix", "frame blending")?;
            let speed = if req.speed == 0.0 { 1.0 } else { req.speed };
            if speed > 1.0 {
                return Err(inp(format!(
                    "blend speed {speed} must be <= 1 (frame blending stretches or ghosts, it does not speed up)"
                )));
            }
            let fps = if req.target_fps == 0.0 { src_fps } else { req.target_fps };
            let frames = if req.blend_frames == 0 { 4 } else { req.blend_frames };
            // tmix mixes successive frames (ghosting); when
            // stretching, blend at the stretched rate first.
            let pre_fps = (fps / speed).min(480.0);
            let weights = vec!["1"; frames as usize].join(" ");
            let filter = if speed < 1.0 {
                // Pre-blend at the stretched rate; degrade to
                // framerate/fps when minterpolate is absent
                // (ffmpeg < 4.3) — tmix still does the blending.
                let chosen = choose_interpolator(
                    "blend",
                    crate::decorate::ffmpeg_has_filter("minterpolate"),
                    crate::decorate::ffmpeg_has_filter("framerate"),
                );
                let pre = match chosen {
                    "minterpolate" => format!("minterpolate=fps={pre_fps:.3}:mi_mode=blend"),
                    "framerate" => format!("framerate=fps={pre_fps:.3}"),
                    _ => format!("fps={pre_fps:.3}"),
                };
                if chosen != "minterpolate" {
                    notes.push(format!(
                        "degraded: this ffmpeg build has no minterpolate filter (needs ffmpeg >= 4.3); pre-blend used {chosen}, tmix blending unchanged"
                    ));
                }
                format!(
                    "tpad=stop_mode=clone:stop_duration=1,{pre},tmix=frames={frames}:weights='{weights}',setpts=PTS/{speed:.6},fps={fps:.3}"
                )
            } else {
                format!("tmix=frames={frames}:weights='{weights}',fps={fps:.3}")
            };
            notes.push(format!(
                "frame blending: {frames}-frame tmix average (ghost trails on motion, labelled)"
            ));
            Ok(Plan {
                filter,
                speed,
                fps,
                mode_label: "blend".into(),
                keep_audio,
                audio_filter: (keep_audio && speed < 1.0).then(|| atempo_chain(speed)),
                notes,
                vidstab_trf: None,
                trim_ms: Some((src.duration_ms as f64 / speed).round() as u64),
            })
        }
        "timelapse" | "hyperlapse" => {
            let hyper = req.action == "hyperlapse";
            let speed = if req.interval > 0 {
                req.interval as f64
            } else if req.speed == 0.0 {
                8.0
            } else {
                req.speed
            };
            if speed <= 1.0 {
                return Err(inp(format!(
                    "{} speed {speed} must be > 1 (use slowmo for slow motion)",
                    req.action
                )));
            }
            let fps = if req.target_fps == 0.0 { src_fps } else { req.target_fps };
            let (stab, trf) = stabilise_filter(req, hyper, &mut notes)?;
            let mut parts: Vec<String> = Vec::new();
            // Stabilise BEFORE the speed-up: full-rate motion
            // data (prep-proven order).
            if let Some(s) = &stab {
                parts.push(s.clone());
            }
            if req.interval > 0 {
                // Keep every Nth frame, renumber timestamps.
                parts.push(format!(
                    "select='not(mod(n\\,{}))',setpts=N/({fps:.3}*TB)",
                    req.interval
                ));
                notes.push(format!(
                    "timelapse: every {}th frame kept ({}x), output {fps:.3} fps",
                    req.interval, speed
                ));
            } else {
                parts.push(format!("setpts=PTS/{speed:.6}"));
                notes.push(format!(
                    "{}: {speed}x speed-up, output {fps:.3} fps",
                    req.action
                ));
            }
            if hyper {
                let zoom = if req.zoom == 0.0 { 1.1 } else { req.zoom };
                if zoom > 1.0 {
                    parts.push(format!(
                        "crop=iw/{zoom:.3}:ih/{zoom:.3},scale={}:{}:flags=lanczos",
                        src.width, src.height
                    ));
                    notes.push(format!(
                        "hyperlapse crop zoom {zoom:.2} hides stabilise borders"
                    ));
                }
            }
            parts.push(format!("fps={fps:.3}"));
            if !keep_audio {
                notes.push("audio dropped (timelapse/hyperlapse default; audio=keep to atempo-stretch it)".into());
            }
            Ok(Plan {
                filter: parts.join(","),
                speed,
                fps,
                mode_label: req.action.clone(),
                keep_audio,
                audio_filter: keep_audio.then(|| atempo_chain(speed)),
                notes,
                vidstab_trf: trf,
                trim_ms: None,
            })
        }
        other => Err(inp(format!(
            "unknown retime action {other:?} (slowmo|interpolate|blend|timelapse|hyperlapse)"
        ))),
    }
}

pub fn run_retime(req: &RetimeRequest) -> Result<RetimeResult> {
    validate(req)?;
    let source = source_path(&req.source, &req.action)?;
    let src = probe_media(&source)?;
    if src.width == 0 || src.height == 0 {
        return Err(DriverError::Unsupported(format!(
            "no video stream in {}",
            source.display()
        )));
    }
    let output = output_path(&source, &req.output, &req.action)?;
    let mut plan = plan(req, &src)?;
    plan.filter.push_str(&preserve_color_suffix(&src));
    if src.is_hdr() {
        plan.notes.push(
            "source is HDR: output is 8-bit yuv420p without HDR tags — tonemap first (hdr tonemap) for correct SDR colour".into(),
        );
    }

    // vidstab detect pre-pass runs on the sped-up stream (the
    // part of the filter before vidstabtransform).
    if let Some(trf) = &plan.vidstab_trf {
        let detect_filter = {
            let pre = plan
                .filter
                .split("vidstabtransform=")
                .next()
                .unwrap_or_default()
                .trim_end_matches(',');
            if pre.is_empty() { "null".to_string() } else { pre.to_string() }
        };
        let args: Vec<String> = vec![
            "-y".into(), "-v".into(), "error".into(),
            "-i".into(), source.to_string_lossy().into_owned(),
            "-vf".into(),
            format!(
                "{detect_filter},vidstabdetect=result={}:shakiness=5:accuracy=15",
                esc_filter_path(trf)
            ),
            "-an".into(), "-f".into(), "null".into(), "-".into(),
        ];
        run_ffmpeg(&args, "vidstab detect")?;
    }
    let trim_extra: Vec<String> = plan
        .trim_ms
        .map(|ms| vec!["-t".into(), format!("{:.3}", ms as f64 / 1000.0)])
        .unwrap_or_default();
    let args = encode_args(
        &source,
        &plan.filter,
        "libx264",
        "yuv420p",
        &trim_extra,
        src.has_audio,
        plan.audio_filter.as_deref(),
        plan.keep_audio,
        &output,
    );
    let render = run_ffmpeg(&args, &format!("retime {}", req.action));
    if let Some(trf) = &plan.vidstab_trf {
        let _ = std::fs::remove_file(trf);
    }
    render?;
    let out = probe_media(&output)?;
    let expected = (src.duration_ms as f64 / plan.speed).round() as u64;
    // Frame-quantised outputs can differ by a frame or two; the
    // tolerance scales with the output frame duration.
    let tol = (2500.0 / plan.fps).max(200.0) as i64;
    let verified = out.width == src.width
        && out.height == src.height
        && (out.duration_ms as i64 - expected as i64).abs() <= tol
        && (out.fps - plan.fps).abs() <= 1.0;
    let mut notes = plan.notes;
    notes.push(format!(
        "measured: {:.3} -> {:.3} fps, {} -> {} ms (expected {} ms at {}x)",
        src.fps, out.fps, src.duration_ms, out.duration_ms, expected, plan.speed
    ));
    Ok(RetimeResult {
        action: req.action.clone(),
        output: output.display().to_string(),
        source_width: src.width,
        source_height: src.height,
        width: out.width,
        height: out.height,
        source_duration_ms: src.duration_ms,
        duration_ms: out.duration_ms,
        expected_duration_ms: expected,
        source_fps: src.fps,
        fps: out.fps,
        speed: plan.speed,
        mode: plan.mode_label,
        frames: out.nb_frames,
        verified,
        notes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn src() -> MediaInfo {
        MediaInfo {
            width: 320,
            height: 180,
            duration_ms: 2000,
            fps: 10.0,
            has_audio: true,
            ..Default::default()
        }
    }

    #[test]
    fn atempo_chains_below_half() {
        assert_eq!(atempo_chain(0.25), "atempo=0.5,atempo=0.500000");
        assert_eq!(atempo_chain(8.0), "atempo=8.000000");
    }

    #[test]
    fn plan_shapes() {
        let mut r = RetimeRequest::default();
        let p = plan(&r, &src()).unwrap();
        // Capability-aware: minterpolate when present, labelled
        // framerate/fps degradation on ffmpeg < 4.3.
        assert!(
            (p.filter.contains("minterpolate")
                || p.filter.contains("framerate=")
                || p.filter.contains("fps="))
                && p.filter.contains("setpts=PTS/0.25"),
            "{}",
            p.filter
        );
        assert_eq!(p.speed, 0.25);
        r.action = "timelapse".into();
        r.speed = 0.0;
        let p = plan(&r, &src()).unwrap();
        assert!(p.filter.contains("setpts=PTS/8") && !p.keep_audio);
        r.action = "slowmo".into();
        r.speed = 2.0;
        assert_eq!(plan(&r, &src()).err().unwrap().mcp_kind(), "input");
    }

    #[test]
    fn interpolator_degrades_without_minterpolate() {
        assert_eq!(choose_interpolator("mci", true, true), "minterpolate");
        assert_eq!(choose_interpolator("mci", false, true), "framerate");
        assert_eq!(choose_interpolator("mci", false, false), "fps");
        assert_eq!(choose_interpolator("framerate", false, true), "framerate");
        assert_eq!(choose_interpolator("framerate", true, false), "fps");
    }

    #[test]
    fn validation_refusals() {
        let mut r = RetimeRequest::default();
        r.target_fps = 999.0;
        assert!(validate(&r).is_err());
        r.target_fps = 0.0;
        r.mode = "ai".into();
        assert_eq!(mode(&r).unwrap_err().mcp_kind(), "input");
    }
}
