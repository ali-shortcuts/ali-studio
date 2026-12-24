//! QC round: delivery quality checker. Measured checks only —
//! ffmpeg blackdetect/freezedetect/silencedetect in one decode
//! pass, loudnorm measurement (integrated LUFS + true peak +
//! LRA), ffprobe format fields, caller SRT caption timing /
//! reading-speed / safe-zone position checks. No model
//! weights, no AI. A QC *fail* verdict is a result, not an
//! error; unmeasurable properties report `not_measured`.
//!
//! Broadcast presets: youtube (-14 LUFS), tv (-23 LUFS,
//! EBU R128), podcast (-16 LUFS), social (-14 LUFS, 9:16).
//! Safe zones are the approximate fractions from `social`
//! (platforms move their UI — labelled approximate).
//! Reading-speed limits are labelled rules of thumb
//! (en 20/25 chars-per-second warn/fail, fa 15/20).
//!
//! `fix` optionally trims head/tail black+silence and applies
//! two-pass loudnorm to the preset target, then re-checks the
//! written file and reports the new verdict.

use crate::driver_common::{check_input_output, read_text_capped, run_with_timeout, DriverError};
use crate::rust_form::real_render::parse_srt;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

type Result<T> = std::result::Result<T, DriverError>;

fn inp(m: impl Into<String>) -> DriverError {
    DriverError::Input(m.into())
}
fn s(v: &str) -> String {
    v.to_string()
}

// ---------------------------------------------------------------- request

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QcRequest {
    /// check | fix
    pub action: String,
    /// Source media file to check.
    #[serde(default)]
    pub source: Option<String>,
    /// check: optional report path (.json or .html by
    /// extension). fix: required fixed-media output path.
    #[serde(default)]
    pub output: String,
    /// youtube | tv | podcast | social (default youtube).
    #[serde(default = "default_preset")]
    pub preset: String,
    /// Override preset loudness target LUFS (0 = preset).
    #[serde(default)]
    pub target_lufs: f64,
    /// Override true-peak ceiling dBTP (0 = preset -1).
    #[serde(default)]
    pub true_peak_db: f64,
    /// Optional caller SRT for caption checks.
    #[serde(default)]
    pub srt_path: Option<String>,
    /// Caption language for reading speed: fa | en | auto.
    #[serde(default = "default_lang")]
    pub language: String,
    /// Platform for safe-zone caption check:
    /// tiktok | reels | shorts | "" (none; social preset
    /// defaults to tiktok).
    #[serde(default)]
    pub platform: String,
    /// Caption block centre-y as frame fraction 0..1
    /// (0 = assume 0.88, typical bottom captions).
    #[serde(default)]
    pub caption_y: f64,
    /// Minimum black/freeze/silence span to report, ms
    /// (0 = 500).
    #[serde(default)]
    pub min_span_ms: u64,
    /// fix: trim head/tail black+silence (default true).
    #[serde(default = "default_true")]
    pub fix_trim: bool,
    /// fix: two-pass loudnorm to target (default true).
    #[serde(default = "default_true")]
    pub fix_loudness: bool,
}
fn default_preset() -> String { "youtube".into() }
fn default_lang() -> String { "auto".into() }
fn default_true() -> bool { true }

impl Default for QcRequest {
    fn default() -> Self {
        Self {
            action: "check".into(),
            source: None,
            output: String::new(),
            preset: default_preset(),
            target_lufs: 0.0,
            true_peak_db: 0.0,
            srt_path: None,
            language: default_lang(),
            platform: String::new(),
            caption_y: 0.0,
            min_span_ms: 0,
            fix_trim: true,
            fix_loudness: true,
        }
    }
}

// ---------------------------------------------------------------- preset

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QcPreset {
    pub name: String,
    pub target_lufs: f64,
    pub lufs_tolerance: f64,
    pub true_peak_db: f64,
    /// Expected aspect (w,h); (0,0) = any.
    pub aspect: (u32, u32),
    pub max_fps: f64,
    pub video_codecs: Vec<String>,
    pub audio_required: bool,
    pub video_required: bool,
}

pub fn qc_preset(name: &str) -> Result<QcPreset> {
    let p = |name: &str, lufs: f64, tol: f64, aspect: (u32, u32), max_fps: f64,
             codecs: &[&str], audio: bool, video: bool| QcPreset {
        name: name.into(),
        target_lufs: lufs,
        lufs_tolerance: tol,
        true_peak_db: -1.0,
        aspect,
        max_fps,
        video_codecs: codecs.iter().map(|c| c.to_string()).collect(),
        audio_required: audio,
        video_required: video,
    };
    match name {
        "youtube" => Ok(p("youtube", -14.0, 1.0, (0, 0), 60.0,
                          &["h264", "hevc", "vp9", "av1"], true, true)),
        "tv" => Ok(p("tv", -23.0, 0.5, (16, 9), 50.0,
                      &["h264", "hevc", "mpeg2video"], true, true)),
        "podcast" => Ok(p("podcast", -16.0, 1.0, (0, 0), 0.0,
                           &[], true, false)),
        "social" => Ok(p("social", -14.0, 1.0, (9, 16), 60.0,
                          &["h264", "hevc"], true, true)),
        other => Err(inp(format!(
            "qc: unknown preset {other:?} (youtube | tv | podcast | social)"
        ))),
    }
}

// ---------------------------------------------------------------- result

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QcRange {
    pub start_ms: u64,
    pub end_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QcCheck {
    pub id: String,
    /// pass | warn | fail | not_measured
    pub status: String,
    pub measured: String,
    pub expected: String,
    pub detail: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct QcResult {
    pub action: String,
    pub source: String,
    pub output: String,
    pub preset: String,
    /// pass | warn | fail
    pub verdict: String,
    pub pass_count: u32,
    pub warn_count: u32,
    pub fail_count: u32,
    pub not_measured_count: u32,
    pub duration_ms: u64,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub video_codec: String,
    pub audio_codec: String,
    pub integrated_lufs: Option<f64>,
    pub true_peak_db: Option<f64>,
    pub lra: Option<f64>,
    pub black_ranges: Vec<QcRange>,
    pub freeze_ranges: Vec<QcRange>,
    pub silence_ranges: Vec<QcRange>,
    pub checks: Vec<QcCheck>,
    /// fix: applied operations, labelled.
    pub fixes_applied: Vec<String>,
    /// fix: verdict of the re-check on the written file.
    pub fixed_verdict: String,
    pub report_path: String,
    pub notes: Vec<String>,
}

fn check(id: &str, status: &str, measured: String, expected: &str, detail: String) -> QcCheck {
    QcCheck {
        id: id.into(),
        status: status.into(),
        measured,
        expected: expected.into(),
        detail,
    }
}

// ---------------------------------------------------------------- parsers

fn num_after(line: &str, key: &str) -> Option<f64> {
    let i = line.find(key)? + key.len();
    let rest = line[i..].trim_start_matches([':', ' ']);
    let end = rest
        .find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-'))
        .unwrap_or(rest.len());
    rest[..end].parse().ok()
}

fn to_range(start_s: f64, end_s: f64, duration_ms: u64) -> QcRange {
    let start = (start_s.max(0.0) * 1000.0).round() as u64;
    let mut end = (end_s.max(0.0) * 1000.0).round() as u64;
    if duration_ms > 0 {
        end = end.min(duration_ms);
    }
    QcRange { start_ms: start.min(end), end_ms: end }
}

/// blackdetect lines: `black_start:0 black_end:2 black_duration:2`.
pub fn parse_black(stderr: &str, duration_ms: u64) -> Vec<QcRange> {
    let mut out = Vec::new();
    for line in stderr.lines() {
        if let (Some(a), Some(b)) = (num_after(line, "black_start"), num_after(line, "black_end")) {
            out.push(to_range(a, b, duration_ms));
        }
    }
    out
}

/// freezedetect: three lines start/duration/end; an open
/// start at EOF (ffmpeg quirk) closes at file duration.
pub fn parse_freeze(stderr: &str, duration_ms: u64) -> Vec<QcRange> {
    let mut out = Vec::new();
    let mut open: Option<f64> = None;
    for line in stderr.lines() {
        if let Some(v) = num_after(line, "freeze_start") {
            if let Some(a) = open.take() {
                out.push(to_range(a, duration_ms as f64 / 1000.0, duration_ms));
            }
            open = Some(v);
        } else if let Some(v) = num_after(line, "freeze_end") {
            if let Some(a) = open.take() {
                out.push(to_range(a, v, duration_ms));
            }
        }
    }
    if let Some(a) = open {
        out.push(to_range(a, duration_ms as f64 / 1000.0, duration_ms));
    }
    out
}

/// silencedetect start/end line pairs; clamp AAC padding.
pub fn parse_silence(stderr: &str, duration_ms: u64) -> Vec<QcRange> {
    let mut out = Vec::new();
    let mut open: Option<f64> = None;
    for line in stderr.lines() {
        if line.contains("silence_start") {
            if let Some(v) = num_after(line, "silence_start") {
                open = Some(v);
            }
        } else if line.contains("silence_end") {
            if let (Some(a), Some(b)) = (open.take(), num_after(line, "silence_end")) {
                out.push(to_range(a, b, duration_ms));
            }
        }
    }
    if let Some(a) = open {
        out.push(to_range(a, duration_ms as f64 / 1000.0, duration_ms));
    }
    out
}

/// Drop freeze ranges mostly covered by black ranges
/// (black head/tail also reads as freeze).
pub fn dedupe_freeze(freeze: Vec<QcRange>, black: &[QcRange]) -> Vec<QcRange> {
    freeze
        .into_iter()
        .filter(|f| {
            let len = f.end_ms.saturating_sub(f.start_ms).max(1) as f64;
            let covered: u64 = black
                .iter()
                .map(|b| {
                    let a = f.start_ms.max(b.start_ms);
                    let e = f.end_ms.min(b.end_ms);
                    e.saturating_sub(a)
                })
                .sum();
            (covered as f64) < len * 0.8
        })
        .collect()
}

/// Head/tail bad span from ranges touching the edges.
pub fn edge_spans(ranges: &[QcRange], duration_ms: u64) -> (u64, u64) {
    let head = ranges
        .iter()
        .filter(|r| r.start_ms <= 100)
        .map(|r| r.end_ms)
        .max()
        .unwrap_or(0);
    let tail_start = ranges
        .iter()
        .filter(|r| duration_ms > 0 && r.end_ms + 100 >= duration_ms)
        .map(|r| r.start_ms)
        .min()
        .unwrap_or(duration_ms);
    (head, tail_start)
}

/// Reading speed chars/sec; fa counts codepoints too
/// (labelled rule of thumb, spaces excluded).
pub fn reading_speed_cps(text: &str, start_ms: u64, end_ms: u64) -> f64 {
    let secs = (end_ms.saturating_sub(start_ms)) as f64 / 1000.0;
    if secs <= 0.0 {
        return f64::INFINITY;
    }
    let chars = text.chars().filter(|c| !c.is_whitespace()).count() as f64;
    chars / secs
}

pub fn detect_caption_lang(text: &str, requested: &str) -> String {
    match requested {
        "fa" | "en" => requested.into(),
        _ => {
            let fa = text
                .chars()
                .filter(|c| ('\u{0600}'..='\u{06FF}').contains(c))
                .count();
            if fa > 0 { "fa".into() } else { "en".into() }
        }
    }
}

fn html_escape(t: &str) -> String {
    t.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

pub fn qc_report_html(r: &QcResult) -> String {
    let mut rows = String::new();
    for c in &r.checks {
        rows.push_str(&format!(
            "<tr class=\"{}\"><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>\n",
            html_escape(&c.status),
            html_escape(&c.id),
            html_escape(&c.status),
            html_escape(&c.measured),
            html_escape(&c.expected),
            html_escape(&c.detail),
        ));
    }
    if rows.is_empty() {
        rows = "<tr><td colspan=\"5\">No checks were measured for this file.</td></tr>\n".to_string();
    }
    let notes: Vec<String> = r.notes.iter().map(|n| html_escape(n)).collect();
    format!(
        "<!DOCTYPE html>\n<html lang=\"en\" dir=\"ltr\"><head><meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <meta name=\"color-scheme\" content=\"dark light\">\n\
         <title>Ali Studio QC — {verdict}</title>\n<style>\n\
         :root{{--bg:#0b0e17;--surface:#141a2e;--surface-2:#1b233c;--border:#3d4a78;--text:#edf0fa;--muted:#9aa6c7;--ok:#2ee6a8;--warn:#ffb454;--fail:#ff6b7a}}\n\
         @media (prefers-color-scheme:light){{:root{{--bg:#eef1f9;--surface:#fff;--surface-2:#f0f3fb;--border:#a8b4d4;--text:#18203a;--muted:#46537c;--ok:#056b47;--warn:#8a5208;--fail:#c81e3a}}}}\n\
         *{{box-sizing:border-box}}body{{font-family:Inter,'Segoe UI',system-ui,-apple-system,Roboto,Arial,sans-serif;margin:0;padding:28px;background:var(--bg);color:var(--text);line-height:1.6;font-variant-numeric:tabular-nums}}\n\
         h1{{letter-spacing:-.02em}}.meta,.foot{{color:var(--muted)}}\n\
         .table-wrap{{overflow-x:auto;border:1px solid var(--border);border-radius:14px;background:var(--surface)}}\n\
         table{{border-collapse:collapse;width:100%;min-width:640px;font-size:14px}}\n\
         td,th{{border-bottom:1px solid var(--border);padding:.65rem .8rem;text-align:left;vertical-align:top;overflow-wrap:anywhere}}\n\
         th{{background:var(--surface-2);font-size:11px;text-transform:uppercase;letter-spacing:.06em;color:var(--muted)}}\n\
         tr:last-child td{{border-bottom:0}}tbody tr:hover{{background:var(--surface-2)}}\n\
         tr.pass td:nth-child(2){{color:var(--ok);font-weight:700}}tr.warn td:nth-child(2){{color:var(--warn);font-weight:700}}\n\
         tr.fail td:nth-child(2){{color:var(--fail);font-weight:700}}tr.not_measured td:nth-child(2){{color:var(--muted);font-weight:700}}\n\
         @media (prefers-reduced-motion:reduce){{*{{transition:none!important;animation:none!important}}}}\n\
         </style></head><body>\n<h1>Ali Studio QC — {verdict}</h1>\n\
         <p class=\"meta\">Source: {source}<br>Preset: {preset} · Duration: {dur} ms · \
         {w}x{h} @ {fps:.2} fps · video {vc} · audio {ac}<br>\n\
         Loudness: {lufs} LUFS · true peak {tp} dBTP · LRA {lra} LU<br>\n\
         Checks: {p} pass · {wn} warn · {f} fail · {nm} not measured</p>\n\
         <div class=\"table-wrap\" tabindex=\"0\" role=\"region\" aria-label=\"QC checks\"><table><thead><tr><th scope=\"col\">Check</th><th scope=\"col\">Status</th><th scope=\"col\">Measured</th><th scope=\"col\">Expected</th><th scope=\"col\">Detail</th></tr></thead><tbody>\n{rows}</tbody></table></div>\n\
         <p>{notes}</p>\n<p class=\"foot\">Measured locally with ffmpeg detectors; safe zones approximate; \
         reading-speed limits are rules of thumb. No AI, no weights.</p>\n</body></html>\n",
        verdict = html_escape(&r.verdict),
        source = html_escape(&r.source),
        preset = html_escape(&r.preset),
        dur = r.duration_ms,
        w = r.width,
        h = r.height,
        fps = r.fps,
        vc = html_escape(&r.video_codec),
        ac = html_escape(&r.audio_codec),
        lufs = r.integrated_lufs.map(|v| format!("{v:.2}")).unwrap_or_else(|| "not measured".into()),
        tp = r.true_peak_db.map(|v| format!("{v:.2}")).unwrap_or_else(|| "not measured".into()),
        lra = r.lra.map(|v| format!("{v:.2}")).unwrap_or_else(|| "not measured".into()),
        p = r.pass_count,
        wn = r.warn_count,
        f = r.fail_count,
        nm = r.not_measured_count,
        rows = rows,
        notes = notes.join("<br>"),
    )
}

// ---------------------------------------------------------------- engine

fn source_path(req: &QcRequest) -> Result<PathBuf> {
    let src = req
        .source
        .as_deref()
        .filter(|v| !v.trim().is_empty())
        .ok_or_else(|| inp(format!("qc {}: source is required", req.action)))?;
    let p = PathBuf::from(src);
    if !p.is_file() {
        return Err(inp(format!("qc: source not found: {src}")));
    }
    Ok(p)
}

fn run_ffmpeg(args: &[String], what: &str) -> Result<String> {
    let (code, _out, stderr) = run_with_timeout("ffmpeg", args, None, 0, None)?;
    if code != 0 {
        let tail: String = stderr.chars().rev().take(700).collect::<String>()
            .chars().rev().collect();
        return Err(DriverError::FfmpegError(format!(
            "ffmpeg {what} exit {code}: {tail}"
        )));
    }
    Ok(stderr)
}

struct ProbeInfo {
    duration_ms: u64,
    width: u32,
    height: u32,
    fps: f64,
    r_fps: f64,
    video_codec: String,
    audio_codec: String,
    pix_fmt: String,
    sample_rate: u32,
    channels: u32,
    format_name: String,
    bit_rate: u64,
}

fn rational(v: &serde_json::Value) -> f64 {
    let t = v.as_str().unwrap_or("");
    let mut it = t.split('/');
    let a: f64 = it.next().unwrap_or("0").parse().unwrap_or(0.0);
    let b: f64 = it.next().unwrap_or("1").parse().unwrap_or(1.0);
    if b == 0.0 { 0.0 } else { a / b }
}

fn probe_info(path: &Path) -> Result<ProbeInfo> {
    let report = crate::probe_sync(&path.to_path_buf())
        .map_err(|e| DriverError::FfmpegError(format!("probe {}: {e}", path.display())))?;
    let raw: serde_json::Value = serde_json::from_str(&report.raw_json)
        .unwrap_or(serde_json::Value::Null);
    let streams = raw["streams"].as_array().cloned().unwrap_or_default();
    let v = streams.iter().find(|x| x["codec_type"] == "video");
    let a = streams.iter().find(|x| x["codec_type"] == "audio");
    let num = |x: Option<&serde_json::Value>, k: &str| -> u64 {
        x.and_then(|x| x[k].as_u64().or_else(|| x[k].as_str()?.parse().ok()))
            .unwrap_or(0)
    };
    Ok(ProbeInfo {
        duration_ms: (report.duration_s.max(0.0) * 1000.0).round() as u64,
        width: report.width.unwrap_or(0),
        height: report.height.unwrap_or(0),
        fps: v.map(|x| rational(&x["avg_frame_rate"])).unwrap_or(0.0),
        r_fps: v.map(|x| rational(&x["r_frame_rate"])).unwrap_or(0.0),
        video_codec: report.video_codec.clone().unwrap_or_default(),
        audio_codec: report.audio_codec.clone().unwrap_or_default(),
        pix_fmt: v.and_then(|x| x["pix_fmt"].as_str()).unwrap_or("").into(),
        sample_rate: num(a, "sample_rate") as u32,
        channels: report.channels.unwrap_or(0),
        format_name: report.format_name.clone().unwrap_or_default(),
        bit_rate: raw["format"]["bit_rate"]
            .as_str()
            .and_then(|t| t.parse().ok())
            .unwrap_or(0),
    })
}

/// One decode pass: black + freeze (+ silence when audio).
fn detect_ranges(
    path: &Path,
    info: &ProbeInfo,
    min_span_ms: u64,
) -> Result<(Vec<QcRange>, Vec<QcRange>, Vec<QcRange>)> {
    let d = (min_span_ms as f64 / 1000.0).max(0.1);
    let mut args: Vec<String> = vec![
        "-hide_banner".into(), "-i".into(), path.to_string_lossy().into(),
    ];
    let has_v = info.width > 0;
    let has_a = !info.audio_codec.is_empty();
    if has_v && has_a {
        args.extend([
            "-filter_complex".into(),
            format!("[0:v]blackdetect=d={d}:pix_th=0.10,freezedetect=n=-30dB:d={d}[v];[0:a]silencedetect=n=-50dB:d={d}[a]"),
            "-map".into(), "[v]".into(), "-map".into(), "[a]".into(),
        ]);
    } else if has_v {
        args.extend([
            "-vf".into(),
            format!("blackdetect=d={d}:pix_th=0.10,freezedetect=n=-30dB:d={d}"),
            "-an".into(),
        ]);
    } else if has_a {
        args.extend([
            "-af".into(), format!("silencedetect=n=-50dB:d={d}"), "-vn".into(),
        ]);
    } else {
        return Err(inp(format!("qc: {} has no audio or video stream", path.display())));
    }
    args.extend(["-f".into(), "null".into(), "-".into()]);
    let stderr = run_ffmpeg(&args, "qc detect")?;
    let black = parse_black(&stderr, info.duration_ms);
    let freeze = dedupe_freeze(parse_freeze(&stderr, info.duration_ms), &black);
    let silence = parse_silence(&stderr, info.duration_ms);
    Ok((black, freeze, silence))
}

fn measure_loudness(path: &Path, target: f64, tp: f64) -> Option<(f64, f64, f64, String)> {
    let args: Vec<String> = vec![
        "-hide_banner".into(), "-i".into(), path.to_string_lossy().into(),
        "-vn".into(),
        "-af".into(), format!("loudnorm=I={target}:TP={tp}:LRA=11:print_format=json"),
        "-f".into(), "null".into(), "-".into(),
    ];
    let (_code, _out, stderr) = run_with_timeout("ffmpeg", &args, None, 0, None).ok()?;
    // loudnorm JSON values are quoted strings; parse directly
    // (tools::loudness::parse_measurement expects unquoted).
    let f = |k: &str| json_str_field(&stderr, k)?.parse::<f64>().ok();
    let (lufs, tpv, lra) = (f("input_i")?, f("input_tp")?, f("input_lra")?);
    if !lufs.is_finite() {
        return None;
    }
    Some((lufs, tpv, lra, stderr))
}

fn ranges_text(ranges: &[QcRange]) -> String {
    if ranges.is_empty() {
        return "none".into();
    }
    ranges
        .iter()
        .map(|r| format!("{}-{}ms", r.start_ms, r.end_ms))
        .collect::<Vec<_>>()
        .join(", ")
}

fn caption_checks(req: &QcRequest, info: &ProbeInfo, preset: &QcPreset) -> Result<Vec<QcCheck>> {
    let mut out = Vec::new();
    let Some(srt) = req.srt_path.as_deref().filter(|v| !v.trim().is_empty()) else {
        out.push(check("captions", "not_measured", s("no SRT supplied"),
                       "caller SRT", s("pass srt_path to check caption timing")));
        return Ok(out);
    };
    let text = read_text_capped(Path::new(srt), crate::driver_common::CAP_SUBTITLE, "srt")?;
    let cues = parse_srt(&text)?;
    if cues.is_empty() {
        out.push(check("captions", "fail", s("0 cues"), ">=1 cue",
                       format!("{srt} parsed to no cues")));
        return Ok(out);
    }
    let lang = detect_caption_lang(
        &cues.iter().map(|c| c.text.as_str()).collect::<Vec<_>>().join(" "),
        &req.language,
    );
    let (warn_cps, fail_cps) = if lang == "fa" { (15.0, 20.0) } else { (20.0, 25.0) };
    let mut overlaps = 0u32;
    let mut invalid = 0u32;
    let mut fast_warn = 0u32;
    let mut fast_fail = 0u32;
    let mut worst_cps = 0.0f64;
    let mut long_lines = 0u32;
    let mut past_end = 0u32;
    for (i, c) in cues.iter().enumerate() {
        if c.end_ms <= c.start_ms {
            invalid += 1;
        }
        if i > 0 && c.start_ms < cues[i - 1].end_ms {
            overlaps += 1;
        }
        let cps = reading_speed_cps(&c.text, c.start_ms, c.end_ms);
        if cps.is_finite() {
            worst_cps = worst_cps.max(cps);
            if cps > fail_cps {
                fast_fail += 1;
            } else if cps > warn_cps {
                fast_warn += 1;
            }
        }
        if c.text.lines().any(|l| l.chars().count() > 42) {
            long_lines += 1;
        }
        if info.duration_ms > 0 && c.end_ms > info.duration_ms + 500 {
            past_end += 1;
        }
    }
    out.push(check(
        "caption-overlaps",
        if overlaps + invalid > 0 { "fail" } else { "pass" },
        format!("{} cues, {overlaps} overlaps, {invalid} end<=start", cues.len()),
        "no overlaps",
        s("overlapping/invalid cues break players and burn-in"),
    ));
    out.push(check(
        "caption-reading-speed",
        if fast_fail > 0 { "fail" } else if fast_warn > 0 { "warn" } else { "pass" },
        format!("worst {worst_cps:.1} chars/s ({lang}), {fast_warn} warn, {fast_fail} fail"),
        &format!("<= {warn_cps:.0} chars/s ({lang}, rule of thumb)"),
        s("reading-speed limits are labelled rules of thumb"),
    ));
    out.push(check(
        "caption-lines",
        if long_lines > 0 || past_end > 0 { "warn" } else { "pass" },
        format!("{long_lines} lines >42 chars, {past_end} cues past media end"),
        "lines <=42 chars, cues within duration",
        s("long lines overflow small screens"),
    ));
    // Safe-zone intrusion: caption block centre-y vs zones.
    let platform = if !req.platform.trim().is_empty() {
        req.platform.trim().to_string()
    } else if preset.name == "social" {
        "tiktok".into()
    } else {
        String::new()
    };
    if platform.is_empty() {
        out.push(check("caption-safe-zone", "not_measured", s("no platform"),
                       "tiktok|reels|shorts", s("set platform to check caption position")));
    } else {
        let zones = crate::social::safe_zones(&platform)?;
        let y = if req.caption_y > 0.0 { req.caption_y } else { 0.88 };
        if !(0.0..=1.0).contains(&y) {
            return Err(inp("qc: caption_y must be within 0..=1"));
        }
        let hit: Vec<String> = zones
            .iter()
            .filter(|z| y >= z.y && y <= z.y + z.h)
            .map(|z| z.name.clone())
            .collect();
        out.push(check(
            "caption-safe-zone",
            if hit.is_empty() { "pass" } else { "warn" },
            format!("caption centre-y {y:.2} on {platform}"),
            "outside platform UI zones (approximate)",
            if hit.is_empty() {
                s("caption block clears approximate UI zones")
            } else {
                format!("caption block sits in {} zone(s); platform UI may cover it (approximate zones)", hit.join(", "))
            },
        ));
    }
    Ok(out)
}

fn run_check(req: &QcRequest, source: &Path) -> Result<QcResult> {
    let mut preset = qc_preset(&req.preset)?;
    if req.target_lufs != 0.0 {
        if !(-40.0..=-5.0).contains(&req.target_lufs) {
            return Err(inp("qc: target_lufs must be within -40..=-5"));
        }
        preset.target_lufs = req.target_lufs;
    }
    if req.true_peak_db != 0.0 {
        if !(-10.0..=0.0).contains(&req.true_peak_db) {
            return Err(inp("qc: true_peak_db must be within -10..=0"));
        }
        preset.true_peak_db = req.true_peak_db;
    }
    let min_span = if req.min_span_ms == 0 { 500 } else { req.min_span_ms };
    let info = probe_info(source)?;
    let (black, freeze, silence) = detect_ranges(source, &info, min_span)?;
    let loud = if info.audio_codec.is_empty() {
        None
    } else {
        measure_loudness(source, preset.target_lufs, preset.true_peak_db)
    };

    let mut checks: Vec<QcCheck> = Vec::new();
    let has_v = info.width > 0;
    let has_a = !info.audio_codec.is_empty();

    // Format / codec / aspect / fps.
    if preset.video_required && !has_v {
        checks.push(check("video-stream", "fail", s("none"), "video stream",
                          format!("{} preset needs video", preset.name)));
    } else if has_v {
        let codec_ok = preset.video_codecs.is_empty()
            || preset.video_codecs.iter().any(|c| c == &info.video_codec);
        checks.push(check(
            "video-codec",
            if codec_ok { "pass" } else { "warn" },
            format!("{} {} {}x{}", info.video_codec, info.pix_fmt, info.width, info.height),
            &format!("one of {}", preset.video_codecs.join("/")),
            s("codec outside preset list may need transcode for delivery"),
        ));
        if preset.aspect != (0, 0) {
            let want = preset.aspect.0 as f64 / preset.aspect.1 as f64;
            let got = info.width as f64 / info.height.max(1) as f64;
            let ok = (got - want).abs() / want < 0.02;
            checks.push(check(
                "aspect",
                if ok { "pass" } else { "fail" },
                format!("{}x{} ({got:.3})", info.width, info.height),
                &format!("{}:{} ({want:.3})", preset.aspect.0, preset.aspect.1),
                s("aspect mismatch crops or letterboxes on the platform"),
            ));
        } else {
            checks.push(check("aspect", "pass",
                              format!("{}x{}", info.width, info.height),
                              "any", s("preset allows any aspect")));
        }
        if preset.max_fps > 0.0 {
            let vfr = info.r_fps > 0.0 && (info.r_fps - info.fps).abs() > 0.5;
            checks.push(check(
                "fps",
                if info.fps > preset.max_fps + 0.5 {
                    "fail"
                } else if vfr {
                    "warn"
                } else {
                    "pass"
                },
                format!("{:.2} fps{}", info.fps, if vfr { format!(" (r_frame_rate {:.2}, possible VFR)", info.r_fps) } else { String::new() }),
                &format!("<= {:.0} fps, constant", preset.max_fps),
                s("VFR can desync captions/audio on some players"),
            ));
        }
    }
    if preset.audio_required && !has_a {
        checks.push(check("audio-stream", "fail", s("none"), "audio stream",
                          format!("{} preset needs audio", preset.name)));
    } else if has_a {
        checks.push(check(
            "audio-format",
            if info.sample_rate == 48000 || info.sample_rate == 44100 { "pass" } else { "warn" },
            format!("{} {} Hz {}ch", info.audio_codec, info.sample_rate, info.channels),
            "aac/opus/mp3, 44.1/48 kHz",
            s("unusual sample rate may resample on delivery"),
        ));
    }
    checks.push(check(
        "container",
        "pass",
        format!("{} {} kbps", info.format_name, info.bit_rate / 1000),
        "mp4/mov/mkv/wav/mp3",
        s("container as probed"),
    ));

    // Black / freeze / silence.
    let (b_head, b_tail) = edge_spans(&black, info.duration_ms);
    let b_mid: Vec<&QcRange> = black.iter()
        .filter(|r| r.start_ms > 100 && r.end_ms + 100 < info.duration_ms)
        .collect();
    checks.push(check(
        "black-frames",
        if b_head >= min_span || (info.duration_ms > 0 && info.duration_ms - b_tail >= min_span) {
            "fail"
        } else if !b_mid.is_empty() {
            "warn"
        } else {
            "pass"
        },
        ranges_text(&black),
        &format!("no black span >= {min_span} ms at head/tail"),
        format!("head black {b_head} ms, tail black from {b_tail} ms; pix_th=0.10 also flags near-black"),
    ));
    checks.push(check(
        "freeze-frames",
        if freeze.iter().any(|r| r.end_ms - r.start_ms >= 2000) { "warn" } else { "pass" },
        ranges_text(&freeze),
        "no frozen span >= 2000 ms",
        s("freezedetect n=-30dB; slow motion can false-positive, black overlap removed"),
    ));
    if has_a {
        let (s_head, s_tail) = edge_spans(&silence, info.duration_ms);
        let long_mid = silence.iter().any(|r| {
            r.start_ms > 100 && r.end_ms + 100 < info.duration_ms
                && r.end_ms - r.start_ms >= 2000
        });
        checks.push(check(
            "silence-gaps",
            if s_head >= 1000 || (info.duration_ms > 0 && info.duration_ms - s_tail >= 1000) {
                "warn"
            } else if long_mid {
                "warn"
            } else {
                "pass"
            },
            ranges_text(&silence),
            "head/tail silence < 1000 ms, no mid gap >= 2000 ms",
            format!("head silence {s_head} ms, tail silence from {s_tail} ms; silencedetect n=-50dB peak"),
        ));
    }

    // Loudness.
    match &loud {
        Some((lufs, tp, lra, _)) => {
            let diff = (lufs - preset.target_lufs).abs();
            checks.push(check(
                "loudness",
                if diff <= preset.lufs_tolerance {
                    "pass"
                } else if diff <= preset.lufs_tolerance + 1.0 {
                    "warn"
                } else {
                    "fail"
                },
                format!("{lufs:.2} LUFS"),
                &format!("{:.1} ± {:.1} LUFS ({})", preset.target_lufs, preset.lufs_tolerance, preset.name),
                s("integrated loudness, loudnorm measurement (gated)"),
            ));
            checks.push(check(
                "true-peak",
                if *tp <= preset.true_peak_db { "pass" } else { "fail" },
                format!("{tp:.2} dBTP"),
                &format!("<= {:.1} dBTP", preset.true_peak_db),
                s("true peak above ceiling clips after platform transcode"),
            ));
            checks.push(check(
                "loudness-range",
                "pass",
                format!("{lra:.2} LU"),
                "reported only",
                s("LRA is informational for delivery"),
            ));
        }
        None => {
            if has_a {
                checks.push(check("loudness", "not_measured", s("loudnorm gave no measurement"),
                                  &format!("{:.1} LUFS", preset.target_lufs),
                                  s("silent or unmeasurable audio")));
            }
        }
    }

    checks.extend(caption_checks(req, &info, &preset)?);

    let mut r = QcResult {
        action: req.action.clone(),
        source: source.to_string_lossy().into(),
        preset: preset.name.clone(),
        duration_ms: info.duration_ms,
        width: info.width,
        height: info.height,
        fps: info.fps,
        video_codec: info.video_codec.clone(),
        audio_codec: info.audio_codec.clone(),
        integrated_lufs: loud.as_ref().map(|x| x.0),
        true_peak_db: loud.as_ref().map(|x| x.1),
        lra: loud.as_ref().map(|x| x.2),
        black_ranges: black,
        freeze_ranges: freeze,
        silence_ranges: silence,
        checks,
        notes: vec![
            s("measured locally: blackdetect pix_th=0.10, freezedetect n=-30dB, silencedetect n=-50dB, loudnorm print_format=json"),
            s("safe zones approximate; reading-speed limits are rules of thumb; no AI, no weights"),
        ],
        ..Default::default()
    };
    tally(&mut r);
    Ok(r)
}

fn tally(r: &mut QcResult) {
    r.pass_count = r.checks.iter().filter(|c| c.status == "pass").count() as u32;
    r.warn_count = r.checks.iter().filter(|c| c.status == "warn").count() as u32;
    r.fail_count = r.checks.iter().filter(|c| c.status == "fail").count() as u32;
    r.not_measured_count =
        r.checks.iter().filter(|c| c.status == "not_measured").count() as u32;
    r.verdict = if r.fail_count > 0 {
        "fail".into()
    } else if r.warn_count > 0 {
        "warn".into()
    } else {
        "pass".into()
    };
}

fn json_str_field(stderr: &str, key: &str) -> Option<String> {
    let pat = format!("\"{key}\"");
    let i = stderr.rfind(&pat)? + pat.len();
    let rest = stderr[i..].trim_start_matches([':', ' ', '"']);
    let end = rest.find('"')?;
    Some(rest[..end].to_string())
}

fn act_fix(req: &QcRequest, source: &Path) -> Result<QcResult> {
    if req.output.trim().is_empty() {
        return Err(inp("qc fix: output is required"));
    }
    let out = PathBuf::from(&req.output);
    check_input_output(source, &out)?;
    let mut r = run_check(&QcRequest { action: "check".into(), ..req.clone() }, source)?;
    let preset = qc_preset(&req.preset)?;
    let target = if req.target_lufs != 0.0 { req.target_lufs } else { preset.target_lufs };
    let tp = if req.true_peak_db != 0.0 { req.true_peak_db } else { preset.true_peak_db };

    // Keep range: trim head/tail where black or silence touches edges.
    let (mut keep_start, mut keep_end) = (0u64, r.duration_ms);
    if req.fix_trim {
        let (bh, bt) = edge_spans(&r.black_ranges, r.duration_ms);
        let (sh, st) = edge_spans(&r.silence_ranges, r.duration_ms);
        keep_start = bh.max(sh);
        keep_end = bt.min(st);
        if keep_end <= keep_start || keep_end - keep_start < 200 {
            return Err(inp(
                "qc fix: head/tail trim would leave <200 ms; refusing (check ranges first)",
            ));
        }
    }
    let trimmed = keep_start > 0 || keep_end < r.duration_ms;

    // Two-pass loudnorm needs measurement of the kept range;
    // measure source then trim+normalize in one encode using
    // measured values (labelled; re-check verifies result).
    let mut loud_filter = String::new();
    if req.fix_loudness && !r.audio_codec.is_empty() {
        if let Some((_, _, _, stderr)) = measure_loudness(source, target, tp) {
            let f = |k: &str| json_str_field(&stderr, k).unwrap_or_default();
            let (mi, mtp, mlra, mth, off) =
                (f("input_i"), f("input_tp"), f("input_lra"), f("input_thresh"), f("target_offset"));
            if !mi.is_empty() && mi != "-inf" {
                loud_filter = format!(
                    "loudnorm=I={target}:TP={tp}:LRA=11:measured_I={mi}:measured_TP={mtp}:measured_LRA={mlra}:measured_thresh={mth}:offset={off}:linear=true,aresample=48000"
                );
            }
        }
        if loud_filter.is_empty() {
            r.notes.push(s("fix: loudness unmeasurable (silent?), loudnorm skipped"));
        }
    }

    let ks = keep_start as f64 / 1000.0;
    let ke = keep_end as f64 / 1000.0;
    let has_v = r.width > 0;
    let has_a = !r.audio_codec.is_empty();
    let mut args: Vec<String> = vec![
        "-hide_banner".into(), "-y".into(),
        "-i".into(), source.to_string_lossy().into(),
    ];
    let mut fc = String::new();
    if has_v {
        fc.push_str(&format!("[0:v]trim=start={ks}:end={ke},setpts=PTS-STARTPTS[v];"));
    }
    if has_a {
        fc.push_str(&format!("[0:a]atrim=start={ks}:end={ke},asetpts=PTS-STARTPTS"));
        if !loud_filter.is_empty() {
            fc.push(',');
            fc.push_str(&loud_filter);
        }
        fc.push_str("[a]");
    }
    if !fc.is_empty() {
        args.extend(["-filter_complex".into(), fc.trim_end_matches(';').into()]);
    }
    if has_v {
        args.extend(["-map".into(), "[v]".into(),
                     "-c:v".into(), "libx264".into(),
                     "-preset".into(), "medium".into(),
                     "-crf".into(), "18".into(),
                     "-pix_fmt".into(), "yuv420p".into()]);
    }
    if has_a {
        args.extend(["-map".into(), "[a]".into(),
                     "-c:a".into(), "aac".into(), "-b:a".into(), "192k".into()]);
    }
    args.push(out.to_string_lossy().into());
    run_ffmpeg(&args, "qc fix")?;

    if trimmed {
        r.fixes_applied.push(format!(
            "trim head/tail black+silence: kept {keep_start}-{keep_end} ms"
        ));
    }
    if !loud_filter.is_empty() {
        r.fixes_applied.push(format!(
            "two-pass loudnorm to {target:.1} LUFS / {tp:.1} dBTP (measured on source, verified by re-check)"
        ));
    }
    if r.fixes_applied.is_empty() {
        r.fixes_applied.push(s("re-encode only (no trim/loudness applied)"));
    }
    r.output = req.output.clone();
    // Re-check the written file; verdict of fix = new verdict.
    let after = run_check(
        &QcRequest { action: "check".into(), output: String::new(), ..req.clone() },
        &out,
    )?;
    r.fixed_verdict = after.verdict.clone();
    r.notes.push(format!(
        "after fix: verdict {} ({} pass, {} warn, {} fail), duration {} ms, loudness {}",
        after.verdict, after.pass_count, after.warn_count, after.fail_count,
        after.duration_ms,
        after.integrated_lufs.map(|v| format!("{v:.2} LUFS")).unwrap_or_else(|| "not measured".into()),
    ));
    r.action = "fix".into();
    Ok(r)
}

fn write_report(req: &QcRequest, source: &Path, r: &mut QcResult) -> Result<()> {
    if req.output.trim().is_empty() {
        return Ok(());
    }
    let out = PathBuf::from(&req.output);
    check_input_output(source, &out)?;
    let lower = req.output.to_lowercase();
    let body = if lower.ends_with(".html") || lower.ends_with(".htm") {
        qc_report_html(r)
    } else if lower.ends_with(".json") {
        serde_json::to_string_pretty(r)
            .map_err(|e| DriverError::FfmpegError(format!("qc report json: {e}")))?
    } else {
        return Err(inp("qc check: output report must end .json or .html"));
    };
    std::fs::write(&out, body)
        .map_err(|e| DriverError::FfmpegError(format!("qc report write {}: {e}", out.display())))?;
    r.report_path = req.output.clone();
    r.output = req.output.clone();
    Ok(())
}

pub fn run_qc(req: &QcRequest) -> Result<QcResult> {
    let source = source_path(req)?;
    match req.action.as_str() {
        "check" => {
            let mut r = run_check(req, &source)?;
            write_report(req, &source, &mut r)?;
            Ok(r)
        }
        "fix" => act_fix(req, &source),
        other => Err(inp(format!(
            "qc: unknown action {other:?} (check | fix)"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_and_refusal() {
        assert_eq!(qc_preset("youtube").unwrap().target_lufs, -14.0);
        assert_eq!(qc_preset("tv").unwrap().target_lufs, -23.0);
        assert_eq!(qc_preset("podcast").unwrap().target_lufs, -16.0);
        assert_eq!(qc_preset("social").unwrap().aspect, (9, 16));
        assert!(qc_preset("cinema").is_err());
    }

    #[test]
    fn parse_detectors() {
        let err = "[Parsed_blackdetect_0 @ 0x1] black_start:0 black_end:2 black_duration:2\n\
                   [Parsed_blackdetect_0 @ 0x1] black_start:10 black_end:11.96 black_duration:1.96\n\
                   lavfi.freezedetect.freeze_start: 5\n\
                   lavfi.freezedetect.freeze_duration: 3\n\
                   lavfi.freezedetect.freeze_end: 8\n\
                   lavfi.freezedetect.freeze_start: 10\n\
                   silence_start: 0\nsilence_end: 2.000021 | silence_duration: 2.000021\n\
                   silence_start: 10\nsilence_end: 12.010667 | silence_duration: 2.010667\n";
        let black = parse_black(err, 12000);
        assert_eq!(black.len(), 2);
        assert_eq!(black[1].end_ms, 11960);
        let freeze = parse_freeze(err, 12000);
        assert_eq!(freeze.len(), 2);
        assert_eq!(freeze[1], QcRange { start_ms: 10000, end_ms: 12000 });
        let silence = parse_silence(err, 12000);
        assert_eq!(silence[1].end_ms, 12000); // clamped
        assert_eq!(edge_spans(&black, 12000), (2000, 10000));
    }

    #[test]
    fn dedupe_freeze_against_black() {
        let black = vec![QcRange { start_ms: 0, end_ms: 2000 }];
        let freeze = vec![
            QcRange { start_ms: 0, end_ms: 2000 },
            QcRange { start_ms: 5000, end_ms: 8000 },
        ];
        let kept = dedupe_freeze(freeze, &black);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].start_ms, 5000);
    }

    #[test]
    fn reading_speed_and_lang() {
        assert!((reading_speed_cps("hello world", 0, 1000) - 10.0).abs() < 0.01);
        assert!(reading_speed_cps("x", 1000, 1000).is_infinite());
        assert_eq!(detect_caption_lang("\u{633}\u{644}\u{627}\u{645} \u{62f}\u{646}\u{6cc}\u{627}", "auto"), "fa");
        assert_eq!(detect_caption_lang("hello", "auto"), "en");
        assert_eq!(detect_caption_lang("hello", "fa"), "fa");
    }

    #[test]
    fn html_report_escapes() {
        let mut r = QcResult {
            verdict: "fail".into(),
            source: "<script>.mp4".into(),
            checks: vec![check("x", "fail", s("<b>"), "y", s("d"))],
            ..Default::default()
        };
        tally(&mut r);
        let html = qc_report_html(&r);
        assert!(html.contains("&lt;script&gt;"));
        assert!(!html.contains("<script>"));
        assert_eq!(r.verdict, "fail");
    }

    #[test]
    fn unknown_action_refused() {
        let req = QcRequest { action: "bogus".into(), source: Some("/etc/hostname".into()), ..Default::default() };
        let e = run_qc(&req).unwrap_err();
        assert_eq!(e.mcp_kind(), "input");
    }
}
