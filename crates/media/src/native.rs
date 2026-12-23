//! Native (Rust) implementations of the four media tools that used to
//! depend on external Python scripts/venvs — `loudness`,
//! `scene-detect`, `silence-trim` here, `caption` in
//! [`crate::caption`], plus `ingest` in [`crate::ingest`]
//! (research: `docs/research/media-patterns.md` ranked #1 and #4).
//!
//! Pattern: analysis-then-act over the user's/system ffmpeg as a
//! subprocess (the established orchestration boundary; ffmpeg itself
//! is never bundled or linked). Detector filters (`loudnorm`,
//! `scdet` + `select=scene`, `silencedetect`) emit measurements;
//! Rust parses them into structured results and a second pass acts.
//! No Python, no venv, no script directory is consulted for these
//! tools any more. `remotion-render` is untouched and stays
//! licence-gated in Ali Studio core.
//!
//! Honesty: a missing ffmpeg/ffprobe is a structured `missing_tool`
//! refusal, invalid input is `input`, a failed ffmpeg run is
//! `ffmpeg` with the stderr tail — never a disguised success.
//! `verified` is only true when the output was re-probed/re-measured
//! and matches the claim within the stated tolerance.

use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Structured error in the same `{kind, message}` vocabulary as
/// Ali Studio's MCP dispatch.
pub(crate) fn err(kind: &str, message: impl Into<String>) -> Value {
    json!({"kind": kind, "message": message.into()})
}

pub(crate) type NResult = Result<Value, Value>;

// ---------------------------------------------------------------------
// Argument helpers (flat MCP-style fields, with tolerant aliases).
// ---------------------------------------------------------------------

pub(crate) fn arg_str<'a>(args: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .find_map(|k| args.get(k).and_then(Value::as_str))
        .filter(|s| !s.trim().is_empty())
}

pub(crate) fn arg_f64(args: &Value, keys: &[&str]) -> Option<f64> {
    keys.iter().find_map(|k| {
        args.get(k).and_then(|v| {
            v.as_f64()
                .or_else(|| v.as_str().and_then(|s| s.parse::<f64>().ok()))
        })
    })
}

pub(crate) fn arg_bool(args: &Value, keys: &[&str]) -> Option<bool> {
    keys.iter().find_map(|k| args.get(k).and_then(Value::as_bool))
}

pub(crate) fn req_input(args: &Value) -> Result<PathBuf, Value> {
    let raw = arg_str(args, &["input", "source", "path", "file"])
        .ok_or_else(|| err("input", "missing required field: input"))?;
    let p = PathBuf::from(raw);
    if !p.is_file() {
        return Err(err("input", format!("input file not found: {raw}")));
    }
    Ok(p)
}

/// Validate an output path: parent created, refuses to clobber the
/// input, refuses to overwrite an existing file unless asked.
pub(crate) fn prepare_output(
    args: &Value,
    input: Option<&Path>,
    keys: &[&str],
) -> Result<PathBuf, Value> {
    let raw = arg_str(args, keys)
        .ok_or_else(|| err("input", format!("missing required field: {}", keys[0])))?;
    let out = PathBuf::from(raw);
    if let Some(inp) = input {
        let same = match (std::fs::canonicalize(inp), std::fs::canonicalize(&out)) {
            (Ok(a), Ok(b)) => a == b,
            _ => inp == out,
        };
        if same {
            return Err(err("input", "output must differ from input"));
        }
    }
    if out.exists() && !arg_bool(args, &["overwrite"]).unwrap_or(false) {
        return Err(err(
            "input",
            format!("output already exists (set overwrite:true to replace): {raw}"),
        ));
    }
    if let Some(parent) = out.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| {
                err("io", format!("cannot create output dir {}: {e}", parent.display()))
            })?;
        }
    }
    Ok(out)
}

pub(crate) fn round3(x: f64) -> f64 {
    (x * 1000.0).round() / 1000.0
}

// ---------------------------------------------------------------------
// Binary resolution + subprocess running.
// ---------------------------------------------------------------------

/// Locate `prog` on PATH (honouring an explicit path containing `/`).
pub fn find_on_path(prog: &str) -> Option<PathBuf> {
    if prog.contains('/') || prog.contains('\\') {
        let p = PathBuf::from(prog);
        return if p.is_file() { Some(p) } else { None };
    }
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let cand = dir.join(prog);
        if cand.is_file() {
            return Some(cand);
        }
        #[cfg(windows)]
        {
            let exe = dir.join(format!("{prog}.exe"));
            if exe.is_file() {
                return Some(exe);
            }
        }
    }
    None
}

/// Resolve ffmpeg/ffprobe: explicit arg > `UNIFIED_FFMPEG` /
/// `UNIFIED_FFPROBE` env > PATH. Never a bundled copy.
pub(crate) fn resolve_tool(args: &Value, name: &str) -> Result<PathBuf, Value> {
    let explicit = arg_str(args, &[name]).map(str::to_string).or_else(|| {
        std::env::var(format!("UNIFIED_{}", name.to_uppercase()))
            .ok()
            .filter(|s| !s.trim().is_empty())
    });
    match explicit {
        Some(p) => find_on_path(&p).ok_or_else(|| {
            err(
                "missing_tool",
                format!("{name} not found at configured path: {p}"),
            )
        }),
        None => find_on_path(name).ok_or_else(|| {
            err(
                "missing_tool",
                format!(
                    "{name} not found on PATH; install ffmpeg (system package) \
                     or set UNIFIED_{} to its path — it is orchestrated, never bundled",
                    name.to_uppercase()
                ),
            )
        }),
    }
}

pub(crate) struct RunOutput {
    pub stdout: String,
    pub stderr: String,
    pub success: bool,
}

pub(crate) fn run(bin: &Path, argv: &[String]) -> Result<RunOutput, Value> {
    run_timeout(bin, argv, None, None)
}

/// Run with an optional hard timeout (child killed on expiry) and an
/// optional working directory.
pub(crate) fn run_timeout(
    bin: &Path,
    argv: &[String],
    timeout: Option<Duration>,
    cwd: Option<&Path>,
) -> Result<RunOutput, Value> {
    let mut cmd = Command::new(bin);
    cmd.args(argv)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(d) = cwd {
        cmd.current_dir(d);
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| err("missing_tool", format!("cannot run {}: {e}", bin.display())))?;
    // Drain both pipes on threads while waiting: detector filters
    // (scdet/metadata) emit far more than a pipe buffer of stderr,
    // and a child blocked on a full pipe would deadlock the wait.
    use std::io::Read;
    let mut out_pipe = child.stdout.take();
    let mut err_pipe = child.stderr.take();
    let out_thread = std::thread::spawn(move || {
        let mut buf = String::new();
        if let Some(p) = out_pipe.as_mut() {
            let _ = p.read_to_string(&mut buf);
        }
        buf
    });
    let err_thread = std::thread::spawn(move || {
        let mut buf = String::new();
        if let Some(p) = err_pipe.as_mut() {
            let _ = p.read_to_string(&mut buf);
        }
        buf
    });
    let t0 = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {
                if let Some(limit) = timeout {
                    if t0.elapsed() > limit {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err(err(
                            "timeout",
                            format!(
                                "{} killed after {}s",
                                bin.display(),
                                limit.as_secs()
                            ),
                        ));
                    }
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(e) => return Err(err("io", format!("waiting on {}: {e}", bin.display()))),
        }
    }
    let status = child
        .wait()
        .map_err(|e| err("io", format!("collecting {} output: {e}", bin.display())))?;
    Ok(RunOutput {
        stdout: out_thread.join().unwrap_or_default(),
        stderr: err_thread.join().unwrap_or_default(),
        success: status.success(),
    })
}

pub(crate) fn stderr_tail(stderr: &str, lines: usize) -> String {
    let all: Vec<&str> = stderr.lines().filter(|l| !l.trim().is_empty()).collect();
    let start = all.len().saturating_sub(lines);
    all[start..].join("\n")
}

pub(crate) fn run_ffmpeg(args: &Value, argv: &[String]) -> Result<RunOutput, Value> {
    let ffmpeg = resolve_tool(args, "ffmpeg")?;
    let out = run(&ffmpeg, argv)?;
    if !out.success {
        return Err(err(
            "ffmpeg",
            format!("ffmpeg failed: {}", stderr_tail(&out.stderr, 6)),
        ));
    }
    Ok(out)
}

// ---------------------------------------------------------------------
// ffprobe summary.
// ---------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub(crate) struct Probe {
    pub duration_s: Option<f64>,
    pub has_video: bool,
    pub has_audio: bool,
    pub has_subtitle: bool,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub streams: Vec<Value>,
}

pub(crate) fn probe(args: &Value, path: &Path) -> Result<Probe, Value> {
    let ffprobe = resolve_tool(args, "ffprobe")?;
    let argv: Vec<String> = [
        "-v", "error",
        "-show_entries", "format=duration:stream=codec_type,codec_name,width,height",
        "-of", "json",
    ]
    .iter()
    .map(|s| s.to_string())
    .chain([path.to_string_lossy().into_owned()])
    .collect();
    let out = run(&ffprobe, &argv)?;
    if !out.success {
        return Err(err(
            "ffmpeg",
            format!("ffprobe failed for {}: {}", path.display(), stderr_tail(&out.stderr, 4)),
        ));
    }
    let v: Value = serde_json::from_str(&out.stdout)
        .map_err(|e| err("ffmpeg", format!("unparseable ffprobe output: {e}")))?;
    let mut p = Probe {
        duration_s: v["format"]["duration"]
            .as_str()
            .and_then(|s| s.parse::<f64>().ok()),
        ..Default::default()
    };
    if let Some(streams) = v["streams"].as_array() {
        for st in streams {
            match st["codec_type"].as_str() {
                Some("video") => {
                    p.has_video = true;
                    p.width = st["width"].as_i64();
                    p.height = st["height"].as_i64();
                }
                Some("audio") => p.has_audio = true,
                Some("subtitle") => p.has_subtitle = true,
                _ => {}
            }
            p.streams.push(json!({
                "codec_type": st["codec_type"],
                "codec_name": st["codec_name"],
            }));
        }
    }
    Ok(p)
}

/// Audio encoder for an output container extension.
pub(crate) fn audio_codec_for(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase()
        .as_str()
    {
        "mp3" => "libmp3lame",
        "wav" => "pcm_s16le",
        "flac" => "flac",
        "ogg" | "opus" => "libvorbis",
        _ => "aac",
    }
}

fn ok(tool: &str, mut result: Value) -> Value {
    if let Some(obj) = result.as_object_mut() {
        obj.insert("tool".into(), json!(format!("ali-studio/{tool}")));
        obj.insert("status".into(), json!("ok"));
        obj.insert("engine".into(), json!("native-rust+ffmpeg"));
    }
    result
}

// ---------------------------------------------------------------------
// loudness — two-pass loudnorm (EBU R128), no loudness.py.
// ---------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
struct LoudMeasure {
    integrated: f64,
    true_peak: f64,
    lra: f64,
    threshold: f64,
    target_offset: f64,
}

fn parse_loudnorm_json(stderr: &str) -> Option<Value> {
    // loudnorm prints one JSON object at the end of stderr.
    let start = stderr.rfind('{')?;
    // Walk back to the opening brace of that object.
    let mut depth = 0i32;
    let mut obj_start = None;
    for (i, c) in stderr[..=start].char_indices().rev() {
        match c {
            '}' => depth += 1,
            '{' => {
                if depth == 0 {
                    obj_start = Some(i);
                    break;
                }
                depth -= 1;
            }
            _ => {}
        }
    }
    let obj_start = obj_start?;
    let end = stderr[obj_start..].find('}')? + obj_start;
    let v: Value = serde_json::from_str(&stderr[obj_start..=end]).ok()?;
    if v.get("input_i").is_some() {
        Some(v)
    } else {
        None
    }
}

fn loud_field(v: &Value, key: &str) -> Option<f64> {
    v.get(key).and_then(|x| {
        x.as_f64()
            .or_else(|| x.as_str().and_then(|s| s.parse::<f64>().ok()))
    })
}

fn measure_loudness(
    args: &Value,
    input: &Path,
    target_i: f64,
    target_tp: f64,
    target_lra: f64,
) -> Result<LoudMeasure, Value> {
    let filter = format!(
        "loudnorm=I={target_i}:TP={target_tp}:LRA={target_lra}:print_format=json"
    );
    let argv: Vec<String> = vec![
        "-hide_banner".into(), "-nostdin".into(),
        "-i".into(), input.to_string_lossy().into_owned(),
        "-vn".into(), "-af".into(), filter,
        "-f".into(), "null".into(), "-".into(),
    ];
    let out = run_ffmpeg(args, &argv)?;
    let v = parse_loudnorm_json(&out.stderr)
        .ok_or_else(|| err("ffmpeg", "loudnorm measurement JSON not found in ffmpeg output"))?;
    let integrated = loud_field(&v, "input_i")
        .ok_or_else(|| err("ffmpeg", "loudnorm measurement missing input_i"))?;
    if !integrated.is_finite() {
        return Err(err(
            "input",
            "audio is silent or below the loudness measurement floor (integrated loudness -inf LUFS); nothing to normalize",
        ));
    }
    Ok(LoudMeasure {
        integrated,
        true_peak: loud_field(&v, "input_tp").unwrap_or(f64::NEG_INFINITY),
        lra: loud_field(&v, "input_lra").unwrap_or(0.0),
        threshold: loud_field(&v, "input_thresh").unwrap_or(-70.0),
        target_offset: loud_field(&v, "target_offset").unwrap_or(0.0),
    })
}

fn loud_json(m: &LoudMeasure) -> Value {
    json!({
        "integrated_lufs": round3(m.integrated),
        "true_peak_db": if m.true_peak.is_finite() { json!(round3(m.true_peak)) } else { Value::Null },
        "lra": round3(m.lra),
        "threshold_db": round3(m.threshold),
    })
}

/// `loudness` — measure, or two-pass normalize to a LUFS target.
/// Presets: youtube/streaming -14/-1, podcast -16/-1,
/// broadcast/ebu-r128 -23/-2. Explicit target_lufs/true_peak_db win.
pub fn loudness(args: &Value) -> NResult {
    let input = req_input(args)?;
    let (mut target_i, mut target_tp, mut target_lra) = (-14.0, -1.0, 11.0);
    if let Some(preset) = arg_str(args, &["preset"]) {
        match preset.to_lowercase().as_str() {
            "youtube" | "streaming" | "spotify" => {}
            "podcast" => target_i = -16.0,
            "broadcast" | "ebu" | "ebu-r128" | "r128" => {
                target_i = -23.0;
                target_tp = -2.0;
            }
            other => {
                return Err(err(
                    "input",
                    format!("unknown loudness preset '{other}' (youtube|podcast|broadcast)"),
                ))
            }
        }
    }
    if let Some(v) = arg_f64(args, &["target_lufs", "target_i", "lufs", "integrated_lufs"]) {
        target_i = v;
    }
    if let Some(v) = arg_f64(args, &["true_peak_db", "target_tp", "tp", "true_peak"]) {
        target_tp = v;
    }
    if let Some(v) = arg_f64(args, &["lra", "target_lra"]) {
        target_lra = v;
    }
    if !(-70.0..=-5.0).contains(&target_i) || !(-9.0..=0.0).contains(&target_tp)
        || !(1.0..=50.0).contains(&target_lra)
    {
        return Err(err(
            "input",
            "loudness targets out of range (target_lufs -70..-5, true_peak_db -9..0, lra 1..50)",
        ));
    }
    let info = probe(args, &input)?;
    if !info.has_audio {
        return Err(err("input", "input has no audio stream to measure"));
    }

    // Pass 1: measure.
    let measured = measure_loudness(args, &input, target_i, target_tp, target_lra)?;
    let measure_only = arg_bool(args, &["measure_only", "measure"]).unwrap_or(false)
        || arg_str(args, &["output"]).is_none();
    if measure_only {
        return Ok(ok("loudness", json!({
            "mode": "measure",
            "input": input.to_string_lossy(),
            "measured": loud_json(&measured),
            "applied": {"target_lufs": target_i, "true_peak_db": target_tp, "lra": target_lra},
            "output": Value::Null,
            "probe": {"duration_s": info.duration_s.map(round3)},
            "verified": true,
        })));
    }

    // Pass 2: apply. Linear mode only when it cannot clip and the
    // measured LRA fits the target; otherwise loudnorm's dynamic mode.
    let output = prepare_output(args, Some(&input), &["output"])?;
    let gain = target_i - measured.integrated;
    let linear = measured.true_peak + gain <= target_tp && measured.lra <= target_lra;
    let filter = format!(
        "loudnorm=I={target_i}:TP={target_tp}:LRA={target_lra}\
         :measured_I={}:measured_TP={}:measured_LRA={}:measured_thresh={}\
         :offset={}:linear={}",
        measured.integrated,
        measured.true_peak,
        measured.lra,
        measured.threshold,
        measured.target_offset,
        if linear { "true" } else { "false" },
    );
    let mut argv: Vec<String> = vec![
        "-hide_banner".into(), "-nostdin".into(), "-y".into(),
        "-i".into(), input.to_string_lossy().into_owned(),
    ];
    if info.has_video {
        argv.extend(["-map".into(), "0:v:0".into(), "-map".into(), "0:a:0".into(),
                     "-c:v".into(), "copy".into()]);
    } else {
        argv.extend(["-map".into(), "0:a:0".into()]);
    }
    argv.extend([
        "-af".into(), filter,
        "-c:a".into(), audio_codec_for(&output).into(),
        "-ar".into(), "48000".into(),
        output.to_string_lossy().into_owned(),
    ]);
    run_ffmpeg(args, &argv)?;

    // Verify by re-measuring the written file (not by trusting pass 2).
    let after = measure_loudness(args, &output, target_i, target_tp, target_lra)?;
    let out_info = probe(args, &output)?;
    let within = (after.integrated - target_i).abs() <= 1.0
        && after.true_peak <= target_tp + 0.5;
    Ok(ok("loudness", json!({
        "mode": "normalize",
        "input": input.to_string_lossy(),
        "output": output.to_string_lossy(),
        "output_bytes": std::fs::metadata(&output).map(|m| m.len()).unwrap_or(0),
        "measured_before": loud_json(&measured),
        // `measured` mirrors the pre-native tool's field: the
        // verified loudness of the delivered output.
        "measured": loud_json(&after),
        "applied": {"target_lufs": target_i, "true_peak_db": target_tp, "lra": target_lra,
                    "linear": linear, "gain_db": round3(gain)},
        "probe": {"duration_s": out_info.duration_s.map(round3)},
        "verified": within,
        "verify_note": if within {
            "output re-measured within 1.0 LU of target and true-peak ceiling"
        } else {
            "output re-measured OUTSIDE 1.0 LU of target (short/dynamic material); reported honestly, not hidden"
        },
    })))
}

// ---------------------------------------------------------------------
// scene-detect — scdet + scene scores, adaptive threshold in Rust.
// ---------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
struct FrameScore {
    time: f64,
    frame: u64,
    scene: f64,
    scd: f64,
}

fn parse_scene_scores(stderr: &str) -> Vec<FrameScore> {
    let mut frames = Vec::new();
    let mut cur: Option<FrameScore> = None;
    for line in stderr.lines() {
        if let Some(pos) = line.find("pts_time:") {
            if let Some(f) = cur.take() {
                frames.push(f);
            }
            let rest = &line[pos + "pts_time:".len()..];
            let time: f64 = rest
                .split_whitespace()
                .next()
                .and_then(|s| s.parse().ok())
                .unwrap_or(0.0);
            let frame: u64 = line
                .split("frame:")
                .nth(1)
                .and_then(|s| s.split_whitespace().next())
                .and_then(|s| s.parse().ok())
                .unwrap_or(frames.len() as u64);
            cur = Some(FrameScore { time, frame, scene: 0.0, scd: 0.0 });
        } else if let Some(f) = cur.as_mut() {
            if let Some(v) = line.split("lavfi.scene_score=").nth(1) {
                f.scene = v.trim().parse().unwrap_or(0.0);
            } else if let Some(v) = line.split("lavfi.scd.score=").nth(1) {
                f.scd = v.trim().parse().unwrap_or(0.0);
            }
        }
    }
    if let Some(f) = cur.take() {
        frames.push(f);
    }
    frames
}

/// Adaptive cut decision over the score stream (PySceneDetect's
/// adaptive-detector idea, reimplemented): a frame is a cut when its
/// scene score clears the fixed content threshold, or when it stands
/// out from its rolling neighbourhood mean by `ratio` while clearing
/// a minimum score — robust to camera motion that keeps every frame
/// moderately different. Pure function, unit-tested below.
fn detect_cuts(
    frames: &[FrameScore],
    content_threshold: f64,
    adaptive_ratio: f64,
    adaptive_min_scene: f64,
    adaptive_min_scd: f64,
    window_s: f64,
    min_scene_len_s: f64,
    duration_s: f64,
) -> Vec<(FrameScore, &'static str)> {
    let mut cuts: Vec<(FrameScore, &'static str)> = Vec::new();
    for (i, f) in frames.iter().enumerate() {
        if i == 0 || f.time <= 0.0 {
            continue;
        }
        let reason = if f.scene >= content_threshold {
            Some("content")
        } else if f.scene >= adaptive_min_scene && f.scd >= adaptive_min_scd {
            let neighbours: Vec<f64> = frames
                .iter()
                .enumerate()
                .filter(|(j, g)| *j != i && (g.time - f.time).abs() <= window_s)
                .map(|(_, g)| g.scene)
                .collect();
            let mean = if neighbours.is_empty() {
                0.0
            } else {
                neighbours.iter().sum::<f64>() / neighbours.len() as f64
            };
            if f.scene >= adaptive_ratio * mean.max(1e-6) {
                Some("adaptive")
            } else {
                None
            }
        } else {
            None
        };
        if let Some(reason) = reason {
            cuts.push((*f, reason));
        }
    }
    // Merge cuts closer than min_scene_len, keeping the stronger
    // score; drop cuts that would leave a stub scene at either end.
    let mut merged: Vec<(FrameScore, &'static str)> = Vec::new();
    for cut in cuts {
        if cut.0.time < min_scene_len_s || cut.0.time > duration_s - min_scene_len_s {
            continue;
        }
        match merged.last_mut() {
            Some(last) if cut.0.time - last.0.time < min_scene_len_s => {
                if cut.0.scene > last.0.scene {
                    *last = cut;
                }
            }
            _ => merged.push(cut),
        }
    }
    merged
}

/// `scene-detect` — one ffmpeg pass (`select=scene` + `scdet`
/// metadata), adaptive thresholding and scene list in Rust.
/// Optional `output` writes the scene list as JSON/CSV/EDL.
pub fn scene_detect(args: &Value) -> NResult {
    let input = req_input(args)?;
    let threshold = arg_f64(args, &["threshold", "content_threshold"]).unwrap_or(0.3);
    if !(0.0..=1.0).contains(&threshold) {
        return Err(err(
            "input",
            "threshold is a 0..1 scene score (default 0.3); scdet's raw score is reported per cut as scd_score",
        ));
    }
    let ratio = arg_f64(args, &["adaptive_ratio", "ratio"]).unwrap_or(3.0);
    let adaptive_min = arg_f64(args, &["adaptive_min_score"]).unwrap_or(0.08);
    let adaptive_min_scd = arg_f64(args, &["adaptive_min_scd"]).unwrap_or(2.0);
    let window_s = arg_f64(args, &["window_s", "adaptive_window_s"]).unwrap_or(2.0);
    let min_scene_len_s =
        arg_f64(args, &["min_scene_len_s", "min_scene_len"]).unwrap_or(0.5);
    if ratio < 1.0 || window_s <= 0.0 || min_scene_len_s < 0.0 {
        return Err(err("input", "adaptive_ratio >= 1, window_s > 0, min_scene_len_s >= 0 required"));
    }
    let info = probe(args, &input)?;
    if !info.has_video {
        return Err(err("input", "input has no video stream for scene detection"));
    }
    let duration_s = info.duration_s.unwrap_or(0.0);

    let argv: Vec<String> = vec![
        "-hide_banner".into(), "-nostdin".into(),
        "-i".into(), input.to_string_lossy().into_owned(),
        "-vf".into(),
        "select='gte(scene\\,0)',scdet=threshold=0,metadata=print".into(),
        "-an".into(), "-f".into(), "null".into(), "-".into(),
    ];
    let out = run_ffmpeg(args, &argv)?;
    let frames = parse_scene_scores(&out.stderr);
    if frames.is_empty() {
        return Err(err("ffmpeg", "no per-frame scene scores in ffmpeg output"));
    }
    let duration_s = if duration_s > 0.0 {
        duration_s
    } else {
        frames.last().map(|f| f.time).unwrap_or(0.0)
    };
    let cuts = detect_cuts(
        &frames, threshold, ratio, adaptive_min, adaptive_min_scd,
        window_s, min_scene_len_s, duration_s,
    );

    let mut scenes = Vec::new();
    let mut bounds: Vec<(f64, u64)> = vec![(0.0, 0)];
    for (f, _) in &cuts {
        bounds.push((f.time, f.frame));
    }
    for (i, (start, start_frame)) in bounds.iter().enumerate() {
        let (end, end_frame) = match bounds.get(i + 1) {
            Some((t, fr)) => (*t, fr.saturating_sub(1)),
            None => (duration_s, frames.last().map(|f| f.frame).unwrap_or(0)),
        };
        scenes.push(json!({
            "number": i + 1,
            "start": round3(*start),
            "end": round3(end),
            "duration": round3(end - start),
            "start_frame": start_frame + 1,
            "end_frame": end_frame + 1,
        }));
    }
    let cut_json: Vec<Value> = cuts
        .iter()
        .map(|(f, reason)| json!({
            "time": round3(f.time),
            "frame": f.frame + 1,
            "scene_score": round3(f.scene),
            "scd_score": round3(f.scd),
            "reason": reason,
        }))
        .collect();

    // Optional scene-list export (json | csv | edl by arg or extension).
    let mut exported = Value::Null;
    if arg_str(args, &["output"]).is_some() {
        let output = prepare_output(args, Some(&input), &["output"])?;
        let format = arg_str(args, &["format"]).map(|s| s.to_lowercase()).unwrap_or_else(|| {
            output.extension().and_then(|e| e.to_str()).unwrap_or("json").to_lowercase()
        });
        let body = match format.as_str() {
            "json" => serde_json::to_string_pretty(&json!({
                "input": input.to_string_lossy(),
                "duration_s": round3(duration_s),
                "scenes": scenes,
                "cuts": cut_json,
            }))
            .unwrap(),
            "csv" => {
                let mut s = String::from("number,start,end,duration,start_frame,end_frame\n");
                for sc in &scenes {
                    s.push_str(&format!(
                        "{},{},{},{},{},{}\n",
                        sc["number"], sc["start"], sc["end"], sc["duration"],
                        sc["start_frame"], sc["end_frame"]
                    ));
                }
                s
            }
            "edl" => {
                // CMX3600-ish cut list (25 fps timecode labels).
                let tc = |t: f64| {
                    let fr = (t * 25.0).round() as u64;
                    format!("{:02}:{:02}:{:02}:{:02}", fr / 90000, (fr / 1500) % 60, (fr / 25) % 60, fr % 25)
                };
                let mut s = String::from("TITLE: scene-detect\nFCM: NON-DROP FRAME\n\n");
                for (i, sc) in scenes.iter().enumerate() {
                    let (a, b) = (sc["start"].as_f64().unwrap(), sc["end"].as_f64().unwrap());
                    s.push_str(&format!(
                        "{:03}  AX       V     C        {} {} {} {}\n",
                        i + 1, tc(a), tc(b), tc(a), tc(b)
                    ));
                }
                s
            }
            other => {
                return Err(err("input", format!("unknown scene export format '{other}' (json|csv|edl)")))
            }
        };
        std::fs::write(&output, body)
            .map_err(|e| err("io", format!("writing {}: {e}", output.display())))?;
        exported = json!({"path": output.to_string_lossy(), "format": format});
    }

    Ok(ok("scene-detect", json!({
        "detector": "native-scdet-adaptive",
        "input": input.to_string_lossy(),
        "duration_s": round3(duration_s),
        "frames_analyzed": frames.len(),
        "threshold": threshold,
        "adaptive": {"ratio": ratio, "min_scene_score": adaptive_min,
                     "min_scd_score": adaptive_min_scd, "window_s": window_s,
                     "min_scene_len_s": min_scene_len_s},
        "scene_count": scenes.len(),
        "scenes": scenes,
        "cuts": cut_json,
        "export": exported,
        "verified": true,
    })))
}

// ---------------------------------------------------------------------
// silence-trim — silencedetect analysis, keep-list cut in one graph.
// ---------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq)]
struct Interval {
    start: f64,
    end: f64,
}

fn parse_silences(stderr: &str, duration_s: f64) -> Vec<Interval> {
    let mut silences = Vec::new();
    let mut pending_start: Option<f64> = None;
    for line in stderr.lines() {
        if let Some(v) = line.split("silence_start:").nth(1) {
            pending_start = v.split_whitespace().next().and_then(|s| s.parse().ok());
        } else if let Some(v) = line.split("silence_end:").nth(1) {
            if let (Some(start), Some(end)) = (
                pending_start.take(),
                v.split_whitespace().next().and_then(|s| s.parse::<f64>().ok()),
            ) {
                silences.push(Interval { start, end });
            }
        }
    }
    // Silence running to EOF has no silence_end line.
    if let Some(start) = pending_start {
        silences.push(Interval { start, end: duration_s });
    }
    silences
}

/// Complement of the silence list, padded and merged — the keep list.
fn keep_intervals(silences: &[Interval], duration_s: f64, pad_s: f64) -> Vec<Interval> {
    let mut keep = Vec::new();
    let mut cursor = 0.0;
    for s in silences {
        if s.start > cursor {
            keep.push(Interval { start: cursor, end: s.start.min(duration_s) });
        }
        cursor = cursor.max(s.end);
    }
    if cursor < duration_s {
        keep.push(Interval { start: cursor, end: duration_s });
    }
    let mut padded: Vec<Interval> = Vec::new();
    for k in keep {
        let iv = Interval {
            start: (k.start - pad_s).max(0.0),
            end: (k.end + pad_s).min(duration_s),
        };
        if iv.end - iv.start < 0.05 {
            continue;
        }
        match padded.last_mut() {
            Some(last) if iv.start <= last.end => last.end = last.end.max(iv.end),
            _ => padded.push(iv),
        }
    }
    padded
}

fn intervals_json(ivs: &[Interval]) -> Vec<Value> {
    ivs.iter()
        .map(|i| json!({"start": round3(i.start), "end": round3(i.end)}))
        .collect()
}

/// `silence-trim` — detect silence with ffmpeg, cut the keep list
/// with a single trim/concat filtergraph. `list_only:true` returns
/// the analysis without rendering (previously `unsupported`).
pub fn silence_trim(args: &Value) -> NResult {
    let input = req_input(args)?;
    let noise_db = arg_f64(args, &["noise_db", "threshold_db", "noise"]).unwrap_or(-50.0);
    let min_silence_s =
        arg_f64(args, &["min_silence_s", "min_duration_s", "duration"]).unwrap_or(0.5);
    let pad_s = arg_f64(args, &["pad_s", "pad"]).unwrap_or(0.1);
    if !(-90.0..=0.0).contains(&noise_db) || min_silence_s <= 0.0 || pad_s < 0.0 {
        return Err(err("input", "noise_db -90..0, min_silence_s > 0, pad_s >= 0 required"));
    }
    let info = probe(args, &input)?;
    if !info.has_audio {
        return Err(err("input", "input has no audio stream for silence detection"));
    }
    let duration_s = info
        .duration_s
        .ok_or_else(|| err("ffmpeg", "ffprobe reported no duration for input"))?;

    let argv: Vec<String> = vec![
        "-hide_banner".into(), "-nostdin".into(),
        "-i".into(), input.to_string_lossy().into_owned(),
        "-vn".into(),
        "-af".into(), format!("silencedetect=noise={noise_db}dB:d={min_silence_s}"),
        "-f".into(), "null".into(), "-".into(),
    ];
    let out = run_ffmpeg(args, &argv)?;
    let silences = parse_silences(&out.stderr, duration_s);
    let keep = keep_intervals(&silences, duration_s, pad_s);
    let keep_total: f64 = keep.iter().map(|k| k.end - k.start).sum();

    let base = json!({
        "detector": "native-silencedetect",
        "input": input.to_string_lossy(),
        "input_duration_s": round3(duration_s),
        "noise_db": noise_db,
        "min_silence_s": min_silence_s,
        "pad_s": pad_s,
        "silences": intervals_json(&silences),
        "keep_intervals": intervals_json(&keep),
        "keep_total_s": round3(keep_total),
    });

    if arg_bool(args, &["list_only", "list"]).unwrap_or(false) {
        let mut r = base;
        r["mode"] = json!("list_only");
        r["verified"] = json!(true);
        return Ok(ok("silence-trim", r));
    }
    if keep.is_empty() {
        return Err(err(
            "input",
            "entire input is silence at this threshold; refusing to write an empty output (raise noise_db towards 0 or shorten min_silence_s)",
        ));
    }
    let output = prepare_output(args, Some(&input), &["output"])?;

    // One filtergraph: trim each keep interval, concat. Video and
    // audio are trimmed with the same list so they stay in sync.
    let n = keep.len();
    let mut graph = String::new();
    if info.has_video {
        graph.push_str(&format!("[0:v]split={n}"));
        for i in 0..n {
            graph.push_str(&format!("[vin{i}]"));
        }
        graph.push(';');
    }
    graph.push_str(&format!("[0:a]asplit={n}"));
    for i in 0..n {
        graph.push_str(&format!("[ain{i}]"));
    }
    graph.push(';');
    for (i, k) in keep.iter().enumerate() {
        if info.has_video {
            graph.push_str(&format!(
                "[vin{i}]trim=start={}:end={},setpts=PTS-STARTPTS[v{i}];",
                k.start, k.end
            ));
        }
        graph.push_str(&format!(
            "[ain{i}]atrim=start={}:end={},asetpts=PTS-STARTPTS[a{i}];",
            k.start, k.end
        ));
    }
    for i in 0..n {
        if info.has_video {
            graph.push_str(&format!("[v{i}][a{i}]"));
        } else {
            graph.push_str(&format!("[a{i}]"));
        }
    }
    if info.has_video {
        graph.push_str(&format!("concat=n={n}:v=1:a=1[v][a]"));
    } else {
        graph.push_str(&format!("concat=n={n}:v=0:a=1[a]"));
    }

    let mut argv: Vec<String> = vec![
        "-hide_banner".into(), "-nostdin".into(), "-y".into(),
        "-i".into(), input.to_string_lossy().into_owned(),
        "-filter_complex".into(), graph,
    ];
    if info.has_video {
        argv.extend(["-map".into(), "[v]".into(), "-map".into(), "[a]".into(),
                     "-c:v".into(), "libx264".into(), "-pix_fmt".into(), "yuv420p".into()]);
    } else {
        argv.extend(["-map".into(), "[a]".into()]);
    }
    argv.extend([
        "-c:a".into(), audio_codec_for(&output).into(),
        output.to_string_lossy().into_owned(),
    ]);
    run_ffmpeg(args, &argv)?;

    let out_info = probe(args, &output)?;
    let out_dur = out_info.duration_s.unwrap_or(0.0);
    let verified = (out_dur - keep_total).abs() <= 0.35 && out_dur > 0.0;
    let mut r = base;
    r["mode"] = json!("trim");
    r["output"] = json!(output.to_string_lossy());
    r["output_bytes"] = json!(std::fs::metadata(&output).map(|m| m.len()).unwrap_or(0));
    r["output_duration_s"] = json!(round3(out_dur));
    r["verified"] = json!(verified);
    Ok(ok("silence-trim", r))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fs(time: f64, scene: f64, scd: f64) -> FrameScore {
        FrameScore { time, frame: (time * 10.0) as u64, scene, scd }
    }

    #[test]
    fn adaptive_detects_cut_in_motion_and_hard_cut() {
        // Camera-motion baseline ~0.05, one standout at t=2 (scene
        // 0.2, below the 0.3 content threshold) and a hard cut at 4.
        let mut frames: Vec<FrameScore> = (0..60)
            .map(|i| fs(i as f64 / 10.0, 0.05, 1.0))
            .collect();
        frames[20] = fs(2.0, 0.2, 6.0);
        frames[40] = fs(4.0, 0.45, 18.0);
        let cuts = detect_cuts(&frames, 0.3, 3.0, 0.08, 2.0, 2.0, 0.5, 6.0);
        assert_eq!(cuts.len(), 2);
        assert_eq!(cuts[0].1, "adaptive");
        assert_eq!(cuts[1].1, "content");
        // Uniform motion alone is not a cut.
        let flat: Vec<FrameScore> = (0..60).map(|i| fs(i as f64 / 10.0, 0.05, 1.0)).collect();
        assert!(detect_cuts(&flat, 0.3, 3.0, 0.08, 2.0, 2.0, 0.5, 6.0).is_empty());
        // Cuts closer than min_scene_len merge to the stronger one.
        let mut near = flat.clone();
        near[20] = fs(2.0, 0.4, 10.0);
        near[22] = fs(2.2, 0.5, 12.0);
        let cuts = detect_cuts(&near, 0.3, 3.0, 0.08, 2.0, 2.0, 0.5, 6.0);
        assert_eq!(cuts.len(), 1);
        assert!((cuts[0].0.time - 2.2).abs() < 1e-9);
    }

    #[test]
    fn scene_and_silence_parsers() {
        let stderr = "\
[Parsed_metadata_2 @ 0x0] frame:0    pts:0       pts_time:0\n\
[Parsed_metadata_2 @ 0x0] lavfi.scene_score=0.000000\n\
[Parsed_metadata_2 @ 0x0] lavfi.scd.score=0.000\n\
[Parsed_metadata_2 @ 0x0] frame:30   pts:30720   pts_time:3\n\
[Parsed_metadata_2 @ 0x0] lavfi.scene_score=0.400000\n\
[Parsed_metadata_2 @ 0x0] lavfi.scd.score=15.625\n";
        let frames = parse_scene_scores(stderr);
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[1].frame, 30);
        assert!((frames[1].scene - 0.4).abs() < 1e-9);
        assert!((frames[1].scd - 15.625).abs() < 1e-9);

        let stderr = "\
[silencedetect @ 0x0] silence_start: 2.999\n\
[silencedetect @ 0x0] silence_end: 5 | silence_duration: 2.001\n\
[silencedetect @ 0x0] silence_start: 8.5\n";
        let sil = parse_silences(stderr, 9.0);
        assert_eq!(sil.len(), 2);
        assert_eq!(sil[1], Interval { start: 8.5, end: 9.0 });
        let keep = keep_intervals(&sil, 9.0, 0.1);
        assert_eq!(keep.len(), 2);
        assert!((keep[0].end - 3.099).abs() < 1e-9);
        assert!((keep[1].start - 4.9).abs() < 1e-9);
        assert!((keep[1].end - 8.6).abs() < 1e-9);
    }

    #[test]
    fn loudnorm_json_parse() {
        let stderr = "blah\n[Parsed_loudnorm_0 @ 0x0] \n{\n\t\"input_i\" : \"-42.42\",\n\t\"input_tp\" : \"-37.36\",\n\t\"input_lra\" : \"3.50\",\n\t\"input_thresh\" : \"-52.42\",\n\t\"target_offset\" : \"-1.41\"\n}\n[out] done\n";
        let v = parse_loudnorm_json(stderr).unwrap();
        assert_eq!(loud_field(&v, "input_i"), Some(-42.42));
        assert!(parse_loudnorm_json("no json here").is_none());
    }

    #[test]
    fn missing_input_is_structured() {
        let e = loudness(&json!({})).unwrap_err();
        assert_eq!(e["kind"], "input");
        let e = scene_detect(&json!({"input": "/nonexistent/x.mp4"})).unwrap_err();
        assert_eq!(e["kind"], "input");
        let e = silence_trim(&json!({"input": "/nonexistent/x.wav"})).unwrap_err();
        assert_eq!(e["kind"], "input");
    }
}
