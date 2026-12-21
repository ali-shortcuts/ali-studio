//! Real-render wiring for plan shapes (2026-12-13).
//! Opt-in only: callers pass `execute_real: true` + `source_path`;
//! default plan behaviour of every shape is unchanged.
//! Uses system ffmpeg/ffprobe subprocesses; no weights, no transcribe.

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RealOutput {
    pub path: String,
    pub duration_ms: u64,
    pub width: u32,
    pub height: u32,
    pub loudness_lufs: Option<f64>,
    pub verified: bool,
    /// Effects actually applied by the render (labelled, e.g.
    /// `eq(contrast=1.20)` or the DaVinci starter-tree
    /// approximation note). Empty when none were requested.
    #[serde(default)]
    pub effects_applied: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaptionCue {
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
}

pub fn require_source(source: &Option<String>, shape: &str) -> Result<PathBuf> {
    let s = source.as_deref().filter(|v| !v.is_empty()).ok_or_else(|| {
        DriverError::Input(format!(
            "{shape}: execute_real needs source_path (caller media); transcribe is Unsupported without weights, supply media+transcript"
        ))
    })?;
    let p = PathBuf::from(s);
    if !p.is_file() {
        return Err(DriverError::Input(format!(
            "{shape}: source_path not found: {s}"
        )));
    }
    Ok(p)
}

pub fn output_dir(
    output_dir: &Option<String>,
    output_path: &Option<String>,
    work_dir: &Option<String>,
    shape: &str,
) -> Result<PathBuf> {
    let d = output_dir
        .clone()
        .or_else(|| output_path.clone())
        .or_else(|| work_dir.clone())
        .unwrap_or_else(|| format!("ali-studio-{shape}-out"));
    let p = PathBuf::from(d);
    std::fs::create_dir_all(&p)
        .map_err(|e| DriverError::Input(format!("{shape}: cannot create output dir: {e}")))?;
    Ok(p)
}

pub fn output_file(
    output_path: &Option<String>,
    work_dir: &Option<String>,
    default_name: &str,
) -> Result<PathBuf> {
    let p = output_path
        .clone()
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            work_dir
                .clone()
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("."))
                .join(default_name)
        });
    if let Some(parent) = p.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| {
                DriverError::Input(format!("cannot create output parent: {e}"))
            })?;
        }
    }
    Ok(p)
}

fn run(cmd: &str, args: &[String]) -> Result<String> {
    let out = Command::new(cmd).args(args).output().map_err(|e| {
        DriverError::MissingTool(format!("{cmd} not available: {e}"))
    })?;
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    if !out.status.success() {
        let tail: String = stderr.chars().rev().take(1200).collect::<String>()
            .chars().rev().collect();
        return Err(DriverError::FfmpegError(format!(
            "{cmd} failed ({}): {tail}",
            out.status
        )));
    }
    Ok(format!("{stdout}\n{stderr}"))
}

/// Shared ffmpeg runner for sibling modules (decorate/batch).
pub(crate) fn run_ffmpeg(args: &[String]) -> Result<String> {
    run("ffmpeg", args)
}

pub fn probe(path: &Path) -> Result<(u64, u32, u32)> {
    let txt = run(
        "ffprobe",
        &[
            "-v".into(), "error".into(),
            "-select_streams".into(), "v:0".into(),
            "-show_entries".into(), "stream=width,height:format=duration".into(),
            "-of".into(), "csv=p=0".into(),
            path.to_string_lossy().to_string(),
        ],
    )?;
    // csv lines: "1080,1920" and "2.000000" (order may vary)
    let mut w = 0u32; let mut h = 0u32; let mut dur = 0f64;
    for line in txt.lines() {
        let line = line.trim();
        if line.contains(',') {
            let p: Vec<&str> = line.split(',').collect();
            if p.len() >= 2 {
                w = p[0].trim().parse().unwrap_or(0);
                h = p[1].trim().parse().unwrap_or(0);
            }
        } else if let Ok(v) = line.parse::<f64>() {
            dur = v;
        }
    }
    if w == 0 || h == 0 || dur <= 0.0 {
        return Err(DriverError::NotMeasured(format!(
            "ffprobe could not measure {}: {txt}",
            path.display()
        )));
    }
    Ok(((dur * 1000.0).round() as u64, w, h))
}

pub fn measure_lufs(path: &Path) -> Option<f64> {
    let txt = run(
        "ffmpeg",
        &[
            "-hide_banner".into(), "-i".into(), path.to_string_lossy().to_string(),
            "-af".into(), "loudnorm=print_format=json".into(),
            "-f".into(), "null".into(), "-".into(),
        ],
    ).ok()?;
    // last "input_i" : "-14.02"
    let idx = txt.rfind("\"input_i\"")?;
    let rest = &txt[idx..];
    let start = rest.find(':')? + 1;
    let rest = rest[start..].trim().trim_start_matches('"');
    let end = rest.find('"')?;
    rest[..end].parse::<f64>().ok()
}

pub(crate) fn esc_filter_path(p: &Path) -> String {
    p.to_string_lossy()
        .replace('\\', "\\\\")
        .replace(':', "\\:")
        .replace('\'', "\\'")
}

fn caption_filters(cues: &[CaptionCue], dir: &Path, tag: &str) -> Result<String> {
    let mut parts = Vec::new();
    for (i, cue) in cues.iter().enumerate() {
        if cue.text.trim().is_empty() { continue; }
        let tf = dir.join(format!(".{tag}-cap{i}.txt"));
        std::fs::write(&tf, cue.text.trim())
            .map_err(|e| DriverError::Input(format!("caption textfile: {e}")))?;
        parts.push(format!(
            "drawtext=textfile='{}':expansion=none:fontcolor=white:fontsize=44:box=1:boxcolor=black@0.55:boxborderw=12:x=(w-text_w)/2:y=h-230:enable='between(t,{:.3},{:.3})'",
            esc_filter_path(&tf),
            cue.start_ms as f64 / 1000.0,
            cue.end_ms as f64 / 1000.0
        ));
    }
    Ok(parts.join(","))
}

/// Render ranges from one source, concatenated, optional vertical
/// 1080x1920 centre-crop, burned captions (retimed cues), loudnorm
/// to -14 LUFS. Returns measured output.
pub fn render_ranges(
    source: &Path,
    ranges: &[(u64, u64)],
    cues: &[CaptionCue],
    vertical: bool,
    out: &Path,
    shape: &str,
) -> Result<RealOutput> {
    render_ranges_fx(source, ranges, cues, vertical, &[], out, shape)
}

/// render_ranges with validated effects (see RealEffect).
#[allow(clippy::too_many_arguments)]
pub fn render_ranges_fx(
    source: &Path,
    ranges: &[(u64, u64)],
    cues: &[CaptionCue],
    vertical: bool,
    effects: &[RealEffect],
    out: &Path,
    shape: &str,
) -> Result<RealOutput> {
    if ranges.is_empty() {
        return Err(DriverError::Input(format!("{shape}: no ranges to render")));
    }
    for &(s, e) in ranges {
        if e <= s {
            return Err(DriverError::Input(format!("{shape}: bad range {s}..{e}")));
        }
    }
    let parent = out.parent().unwrap_or(Path::new(".")).to_path_buf();
    std::fs::create_dir_all(&parent)
        .map_err(|e| DriverError::Input(format!("output dir: {e}")))?;
    let mut fc = String::new();
    for (i, &(s, e)) in ranges.iter().enumerate() {
        fc.push_str(&format!(
            "[0:v]trim=start={:.3}:end={:.3},setpts=PTS-STARTPTS[v{i}];[0:a]atrim=start={:.3}:end={:.3},asetpts=PTS-STARTPTS[a{i}];",
            s as f64/1000.0, e as f64/1000.0, s as f64/1000.0, e as f64/1000.0
        ));
    }
    for i in 0..ranges.len() {
        fc.push_str(&format!("[v{i}][a{i}]"));
    }
    fc.push_str(&format!("concat=n={}:v=1:a=1[cv][ca];", ranges.len()));
    let mut vchain = if vertical {
        "crop='min(iw,ih*9/16)':'min(ih,iw*16/9)',scale=1080:1920:flags=lanczos,setsar=1,fps=30".to_string()
    } else {
        "scale='trunc(iw/2)*2':'trunc(ih/2)*2',setsar=1,fps=30".to_string()
    };
    let planned_ms: u64 = ranges.iter().map(|(a, b)| b - a).sum();
    let dims = if vertical {
        Some((1080, 1920))
    } else {
        probe_dims(source).ok()
    };
    let fx = effect_chains_dims(effects, planned_ms, dims)?;
    for f in &fx.video_pre { vchain.push(','); vchain.push_str(f); }
    let caps = caption_filters(cues, &parent, shape)?;
    let mut rest = "null".to_string();
    if !caps.is_empty() {
        rest.push(',');
        rest.push_str(&caps);
    }
    for f in &fx.video_post { rest.push(','); rest.push_str(f); }
    let achain = audio_chain(&fx);
    let mut args: Vec<String> = vec![
        "-y".into(), "-hide_banner".into(), "-loglevel".into(), "error".into(),
        "-i".into(), source.to_string_lossy().to_string(),
    ];
    if let Some(bg) = &fx.background_path {
        fc.push_str(&format!("[cv]{vchain}[fg];"));
        composite_plate(&mut fc, 1, planned_ms);
        fc.push_str(&format!("[comp]{rest}[vout];[ca]{achain}[aout]"));
        args.extend(plate_input_args(bg, planned_ms));
    } else {
        fc.push_str(&format!("[cv]{vchain},{rest}[vout];[ca]{achain}[aout]"));
    }
    args.extend([
        "-filter_complex".into(), fc,
        "-map".into(), "[vout]".into(), "-map".into(), "[aout]".into(),
        "-c:v".into(), crate::hwaccel::choose_encoder().encoder, "-pix_fmt".into(), "yuv420p".into(),
        "-c:a".into(), "aac".into(), "-b:a".into(), "160k".into(),
        "-movflags".into(), "+faststart".into(),
        out.to_string_lossy().to_string(),
    ]);
    run("ffmpeg", &args)?;
    let (duration_ms, width, height) = probe(out)?;
    let planned: u64 = ranges.iter().map(|(s, e)| e - s).sum();
    let verified = duration_ms.abs_diff(planned) <= 350
        && (!vertical || fx.changes_dims || (width == 1080 && height == 1920));
    Ok(RealOutput {
        path: out.to_string_lossy().to_string(),
        duration_ms,
        width,
        height,
        loudness_lufs: measure_lufs(out),
        verified,
        effects_applied: { let mut a = fx.applied; a.push(format!("encoder:{}", crate::hwaccel::choose_encoder().label)); a },
    })
}

// ---- Round 2 (2026-12-14): multi-file clips, SRT, karaoke, face-track
// crop (caller-supplied boxes only; NO face detector/model), thumbnail.

/// One caller-media range to render (multi-file shapes).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RealClip {
    pub source: String,
    pub start_ms: u64,
    pub end_ms: u64,
}

/// Caller-supplied word timing for karaoke captions. Timings are
/// never invented: no transcript/weights => caller supplies these.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct KaraokeWord {
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
}

/// Caller-supplied face box, normalised 0..=1, times in source ms.
/// This is a crop-follow placeholder: Ali Studio has NO face
/// detector model; boxes must come from the caller.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FaceBox {
    pub start_ms: u64,
    pub end_ms: u64,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

#[derive(Debug, Clone, Default)]
pub struct RenderOpts {
    pub vertical: bool,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub overlay_text: Option<String>,
    pub karaoke_words: Vec<KaraokeWord>,
    pub face_track: Vec<FaceBox>,
    /// Round 3: one transition per clip boundary (len = clips-1,
    /// or empty = all cuts). Non-cut kinds render via xfade +
    /// acrossfade and shorten the output by the overlap.
    pub transitions: Vec<RealTransition>,
    /// Effects round: validated ffmpeg filter effects applied in
    /// order (video effects before captions/overlay, fades after,
    /// volume/fade audio after loudnorm). Empty = none.
    pub effects: Vec<RealEffect>,
}

/// Caller-supplied transition between consecutive clips.
/// `kind`: cut | cross_dissolve | fade_black | wipe[_left|_right|
/// _up|_down] | slide[_left|_right|_up|_down] | push | circle_open
/// | circle_close | radial. Unknown kinds are refused `input`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RealTransition {
    pub kind: String,
    #[serde(default)]
    pub duration_ms: u64,
}

/// Caller-supplied still frame (PNG/JPG) held for `duration_ms`.
/// Animation shapes render their caller/Lane-A frame sequence
/// through this; Ali Studio does not draw the frames itself.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RealFrame {
    pub path: String,
    pub duration_ms: u64,
}

/// One caller-supplied render effect (effects round, 2026-12-14).
/// `kind` selects the ffmpeg filter; only the fields named for
/// that kind are read, every value is range-validated, and an
/// unknown kind or out-of-range value is refused `input` — an
/// effect is never silently dropped or approximated here (the
/// one labelled approximation is the DaVinci starter tree).
///
/// Kinds and fields:
/// - `eq`: brightness -1..=1, contrast 0..=2, saturation 0..=3,
///   gamma 0.1..=10 (at least one required)
/// - `hue`: degrees -180..=180 (required), saturation -10..=10
/// - `blur`: radius 0.1..=50 (gblur sigma, required)
/// - `sharpen`: amount 0..=5 (unsharp luma amount, required)
/// - `vignette`: amount 0..=1 strength (required)
/// - `chromakey`: color "RRGGBB" hex (required), similarity
///   0.01..=1 (default 0.1), blend 0..=1 (default 0); keyed
///   pixels become black in the yuv420p output
/// - `crop`: w,h normalised (0,1] (required), x,y normalised
///   top-left (default 0); x+w and y+h must be <= 1
/// - `zoom`: zoom 1..=5 (required), x,y normalised centre
///   (default 0.5); centre-crop then scale back to frame size
/// - `fade_in` / `fade_out`: duration_ms > 0 (required, must not
///   exceed the planned duration); video + audio fade
/// - `volume`: gain_db -60..=24 (required), applied AFTER
///   loudnorm so the gain is not normalised away
/// Polish round kinds:
/// - `brightness_keyframes`: keyframes [{at_ms,value -1..=1}]
///   piecewise-linear via eq eval=frame (hold outside range)
/// - `zoom_keyframes`: keyframes value 1..=5 via zoompan, x/y
///   centre (default 0.5); needs known frame size (renderer)
/// - `zoompan`: from_zoom/to_zoom 1..=5 animated over
///   duration_ms (default planned), x/y centre
/// - `opacity_keyframes`: keyframes value 0..=1 via geq alpha
///   (exact interpolation; slower than fade — labelled)
/// - `volume_keyframes`: keyframes value = gain dB -60..=12,
///   piecewise-linear in dB via volume eval=frame, after loudnorm
/// - `chromakey` + `background_path`: keyed foreground composited
///   over caller plate image/clip (scale2ref+overlay)
/// - `eq_bands`: bass_db/mid_db/treble_db -15..=15 (100/1k/8k Hz)
/// - `compressor`: threshold_db -60..=0, ratio 1..=20,
///   attack_ms, release_ms, makeup_db 0..=24 (acompressor)
/// - `reverb`: delay_ms 1..=1000, decay 0..=1 — aecho multi-tap
///   APPROXIMATION, labelled; extends tail by max delay
/// - `denoise`: noise_reduction 0.01..=97 dB, noise_floor
///   -80..=-20 dB (afftdn; floor must match actual noise)
/// Audio effects (eq_bands/compressor/reverb/denoise) run BEFORE
/// loudnorm; volume/fades stay after it.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RealEffect {
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brightness: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contrast: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saturation: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gamma: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub degrees: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub amount: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub radius: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub similarity: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blend: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub x: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub y: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub w: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub h: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zoom: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gain_db: Option<f64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keyframes: Vec<EffectKeyframe>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_zoom: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_zoom: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bass_db: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mid_db: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub treble_db: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub threshold_db: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ratio: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attack_ms: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_ms: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub makeup_db: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delay_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decay: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub noise_reduction: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub noise_floor: Option<f64>,
}

/// One keyframe for *_keyframes effects. Times are output ms.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct EffectKeyframe {
    pub at_ms: u64,
    pub value: f64,
}

impl RealEffect {
    pub fn new(kind: &str) -> Self {
        Self { kind: kind.to_string(), ..Default::default() }
    }
    pub fn eq(brightness: Option<f64>, contrast: Option<f64>, saturation: Option<f64>) -> Self {
        Self { brightness, contrast, saturation, ..Self::new("eq") }
    }
}

/// Validated ffmpeg filter chains for a list of effects.
/// Video effects run before captions/overlay (text stays crisp),
/// fades run after them (everything fades), audio effects run
/// after loudnorm (gain/fade are not normalised away).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EffectChains {
    pub video_pre: Vec<String>,
    pub video_post: Vec<String>,
    /// Audio effects before loudnorm (eq_bands/compressor/...).
    pub audio_pre: Vec<String>,
    pub audio_post: Vec<String>,
    /// Chromakey background plate (caller image/clip), if any.
    /// Renderer adds it as an extra input and composites.
    pub background_path: Option<String>,
    /// Human-readable labels of what was applied, in order.
    pub applied: Vec<String>,
    /// True when an effect changes output dimensions (crop/zoom),
    /// so dimension verification must not demand the pre-effect size.
    pub changes_dims: bool,
}

fn fx_req(kind: &str, field: &str, v: Option<f64>) -> Result<f64> {
    v.ok_or_else(|| DriverError::Input(format!("effect {kind}: {field} is required")))
}
fn fx_range(kind: &str, field: &str, v: f64, lo: f64, hi: f64) -> Result<f64> {
    if !v.is_finite() || v < lo || v > hi {
        return Err(DriverError::Input(format!(
            "effect {kind}: {field}={v} out of range {lo}..={hi}"
        )));
    }
    Ok(v)
}
fn fx_opt(kind: &str, field: &str, v: Option<f64>, lo: f64, hi: f64) -> Result<Option<f64>> {
    match v {
        Some(v) => Ok(Some(fx_range(kind, field, v, lo, hi)?)),
        None => Ok(None),
    }
}

fn validate_keyframes(
    kind: &str,
    kfs: &[EffectKeyframe],
    planned_ms: u64,
    lo: f64,
    hi: f64,
) -> Result<Vec<EffectKeyframe>> {
    if kfs.len() < 2 {
        return Err(DriverError::Input(format!(
            "effect {kind}: keyframes needs at least 2 entries"
        )));
    }
    for (i, k) in kfs.iter().enumerate() {
        fx_range(kind, "keyframe value", k.value, lo, hi)?;
        if planned_ms != u64::MAX / 2 && k.at_ms > planned_ms {
            return Err(DriverError::Input(format!(
                "effect {kind}: keyframe at_ms={} exceeds planned duration {planned_ms}ms",
                k.at_ms
            )));
        }
        if i > 0 && k.at_ms <= kfs[i - 1].at_ms {
            return Err(DriverError::Input(format!(
                "effect {kind}: keyframes must be strictly increasing in at_ms"
            )));
        }
    }
    Ok(kfs.to_vec())
}

/// Piecewise-linear ffmpeg expression in time variable `var`
/// (t / time / T), holding first/last value outside the range.
/// Commas are escaped for filtergraph use (prep-lane proven).
fn keyframe_expr(var: &str, kfs: &[EffectKeyframe]) -> String {
    let mut expr = format!("{:.6}", kfs.last().unwrap().value);
    for w in kfs.windows(2).rev() {
        let (a, b) = (w[0], w[1]);
        let (t0, t1) = (a.at_ms as f64 / 1000.0, b.at_ms as f64 / 1000.0);
        expr = format!(
            "if(lt({var}\\,{t1:.3})\\,{:.6}+({:.6})*({var}-{t0:.3})/{:.3}\\,{expr})",
            a.value,
            b.value - a.value,
            t1 - t0
        );
    }
    if kfs[0].at_ms > 0 {
        expr = format!(
            "if(lt({var}\\,{:.3})\\,{:.6}\\,{expr})",
            kfs[0].at_ms as f64 / 1000.0,
            kfs[0].value
        );
    }
    expr
}

/// ffmpeg `volume` filter for dB keyframes, shifted by
/// `offset_ms` on the output timeline (clip position). Gain is
/// piecewise-linear in dB, converted per frame: 10^(dB/20).
/// Caller validates ranges (effect_chains does for specs).
pub fn volume_keyframe_filter(kfs: &[EffectKeyframe], offset_ms: u64) -> String {
    let shifted: Vec<EffectKeyframe> = kfs
        .iter()
        .map(|k| EffectKeyframe { at_ms: k.at_ms + offset_ms, value: k.value })
        .collect();
    format!(
        "volume='pow(10\\,({})/20)':eval=frame",
        keyframe_expr("t", &shifted)
    )
}

/// Validate effects and build their filter chains. `planned_ms`
/// is the planned output duration (fade_out timing); unknown
/// kinds and out-of-range values refuse `input`.
pub fn effect_chains(effects: &[RealEffect], planned_ms: u64) -> Result<EffectChains> {
    effect_chains_dims(effects, planned_ms, None)
}

/// effect_chains with known frame size (zoompan/zoom_keyframes
/// need an explicit output size; without it they refuse `input`).
pub fn effect_chains_dims(
    effects: &[RealEffect],
    planned_ms: u64,
    dims: Option<(u32, u32)>,
) -> Result<EffectChains> {
    let mut alpha_keyed = false;
    let mut out = EffectChains::default();
    for e in effects {
        match e.kind.as_str() {
            "eq" => {
                let mut parts = Vec::new();
                let mut label = Vec::new();
                for (field, v, lo, hi) in [
                    ("brightness", e.brightness, -1.0, 1.0),
                    ("contrast", e.contrast, 0.0, 2.0),
                    ("saturation", e.saturation, 0.0, 3.0),
                    ("gamma", e.gamma, 0.1, 10.0),
                ] {
                    if let Some(v) = fx_opt("eq", field, v, lo, hi)? {
                        parts.push(format!("{field}={v:.4}"));
                        label.push(format!("{field}={v:.2}"));
                    }
                }
                if parts.is_empty() {
                    return Err(DriverError::Input(
                        "effect eq: at least one of brightness/contrast/saturation/gamma is required".into(),
                    ));
                }
                out.video_pre.push(format!("eq={}", parts.join(":")));
                out.applied.push(format!("eq({})", label.join(",")));
            }
            "hue" => {
                let d = fx_range("hue", "degrees", fx_req("hue", "degrees", e.degrees)?, -180.0, 180.0)?;
                let mut f = format!("hue=h={d:.3}");
                let mut label = format!("hue(degrees={d:.1}");
                if let Some(s) = fx_opt("hue", "saturation", e.saturation, -10.0, 10.0)? {
                    f.push_str(&format!(":s={s:.4}"));
                    label.push_str(&format!(",saturation={s:.2}"));
                }
                label.push(')');
                out.video_pre.push(f);
                out.applied.push(label);
            }
            "blur" => {
                let r = fx_range("blur", "radius", fx_req("blur", "radius", e.radius)?, 0.1, 50.0)?;
                out.video_pre.push(format!("gblur=sigma={r:.3}"));
                out.applied.push(format!("blur(radius={r:.1})"));
            }
            "sharpen" => {
                let a = fx_range("sharpen", "amount", fx_req("sharpen", "amount", e.amount)?, 0.0, 5.0)?;
                out.video_pre.push(format!("unsharp=5:5:{a:.3}:5:5:0"));
                out.applied.push(format!("sharpen(amount={a:.2})"));
            }
            "vignette" => {
                let a = fx_range("vignette", "amount", fx_req("vignette", "amount", e.amount)?, 0.0, 1.0)?;
                // ffmpeg vignette angle: smaller angle = stronger
                // darkening. Map strength 0..=1 to angle 1.30..=0.10.
                let angle = 1.30 - 1.20 * a;
                out.video_pre.push(format!("vignette=angle={angle:.4}"));
                out.applied.push(format!("vignette(amount={a:.2})"));
            }
            "chromakey" => {
                let color = e.color.as_deref().ok_or_else(|| {
                    DriverError::Input("effect chromakey: color is required (RRGGBB hex)".into())
                })?;
                let hex = color.trim().trim_start_matches('#');
                if hex.len() != 6 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
                    return Err(DriverError::Input(format!(
                        "effect chromakey: color {color:?} is not RRGGBB hex"
                    )));
                }
                let sim = fx_range("chromakey", "similarity",
                    e.similarity.unwrap_or(0.1), 0.01, 1.0)?;
                let blend = fx_range("chromakey", "blend",
                    e.blend.unwrap_or(0.0), 0.0, 1.0)?;
                if let Some(bg) = e.background_path.as_deref().filter(|b| !b.is_empty()) {
                    if out.background_path.is_some() {
                        return Err(DriverError::Input(
                            "effect chromakey: only one background_path plate per render".into(),
                        ));
                    }
                    if !Path::new(bg).is_file() {
                        return Err(DriverError::Input(format!(
                            "effect chromakey: background_path not found: {bg}"
                        )));
                    }
                    // Keep alpha: renderer composites over the plate.
                    out.video_pre.push(format!(
                        "format=yuva420p,chromakey=0x{}:{sim:.3}:{blend:.3}",
                        hex.to_ascii_uppercase()
                    ));
                    out.background_path = Some(bg.to_string());
                    alpha_keyed = true;
                    out.applied.push(format!(
                        "chromakey(color=#{},similarity={sim:.2},blend={blend:.2},background-plate={bg})",
                        hex.to_ascii_uppercase()
                    ));
                } else {
                    out.video_pre.push(format!(
                        "format=yuva420p,chromakey=0x{}:{sim:.3}:{blend:.3},format=yuv420p",
                        hex.to_ascii_uppercase()
                    ));
                    out.applied.push(format!(
                        "chromakey(color=#{},similarity={sim:.2},blend={blend:.2},keyed-to-black)",
                        hex.to_ascii_uppercase()
                    ));
                }
            }
            "crop" => {
                let w = fx_range("crop", "w", fx_req("crop", "w", e.w)?, 0.01, 1.0)?;
                let h = fx_range("crop", "h", fx_req("crop", "h", e.h)?, 0.01, 1.0)?;
                let x = fx_range("crop", "x", e.x.unwrap_or(0.0), 0.0, 1.0)?;
                let y = fx_range("crop", "y", e.y.unwrap_or(0.0), 0.0, 1.0)?;
                if x + w > 1.0001 || y + h > 1.0001 {
                    return Err(DriverError::Input(format!(
                        "effect crop: x+w={:.3} and y+h={:.3} must be <= 1", x + w, y + h
                    )));
                }
                out.video_pre.push(format!(
                    "crop=w='max(2,trunc(iw*{w:.4}/2)*2)':h='max(2,trunc(ih*{h:.4}/2)*2)':x='iw*{x:.4}':y='ih*{y:.4}'"
                ));
                out.changes_dims = true;
                out.applied.push(format!("crop(x={x:.2},y={y:.2},w={w:.2},h={h:.2})"));
            }
            "zoom" => {
                let z = fx_range("zoom", "zoom", fx_req("zoom", "zoom", e.zoom)?, 1.0, 5.0)?;
                let cx = fx_range("zoom", "x", e.x.unwrap_or(0.5), 0.0, 1.0)?;
                let cy = fx_range("zoom", "y", e.y.unwrap_or(0.5), 0.0, 1.0)?;
                out.video_pre.push(format!(
                    "crop=w='max(2,trunc(iw/{z:.4}/2)*2)':h='max(2,trunc(ih/{z:.4}/2)*2)':x='max(0,min(in_w-out_w,in_w*{cx:.4}-out_w/2))':y='max(0,min(in_h-out_h,in_h*{cy:.4}-out_h/2))',scale='trunc(iw*{z:.4}/2)*2':'trunc(ih*{z:.4}/2)*2'"
                ));
                out.changes_dims = true;
                out.applied.push(format!("zoom(zoom={z:.2},x={cx:.2},y={cy:.2})"));
            }
            "fade_in" | "fade_out" => {
                let kind = e.kind.as_str();
                let d = e.duration_ms.filter(|d| *d > 0).ok_or_else(|| {
                    DriverError::Input(format!("effect {kind}: duration_ms > 0 is required"))
                })?;
                if planned_ms == 0 || d > planned_ms {
                    return Err(DriverError::Input(format!(
                        "effect {kind}: duration_ms={d} exceeds planned duration {planned_ms}ms"
                    )));
                }
                let (t, st) = if kind == "fade_in" {
                    ("in", 0)
                } else {
                    ("out", planned_ms - d)
                };
                out.video_post.push(format!(
                    "fade=t={t}:st={:.3}:d={:.3}", st as f64 / 1000.0, d as f64 / 1000.0
                ));
                out.audio_post.push(format!(
                    "afade=t={t}:st={:.3}:d={:.3}", st as f64 / 1000.0, d as f64 / 1000.0
                ));
                out.applied.push(format!("{kind}(duration_ms={d})"));
            }
            "volume" => {
                let g = fx_range("volume", "gain_db",
                    fx_req("volume", "gain_db", e.gain_db)?, -60.0, 24.0)?;
                out.audio_post.push(format!("volume={g:.2}dB"));
                out.applied.push(format!("volume(gain_db={g:.1},after-loudnorm)"));
            }

            "volume_keyframes" => {
                let kfs = validate_keyframes("volume_keyframes", &e.keyframes, planned_ms, -60.0, 12.0)?;
                out.audio_post.push(volume_keyframe_filter(&kfs, 0));
                out.applied.push(format!(
                    "volume_keyframes({} keys,piecewise-linear-dB,after-loudnorm)",
                    kfs.len()
                ));
            }
            "brightness_keyframes" => {
                let kfs = validate_keyframes("brightness_keyframes", &e.keyframes, planned_ms, -1.0, 1.0)?;
                out.video_pre.push(format!(
                    "eq=brightness='{}':eval=frame",
                    keyframe_expr("t", &kfs)
                ));
                out.applied.push(format!(
                    "brightness_keyframes({} keys,piecewise-linear)",
                    kfs.len()
                ));
            }
            "zoom_keyframes" | "zoompan" => {
                let kind = e.kind.as_str();
                let (w, h) = dims.ok_or_else(|| {
                    DriverError::Input(format!(
                        "effect {kind}: needs known frame size (renderer supplies it; validation-only callers pass dims)"
                    ))
                })?;
                let cx = fx_range(kind, "x", e.x.unwrap_or(0.5), 0.0, 1.0)?;
                let cy = fx_range(kind, "y", e.y.unwrap_or(0.5), 0.0, 1.0)?;
                let (zexpr, label) = if kind == "zoom_keyframes" {
                    let kfs = validate_keyframes(kind, &e.keyframes, planned_ms, 1.0, 5.0)?;
                    (
                        keyframe_expr("time", &kfs),
                        format!("zoom_keyframes({} keys,x={cx:.2},y={cy:.2})", kfs.len()),
                    )
                } else {
                    let from = fx_range(kind, "from_zoom",
                        fx_req(kind, "from_zoom", e.from_zoom)?, 1.0, 5.0)?;
                    let to = fx_range(kind, "to_zoom",
                        fx_req(kind, "to_zoom", e.to_zoom)?, 1.0, 5.0)?;
                    let d = e.duration_ms.unwrap_or(planned_ms);
                    if d == 0 || (planned_ms != u64::MAX / 2 && d > planned_ms) {
                        return Err(DriverError::Input(format!(
                            "effect zoompan: duration_ms={d} must be 1..=planned {planned_ms}ms"
                        )));
                    }
                    (
                        format!("{from:.4}+({:.4})*min(time/{:.3}\\,1)", to - from, d as f64 / 1000.0),
                        format!("zoompan(from={from:.2},to={to:.2},duration_ms={d},x={cx:.2},y={cy:.2})"),
                    )
                };
                out.video_pre.push(format!(
                    "zoompan=z='{zexpr}':x='max(0\\,min(iw-iw/zoom\\,iw*{cx:.4}-iw/zoom/2))':y='max(0\\,min(ih-ih/zoom\\,ih*{cy:.4}-ih/zoom/2))':d=1:fps=30:s={w}x{h}"
                ));
                out.applied.push(label);
            }
            "opacity_keyframes" => {
                let kfs = validate_keyframes("opacity_keyframes", &e.keyframes, planned_ms, 0.0, 1.0)?;
                let expr = keyframe_expr("T", &kfs);
                // After a keyed foreground, multiply its alpha;
                // with a plate, alpha composites over it. Without
                // a plate, blend lum/chroma toward black directly:
                // converting yuva->yuv would DROP alpha and leave
                // the frame unchanged (measured), so alpha alone
                // is not opacity-over-black.
                if alpha_keyed || out.background_path.is_some() {
                    let alpha = if alpha_keyed {
                        format!("alpha(X\\,Y)*({expr})")
                    } else {
                        format!("255*({expr})")
                    };
                    out.video_pre.push(format!(
                        "format=yuva420p,geq=lum='lum(X\\,Y)':cb='cb(X\\,Y)':cr='cr(X\\,Y)':a='{alpha}'"
                    ));
                } else {
                    out.video_pre.push(format!(
                        "format=yuv420p,geq=lum='16+({expr})*(lum(X\\,Y)-16)':cb='128+({expr})*(cb(X\\,Y)-128)':cr='128+({expr})*(cr(X\\,Y)-128)'"
                    ));
                }
                out.applied.push(format!(
                    "opacity_keyframes({} keys,geq-alpha,exact-interpolation{})",
                    kfs.len(),
                    if out.background_path.is_some() { ",over-plate" } else { ",over-black" }
                ));
            }
            "eq_bands" => {
                let mut parts = Vec::new();
                let mut label = Vec::new();
                for (field, v, freq) in [
                    ("bass_db", e.bass_db, 100),
                    ("mid_db", e.mid_db, 1000),
                    ("treble_db", e.treble_db, 8000),
                ] {
                    if let Some(v) = fx_opt("eq_bands", field, v, -15.0, 15.0)? {
                        parts.push(format!("equalizer=f={freq}:width_type=q:width=1:gain={v:.2}"));
                        label.push(format!("{field}={v:.1}"));
                    }
                }
                if parts.is_empty() {
                    return Err(DriverError::Input(
                        "effect eq_bands: at least one of bass_db/mid_db/treble_db is required".into(),
                    ));
                }
                out.audio_pre.extend(parts);
                out.applied.push(format!("eq_bands({})", label.join(",")));
            }
            "compressor" => {
                let thr_db = fx_range("compressor", "threshold_db",
                    e.threshold_db.unwrap_or(-18.0), -60.0, 0.0)?;
                let ratio = fx_range("compressor", "ratio",
                    e.ratio.unwrap_or(4.0), 1.0, 20.0)?;
                let attack = fx_range("compressor", "attack_ms",
                    e.attack_ms.unwrap_or(20.0), 0.01, 2000.0)?;
                let release = fx_range("compressor", "release_ms",
                    e.release_ms.unwrap_or(250.0), 0.01, 9000.0)?;
                let makeup_db = fx_range("compressor", "makeup_db",
                    e.makeup_db.unwrap_or(0.0), 0.0, 24.0)?;
                let threshold = 10f64.powf(thr_db / 20.0);
                let makeup = 10f64.powf(makeup_db / 20.0);
                out.audio_pre.push(format!(
                    "acompressor=threshold={threshold:.5}:ratio={ratio:.2}:attack={attack:.2}:release={release:.2}:makeup={makeup:.4}"
                ));
                out.applied.push(format!(
                    "compressor(threshold_db={thr_db:.1},ratio={ratio:.1},attack_ms={attack:.0},release_ms={release:.0},makeup_db={makeup_db:.1})"
                ));
            }
            "reverb" => {
                let delay = e.delay_ms.unwrap_or(60);
                if delay == 0 || delay > 1000 {
                    return Err(DriverError::Input(format!(
                        "effect reverb: delay_ms={delay} out of range 1..=1000"
                    )));
                }
                let decay = fx_range("reverb", "decay", e.decay.unwrap_or(0.35), 0.0, 1.0)?;
                // Multi-tap aecho approximation (labelled): taps at
                // delay, 1.5x, 2.25x with decaying gains. Extends
                // the tail by the longest tap; loudnorm/trim in the
                // renderer keeps planned duration.
                let d2 = (delay as f64 * 1.5).round() as u64;
                let d3 = (delay as f64 * 2.25).round() as u64;
                out.audio_pre.push(format!(
                    "aecho=in_gain=0.8:out_gain=0.9:delays={delay}|{d2}|{d3}:decays={decay:.3}|{:.3}|{:.3}",
                    decay * 0.75,
                    decay * 0.5
                ));
                out.applied.push(format!(
                    "reverb-approx(aecho,delay_ms={delay},decay={decay:.2})"
                ));
            }
            "denoise" => {
                let nr = fx_range("denoise", "noise_reduction",
                    fx_req("denoise", "noise_reduction", e.noise_reduction)?, 0.01, 97.0)?;
                let nf = fx_range("denoise", "noise_floor",
                    e.noise_floor.unwrap_or(-35.0), -80.0, -20.0)?;
                out.audio_pre.push(format!("afftdn=nr={nr:.2}:nf={nf:.1}:tn=1"));
                out.applied.push(format!(
                    "denoise(afftdn,noise_reduction={nr:.1},noise_floor={nf:.0})"
                ));
            }
            other => {
                return Err(DriverError::Input(format!(
                    "unknown effect kind {other:?} (eq | hue | blur | sharpen | vignette | chromakey | crop | zoom | fade_in | fade_out | volume | volume_keyframes | brightness_keyframes | zoom_keyframes | zoompan | opacity_keyframes | eq_bands | compressor | reverb | denoise)"
                )))
            }
        }
    }
    Ok(out)
}

/// Audio chain: pre effects -> loudnorm -14 -> post (volume/fade).
fn audio_chain(fx: &EffectChains) -> String {
    let mut parts: Vec<String> = fx.audio_pre.clone();
    parts.push("loudnorm=I=-14:TP=-1:LRA=11".to_string());
    parts.push("aresample=48000".to_string());
    parts.extend(fx.audio_post.iter().cloned());
    parts.join(",")
}

fn is_image_path(path: &str) -> bool {
    Path::new(path)
        .extension()
        .map(|e| {
            matches!(
                e.to_string_lossy().to_ascii_lowercase().as_str(),
                "png" | "jpg" | "jpeg" | "webp" | "bmp" | "tif" | "tiff"
            )
        })
        .unwrap_or(false)
}

/// ffmpeg input args for a chromakey background plate: stills loop
/// for the planned duration, clips stream-loop (trimmed in graph).
fn plate_input_args(path: &str, planned_ms: u64) -> Vec<String> {
    if is_image_path(path) {
        vec![
            "-loop".into(), "1".into(),
            "-t".into(), format!("{:.3}", planned_ms as f64 / 1000.0),
            "-i".into(), path.to_string(),
        ]
    } else {
        vec!["-stream_loop".into(), "-1".into(), "-i".into(), path.to_string()]
    }
}

/// Append plate composite to filtergraph: [fg] keyed foreground over
/// plate input `plate_idx`, scaled to fg via scale2ref -> [comp].
fn composite_plate(fc: &mut String, plate_idx: usize, planned_ms: u64) {
    fc.push_str(&format!(
        "[{plate_idx}:v]trim=duration={:.3},setpts=PTS-STARTPTS,setsar=1,fps=30[plate];[plate][fg]scale2ref[bg][fg2];[bg][fg2]overlay=0:0:format=auto,format=yuv420p[comp];",
        planned_ms as f64 / 1000.0
    ));
}

fn xfade_name(kind: &str) -> Result<Option<&'static str>> {
    Ok(Some(match kind {
        "cut" | "none" | "" => return Ok(None),
        "cross_dissolve" | "crossdissolve" | "dissolve" | "fade" | "crossfade" => "fade",
        "fade_black" | "fade_to_black" | "fadeblack" => "fadeblack",
        "wipe" | "wipe_left" | "wipeleft" => "wipeleft",
        "wipe_right" | "wiperight" => "wiperight",
        "wipe_up" | "wipeup" => "wipeup",
        "wipe_down" | "wipedown" => "wipedown",
        "slide" | "slide_left" | "slideleft" | "push" => "slideleft",
        "slide_right" | "slideright" => "slideright",
        "slide_up" | "slideup" => "slideup",
        "slide_down" | "slidedown" => "slidedown",
        "circle_open" | "circleopen" => "circleopen",
        "circle_close" | "circleclose" => "circleclose",
        "radial" => "radial",
        other => {
            return Err(DriverError::Input(format!(
                "unknown transition kind {other:?} (cut | cross_dissolve | fade_black | wipe | slide | push | circle_open | circle_close | radial)"
            )))
        }
    }))
}

pub fn parse_srt(text: &str) -> Result<Vec<CaptionCue>> {
    fn ts(v: &str) -> Option<u64> {
        let v = v.trim().replace(',', ".");
        let (hms, ms) = v.rsplit_once('.')?;
        let p: Vec<&str> = hms.split(':').collect();
        if p.len() != 3 { return None; }
        Some(p[0].parse::<u64>().ok()? * 3_600_000
            + p[1].parse::<u64>().ok()? * 60_000
            + p[2].parse::<u64>().ok()? * 1000
            + ms.parse::<u64>().ok()?)
    }
    let mut cues = Vec::new();
    for block in text.replace("\r\n", "\n").split("\n\n") {
        let lines: Vec<&str> = block.lines().filter(|l| !l.trim().is_empty()).collect();
        let Some(ti) = lines.iter().position(|l| l.contains("-->")) else { continue };
        let (a, b) = lines[ti].split_once("-->").unwrap();
        let (Some(start_ms), Some(end_ms)) = (ts(a), ts(b)) else {
            return Err(DriverError::Input(format!("bad SRT timing: {}", lines[ti])));
        };
        let txt = lines[ti + 1..].join(" ");
        if end_ms <= start_ms || txt.trim().is_empty() {
            return Err(DriverError::Input(format!("bad SRT cue: {}", lines[ti])));
        }
        cues.push(CaptionCue { start_ms, end_ms, text: txt });
    }
    if cues.is_empty() {
        return Err(DriverError::Input("SRT contained no cues".into()));
    }
    Ok(cues)
}

pub fn load_srt(path: &str) -> Result<Vec<CaptionCue>> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| DriverError::Input(format!("cannot read SRT {path}: {e}")))?;
    parse_srt(&text)
}

pub(crate) fn has_audio(path: &Path) -> bool {
    run("ffprobe", &["-v".into(), "error".into(), "-select_streams".into(), "a:0".into(),
        "-show_entries".into(), "stream=codec_type".into(), "-of".into(), "csv=p=0".into(),
        path.to_string_lossy().to_string()])
        .map(|t| t.contains("audio")).unwrap_or(false)
}

fn karaoke_filters(words: &[KaraokeWord], dir: &Path, tag: &str) -> Result<String> {
    // Group into lines of <=4 words (gap >800ms breaks a line); draw
    // the line in white and the active word large in yellow above it.
    let mut lines: Vec<Vec<&KaraokeWord>> = Vec::new();
    for w in words {
        let brk = lines.last().map(|l: &Vec<&KaraokeWord>| {
            l.len() >= 4 || w.start_ms.saturating_sub(l.last().unwrap().end_ms) > 800
        }).unwrap_or(true);
        if brk { lines.push(vec![w]); } else { lines.last_mut().unwrap().push(w); }
    }
    let mut parts = Vec::new();
    for (li, line) in lines.iter().enumerate() {
        let tf = dir.join(format!(".{tag}-kara{li}.txt"));
        std::fs::write(&tf, line.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" "))
            .map_err(|e| DriverError::Input(format!("karaoke textfile: {e}")))?;
        parts.push(format!(
            "drawtext=textfile='{}':expansion=none:fontcolor=white:fontsize=44:box=1:boxcolor=black@0.55:boxborderw=12:x=(w-text_w)/2:y=h-230:enable='between(t,{:.3},{:.3})'",
            esc_filter_path(&tf),
            line.first().unwrap().start_ms as f64 / 1000.0,
            line.last().unwrap().end_ms as f64 / 1000.0));
        for (wi, w) in line.iter().enumerate() {
            let wf = dir.join(format!(".{tag}-kara{li}-{wi}.txt"));
            std::fs::write(&wf, &w.text)
                .map_err(|e| DriverError::Input(format!("karaoke textfile: {e}")))?;
            parts.push(format!(
                "drawtext=textfile='{}':expansion=none:fontcolor=yellow:fontsize=72:box=1:boxcolor=black@0.65:boxborderw=14:x=(w-text_w)/2:y=h-380:enable='between(t,{:.3},{:.3})'",
                esc_filter_path(&wf),
                w.start_ms as f64 / 1000.0, w.end_ms as f64 / 1000.0));
        }
    }
    Ok(parts.join(","))
}

fn overlay_filter(text: &str, dir: &Path, tag: &str) -> Result<String> {
    let tf = dir.join(format!(".{tag}-overlay.txt"));
    std::fs::write(&tf, text)
        .map_err(|e| DriverError::Input(format!("overlay textfile: {e}")))?;
    Ok(format!(
        "drawtext=textfile='{}':expansion=none:fontcolor=white:fontsize=52:box=1:boxcolor=black@0.55:boxborderw=14:x=(w-text_w)/2:y=60",
        esc_filter_path(&tf)))
}

/// Split one clip range by face-track boxes (source-time) into
/// (start,end,Option<crop-centre-x>) sub-ranges.
fn face_segments(start: u64, end: u64, track: &[FaceBox]) -> Vec<(u64, u64, Option<f64>)> {
    if track.is_empty() { return vec![(start, end, None)]; }
    let mut pts = vec![start, end];
    for b in track {
        if b.start_ms > start && b.start_ms < end { pts.push(b.start_ms); }
        if b.end_ms > start && b.end_ms < end { pts.push(b.end_ms); }
    }
    pts.sort_unstable(); pts.dedup();
    pts.windows(2).map(|w| {
        let mid = (w[0] + w[1]) / 2;
        let cx = track.iter()
            .find(|b| mid >= b.start_ms && mid < b.end_ms)
            .map(|b| (b.x + b.w / 2.0).clamp(0.0, 1.0));
        (w[0], w[1], cx)
    }).collect()
}

/// Render caller clips (possibly several files) concatenated, with
/// burned cues / karaoke / overlay, optional vertical or fixed-size
/// crop (face-track centres the vertical crop when supplied),
/// loudnorm -14 LUFS. Measured output; verified vs planned duration
/// and requested dimensions.
pub fn render_clips(
    clips: &[RealClip],
    cues: &[CaptionCue],
    opts: &RenderOpts,
    out: &Path,
    shape: &str,
) -> Result<RealOutput> {
    if clips.is_empty() {
        return Err(DriverError::Input(format!("{shape}: no clips to render")));
    }
    for c in clips {
        if c.end_ms <= c.start_ms {
            return Err(DriverError::Input(format!("{shape}: bad clip range {}..{}", c.start_ms, c.end_ms)));
        }
        if !Path::new(&c.source).is_file() {
            return Err(DriverError::Input(format!("{shape}: clip source not found: {}", c.source)));
        }
    }
    for b in &opts.face_track {
        if b.end_ms <= b.start_ms || !(0.0..=1.0).contains(&b.x) || !(0.0..=1.0).contains(&b.w) {
            return Err(DriverError::Input(format!("{shape}: bad face box (caller-supplied, normalised 0..=1)")));
        }
    }
    // Round 3 transitions: validate kinds up front; xfade chain
    // does not combine with face-track segment splitting.
    let mut trans: Vec<Option<(&'static str, u64)>> = Vec::new();
    if !opts.transitions.is_empty() {
        if opts.transitions.len() != clips.len().saturating_sub(1) {
            return Err(DriverError::Input(format!(
                "{shape}: transitions must have one entry per clip boundary ({} for {} clips)",
                clips.len().saturating_sub(1), clips.len())));
        }
        for t in &opts.transitions {
            match xfade_name(&t.kind)? {
                None => trans.push(None),
                Some(name) => {
                    if t.duration_ms == 0 {
                        return Err(DriverError::Input(format!(
                            "{shape}: transition {} needs duration_ms > 0", t.kind)));
                    }
                    trans.push(Some((name, t.duration_ms)));
                }
            }
        }
        if trans.iter().any(|t| t.is_some()) && !opts.face_track.is_empty() {
            return Err(DriverError::Input(format!(
                "{shape}: transitions + face_track combination is not rendered; supply one or the other")));
        }
    }
    let parent = out.parent().unwrap_or(Path::new(".")).to_path_buf();
    std::fs::create_dir_all(&parent)
        .map_err(|e| DriverError::Input(format!("output dir: {e}")))?;
    // Segments: (input idx, start, end, face centre)
    let mut segs: Vec<(usize, u64, u64, Option<f64>)> = Vec::new();
    for (i, c) in clips.iter().enumerate() {
        for (s, e, cx) in face_segments(c.start_ms, c.end_ms, &opts.face_track) {
            segs.push((i, s, e, cx));
        }
    }
    let (tw, th) = if opts.vertical { (1080, 1920) }
        else { (opts.width.unwrap_or(0), opts.height.unwrap_or(0)) };
    let mut fc = String::new();
    for (n, (i, s, e, cx)) in segs.iter().enumerate() {
        let crop = if opts.vertical {
            match cx {
                Some(cx) => format!(",crop=w='min(iw,ih*9/16)':h='min(ih,iw*16/9)':x='max(0,min(in_w-out_w,in_w*{cx:.4}-out_w/2))':y='(in_h-out_h)/2',scale=1080:1920:flags=lanczos"),
                None => ",crop='min(iw,ih*9/16)':'min(ih,iw*16/9)',scale=1080:1920:flags=lanczos".to_string(),
            }
        } else if tw > 0 && th > 0 {
            format!(",scale={tw}:{th}:force_original_aspect_ratio=increase,crop={tw}:{th}")
        } else {
            ",scale='trunc(iw/2)*2':'trunc(ih/2)*2'".to_string()
        };
        fc.push_str(&format!(
            "[{i}:v]trim=start={:.3}:end={:.3},setpts=PTS-STARTPTS{crop},setsar=1,fps=30,format=yuv420p,settb=AVTB[v{n}];",
            *s as f64 / 1000.0, *e as f64 / 1000.0));
        if has_audio(Path::new(&clips[*i].source)) {
            fc.push_str(&format!(
                "[{i}:a]atrim=start={:.3}:end={:.3},asetpts=PTS-STARTPTS,aresample=48000,aformat=sample_fmts=fltp:channel_layouts=stereo[a{n}];",
                *s as f64 / 1000.0, *e as f64 / 1000.0));
        } else {
            fc.push_str(&format!(
                "anullsrc=channel_layout=stereo:sample_rate=48000,atrim=0:{:.3},asetpts=PTS-STARTPTS,aformat=sample_fmts=fltp:channel_layouts=stereo[a{n}];",
                (*e - *s) as f64 / 1000.0));
        }
    }
    // Join segments: plain concat when no transitions (face-track
    // splits included); otherwise a sequential chain where cut
    // boundaries concat and transition boundaries xfade/acrossfade,
    // shortening the timeline by each overlap (matching plan math).
    let planned: u64;
    if trans.iter().all(|t| t.is_none()) {
        for n in 0..segs.len() { fc.push_str(&format!("[v{n}][a{n}]")); }
        fc.push_str(&format!("concat=n={}:v=1:a=1[cv][ca];", segs.len()));
        planned = clips.iter().map(|c| c.end_ms - c.start_ms).sum();
    } else {
        let mut cur_v = "v0".to_string();
        let mut cur_a = "a0".to_string();
        let mut cur_dur = clips[0].end_ms - clips[0].start_ms;
        for i in 1..clips.len() {
            let d = clips[i].end_ms - clips[i].start_ms;
            match trans[i - 1] {
                None => {
                    fc.push_str(&format!(
                        "[{cur_v}][{cur_a}][v{i}][a{i}]concat=n=2:v=1:a=1[xv{i}][xa{i}];"));
                    cur_dur += d;
                }
                Some((name, td)) => {
                    if td >= cur_dur || td >= d {
                        return Err(DriverError::Input(format!(
                            "{shape}: transition duration {td}ms must be shorter than both neighbouring clips")));
                    }
                    fc.push_str(&format!(
                        "[{cur_v}][v{i}]xfade=transition={name}:duration={:.3}:offset={:.3}[xv{i}];[{cur_a}][a{i}]acrossfade=d={:.3}[xa{i}];",
                        td as f64 / 1000.0, (cur_dur - td) as f64 / 1000.0,
                        td as f64 / 1000.0));
                    cur_dur += d - td;
                }
            }
            cur_v = format!("xv{i}");
            cur_a = format!("xa{i}");
        }
        fc.push_str(&format!("[{cur_v}]null[cv];[{cur_a}]anull[ca];"));
        planned = cur_dur;
    }
    let dims = if tw > 0 && th > 0 {
        Some((tw, th))
    } else {
        probe_dims(Path::new(&clips[0].source)).ok()
    };
    let fx = effect_chains_dims(&opts.effects, planned, dims)?;
    let mut vchain = "null".to_string();
    for f in &fx.video_pre { vchain.push(','); vchain.push_str(f); }
    let mut rest = "null".to_string();
    let caps = caption_filters(cues, &parent, shape)?;
    if !caps.is_empty() { rest.push(','); rest.push_str(&caps); }
    if !opts.karaoke_words.is_empty() {
        rest.push(','); rest.push_str(&karaoke_filters(&opts.karaoke_words, &parent, shape)?);
    }
    if let Some(text) = &opts.overlay_text {
        if !text.trim().is_empty() {
            rest.push(','); rest.push_str(&overlay_filter(text, &parent, shape)?);
        }
    }
    for f in &fx.video_post { rest.push(','); rest.push_str(f); }
    let achain = audio_chain(&fx);
    if fx.background_path.is_some() {
        fc.push_str(&format!("[cv]{vchain}[fg];"));
        composite_plate(&mut fc, clips.len(), planned);
        fc.push_str(&format!("[comp]{rest}[vout];[ca]{achain}[aout]"));
    } else {
        fc.push_str(&format!("[cv]{vchain},{rest}[vout];[ca]{achain}[aout]"));
    }
    let mut args: Vec<String> = vec!["-y".into(), "-hide_banner".into(),
        "-loglevel".into(), "error".into()];
    for c in clips { args.push("-i".into()); args.push(c.source.clone()); }
    if let Some(bg) = &fx.background_path {
        args.extend(plate_input_args(bg, planned));
    }
    args.extend(["-filter_complex".into(), fc, "-map".into(), "[vout]".into(),
        "-map".into(), "[aout]".into(), "-c:v".into(), crate::hwaccel::choose_encoder().encoder,
        "-pix_fmt".into(), "yuv420p".into(), "-c:a".into(), "aac".into(),
        "-b:a".into(), "160k".into(), "-movflags".into(), "+faststart".into(),
        out.to_string_lossy().to_string()]);
    run("ffmpeg", &args)?;
    let (duration_ms, width, height) = probe(out)?;
    let verified = duration_ms.abs_diff(planned) <= 350
        && (tw == 0 || fx.changes_dims || (width == tw && height == th));
    Ok(RealOutput {
        path: out.to_string_lossy().to_string(), duration_ms, width, height,
        loudness_lufs: measure_lufs(out), verified,
        effects_applied: { let mut a = fx.applied; a.push(format!("encoder:{}", crate::hwaccel::choose_encoder().label)); a },
    })
}

pub fn probe_dims(path: &Path) -> Result<(u32, u32)> {
    let txt = run("ffprobe", &["-v".into(), "error".into(), "-select_streams".into(),
        "v:0".into(), "-show_entries".into(), "stream=width,height".into(),
        "-of".into(), "csv=p=0".into(), path.to_string_lossy().to_string()])?;
    for line in txt.lines() {
        let p: Vec<&str> = line.trim().split(',').collect();
        if p.len() >= 2 {
            if let (Ok(w), Ok(h)) = (p[0].trim().parse(), p[1].trim().parse()) {
                return Ok((w, h));
            }
        }
    }
    Err(DriverError::NotMeasured(format!("ffprobe could not measure {}", path.display())))
}

/// Real thumbnail PNG: frame at `at_ms`, scaled/cropped to w x h,
/// title burned with drawtext. duration_ms is 0 (still image).
pub fn render_thumbnail(
    source: &Path, at_ms: u64, title: &str, width: u32, height: u32, out: &Path,
) -> Result<RealOutput> {
    let parent = out.parent().unwrap_or(Path::new(".")).to_path_buf();
    std::fs::create_dir_all(&parent)
        .map_err(|e| DriverError::Input(format!("output dir: {e}")))?;
    let mut vf = format!(
        "scale={width}:{height}:force_original_aspect_ratio=increase,crop={width}:{height}");
    if !title.trim().is_empty() {
        vf.push(',');
        vf.push_str(&overlay_filter(title, &parent, "thumb")?);
    }
    run("ffmpeg", &["-y".into(), "-hide_banner".into(), "-loglevel".into(), "error".into(),
        "-ss".into(), format!("{:.3}", at_ms as f64 / 1000.0),
        "-i".into(), source.to_string_lossy().to_string(),
        "-frames:v".into(), "1".into(), "-vf".into(), vf,
        out.to_string_lossy().to_string()])?;
    let (w, h) = probe_dims(out)?;
    Ok(RealOutput {
        path: out.to_string_lossy().to_string(), duration_ms: 0, width: w, height: h,
        loudness_lufs: None, verified: w == width && h == height,
        effects_applied: Vec::new(),
    })
}

/// Round 3: render a caller frame sequence (animation shapes:
/// pencil2d/krita/opentoonz/.../motion/lottie/manim/animejs) to
/// MP4. Frames are caller-supplied stills (drawn by the caller or
/// captured via Lane A); this does not draw/rasterise anything.
/// Optional caller audio is trimmed to the sequence and loudnormed
/// to -14 LUFS; without audio the track is silent and loudness is
/// reported as None (never invented).
pub fn render_frames(
    frames: &[RealFrame],
    audio_path: Option<&Path>,
    opts: &RenderOpts,
    out: &Path,
    shape: &str,
) -> Result<RealOutput> {
    if frames.is_empty() {
        return Err(DriverError::Input(format!("{shape}: no real_frames to render")));
    }
    for f in frames {
        if f.duration_ms == 0 {
            return Err(DriverError::Input(format!("{shape}: frame {} has duration_ms 0", f.path)));
        }
        if !Path::new(&f.path).is_file() {
            return Err(DriverError::Input(format!("{shape}: frame not found: {}", f.path)));
        }
    }
    if let Some(a) = audio_path {
        if !a.is_file() {
            return Err(DriverError::Input(format!("{shape}: audio_path not found: {}", a.display())));
        }
    }
    let parent = out.parent().unwrap_or(Path::new(".")).to_path_buf();
    std::fs::create_dir_all(&parent)
        .map_err(|e| DriverError::Input(format!("output dir: {e}")))?;
    let (tw, th) = if opts.vertical {
        (1080, 1920)
    } else if let (Some(w), Some(h)) = (opts.width, opts.height) {
        (w - w % 2, h - h % 2)
    } else {
        let (w, h) = probe_dims(Path::new(&frames[0].path))?;
        (w - w % 2, h - h % 2)
    };
    if tw == 0 || th == 0 {
        return Err(DriverError::Input(format!("{shape}: bad render size {tw}x{th}")));
    }
    let total_ms: u64 = frames.iter().map(|f| f.duration_ms).sum();
    let mut fc = String::new();
    for (n, f) in frames.iter().enumerate() {
        fc.push_str(&format!(
            "[{n}:v]scale={tw}:{th}:force_original_aspect_ratio=increase,crop={tw}:{th},setsar=1,fps=30,format=yuv420p,settb=AVTB,trim=duration={:.3},setpts=PTS-STARTPTS[v{n}];",
            f.duration_ms as f64 / 1000.0));
    }
    for n in 0..frames.len() { fc.push_str(&format!("[v{n}]")); }
    fc.push_str(&format!("concat=n={}:v=1:a=0[cv];", frames.len()));
    let fx = effect_chains_dims(&opts.effects, total_ms, Some((tw, th)))?;
    let mut vchain = "null".to_string();
    for f in &fx.video_pre { vchain.push(','); vchain.push_str(f); }
    let mut rest = "null".to_string();
    if let Some(text) = &opts.overlay_text {
        if !text.trim().is_empty() {
            rest.push(',');
            rest.push_str(&overlay_filter(text, &parent, shape)?);
        }
    }
    for f in &fx.video_post { rest.push(','); rest.push_str(f); }
    let audio_idx = frames.len();
    let plate_idx = frames.len() + usize::from(audio_path.is_some());
    if fx.background_path.is_some() {
        fc.push_str(&format!("[cv]{vchain}[fg];"));
        composite_plate(&mut fc, plate_idx, total_ms);
        fc.push_str(&format!("[comp]{rest}[vout];"));
    } else {
        fc.push_str(&format!("[cv]{vchain},{rest}[vout];"));
    }
    let achain = if audio_path.is_some() {
        let achain_body = audio_chain(&fx);
        format!("[{audio_idx}:a]atrim=0:{:.3},asetpts=PTS-STARTPTS,aresample=48000,apad=whole_dur={:.3},{achain_body}[aout]",
            total_ms as f64 / 1000.0, total_ms as f64 / 1000.0)
    } else {
        // Silent track: loudnorm of pure silence yields NaN in the
        // AAC encoder, so no loudnorm/pre effects here; volume and
        // fades (audio_post) still apply, loudness stays unmeasured.
        let post = if fx.audio_post.is_empty() {
            "anull".to_string()
        } else {
            fx.audio_post.join(",")
        };
        format!("anullsrc=channel_layout=stereo:sample_rate=48000,atrim=0:{:.3},asetpts=PTS-STARTPTS,{post}[aout]",
            total_ms as f64 / 1000.0)
    };
    fc.push_str(&achain);
    let mut args: Vec<String> = vec!["-y".into(), "-hide_banner".into(),
        "-loglevel".into(), "error".into()];
    for f in frames {
        args.extend(["-loop".into(), "1".into(), "-t".into(),
            format!("{:.3}", f.duration_ms as f64 / 1000.0),
            "-i".into(), f.path.clone()]);
    }
    if let Some(a) = audio_path {
        args.extend(["-i".into(), a.to_string_lossy().to_string()]);
    }
    if let Some(bg) = &fx.background_path {
        args.extend(plate_input_args(bg, total_ms));
    }
    args.extend(["-filter_complex".into(), fc, "-map".into(), "[vout]".into(),
        "-map".into(), "[aout]".into(), "-c:v".into(), crate::hwaccel::choose_encoder().encoder,
        "-pix_fmt".into(), "yuv420p".into(), "-c:a".into(), "aac".into(),
        "-b:a".into(), "160k".into(), "-movflags".into(), "+faststart".into(),
        out.to_string_lossy().to_string()]);
    run("ffmpeg", &args)?;
    let (duration_ms, width, height) = probe(out)?;
    let verified = duration_ms.abs_diff(total_ms) <= 350
        && (fx.changes_dims || (width == tw && height == th));
    Ok(RealOutput {
        path: out.to_string_lossy().to_string(), duration_ms, width, height,
        loudness_lufs: if audio_path.is_some() { measure_lufs(out) } else { None },
        verified,
        effects_applied: { let mut a = fx.applied; a.push(format!("encoder:{}", crate::hwaccel::choose_encoder().label)); a },
    })
}

/// Round 3 generic execute_real for plan shapes: caller frames
/// (animation) win, then caller clips (editor timelines, with
/// transitions), then a single source_path rendered whole.
/// No caller media = honest `input` refusal; nothing is invented
/// and transcribe stays Unsupported without weights/transcript.
#[allow(clippy::too_many_arguments)]
pub fn execute_generic(
    shape: &str,
    execute_real: bool,
    source_path: &Option<String>,
    output_path: &Option<String>,
    work_dir: &Option<String>,
    real_frames: &[RealFrame],
    real_clips: &[RealClip],
    real_transitions: &[RealTransition],
    audio_path: &Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    vertical: bool,
    effects: &[RealEffect],
) -> Result<Option<RealOutput>> {
    if !execute_real {
        return Ok(None);
    }
    let out = output_file(output_path, work_dir, &format!("{shape}.mp4"))?;
    // Validate effects before any render so a bad effect refuses
    // even when caller media is also missing. Planned duration is
    // re-checked inside the renderer (fade_out timing).
    if !effects.is_empty() {
        let planned_hint = if !real_frames.is_empty() {
            real_frames.iter().map(|f| f.duration_ms).sum()
        } else if !real_clips.is_empty() {
            real_clips.iter().map(|c| c.end_ms.saturating_sub(c.start_ms)).sum()
        } else {
            u64::MAX / 2
        };
        effect_chains_dims(effects, planned_hint, Some((640, 360)))?;
    }
    let opts = RenderOpts {
        vertical, width, height,
        transitions: real_transitions.to_vec(),
        effects: effects.to_vec(),
        ..Default::default()
    };
    let rendered = if !real_frames.is_empty() {
        render_frames(real_frames, audio_path.as_deref().map(Path::new), &opts, &out, shape)?
    } else if !real_clips.is_empty() {
        render_clips(real_clips, &[], &opts, &out, shape)?
    } else if let Some(src) = source_path.as_deref().filter(|s| !s.is_empty()) {
        let src = require_source(&Some(src.to_string()), shape)?;
        let (dur, _, _) = probe(&src)?;
        let clips = vec![RealClip {
            source: src.to_string_lossy().to_string(), start_ms: 0, end_ms: dur,
        }];
        render_clips(&clips, &[], &opts, &out, shape)?
    } else {
        return Err(DriverError::Input(format!(
            "{shape}: execute_real needs caller media (real_frames, real_clips, or source_path); transcribe is Unsupported without weights, supply media+transcript")));
    };
    Ok(Some(rendered))
}

/// Round 4 shared opt-in fields, flattened into a shape request
/// (`#[serde(flatten)] pub real: RealRenderFields`) so the JSON is
/// identical to the flat round-3 fields. Default = plan only.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RealRenderFields {
    #[serde(default)]
    pub execute_real: bool,
    #[serde(default)]
    pub source_path: Option<String>,
    #[serde(default)]
    pub output_path: Option<String>,
    #[serde(default)]
    pub work_dir: Option<String>,
    #[serde(default)]
    pub real_frames: Vec<RealFrame>,
    #[serde(default)]
    pub real_clips: Vec<RealClip>,
    #[serde(default)]
    pub real_transitions: Vec<RealTransition>,
    #[serde(default)]
    pub audio_path: Option<String>,
    #[serde(default)]
    pub real_width: Option<u32>,
    #[serde(default)]
    pub real_height: Option<u32>,
    #[serde(default)]
    pub real_vertical: bool,
    /// Validated render effects (see RealEffect); empty = none.
    /// Refused in stream-copy (lossless) renders: effects re-encode.
    #[serde(default)]
    pub real_effects: Vec<RealEffect>,
    /// Titles-batch round: optional decorate stage (titles /
    /// watermark / subtitles / stabilize / speed-ramp) applied
    /// after the generic render; its source/output are overridden
    /// by the render output / this output_path. Generic-path
    /// shapes only; flat-field shapes use `decorate` directly.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub real_decorate: Option<Box<crate::decorate::DecorateSpec>>,
}

impl RealRenderFields {
    /// Render caller media for real, or `Ok(None)` in plan mode.
    pub fn execute(&self, shape: &str) -> Result<Option<RealOutput>> {
        if self.execute_real {
            if let Some(deco) = &self.real_decorate {
                // Render generic first to a scratch file, then the
                // decorate stage writes the caller's output.
                let final_out = output_file(&self.output_path, &self.work_dir, &format!("{shape}.mp4"))?;
                let scratch_dir = output_dir(&None, &None, &self.work_dir, shape)?;
                let scratch = scratch_dir.join(format!(".{shape}-pre-decorate.mp4"));
                let mut inner = self.clone();
                inner.real_decorate = None;
                inner.output_path = Some(scratch.to_string_lossy().into_owned());
                let rendered = inner.execute(shape)?.ok_or_else(|| {
                    DriverError::Input(format!("{shape}: execute_real render produced nothing"))
                })?;
                let mut spec = (**deco).clone();
                spec.source_path = rendered.path.clone();
                spec.output_path = final_out.to_string_lossy().into_owned();
                if spec.work_dir.is_none() {
                    spec.work_dir = self.work_dir.clone();
                }
                let d = crate::decorate::run_decorate(&spec)?;
                let mut applied = rendered.effects_applied.clone();
                applied.extend(d.applied.iter().cloned());
                return Ok(Some(RealOutput {
                    path: d.path,
                    duration_ms: d.duration_ms,
                    width: d.width,
                    height: d.height,
                    loudness_lufs: d.loudness_lufs,
                    verified: d.verified,
                    effects_applied: applied,
                }));
            }
        }
        execute_generic(
            shape,
            self.execute_real,
            &self.source_path,
            &self.output_path,
            &self.work_dir,
            &self.real_frames,
            &self.real_clips,
            &self.real_transitions,
            &self.audio_path,
            self.real_width,
            self.real_height,
            self.real_vertical,
            &self.real_effects,
        )
    }

    /// Round 4 lossless-cut: stream-copy (`-c copy`) keep ranges
    /// only — never re-encodes, never loudnorms, so the lossless
    /// promise holds. Cuts snap to keyframes (ffmpeg input seek);
    /// measured duration is reported, not the requested range.
    /// Frames/transitions/resize would re-encode: refused `input`.
    pub fn execute_stream_copy(
        &self,
        shape: &str,
        fallback_source: &str,
        keep_ranges: &[(u64, u64)],
    ) -> Result<Option<RealOutput>> {
        if !self.execute_real {
            return Ok(None);
        }
        if !self.real_frames.is_empty()
            || !self.real_transitions.is_empty()
            || self.audio_path.is_some()
            || self.real_width.is_some()
            || self.real_height.is_some()
            || self.real_vertical
            || !self.real_effects.is_empty()
            || self.real_decorate.is_some()
        {
            return Err(DriverError::Input(format!(
                "{shape}: stream-copy render takes only source + keep ranges; frames/transitions/audio/resize/effects would re-encode"
            )));
        }
        let ranges: Vec<(String, u64, u64)> = if !self.real_clips.is_empty() {
            self.real_clips
                .iter()
                .map(|c| (c.source.clone(), c.start_ms, c.end_ms))
                .collect()
        } else {
            let src = self
                .source_path
                .clone()
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| fallback_source.to_string());
            keep_ranges
                .iter()
                .map(|(a, b)| (src.clone(), *a, *b))
                .collect()
        };
        if ranges.is_empty() {
            return Err(DriverError::Input(format!(
                "{shape}: execute_real needs keep segments or real_clips ranges"
            )));
        }
        let out = output_file(&self.output_path, &self.work_dir, &format!("{shape}.mp4"))?;
        let scratch = output_dir(&None, &None, &self.work_dir, shape)?;
        let mut parts: Vec<PathBuf> = Vec::new();
        for (i, (src, start_ms, end_ms)) in ranges.iter().enumerate() {
            if end_ms <= start_ms {
                return Err(DriverError::Input(format!(
                    "{shape}: keep range {start_ms}..{end_ms} is empty"
                )));
            }
            let src = require_source(&Some(src.clone()), shape)?;
            let part = scratch.join(format!("{shape}-part{i}.mp4"));
            run(
                "ffmpeg",
                &[
                    "-y".into(),
                    "-hide_banner".into(),
                    "-loglevel".into(),
                    "error".into(),
                    "-ss".into(),
                    format!("{:.3}", *start_ms as f64 / 1000.0),
                    "-i".into(),
                    src.to_string_lossy().to_string(),
                    "-t".into(),
                    format!("{:.3}", (end_ms - start_ms) as f64 / 1000.0),
                    "-c".into(),
                    "copy".into(),
                    "-avoid_negative_ts".into(),
                    "make_zero".into(),
                    part.to_string_lossy().to_string(),
                ],
            )?;
            parts.push(part);
        }
        if parts.len() == 1 {
            std::fs::copy(&parts[0], &out).map_err(|e| {
                DriverError::Input(format!("{shape}: cannot write output: {e}"))
            })?;
        } else {
            let list = scratch.join(format!("{shape}-concat.txt"));
            let body: String = parts
                .iter()
                .map(|p| {
                    format!(
                        "file '{}'\n",
                        p.canonicalize()
                            .unwrap_or_else(|_| p.clone())
                            .to_string_lossy()
                            .replace('\'', "'\\''")
                    )
                })
                .collect();
            std::fs::write(&list, body).map_err(|e| {
                DriverError::Input(format!("{shape}: cannot write concat list: {e}"))
            })?;
            run(
                "ffmpeg",
                &[
                    "-y".into(),
                    "-hide_banner".into(),
                    "-loglevel".into(),
                    "error".into(),
                    "-f".into(),
                    "concat".into(),
                    "-safe".into(),
                    "0".into(),
                    "-i".into(),
                    list.to_string_lossy().to_string(),
                    "-c".into(),
                    "copy".into(),
                    out.to_string_lossy().to_string(),
                ],
            )?;
        }
        let (duration_ms, width, height) = probe(&out)?;
        Ok(Some(RealOutput {
            path: out.to_string_lossy().to_string(),
            duration_ms,
            width,
            height,
            loudness_lufs: measure_lufs(&out),
            verified: duration_ms > 0 && width > 0 && height > 0,
            effects_applied: Vec::new(),
        }))
    }
}

/// Round 4: shapes that stay plan-only because weights, consent,
/// licence, generation or an external app truly block rendering.
/// `execute_real: true` is refused `unsupported` with the named
/// blocker; plan mode is unchanged. Nothing is faked.
pub fn refuse_blocked(shape: &str, execute_real: bool, blocker: &str) -> Result<()> {
    if execute_real {
        return Err(DriverError::Unsupported(format!(
            "{shape}: execute_real refused — {blocker}"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn require_source_refuses_without_path() {
        assert_eq!(require_source(&None, "shorts").unwrap_err().mcp_kind(), "input");
    }
    #[test]
    fn render_ranges_rejects_empty() {
        let e = render_ranges(Path::new("x.mp4"), &[], &[], true, Path::new("o.mp4"), "t")
            .unwrap_err();
        assert_eq!(e.mcp_kind(), "input");
    }

    #[test]
    fn parse_srt_roundtrip_and_refuses_garbage() {
        let cues = parse_srt("1\n00:00:00,500 --> 00:00:02,000\nHello world\n\n2\n00:00:02,500 --> 00:00:04,000\nSecond\n").unwrap();
        assert_eq!(cues.len(), 2);
        assert_eq!((cues[0].start_ms, cues[0].end_ms), (500, 2000));
        assert!(parse_srt("no cues here").is_err());
    }
    #[test]
    fn xfade_names_and_refusals() {
        assert_eq!(xfade_name("cut").unwrap(), None);
        assert_eq!(xfade_name("cross_dissolve").unwrap(), Some("fade"));
        assert_eq!(xfade_name("wipe").unwrap(), Some("wipeleft"));
        assert_eq!(xfade_name("slide").unwrap(), Some("slideleft"));
        assert_eq!(xfade_name("spin").unwrap_err().mcp_kind(), "input");
    }
    #[test]
    fn execute_generic_refuses_without_caller_media() {
        let e = execute_generic("pencil2d", true, &None, &None, &None,
            &[], &[], &[], &None, None, None, false, &[]).unwrap_err();
        assert_eq!(e.mcp_kind(), "input");
        assert!(execute_generic("pencil2d", false, &None, &None, &None,
            &[], &[], &[], &None, None, None, false, &[]).unwrap().is_none());
    }
    #[test]
    fn face_segments_split_on_boxes() {
        let track = vec![FaceBox { start_ms: 1000, end_ms: 2000, x: 0.6, y: 0.1, w: 0.2, h: 0.3 }];
        let segs = face_segments(0, 3000, &track);
        assert_eq!(segs.len(), 3);
        assert_eq!(segs[1].2, Some(0.7));
        assert_eq!(segs[0].2, None);
    }
}
