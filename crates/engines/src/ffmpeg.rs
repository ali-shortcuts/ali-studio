//! Typed FFmpeg job builders. Each builder validates its parameters
//! natively and returns a [`JobPlan`] whose steps are exact argv
//! arrays — reviewable before anything runs, and immune to shell /
//! option injection (paths go through [`crate::safe_path_arg`],
//! filter values through [`escape_filter_value`]).
//!
//! Every plan is labelled [`Execution::EngineDriven`]: the media
//! work happens inside ffmpeg. If ffmpeg was not detected, builders
//! still produce the plan but label it
//! [`Execution::EngineAbsentUnproven`] and execution refuses.

use crate::detect::EngineInfo;
use crate::runner::{run, CommandSpec};
use crate::{safe_path_arg, AuxFile, EResult, EngineError, Execution, JobPlan};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Context builders need: where ffmpeg/ffprobe are (if anywhere) and
/// what the detected build can do.
#[derive(Debug, Clone)]
pub struct FfmpegContext {
    pub ffmpeg: EngineInfo,
    pub ffprobe: EngineInfo,
}

impl FfmpegContext {
    pub fn detect() -> Self {
        let report = crate::detect::DetectionReport::detect();
        FfmpegContext { ffmpeg: report.ffmpeg, ffprobe: report.ffprobe }
    }
    fn program(&self) -> PathBuf {
        self.ffmpeg.path.clone().unwrap_or_else(|| PathBuf::from("ffmpeg"))
    }
    fn execution(&self) -> Execution {
        if self.ffmpeg.present {
            Execution::EngineDriven { engine: "ffmpeg".into() }
        } else {
            Execution::EngineAbsentUnproven { engine: "ffmpeg".into() }
        }
    }
    fn require_capability(&self, cap: &str, what: &str) -> EResult<()> {
        // Only enforced when we actually probed a present binary;
        // an absent engine yields an unproven-labelled plan instead.
        if self.ffmpeg.present && !self.ffmpeg.capabilities.is_empty() && !self.ffmpeg.has_capability(cap) {
            return Err(EngineError::new(
                "unsupported",
                format!(
                    "detected ffmpeg build lacks {cap}, required for {what}; install a fuller ffmpeg build"
                ),
            ));
        }
        Ok(())
    }
    fn base_args(&self) -> Vec<String> {
        // -nostdin: never consume our stdin; -hide_banner: clean logs.
        // Progress lines still go to stderr for the runner to parse.
        vec!["-nostdin".into(), "-hide_banner".into(), "-y".into()]
    }
    fn plan(&self, kind: &str, description: String, steps: Vec<CommandSpec>, outputs: Vec<PathBuf>) -> JobPlan {
        JobPlan {
            kind: kind.into(),
            execution: self.execution(),
            description,
            steps,
            aux_files: vec![],
            outputs,
            notes: vec![],
        }
    }
}

// ------------------------------------------------------------ validation

fn check_input(path: &Path) -> EResult<String> {
    let arg = safe_path_arg(path)?;
    // Existence is checked at plan time only when the path is meant
    // to be a real file; callers building plans for future files can
    // still validate shape via the other checks.
    if !path.is_file() {
        return Err(EngineError::input(format!("input file not found: {}", path.display())));
    }
    Ok(arg)
}

fn check_output(path: &Path, allowed_exts: &[&str]) -> EResult<String> {
    let arg = safe_path_arg(path)?;
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if !allowed_exts.contains(&ext.as_str()) {
        return Err(EngineError::input(format!(
            "output {} must end in one of: {}",
            path.display(),
            allowed_exts.join(", ")
        )));
    }
    Ok(arg)
}

fn check_time(name: &str, secs: f64) -> EResult<()> {
    if !secs.is_finite() || secs < 0.0 || secs > 7.0 * 24.0 * 3600.0 {
        return Err(EngineError::input(format!("{name} must be a finite time in seconds, got {secs}")));
    }
    Ok(())
}

fn check_dims(width: u32, height: u32) -> EResult<()> {
    if width == 0 || height == 0 || width > 7680 || height > 4320 {
        return Err(EngineError::input(format!("invalid dimensions {width}x{height}")));
    }
    if width % 2 != 0 || height % 2 != 0 {
        return Err(EngineError::input(format!(
            "dimensions {width}x{height} must be even for yuv420p encoding"
        )));
    }
    Ok(())
}

fn fmt_secs(secs: f64) -> String {
    format!("{secs:.3}")
}

/// Escape a value embedded in an ffmpeg filter graph (e.g. a subtitle
/// filename). Filter-graph metacharacters are backslash-escaped so a
/// path containing `:`, `'`, `,`, `;`, `[` or `]` cannot break out
/// into extra filters/options.
pub fn escape_filter_value(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 8);
    for c in value.chars() {
        if matches!(c, '\\' | '\'' | ':' | ',' | ';' | '[' | ']' | '=') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

// -------------------------------------------------------------- transcode

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VideoCodec {
    /// libx264 — requires a GPL ffmpeg build.
    H264,
    /// libx265 — requires a GPL ffmpeg build.
    H265,
    /// Native MPEG-4 Part 2 — available in LGPL builds.
    Mpeg4,
}

impl VideoCodec {
    pub fn encoder(&self) -> &'static str {
        match self {
            VideoCodec::H264 => "libx264",
            VideoCodec::H265 => "libx265",
            VideoCodec::Mpeg4 => "mpeg4",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TranscodeJob {
    pub input: PathBuf,
    pub output: PathBuf,
    pub codec: VideoCodec,
    /// Constant quality 0..=51 (x264/x265); ignored range-checked for mpeg4 bitrate mode.
    pub crf: u32,
    pub preset: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub fps: Option<u32>,
    pub audio_bitrate_kbps: u32,
}

impl Default for TranscodeJob {
    fn default() -> Self {
        TranscodeJob {
            input: PathBuf::new(),
            output: PathBuf::new(),
            codec: VideoCodec::H264,
            crf: 20,
            preset: "medium".into(),
            width: None,
            height: None,
            fps: None,
            audio_bitrate_kbps: 160,
        }
    }
}

const X264_PRESETS: &[&str] = &[
    "ultrafast", "superfast", "veryfast", "faster", "fast", "medium", "slow", "slower", "veryslow",
];

pub fn transcode(ctx: &FfmpegContext, job: &TranscodeJob) -> EResult<JobPlan> {
    let input = check_input(&job.input)?;
    let output = check_output(&job.output, &["mp4", "mkv", "mov", "webm"])?;
    if job.crf > 51 {
        return Err(EngineError::input("crf must be in 0..=51"));
    }
    if !X264_PRESETS.contains(&job.preset.as_str()) {
        return Err(EngineError::input(format!("unknown encoder preset: {}", job.preset)));
    }
    if job.audio_bitrate_kbps == 0 || job.audio_bitrate_kbps > 512 {
        return Err(EngineError::input("audio bitrate must be in 1..=512 kbps"));
    }
    if job.codec != VideoCodec::Mpeg4 {
        ctx.require_capability(&format!("encoder:{}", job.codec.encoder()), "this transcode codec")?;
    }
    let mut vf: Vec<String> = Vec::new();
    match (job.width, job.height) {
        (Some(w), Some(h)) => {
            check_dims(w, h)?;
            vf.push(format!("scale={w}:{h}"));
        }
        (Some(w), None) => {
            if w == 0 || w % 2 != 0 {
                return Err(EngineError::input("width must be a positive even number"));
            }
            vf.push(format!("scale={w}:-2"));
        }
        (None, Some(h)) => {
            if h == 0 || h % 2 != 0 {
                return Err(EngineError::input("height must be a positive even number"));
            }
            vf.push(format!("scale=-2:{h}"));
        }
        (None, None) => {}
    }
    if let Some(fps) = job.fps {
        if fps == 0 || fps > 240 {
            return Err(EngineError::input("fps must be in 1..=240"));
        }
        vf.push(format!("fps={fps}"));
    }
    let mut args = ctx.base_args();
    args.extend(["-i".into(), input]);
    if !vf.is_empty() {
        args.extend(["-vf".into(), vf.join(",")]);
    }
    args.extend([
        "-c:v".into(),
        job.codec.encoder().into(),
        "-preset".into(),
        job.preset.clone(),
        "-crf".into(),
        job.crf.to_string(),
        "-pix_fmt".into(),
        "yuv420p".into(),
        "-c:a".into(),
        "aac".into(),
        "-b:a".into(),
        format!("{}k", job.audio_bitrate_kbps),
    ]);
    if job.output.extension().map(|e| e == "mp4").unwrap_or(false) {
        args.extend(["-movflags".into(), "+faststart".into()]);
    }
    args.push(output);
    Ok(ctx.plan(
        "ffmpeg.transcode",
        format!("Transcode to {} (crf {})", job.codec.encoder(), job.crf),
        vec![CommandSpec::new(ctx.program(), args)],
        vec![job.output.clone()],
    ))
}

// ------------------------------------------------------------------- trim

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrimMode {
    /// Re-encode: frame-accurate cut.
    Accurate,
    /// Stream copy: fast, but the cut lands on keyframes.
    CopyKeyframe,
}

pub fn trim(
    ctx: &FfmpegContext,
    input: &Path,
    output: &Path,
    start_secs: f64,
    duration_secs: f64,
    mode: TrimMode,
) -> EResult<JobPlan> {
    let input_arg = check_input(input)?;
    let output_arg = check_output(output, &["mp4", "mkv", "mov", "webm", "mp3", "m4a", "wav"])?;
    check_time("start", start_secs)?;
    check_time("duration", duration_secs)?;
    if duration_secs <= 0.0 {
        return Err(EngineError::input("duration must be greater than zero"));
    }
    let mut args = ctx.base_args();
    // Input seeking (-ss before -i) + re-encode is frame-accurate in
    // modern ffmpeg and fast; copy mode keeps keyframe behaviour.
    args.extend([
        "-ss".into(),
        fmt_secs(start_secs),
        "-i".into(),
        input_arg,
        "-t".into(),
        fmt_secs(duration_secs),
    ]);
    let mut notes = vec![];
    match mode {
        TrimMode::Accurate => {
            ctx.require_capability("encoder:libx264", "accurate trim re-encode")?;
            args.extend([
                "-c:v".into(), "libx264".into(), "-preset".into(), "veryfast".into(),
                "-crf".into(), "18".into(), "-pix_fmt".into(), "yuv420p".into(),
                "-c:a".into(), "aac".into(), "-b:a".into(), "160k".into(),
            ]);
        }
        TrimMode::CopyKeyframe => {
            args.extend(["-c".into(), "copy".into()]);
            notes.push(
                "stream-copy trim: cut points snap to keyframes, so the result may start earlier / run longer than requested"
                    .to_string(),
            );
        }
    }
    args.push(output_arg);
    let mut plan = ctx.plan(
        "ffmpeg.trim",
        format!("Trim {duration_secs:.3}s from {start_secs:.3}s ({mode:?})"),
        vec![CommandSpec::new(ctx.program(), args)],
        vec![output.to_path_buf()],
    );
    plan.notes = notes;
    Ok(plan)
}

// ----------------------------------------------------------------- concat

/// Escape one path for an ffmpeg concat-demuxer list file:
/// `file '<path>'` with `'` written as `'\''`.
pub fn concat_list_entry(path: &Path) -> String {
    // Windows canonical paths carry a verbatim prefix and backslashes
    // (escape characters in ffmpeg's list parser); normalise both.
    let raw = path.to_string_lossy();
    let norm = raw
        .replace(r"\\?\UNC\", r"\\")
        .replace(r"\\?\", "")
        .replace('\\', "/");
    format!("file '{}'\n", norm.replace('\'', "'\\''"))
}

pub fn concat(ctx: &FfmpegContext, inputs: &[PathBuf], output: &Path, list_file: &Path) -> EResult<JobPlan> {
    if inputs.len() < 2 {
        return Err(EngineError::input("concat needs at least two inputs"));
    }
    for input in inputs {
        check_input(input)?;
    }
    let output_arg = check_output(output, &["mp4", "mkv", "mov", "webm"])?;
    let list_arg = safe_path_arg(list_file)?;
    let list_content: String = inputs.iter().map(|p| concat_list_entry(p)).collect();
    let mut args = ctx.base_args();
    args.extend([
        "-f".into(), "concat".into(), "-safe".into(), "0".into(),
        "-i".into(), list_arg,
        "-c".into(), "copy".into(),
        output_arg,
    ]);
    let mut plan = ctx.plan(
        "ffmpeg.concat",
        format!("Concatenate {} files (stream copy)", inputs.len()),
        vec![CommandSpec::new(ctx.program(), args)],
        vec![output.to_path_buf()],
    );
    plan.aux_files.push(AuxFile { path: list_file.to_path_buf(), content: list_content });
    plan.notes.push(
        "stream-copy concat requires identical codecs/parameters across inputs; mismatches fail in ffmpeg rather than producing a broken file silently"
            .to_string(),
    );
    Ok(plan)
}

// ----------------------------------------------------------- caption burn

pub fn burn_captions(
    ctx: &FfmpegContext,
    input: &Path,
    subtitles: &Path,
    output: &Path,
    font_size: Option<u32>,
) -> EResult<JobPlan> {
    let input_arg = check_input(input)?;
    check_input(subtitles)?;
    let sub_ext = subtitles
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if !["srt", "ass", "vtt"].contains(&sub_ext.as_str()) {
        return Err(EngineError::input("subtitles must be .srt, .ass or .vtt"));
    }
    let output_arg = check_output(output, &["mp4", "mkv", "mov"])?;
    ctx.require_capability("filter:subtitles", "caption burn-in (libass)")?;
    ctx.require_capability("encoder:libx264", "caption burn-in re-encode")?;
    let sub_path = subtitles.to_string_lossy().replace('\\', "/");
    let mut filter = format!("subtitles=filename='{}'", escape_filter_value(&sub_path));
    if let Some(size) = font_size {
        if size == 0 || size > 200 {
            return Err(EngineError::input("font size must be in 1..=200"));
        }
        // force_style value itself is filter-escaped as a whole.
        filter.push_str(&format!(":force_style='{}'", escape_filter_value(&format!("FontSize={size}"))));
    }
    let mut args = ctx.base_args();
    args.extend([
        "-i".into(), input_arg,
        "-vf".into(), filter,
        "-c:v".into(), "libx264".into(), "-preset".into(), "veryfast".into(),
        "-crf".into(), "18".into(), "-pix_fmt".into(), "yuv420p".into(),
        "-c:a".into(), "copy".into(),
        output_arg,
    ]);
    let mut plan = ctx.plan(
        "ffmpeg.burn_captions",
        "Burn captions into video frames (libass)".into(),
        vec![CommandSpec::new(ctx.program(), args)],
        vec![output.to_path_buf()],
    );
    plan.notes.push(
        "burned-in captions are part of the picture and cannot be turned off by viewers; keep the subtitle file if a switchable track is also needed"
            .to_string(),
    );
    Ok(plan)
}

// -------------------------------------------------------------- audio mix

fn check_gain(name: &str, db: f64) -> EResult<()> {
    if !db.is_finite() || !(-60.0..=24.0).contains(&db) {
        return Err(EngineError::input(format!("{name} gain must be in -60..=+24 dB")));
    }
    Ok(())
}

/// Mix two audio files (e.g. voice + music at fixed gains) with amix.
pub fn audio_mix(
    ctx: &FfmpegContext,
    first: &Path,
    second: &Path,
    output: &Path,
    first_gain_db: f64,
    second_gain_db: f64,
) -> EResult<JobPlan> {
    let a = check_input(first)?;
    let b = check_input(second)?;
    let output_arg = check_output(output, &["wav", "mp3", "m4a", "aac", "opus"])?;
    check_gain("first", first_gain_db)?;
    check_gain("second", second_gain_db)?;
    ctx.require_capability("filter:amix", "audio mix")?;
    let filter = format!(
        "[0:a]volume={first_gain_db:.2}dB[a0];[1:a]volume={second_gain_db:.2}dB[a1];\
         [a0][a1]amix=inputs=2:duration=longest:normalize=0[aout]"
    );
    let mut args = ctx.base_args();
    args.extend([
        "-i".into(), a, "-i".into(), b,
        "-filter_complex".into(), filter,
        "-map".into(), "[aout]".into(),
        output_arg,
    ]);
    Ok(ctx.plan(
        "ffmpeg.audio_mix",
        format!("Mix two audio tracks ({first_gain_db:+.1} dB / {second_gain_db:+.1} dB)"),
        vec![CommandSpec::new(ctx.program(), args)],
        vec![output.to_path_buf()],
    ))
}

/// Duck music under voice: sidechain compression keyed by the voice,
/// so the music dips automatically while someone speaks.
pub fn audio_ducking(
    ctx: &FfmpegContext,
    voice: &Path,
    music: &Path,
    output: &Path,
    music_gain_db: f64,
    threshold: f64,
    ratio: f64,
) -> EResult<JobPlan> {
    let v = check_input(voice)?;
    let m = check_input(music)?;
    let output_arg = check_output(output, &["wav", "mp3", "m4a", "aac", "opus"])?;
    check_gain("music", music_gain_db)?;
    if !(0.0..=1.0).contains(&threshold) || threshold == 0.0 {
        return Err(EngineError::input("ducking threshold must be in (0, 1]"));
    }
    if !(1.0..=20.0).contains(&ratio) {
        return Err(EngineError::input("ducking ratio must be in 1..=20"));
    }
    ctx.require_capability("filter:sidechaincompress", "audio ducking")?;
    ctx.require_capability("filter:amix", "audio ducking")?;
    let filter = format!(
        "[0:a]asplit=2[voice][sc];\
         [1:a]volume={music_gain_db:.2}dB[music];\
         [music][sc]sidechaincompress=threshold={threshold:.4}:ratio={ratio:.2}:attack=20:release=300[ducked];\
         [voice][ducked]amix=inputs=2:duration=first:normalize=0[aout]"
    );
    let mut args = ctx.base_args();
    args.extend([
        "-i".into(), v, "-i".into(), m,
        "-filter_complex".into(), filter,
        "-map".into(), "[aout]".into(),
        output_arg,
    ]);
    let mut plan = ctx.plan(
        "ffmpeg.audio_ducking",
        "Duck music under voice (sidechain compression)".into(),
        vec![CommandSpec::new(ctx.program(), args)],
        vec![output.to_path_buf()],
    );
    plan.notes.push("output length follows the voice track (duration=first)".to_string());
    Ok(plan)
}

// --------------------------------------------------------------- thumbnail

pub fn thumbnail(
    ctx: &FfmpegContext,
    input: &Path,
    output: &Path,
    at_secs: f64,
    width: Option<u32>,
) -> EResult<JobPlan> {
    let input_arg = check_input(input)?;
    let output_arg = check_output(output, &["jpg", "jpeg", "png"])?;
    check_time("thumbnail time", at_secs)?;
    let mut args = ctx.base_args();
    args.extend(["-ss".into(), fmt_secs(at_secs), "-i".into(), input_arg, "-frames:v".into(), "1".into()]);
    if let Some(w) = width {
        if w == 0 || w > 7680 {
            return Err(EngineError::input("thumbnail width must be in 1..=7680"));
        }
        args.extend(["-vf".into(), format!("scale={w}:-2")]);
    }
    args.extend(["-q:v".into(), "3".into(), output_arg]);
    Ok(ctx.plan(
        "ffmpeg.thumbnail",
        format!("Extract thumbnail frame at {at_secs:.3}s"),
        vec![CommandSpec::new(ctx.program(), args)],
        vec![output.to_path_buf()],
    ))
}

// ---------------------------------------------------------------- loudnorm

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LoudnormTarget {
    /// Integrated loudness target, LUFS (-70..=-5). -16 ≈ podcasts, -14 ≈ streaming.
    pub integrated_lufs: f64,
    /// True-peak ceiling, dBTP (-9..=0).
    pub true_peak_dbtp: f64,
    /// Loudness range target, LU (1..=50).
    pub lra: f64,
}

impl Default for LoudnormTarget {
    fn default() -> Self {
        LoudnormTarget { integrated_lufs: -16.0, true_peak_dbtp: -1.5, lra: 11.0 }
    }
}

impl LoudnormTarget {
    fn validate(&self) -> EResult<()> {
        if !(-70.0..=-5.0).contains(&self.integrated_lufs)
            || !(-9.0..=0.0).contains(&self.true_peak_dbtp)
            || !(1.0..=50.0).contains(&self.lra)
        {
            return Err(EngineError::input(
                "loudnorm target out of range (I -70..=-5 LUFS, TP -9..=0 dBTP, LRA 1..=50)",
            ));
        }
        Ok(())
    }
    fn filter(&self) -> String {
        format!(
            "loudnorm=I={:.2}:TP={:.2}:LRA={:.2}",
            self.integrated_lufs, self.true_peak_dbtp, self.lra
        )
    }
}

/// Measurement produced by loudnorm's first pass (parsed natively
/// from ffmpeg's stderr JSON).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LoudnormMeasurement {
    pub input_i: f64,
    pub input_tp: f64,
    pub input_lra: f64,
    pub input_thresh: f64,
    pub target_offset: f64,
}

/// Parse the JSON block loudnorm prints with `print_format=json`
/// (it is the last `{...}` block in stderr; values are strings).
pub fn parse_loudnorm_measurement(stderr: &str) -> EResult<LoudnormMeasurement> {
    let start = stderr
        .rfind('{')
        .ok_or_else(|| EngineError::new("engine_failed", "loudnorm measurement JSON not found in ffmpeg output"))?;
    // Walk back to the opening brace of that block: find the last
    // `"input_i"` and its enclosing brace.
    let anchor = stderr
        .rfind("\"input_i\"")
        .ok_or_else(|| EngineError::new("engine_failed", "loudnorm measurement missing input_i"))?;
    let block_start = stderr[..anchor]
        .rfind('{')
        .unwrap_or(start);
    let block_end = stderr[anchor..]
        .find('}')
        .map(|i| anchor + i + 1)
        .ok_or_else(|| EngineError::new("engine_failed", "loudnorm measurement JSON is truncated"))?;
    let value: serde_json::Value = serde_json::from_str(&stderr[block_start..block_end])
        .map_err(|e| EngineError::new("engine_failed", format!("loudnorm JSON parse: {e}")))?;
    let get = |key: &str| -> EResult<f64> {
        value
            .get(key)
            .and_then(|v| v.as_str().and_then(|s| s.parse::<f64>().ok()).or_else(|| v.as_f64()))
            .ok_or_else(|| EngineError::new("engine_failed", format!("loudnorm measurement missing {key}")))
    };
    Ok(LoudnormMeasurement {
        input_i: get("input_i")?,
        input_tp: get("input_tp")?,
        input_lra: get("input_lra")?,
        input_thresh: get("input_thresh")?,
        target_offset: get("target_offset")?,
    })
}

/// Native decision: linear normalization (a single gain, no dynamics
/// change) is only possible when raising/lowering to the target
/// keeps true peak under the ceiling. Otherwise loudnorm must run
/// in dynamic mode, which is labelled in the plan.
pub fn loudnorm_linear_possible(measured: &LoudnormMeasurement, target: &LoudnormTarget) -> bool {
    let gain_needed = target.integrated_lufs - measured.input_i;
    measured.input_tp + gain_needed <= target.true_peak_dbtp
}

/// Pass 1 plan: measure only (`-f null`). Execute it, parse stderr
/// with [`parse_loudnorm_measurement`], then build pass 2.
pub fn loudnorm_measure(ctx: &FfmpegContext, input: &Path, target: &LoudnormTarget) -> EResult<JobPlan> {
    let input_arg = check_input(input)?;
    target.validate()?;
    ctx.require_capability("filter:loudnorm", "loudness normalization")?;
    let mut args = ctx.base_args();
    args.extend([
        "-i".into(), input_arg,
        "-vn".into(),
        "-af".into(), format!("{}:print_format=json", target.filter()),
        "-f".into(), "null".into(), "-".into(),
    ]);
    let mut plan = ctx.plan(
        "ffmpeg.loudnorm_measure",
        format!("Measure loudness (target {:.1} LUFS)", target.integrated_lufs),
        vec![CommandSpec::new(ctx.program(), args)],
        vec![],
    );
    plan.notes.push("measurement pass: produces no file; parse stderr JSON".to_string());
    Ok(plan)
}

/// Pass 2 plan: apply normalization using the measurement.
pub fn loudnorm_apply(
    ctx: &FfmpegContext,
    input: &Path,
    output: &Path,
    target: &LoudnormTarget,
    measured: &LoudnormMeasurement,
) -> EResult<JobPlan> {
    let input_arg = check_input(input)?;
    let output_arg = check_output(output, &["wav", "mp3", "m4a", "aac", "opus", "mp4", "mkv"])?;
    target.validate()?;
    ctx.require_capability("filter:loudnorm", "loudness normalization")?;
    let linear = loudnorm_linear_possible(measured, target);
    let filter = format!(
        "{}:measured_I={:.2}:measured_TP={:.2}:measured_LRA={:.2}:measured_thresh={:.2}:offset={:.2}:linear={}",
        target.filter(),
        measured.input_i,
        measured.input_tp,
        measured.input_lra,
        measured.input_thresh,
        measured.target_offset,
        if linear { "true" } else { "false" }
    );
    let mut args = ctx.base_args();
    // loudnorm internally upsamples to 192 kHz; pin the output back
    // to 48 kHz so users do not get surprise huge files.
    args.extend([
        "-i".into(), input_arg, "-vn".into(), "-af".into(), filter,
        "-ar".into(), "48000".into(), output_arg,
    ]);
    let mut plan = ctx.plan(
        "ffmpeg.loudnorm_apply",
        format!(
            "Normalize loudness to {:.1} LUFS ({} mode)",
            target.integrated_lufs,
            if linear { "linear" } else { "dynamic" }
        ),
        vec![CommandSpec::new(ctx.program(), args)],
        vec![output.to_path_buf()],
    );
    if !linear {
        plan.notes.push(
            "dynamic mode: reaching the target would breach the true-peak ceiling with a plain gain, so loudnorm applies dynamic processing"
                .to_string(),
        );
    }
    Ok(plan)
}

/// Convenience: run both loudnorm passes end to end, returning the
/// measurement and whether linear mode was used. Engine-driven;
/// the pass-to-pass decision is native.
pub fn loudnorm_two_pass(
    ctx: &FfmpegContext,
    input: &Path,
    output: &Path,
    target: &LoudnormTarget,
) -> EResult<(LoudnormMeasurement, bool)> {
    let measure_plan = loudnorm_measure(ctx, input, target)?;
    let outcomes = measure_plan.execute(None)?;
    let measured = parse_loudnorm_measurement(&outcomes[0].stderr)?;
    let linear = loudnorm_linear_possible(&measured, target);
    let apply_plan = loudnorm_apply(ctx, input, output, target, &measured)?;
    apply_plan.execute(None)?;
    Ok((measured, linear))
}

// ------------------------------------------------------------------ probe

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProbeStream {
    pub codec_type: String,
    pub codec_name: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub sample_rate: Option<u32>,
    pub channels: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProbeResult {
    pub format_name: String,
    pub duration_secs: Option<f64>,
    pub size_bytes: Option<u64>,
    pub streams: Vec<ProbeStream>,
}

impl ProbeResult {
    pub fn video(&self) -> Option<&ProbeStream> {
        self.streams.iter().find(|s| s.codec_type == "video")
    }
    pub fn audio(&self) -> Option<&ProbeStream> {
        self.streams.iter().find(|s| s.codec_type == "audio")
    }
}

/// Parse ffprobe `-of json` output natively.
pub fn parse_probe_json(json: &str) -> EResult<ProbeResult> {
    let value: serde_json::Value = serde_json::from_str(json)
        .map_err(|e| EngineError::new("engine_failed", format!("ffprobe JSON parse: {e}")))?;
    let format = value.get("format").cloned().unwrap_or(serde_json::Value::Null);
    let streams = value
        .get("streams")
        .and_then(|s| s.as_array())
        .map(|arr| {
            arr.iter()
                .map(|s| ProbeStream {
                    codec_type: s.get("codec_type").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                    codec_name: s.get("codec_name").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                    width: s.get("width").and_then(|v| v.as_u64()).map(|v| v as u32),
                    height: s.get("height").and_then(|v| v.as_u64()).map(|v| v as u32),
                    sample_rate: s
                        .get("sample_rate")
                        .and_then(|v| v.as_str().and_then(|t| t.parse().ok()).or_else(|| v.as_u64()))
                        .map(|v| v as u32),
                    channels: s.get("channels").and_then(|v| v.as_u64()).map(|v| v as u32),
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(ProbeResult {
        format_name: format
            .get("format_name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        duration_secs: format
            .get("duration")
            .and_then(|v| v.as_str().and_then(|t| t.parse().ok()).or_else(|| v.as_f64())),
        size_bytes: format
            .get("size")
            .and_then(|v| v.as_str().and_then(|t| t.parse().ok()).or_else(|| v.as_u64())),
        streams,
    })
}

/// Probe a media file with ffprobe (engine-driven data, native parse).
pub fn probe(ctx: &FfmpegContext, input: &Path) -> EResult<ProbeResult> {
    if !ctx.ffprobe.present {
        return Err(EngineError::missing_tool("ffprobe"));
    }
    let input_arg = check_input(input)?;
    let program = ctx.ffprobe.path.clone().unwrap_or_else(|| PathBuf::from("ffprobe"));
    let spec = CommandSpec::new(
        program,
        vec![
            "-v".into(), "error".into(),
            "-show_format".into(), "-show_streams".into(),
            "-of".into(), "json".into(),
            input_arg,
        ],
    )
    .with_timeout(Duration::from_secs(60));
    let outcome = run(&spec, None)?;
    if !outcome.success {
        return Err(EngineError::new(
            "engine_failed",
            format!("ffprobe failed: {}", outcome.stderr_tail(4)),
        ));
    }
    parse_probe_json(&outcome.stdout)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::EngineInfo;

    fn absent_ctx() -> FfmpegContext {
        let absent = |name: &str| EngineInfo {
            name: name.into(),
            present: false,
            path: None,
            source: None,
            version_line: None,
            version: None,
            build_licence: None,
            configuration: None,
            capabilities: vec![],
            notes: vec![],
        };
        FfmpegContext { ffmpeg: absent("ffmpeg"), ffprobe: absent("ffprobe") }
    }

    fn temp_file(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join("unified-engines-tests");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        std::fs::write(&path, b"placeholder").unwrap();
        path
    }

    #[test]
    fn builders_validate_and_label_unproven_when_absent() {
        let ctx = absent_ctx();
        let input = temp_file("in.mp4");
        let plan = transcode(&ctx, &TranscodeJob {
            input: input.clone(),
            output: PathBuf::from("out.mp4"),
            ..Default::default()
        })
        .unwrap();
        assert!(matches!(plan.execution, Execution::EngineAbsentUnproven { .. }));
        assert!(plan.steps[0].args.contains(&"libx264".to_string()));
        // Invalid inputs are refused natively, before any process.
        assert!(transcode(&ctx, &TranscodeJob {
            input: input.clone(), output: PathBuf::from("out.exe"), ..Default::default()
        }).is_err());
        assert!(transcode(&ctx, &TranscodeJob {
            input: input.clone(), output: PathBuf::from("out.mp4"), crf: 99, ..Default::default()
        }).is_err());
        assert!(transcode(&ctx, &TranscodeJob {
            input: PathBuf::from("/nope/missing.mp4"), output: PathBuf::from("out.mp4"),
            ..Default::default()
        }).is_err());
        assert!(trim(&ctx, &input, Path::new("o.mp4"), 5.0, 0.0, TrimMode::Accurate).is_err());
        assert!(trim(&ctx, &input, Path::new("o.mp4"), -1.0, 2.0, TrimMode::Accurate).is_err());
        assert!(concat(&ctx, std::slice::from_ref(&input), Path::new("o.mp4"), Path::new("l.txt")).is_err());
        assert!(audio_ducking(&ctx, &input, &input, Path::new("o.wav"), -6.0, 0.0, 8.0).is_err());
        assert!(audio_mix(&ctx, &input, &input, Path::new("o.wav"), 100.0, 0.0).is_err());
    }

    #[test]
    fn filter_escaping_neutralizes_metacharacters() {
        assert_eq!(escape_filter_value("a:b'c,d;e[f]"), "a\\:b\\'c\\,d\\;e\\[f\\]");
        assert_eq!(escape_filter_value("plain.srt"), "plain.srt");
        // A hostile subtitle path cannot inject a second filter.
        let ctx = absent_ctx();
        let input = temp_file("hostile-in.mp4");
        let subs = temp_file("x.srt',drawtext=text='pwned.srt");
        let plan = burn_captions(&ctx, &input, &subs, Path::new("o.mp4"), None).unwrap();
        let vf = &plan.steps[0].args[plan.steps[0].args.iter().position(|a| a == "-vf").unwrap() + 1];
        assert!(vf.contains("\\'"), "unescaped quote in filter: {vf}");
        assert!(!vf.contains("',drawtext"), "filter injection possible: {vf}");
    }

    #[test]
    fn concat_list_escaping() {
        assert_eq!(
            concat_list_entry(Path::new("/tmp/it's a file.mp4")),
            "file '/tmp/it'\\''s a file.mp4'\n"
        );
    }

    #[test]
    fn loudnorm_parse_and_linear_decision() {
        let stderr = "some log\n[Parsed_loudnorm_0 @ 0x123] \n{\n\t\"input_i\" : \"-23.50\",\n\t\"input_tp\" : \"-9.10\",\n\t\"input_lra\" : \"4.20\",\n\t\"input_thresh\" : \"-34.00\",\n\t\"output_i\" : \"-16.00\",\n\t\"target_offset\" : \"0.30\"\n}\n";
        let m = parse_loudnorm_measurement(stderr).unwrap();
        assert!((m.input_i + 23.50).abs() < 0.001);
        let target = LoudnormTarget::default(); // -16 LUFS, TP -1.5
        // +7.5 dB gain, peak -9.1 -> -1.6 <= -1.5: linear possible.
        assert!(loudnorm_linear_possible(&m, &target));
        let hot = LoudnormMeasurement { input_tp: -0.5, ..m.clone() };
        assert!(!loudnorm_linear_possible(&hot, &target));
        assert!(parse_loudnorm_measurement("no json here").is_err());
    }

    #[test]
    fn probe_json_parsing() {
        let json = r#"{"streams":[
          {"codec_type":"video","codec_name":"h264","width":640,"height":360},
          {"codec_type":"audio","codec_name":"aac","sample_rate":"48000","channels":2}],
          "format":{"format_name":"mov,mp4","duration":"4.010000","size":"12345"}}"#;
        let p = parse_probe_json(json).unwrap();
        assert_eq!(p.video().unwrap().width, Some(640));
        assert_eq!(p.audio().unwrap().sample_rate, Some(48000));
        assert!((p.duration_secs.unwrap() - 4.01).abs() < 0.01);
        assert!(parse_probe_json("not json").is_err());
    }
}
