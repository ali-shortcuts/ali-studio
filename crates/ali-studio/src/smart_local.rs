//! Smart-local round (2026-12-15): deterministic, local-only
//! "smart" tools. NO model weights, NO AI/ML inference anywhere in
//! this module — every result is arithmetic over measured signals
//! (ffmpeg scene scores, silence detection, waveform RMS, frame
//! pixels) or caller-supplied data (face boxes, word timings), and
//! is labelled `deterministic` in its result so nobody mistakes a
//! rule for a model:
//!
//! 1. Contact sheet + scene thumbnail strip (ffmpeg thumbnails
//!    tiled into one PNG, timestamps burned when a font is found).
//! 2. Duplicate / similar clip detection via 64-bit dHash
//!    perceptual hashes of sampled frames, computed in Rust.
//! 3. Auto chapters from scene cuts that land near silence ends.
//! 4. Highlight reel: fixed-weight scoring of loudness RMS,
//!    scene-change density and caller face-box presence.
//! 5. Silence / filler-word removal from caller word timings
//!    (English + Persian filler lists; timings are never invented —
//!    without a transcript this refuses by name).

use crate::driver_common::{check_input_output, ffprobe_duration, DriverError};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const LABEL: &str =
    "deterministic local rules over measured signals (no AI model, no weights)";

type Result<T> = std::result::Result<T, DriverError>;

fn run_bin(cmd: &str, args: &[String]) -> Result<(i32, Vec<u8>, String)> {
    let out = std::process::Command::new(cmd)
        .args(args)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .map_err(|e| DriverError::MissingTool(format!("failed to spawn {cmd}: {e}")))?;
    Ok((
        out.status.code().unwrap_or(-1),
        out.stdout,
        String::from_utf8_lossy(&out.stderr).into_owned(),
    ))
}

fn ffmpeg_ok(args: &[String], what: &str) -> Result<Vec<u8>> {
    let (code, stdout, stderr) = run_bin("ffmpeg", args)?;
    if code != 0 {
        let tail: String = stderr.chars().rev().take(600).collect::<String>()
            .chars().rev().collect();
        return Err(DriverError::FfmpegError(format!(
            "ffmpeg {what} exit {code}: {tail}"
        )));
    }
    Ok(stdout)
}

fn s(v: &str) -> String {
    v.to_string()
}

/// Probe (duration_ms, width, height, has_audio) via ffprobe JSON.
pub fn probe_av(path: &Path) -> Result<(u64, u32, u32, bool)> {
    if !path.is_file() {
        return Err(DriverError::Input(format!(
            "input not found: {}",
            path.display()
        )));
    }
    let report = crate::probe_sync(&path.to_path_buf())
        .map_err(|e| DriverError::FfmpegError(format!("probe {}: {e}", path.display())))?;
    Ok((
        (report.duration_s * 1000.0).round() as u64,
        report.width.unwrap_or(0),
        report.height.unwrap_or(0),
        report.audio_codec.is_some(),
    ))
}

// ---------------------------------------------------------------------------
// Measured signal extraction: scene cuts + silence intervals
// ---------------------------------------------------------------------------

/// Scene-cut times (ms) from ffmpeg's scene score. Threshold
/// 0.05..=0.95 (ffmpeg `gt(scene,t)`); 0.4 is the usual default.
pub fn scene_times(path: &Path, threshold: f64) -> Result<Vec<u64>> {
    if !(0.05..=0.95).contains(&threshold) {
        return Err(DriverError::Input(format!(
            "scene threshold {threshold} out of range 0.05..=0.95"
        )));
    }
    let vf = format!(
        "select='gt(scene,{threshold:.3})',metadata=print:key=lavfi.scene_score"
    );
    let args = vec![
        s("-v"), s("info"), s("-i"), path.to_string_lossy().into_owned(),
        s("-vf"), vf, s("-an"), s("-f"), s("null"), s("-"),
    ];
    let (code, _out, stderr) = run_bin("ffmpeg", &args)?;
    if code != 0 {
        return Err(DriverError::FfmpegError(format!(
            "ffmpeg scene detect exit {code} on {}",
            path.display()
        )));
    }
    Ok(parse_scene_times(&stderr))
}

/// Parse `pts_time:` values from metadata=print stderr.
pub fn parse_scene_times(stderr: &str) -> Vec<u64> {
    let mut times = Vec::new();
    for line in stderr.lines() {
        if let Some(idx) = line.find("pts_time:") {
            let rest = &line[idx + "pts_time:".len()..];
            let num: String = rest
                .chars()
                .take_while(|c| c.is_ascii_digit() || *c == '.')
                .collect();
            if let Ok(sec) = num.parse::<f64>() {
                if sec > 0.0 {
                    times.push((sec * 1000.0).round() as u64);
                }
            }
        }
    }
    times.sort_unstable();
    times.dedup();
    times
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Interval {
    pub start_ms: u64,
    pub end_ms: u64,
}

/// Silence intervals from ffmpeg `silencedetect`.
pub fn silence_intervals(
    path: &Path,
    noise_db: f64,
    min_silence_ms: u64,
) -> Result<Vec<Interval>> {
    if !(-80.0..=-5.0).contains(&noise_db) {
        return Err(DriverError::Input(format!(
            "silence noise_db {noise_db} out of range -80..=-5"
        )));
    }
    let af = format!(
        "silencedetect=noise={noise_db:.1}dB:d={:.3}",
        min_silence_ms as f64 / 1000.0
    );
    let args = vec![
        s("-v"), s("info"), s("-i"), path.to_string_lossy().into_owned(),
        s("-vn"), s("-af"), af, s("-f"), s("null"), s("-"),
    ];
    let (code, _out, stderr) = run_bin("ffmpeg", &args)?;
    if code != 0 {
        return Err(DriverError::FfmpegError(format!(
            "ffmpeg silencedetect exit {code} on {} (no audio stream?)",
            path.display()
        )));
    }
    let duration_ms = (ffprobe_duration(path, 30)? * 1000.0).round() as u64;
    Ok(parse_silence(&stderr, duration_ms))
}

/// Parse silencedetect stderr; an open silence at EOF closes at
/// `duration_ms`.
pub fn parse_silence(stderr: &str, duration_ms: u64) -> Vec<Interval> {
    let mut out = Vec::new();
    let mut start: Option<u64> = None;
    for line in stderr.lines() {
        if let Some(idx) = line.find("silence_start:") {
            let rest = line[idx + "silence_start:".len()..].trim();
            if let Ok(sec) = rest.split_whitespace().next().unwrap_or("").parse::<f64>() {
                start = Some((sec.max(0.0) * 1000.0).round() as u64);
            }
        } else if let Some(idx) = line.find("silence_end:") {
            let rest = line[idx + "silence_end:".len()..].trim();
            if let Ok(sec) = rest.split_whitespace().next().unwrap_or("").parse::<f64>() {
                if let Some(st) = start.take() {
                    let en = (sec.max(0.0) * 1000.0).round() as u64;
                    if en > st {
                        out.push(Interval { start_ms: st, end_ms: en });
                    }
                }
            }
        }
    }
    if let Some(st) = start {
        if duration_ms > st {
            out.push(Interval { start_ms: st, end_ms: duration_ms });
        }
    }
    out
}

// ---------------------------------------------------------------------------
// 1. Contact sheet / scene thumbnail strip
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContactSheetRequest {
    pub source: String,
    pub output: String,
    /// "interval" (evenly spaced) | "scenes" (one thumb per scene)
    #[serde(default = "default_mode")]
    pub mode: String,
    /// interval mode: number of thumbnails (1..=100)
    #[serde(default = "default_count")]
    pub count: u32,
    /// grid columns (1..=20); scenes mode with cols=0 = single row strip
    #[serde(default = "default_cols")]
    pub cols: u32,
    #[serde(default = "default_thumb_w")]
    pub thumb_width: u32,
    #[serde(default = "default_threshold")]
    pub scene_threshold: f64,
    #[serde(default = "default_true")]
    pub timestamps: bool,
    /// Caller font for timestamp burn; None = search bundled/system.
    #[serde(default)]
    pub font_path: Option<String>,
}

fn default_mode() -> String { s("interval") }
fn default_count() -> u32 { 12 }
fn default_cols() -> u32 { 4 }
fn default_thumb_w() -> u32 { 320 }
fn default_threshold() -> f64 { 0.4 }
fn default_true() -> bool { true }

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContactSheetResult {
    pub path: String,
    pub mode: String,
    pub tiles: u32,
    pub cols: u32,
    pub rows: u32,
    pub width: u32,
    pub height: u32,
    pub times_ms: Vec<u64>,
    pub timestamps_burned: bool,
    pub label: String,
}

/// Evenly spaced sample times centred in each slice.
pub fn interval_times(duration_ms: u64, count: u32) -> Vec<u64> {
    if count == 0 || duration_ms == 0 {
        return Vec::new();
    }
    (0..count)
        .map(|i| ((2 * i as u64 + 1) * duration_ms) / (2 * count as u64))
        .collect()
}

fn find_font(caller: &Option<String>) -> Option<PathBuf> {
    if let Some(p) = caller {
        let p = PathBuf::from(p);
        return if p.is_file() { Some(p) } else { None };
    }
    // Bundled Liberation Sans (UI crate assets) relative to exe / cwd, then
    // common system fonts. Absence is labelled, never faked.
    let candidates = [
        "crates/ali-studio/assets/LiberationSans-Regular.ttf",
        "assets/LiberationSans-Regular.ttf",
        "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
        "C:\\Windows\\Fonts\\arial.ttf",
    ];
    candidates.iter().map(PathBuf::from).find(|p| p.is_file())
}

fn fmt_ts(ms: u64) -> String {
    let sec = ms / 1000;
    format!("{}:{:02}:{:02}", sec / 3600, (sec / 60) % 60, sec % 60)
}

pub fn contact_sheet(req: &ContactSheetRequest) -> Result<ContactSheetResult> {
    let source = Path::new(&req.source);
    let output = Path::new(&req.output);
    check_input_output(source, output)?;
    if req.mode != "interval" && req.mode != "scenes" {
        return Err(DriverError::Input(format!(
            "contact-sheet mode {:?} unknown (want interval|scenes)",
            req.mode
        )));
    }
    if !(64..=960).contains(&req.thumb_width) {
        return Err(DriverError::Input(format!(
            "thumb_width {} out of range 64..=960",
            req.thumb_width
        )));
    }
    let (duration_ms, vw, vh, _audio) = probe_av(source)?;
    if vw == 0 || vh == 0 {
        return Err(DriverError::Unsupported(format!(
            "no video stream in {} — contact sheet not measured",
            source.display()
        )));
    }
    let times: Vec<u64> = if req.mode == "scenes" {
        let mut t = vec![0u64];
        t.extend(scene_times(source, req.scene_threshold)?);
        t.retain(|&x| x < duration_ms);
        t.truncate(100);
        t
    } else {
        if !(1..=100).contains(&req.count) {
            return Err(DriverError::Input(format!(
                "count {} out of range 1..=100",
                req.count
            )));
        }
        interval_times(duration_ms, req.count)
    };
    if times.is_empty() {
        return Err(DriverError::NotMeasured(
            "no thumbnail times measured".into(),
        ));
    }
    let cols = if req.cols == 0 {
        times.len() as u32 // single-row strip
    } else if req.cols > 20 {
        return Err(DriverError::Input(format!(
            "cols {} out of range 0..=20 (0 = strip)",
            req.cols
        )));
    } else {
        req.cols.min(times.len() as u32)
    };
    let rows = (times.len() as u32).div_ceil(cols);
    let thumb_h = ((req.thumb_width as u64 * vh as u64) / vw as u64).max(2) as u32;
    let thumb_h = thumb_h + (thumb_h % 2);

    let font = if req.timestamps { find_font(&req.font_path) } else { None };
    let tmp = std::env::temp_dir().join(format!(
        "ali-studio-contact-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&tmp)
        .map_err(|e| DriverError::Input(format!("temp dir: {e}")))?;
    let cleanup = |tmp: &Path| {
        let _ = std::fs::remove_dir_all(tmp);
    };

    // Extract thumbnails.
    let mut thumbs: Vec<PathBuf> = Vec::new();
    for (i, &t) in times.iter().enumerate() {
        let thumb = tmp.join(format!("thumb-{i:03}.png"));
        let mut vf = format!("scale={}:{}", req.thumb_width, thumb_h);
        if let Some(f) = &font {
            let fp = crate::rust_form::real_render::esc_filter_path(f);
            vf.push_str(&format!(
                ",drawtext=fontfile='{fp}':expansion=none:text='{}':x=6:y=h-th-6:fontsize=18:fontcolor=white:box=1:boxcolor=black@0.55:boxborderw=4",
                fmt_ts(t).replace(':', "\\:")
            ));
        }
        let args = vec![
            s("-v"), s("error"), s("-y"),
            s("-ss"), format!("{:.3}", t as f64 / 1000.0),
            s("-i"), source.to_string_lossy().into_owned(),
            s("-frames:v"), s("1"), s("-vf"), vf,
            thumb.to_string_lossy().into_owned(),
        ];
        if let Err(e) = ffmpeg_ok(&args, "contact thumbnail") {
            cleanup(&tmp);
            return Err(e);
        }
        thumbs.push(thumb);
    }
    // Pad the last row with black tiles so hstack rows align.
    let total = (cols * rows) as usize;
    while thumbs.len() < total {
        let pad = tmp.join(format!("pad-{:03}.png", thumbs.len()));
        let args = vec![
            s("-v"), s("error"), s("-y"), s("-f"), s("lavfi"),
            s("-i"), format!("color=black:s={}x{}", req.thumb_width, thumb_h),
            s("-frames:v"), s("1"), pad.to_string_lossy().into_owned(),
        ];
        if let Err(e) = ffmpeg_ok(&args, "contact pad") {
            cleanup(&tmp);
            return Err(e);
        }
        thumbs.push(pad);
    }
    // Tile: hstack each row, vstack rows (single row/col shortcuts).
    let mut args: Vec<String> = vec![s("-v"), s("error"), s("-y")];
    for t in &thumbs {
        args.push(s("-i"));
        args.push(t.to_string_lossy().into_owned());
    }
    let filter = if rows == 1 {
        format!("[0:v]{}hstack=inputs={cols}[out]",
            (1..cols).map(|i| format!("[{i}:v]")).collect::<String>())
    } else if cols == 1 {
        format!("[0:v]{}vstack=inputs={rows}[out]",
            (1..rows).map(|i| format!("[{i}:v]")).collect::<String>())
    } else {
        let mut f = String::new();
        for r in 0..rows {
            for c in 0..cols {
                f.push_str(&format!("[{}:v]", r * cols + c));
            }
            f.push_str(&format!("hstack=inputs={cols}[row{r}];"));
        }
        for r in 0..rows {
            f.push_str(&format!("[row{r}]"));
        }
        f.push_str(&format!("vstack=inputs={rows}[out]"));
        f
    };
    args.extend([
        s("-filter_complex"), filter, s("-map"), s("[out]"),
        s("-frames:v"), s("1"), output.to_string_lossy().into_owned(),
    ]);
    let tile_res = ffmpeg_ok(&args, "contact tile");
    cleanup(&tmp);
    tile_res?;
    let (_d, width, height, _a) = probe_av(output)?;
    let expect_w = cols * req.thumb_width;
    let expect_h = rows * thumb_h;
    if width != expect_w || height != expect_h {
        return Err(DriverError::NotMeasured(format!(
            "contact sheet measured {width}x{height}, expected {expect_w}x{expect_h}"
        )));
    }
    Ok(ContactSheetResult {
        path: req.output.clone(),
        mode: req.mode.clone(),
        tiles: times.len() as u32,
        cols,
        rows,
        width,
        height,
        times_ms: times,
        timestamps_burned: font.is_some(),
        label: LABEL.into(),
    })
}

// ---------------------------------------------------------------------------
// 2. Duplicate / similar detection via dHash perceptual hashes
// ---------------------------------------------------------------------------

/// 64-bit difference hash from a 9x8 grayscale frame (72 bytes):
/// bit = left pixel brighter than right neighbour. Pure.
pub fn dhash_from_gray(gray: &[u8]) -> Option<u64> {
    if gray.len() < 72 {
        return None;
    }
    let mut hash: u64 = 0;
    for row in 0..8 {
        for col in 0..8 {
            let l = gray[row * 9 + col];
            let r = gray[row * 9 + col + 1];
            hash = (hash << 1) | u64::from(l > r);
        }
    }
    Some(hash)
}

pub fn hamming(a: u64, b: u64) -> u32 {
    (a ^ b).count_ones()
}

/// dHash of one frame at `at_ms` (ffmpeg scale to 9x8 gray rawvideo).
pub fn frame_dhash(path: &Path, at_ms: u64) -> Result<u64> {
    let args = vec![
        s("-v"), s("error"),
        s("-ss"), format!("{:.3}", at_ms as f64 / 1000.0),
        s("-i"), path.to_string_lossy().into_owned(),
        s("-frames:v"), s("1"), s("-vf"), s("scale=9:8,format=gray"),
        s("-f"), s("rawvideo"), s("pipe:1"),
    ];
    let bytes = ffmpeg_ok(&args, "dhash frame")?;
    dhash_from_gray(&bytes).ok_or_else(|| {
        DriverError::NotMeasured(format!(
            "frame decode of {} at {at_ms}ms produced {} bytes, want 72",
            path.display(),
            bytes.len()
        ))
    })
}

/// Sample `samples` frame hashes spread over the clip.
pub fn clip_hashes(path: &Path, samples: u32) -> Result<Vec<u64>> {
    let (duration_ms, vw, _vh, _a) = probe_av(path)?;
    if vw == 0 {
        return Err(DriverError::Unsupported(format!(
            "no video stream in {} — perceptual hash not measured",
            path.display()
        )));
    }
    let samples = samples.clamp(1, 32);
    interval_times(duration_ms.max(1), samples)
        .iter()
        .map(|&t| frame_dhash(path, t))
        .collect()
}

/// Mean per-sample Hamming distance (0..=64); shorter list wins.
pub fn hash_distance(a: &[u64], b: &[u64]) -> f64 {
    let n = a.len().min(b.len());
    if n == 0 {
        return 64.0;
    }
    a.iter().zip(b.iter()).take(n).map(|(x, y)| hamming(*x, *y) as f64).sum::<f64>()
        / n as f64
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SimilarPair {
    pub a: String,
    pub b: String,
    /// Mean Hamming distance over sampled frames (0 = identical).
    pub mean_distance: f64,
    pub verdict: String, // "duplicate" | "similar"
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DuplicatesResult {
    pub files: u32,
    pub samples_per_clip: u32,
    pub threshold_bits: f64,
    pub pairs: Vec<SimilarPair>,
    /// Groups (indices into the input list) connected by pairs.
    pub groups: Vec<Vec<u32>>,
    pub label: String,
}

/// Pure grouping: union-find over pairs under the threshold.
pub fn group_pairs(n: usize, pairs: &[(usize, usize)]) -> Vec<Vec<u32>> {
    let mut parent: Vec<usize> = (0..n).collect();
    fn find(p: &mut [usize], mut x: usize) -> usize {
        while p[x] != x {
            p[x] = p[p[x]];
            x = p[x];
        }
        x
    }
    for &(a, b) in pairs {
        let (ra, rb) = (find(&mut parent, a), find(&mut parent, b));
        if ra != rb {
            parent[ra] = rb;
        }
    }
    let mut groups: Vec<Vec<u32>> = Vec::new();
    for i in 0..n {
        let r = find(&mut parent, i);
        if let Some(g) = groups.iter_mut().find(|g| find(&mut parent, g[0] as usize) == r) {
            g.push(i as u32);
        } else {
            groups.push(vec![i as u32]);
        }
    }
    groups.retain(|g| g.len() > 1);
    groups
}

pub fn find_duplicates(
    paths: &[String],
    samples: u32,
    threshold_bits: f64,
) -> Result<DuplicatesResult> {
    if paths.len() < 2 {
        return Err(DriverError::Input(
            "duplicates needs at least 2 files".into(),
        ));
    }
    if !(0.0..=32.0).contains(&threshold_bits) {
        return Err(DriverError::Input(format!(
            "threshold_bits {threshold_bits} out of range 0..=32"
        )));
    }
    let samples = samples.clamp(1, 32);
    let mut all: Vec<Vec<u64>> = Vec::new();
    for p in paths {
        all.push(clip_hashes(Path::new(p), samples)?);
    }
    let mut pairs = Vec::new();
    let mut idx_pairs = Vec::new();
    for i in 0..paths.len() {
        for j in (i + 1)..paths.len() {
            let d = hash_distance(&all[i], &all[j]);
            if d <= threshold_bits {
                pairs.push(SimilarPair {
                    a: paths[i].clone(),
                    b: paths[j].clone(),
                    mean_distance: (d * 100.0).round() / 100.0,
                    verdict: if d <= 2.0 { s("duplicate") } else { s("similar") },
                });
                idx_pairs.push((i, j));
            }
        }
    }
    Ok(DuplicatesResult {
        files: paths.len() as u32,
        samples_per_clip: samples,
        threshold_bits,
        groups: group_pairs(paths.len(), &idx_pairs),
        pairs,
        label: LABEL.into(),
    })
}

// ---------------------------------------------------------------------------
// 3. Auto chapters from scene cuts near silence ends
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Chapter {
    pub start_ms: u64,
    pub title: String,
    /// Why this boundary was chosen (measured signals, named).
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AutoChaptersResult {
    pub source: String,
    pub duration_ms: u64,
    pub scene_cuts: u32,
    pub silence_intervals: u32,
    pub chapters: Vec<Chapter>,
    pub youtube_text: String,
    pub label: String,
}

/// Pure chapter selection: a boundary is a scene cut within
/// `snap_ms` after a silence end (speech resumes on a new shot),
/// or — with no audio — a scene cut alone. Boundaries closer than
/// `min_chapter_ms` to the previous chapter are dropped. Titles are
/// positional ("Chapter N"); semantics are never invented.
pub fn select_chapters(
    duration_ms: u64,
    scene_cuts: &[u64],
    silences: &[Interval],
    min_chapter_ms: u64,
    snap_ms: u64,
    has_audio: bool,
) -> Vec<Chapter> {
    let mut chapters = vec![Chapter {
        start_ms: 0,
        title: s("Chapter 1"),
        reason: s("start of media"),
    }];
    let mut last = 0u64;
    for &cut in scene_cuts {
        if cut == 0 || cut >= duration_ms {
            continue;
        }
        if cut.saturating_sub(last) < min_chapter_ms {
            continue;
        }
        let near_silence = silences.iter().any(|iv| {
            cut >= iv.end_ms.saturating_sub(snap_ms) && cut <= iv.end_ms + snap_ms
        });
        if has_audio && !near_silence {
            continue;
        }
        last = cut;
        chapters.push(Chapter {
            start_ms: cut,
            title: format!("Chapter {}", chapters.len() + 1),
            reason: if near_silence {
                s("scene cut near silence end (speech resumes on new shot)")
            } else {
                s("scene cut (no audio stream to confirm)")
            },
        });
    }
    chapters
}

pub fn youtube_text(chapters: &[Chapter]) -> String {
    chapters
        .iter()
        .map(|c| {
            let sec = c.start_ms / 1000;
            if sec >= 3600 {
                format!("{}:{:02}:{:02} {}", sec / 3600, (sec / 60) % 60, sec % 60, c.title)
            } else {
                format!("{}:{:02} {}", sec / 60, sec % 60, c.title)
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn auto_chapters(
    source: &Path,
    min_chapter_ms: u64,
    scene_threshold: f64,
) -> Result<AutoChaptersResult> {
    let (duration_ms, _w, _h, has_audio) = probe_av(source)?;
    let cuts = scene_times(source, scene_threshold)?;
    let silences = if has_audio {
        silence_intervals(source, -35.0, 400)?
    } else {
        Vec::new()
    };
    let chapters = select_chapters(
        duration_ms,
        &cuts,
        &silences,
        min_chapter_ms.max(1_000),
        1_500,
        has_audio,
    );
    Ok(AutoChaptersResult {
        source: source.to_string_lossy().into_owned(),
        duration_ms,
        scene_cuts: cuts.len() as u32,
        silence_intervals: silences.len() as u32,
        youtube_text: youtube_text(&chapters),
        chapters,
        label: LABEL.into(),
    })
}

// ---------------------------------------------------------------------------
// 4. Highlight reel (fixed-weight deterministic scoring)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FaceBox {
    pub start_ms: u64,
    pub end_ms: u64,
    /// Face area as permille of frame (caller-measured; no detector).
    #[serde(default)]
    pub area_permille: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HighlightRequest {
    pub source: String,
    /// None = score/select only, no render.
    #[serde(default)]
    pub output: Option<String>,
    #[serde(default = "default_target")]
    pub target_ms: u64,
    #[serde(default = "default_segment")]
    pub segment_ms: u64,
    #[serde(default)]
    pub face_boxes: Vec<FaceBox>,
    #[serde(default = "default_threshold")]
    pub scene_threshold: f64,
}

fn default_target() -> u64 { 30_000 }
fn default_segment() -> u64 { 5_000 }

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScoredSegment {
    pub start_ms: u64,
    pub end_ms: u64,
    pub score: f64,
    pub loudness_norm: f64,
    pub scene_norm: f64,
    pub face_norm: f64,
    pub selected: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HighlightResult {
    pub source: String,
    pub duration_ms: u64,
    pub weights: String,
    pub segments: Vec<ScoredSegment>,
    pub selected_ms: u64,
    pub output: Option<String>,
    pub measured_ms: Option<u64>,
    pub verified: Option<bool>,
    pub label: String,
}

/// Pure scoring: segment the timeline, normalise each signal to
/// 0..=1 across segments, fixed weights loudness .45 / scene .30 /
/// face .25 (face weight redistributed to loudness+scene when the
/// caller supplied no face boxes — labelled in the result).
/// Selection: greedy by score, non-overlapping, until target met;
/// returned in chronological order.
#[allow(clippy::too_many_arguments)]
pub fn score_segments(
    duration_ms: u64,
    segment_ms: u64,
    rms_buckets: &[f32],
    scene_cuts: &[u64],
    face_boxes: &[FaceBox],
    target_ms: u64,
) -> Vec<ScoredSegment> {
    if duration_ms == 0 || segment_ms == 0 {
        return Vec::new();
    }
    let n = duration_ms.div_ceil(segment_ms) as usize;
    let mut loud = vec![0f64; n];
    let mut scene = vec![0f64; n];
    let mut face = vec![0f64; n];
    if !rms_buckets.is_empty() {
        for (i, &v) in rms_buckets.iter().enumerate() {
            let t = (i as u64 * duration_ms) / rms_buckets.len() as u64;
            let seg = ((t / segment_ms) as usize).min(n - 1);
            loud[seg] = loud[seg].max(v as f64);
        }
    }
    for &cut in scene_cuts {
        let seg = ((cut / segment_ms) as usize).min(n - 1);
        scene[seg] += 1.0;
    }
    for fb in face_boxes {
        let mut t = fb.start_ms;
        while t < fb.end_ms && t < duration_ms {
            let seg = ((t / segment_ms) as usize).min(n - 1);
            let seg_end = ((seg as u64 + 1) * segment_ms).min(duration_ms);
            let overlap = fb.end_ms.min(seg_end).saturating_sub(t) as f64;
            face[seg] += overlap / segment_ms as f64;
            t = seg_end;
        }
    }
    let norm = |v: &[f64]| -> Vec<f64> {
        let max = v.iter().cloned().fold(0.0f64, f64::max);
        if max <= 0.0 {
            vec![0.0; v.len()]
        } else {
            v.iter().map(|x| x / max).collect()
        }
    };
    let (loud_n, scene_n, face_n) = (norm(&loud), norm(&scene), norm(&face));
    let has_face = !face_boxes.is_empty();
    let (wl, ws, wf) = if has_face {
        (0.45, 0.30, 0.25)
    } else {
        (0.60, 0.40, 0.0)
    };
    let mut segs: Vec<ScoredSegment> = (0..n)
        .map(|i| ScoredSegment {
            start_ms: i as u64 * segment_ms,
            end_ms: ((i as u64 + 1) * segment_ms).min(duration_ms),
            score: ((wl * loud_n[i] + ws * scene_n[i] + wf * face_n[i]) * 1000.0).round()
                / 1000.0,
            loudness_norm: (loud_n[i] * 1000.0).round() / 1000.0,
            scene_norm: (scene_n[i] * 1000.0).round() / 1000.0,
            face_norm: (face_n[i] * 1000.0).round() / 1000.0,
            selected: false,
        })
        .collect();
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|&a, &b| {
        segs[b].score.partial_cmp(&segs[a].score).unwrap_or(std::cmp::Ordering::Equal)
    });
    let mut picked = 0u64;
    for i in order {
        if picked >= target_ms {
            break;
        }
        segs[i].selected = true;
        picked += segs[i].end_ms - segs[i].start_ms;
    }
    segs
}

pub fn highlight_reel(req: &HighlightRequest) -> Result<HighlightResult> {
    let source = Path::new(&req.source);
    let (duration_ms, _w, _h, has_audio) = probe_av(source)?;
    if !(1_000..=60_000).contains(&req.segment_ms) {
        return Err(DriverError::Input(format!(
            "segment_ms {} out of range 1000..=60000",
            req.segment_ms
        )));
    }
    if req.target_ms == 0 || req.target_ms > duration_ms.max(1) * 2 {
        return Err(DriverError::Input(format!(
            "target_ms {} must be 1..={}",
            req.target_ms,
            duration_ms * 2
        )));
    }
    for fb in &req.face_boxes {
        if fb.end_ms <= fb.start_ms {
            return Err(DriverError::Input(
                "face box end_ms must exceed start_ms".into(),
            ));
        }
    }
    let rms: Vec<f32> = if has_audio {
        let buckets = ((duration_ms / 100).clamp(16, 4096)) as usize;
        crate::media::waveform_peaks(source, buckets)
            .map(|w| w.rms)
            .map_err(|e| DriverError::FfmpegError(format!("waveform: {e}")))?
    } else {
        Vec::new()
    };
    let cuts = scene_times(source, req.scene_threshold).unwrap_or_default();
    let segments = score_segments(
        duration_ms,
        req.segment_ms,
        &rms,
        &cuts,
        &req.face_boxes,
        req.target_ms,
    );
    let selected: Vec<(u64, u64)> = segments
        .iter()
        .filter(|s| s.selected)
        .map(|s| (s.start_ms, s.end_ms))
        .collect();
    let selected_ms: u64 = selected.iter().map(|(a, b)| b - a).sum();
    let (mut measured_ms, mut verified) = (None, None);
    if let Some(out) = &req.output {
        let out_path = Path::new(out);
        check_input_output(source, out_path)?;
        let rendered = crate::rust_form::real_render::render_ranges(
            source,
            &selected,
            &[],
            false,
            out_path,
            "highlight",
        )?;
        measured_ms = Some(rendered.duration_ms);
        verified = Some(rendered.verified);
    }
    Ok(HighlightResult {
        source: req.source.clone(),
        duration_ms,
        weights: if req.face_boxes.is_empty() {
            s("loudness 0.60 + scene-change 0.40 (no caller face boxes; face weight redistributed)")
        } else {
            s("loudness 0.45 + scene-change 0.30 + caller face-box presence 0.25")
        },
        segments,
        selected_ms,
        output: req.output.clone(),
        measured_ms,
        verified,
        label: LABEL.into(),
    })
}

// ---------------------------------------------------------------------------
// 5. Silence / filler removal from caller word timings
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WordTiming {
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
}

/// Filler words (normalised). Deliberately conservative: ambiguous
/// discourse words (like / well / you know) are NOT removed.
pub const FILLERS_EN: &[&str] = &["um", "uh", "erm", "er", "ah", "hmm", "mm", "uhh", "umm"];
/// Transliterated filler forms only; the shipped product is English-only,
/// so no Arabic-script word list is compiled in.
pub const FILLERS_FA: &[&str] = &["am", "ah", "oom", "hoom"];

pub fn normalize_word(text: &str) -> String {
    text.trim()
        .trim_matches(|c: char| {
            c.is_ascii_punctuation()
                || matches!(c, '\u{60c}' | '\u{61b}' | '\u{61f}' | '\u{ab}' | '\u{bb}' | '\u{2026}' | '\u{200c}')
        })
        .to_lowercase()
}

pub fn is_filler(text: &str) -> bool {
    let w = normalize_word(text);
    FILLERS_EN.contains(&w.as_str()) || FILLERS_FA.contains(&w.as_str())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FillerRequest {
    pub source: String,
    #[serde(default)]
    pub output: Option<String>,
    /// Caller word timings (never invented; no transcript = refuse).
    pub words: Vec<WordTiming>,
    #[serde(default)]
    pub duration_ms: Option<u64>,
    /// Keep this much audio around kept speech.
    #[serde(default = "default_pad")]
    pub pad_ms: u64,
    /// Cut inter-word gaps longer than this (None = keep gaps).
    #[serde(default)]
    pub max_gap_ms: Option<u64>,
    #[serde(default = "default_true")]
    pub remove_fillers: bool,
}

fn default_pad() -> u64 { 80 }

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FillerResult {
    pub source: String,
    pub duration_ms: u64,
    pub keep_ranges: Vec<Interval>,
    pub kept_ms: u64,
    pub removed_fillers: Vec<WordTiming>,
    pub cleaned_text: String,
    /// Kept words re-timed onto the output timeline.
    pub retimed_words: Vec<WordTiming>,
    pub output: Option<String>,
    pub measured_ms: Option<u64>,
    pub verified: Option<bool>,
    pub label: String,
}

/// Pure keep-range planning. Removed filler spans and over-long
/// gaps are cut; `pad_ms` of context is kept around kept speech.
pub fn plan_filler_removal(
    words: &[WordTiming],
    duration_ms: u64,
    pad_ms: u64,
    max_gap_ms: Option<u64>,
    remove_fillers: bool,
) -> (Vec<Interval>, Vec<WordTiming>, Vec<WordTiming>) {
    let kept: Vec<&WordTiming> = words
        .iter()
        .filter(|w| !(remove_fillers && is_filler(&w.text)))
        .collect();
    let removed: Vec<WordTiming> = words
        .iter()
        .filter(|w| remove_fillers && is_filler(&w.text))
        .cloned()
        .collect();
    if kept.is_empty() {
        return (Vec::new(), removed, Vec::new());
    }
    // Keep intervals around kept words, merging overlaps; a gap is
    // only fully kept when no max_gap is set or it is short enough.
    let mut ranges: Vec<Interval> = Vec::new();
    for (i, w) in kept.iter().enumerate() {
        let start = w.start_ms.saturating_sub(pad_ms);
        let mut end = (w.end_ms + pad_ms).min(duration_ms);
        if let Some(max_gap) = max_gap_ms {
            if let Some(next) = kept.get(i + 1) {
                let gap = next.start_ms.saturating_sub(w.end_ms);
                if gap > max_gap {
                    end = end.min(w.end_ms + pad_ms);
                }
            }
        }
        if let Some(last) = ranges.last_mut() {
            let bridge = max_gap_ms
                .map(|g| start.saturating_sub(last.end_ms) <= g)
                .unwrap_or(true);
            if start <= last.end_ms || bridge {
                last.end_ms = last.end_ms.max(end);
                continue;
            }
        }
        ranges.push(Interval { start_ms: start, end_ms: end });
    }
    // Re-time kept words onto the concatenated output.
    let mut retimed = Vec::new();
    let mut offset = 0u64; // output time at current range start
    let mut ri = 0usize;
    for w in &kept {
        while ri < ranges.len() && w.start_ms >= ranges[ri].end_ms {
            offset += ranges[ri].end_ms - ranges[ri].start_ms;
            ri += 1;
        }
        if ri >= ranges.len() {
            break;
        }
        let base = offset + w.start_ms.saturating_sub(ranges[ri].start_ms);
        retimed.push(WordTiming {
            start_ms: base,
            end_ms: base + (w.end_ms - w.start_ms),
            text: w.text.clone(),
        });
    }
    (ranges, removed, retimed)
}

pub fn filler_removal(req: &FillerRequest) -> Result<FillerResult> {
    if req.words.is_empty() {
        return Err(DriverError::Unsupported(
            "filler removal needs caller word timings (no transcript/weights in Ali Studio; timings are never invented)".into(),
        ));
    }
    let source = Path::new(&req.source);
    let duration_ms = match req.duration_ms {
        Some(d) => d,
        None => probe_av(source)?.0,
    };
    let mut words = req.words.clone();
    words.sort_by_key(|w| w.start_ms);
    for w in &words {
        if w.end_ms <= w.start_ms || w.end_ms > duration_ms + 1_000 {
            return Err(DriverError::Input(format!(
                "word {:?} timing {}..{} outside duration {duration_ms}ms",
                w.text, w.start_ms, w.end_ms
            )));
        }
    }
    let (ranges, removed, retimed) = plan_filler_removal(
        &words,
        duration_ms,
        req.pad_ms,
        req.max_gap_ms,
        req.remove_fillers,
    );
    if ranges.is_empty() {
        return Err(DriverError::NotMeasured(
            "every word was a filler; nothing to keep".into(),
        ));
    }
    let kept_ms: u64 = ranges.iter().map(|r| r.end_ms - r.start_ms).sum();
    let cleaned_text = retimed
        .iter()
        .map(|w| w.text.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    let (mut measured_ms, mut verified) = (None, None);
    if let Some(out) = &req.output {
        let out_path = Path::new(out);
        check_input_output(source, out_path)?;
        let pairs: Vec<(u64, u64)> =
            ranges.iter().map(|r| (r.start_ms, r.end_ms)).collect();
        let rendered = crate::rust_form::real_render::render_ranges(
            source,
            &pairs,
            &[],
            false,
            out_path,
            "filler-removal",
        )?;
        measured_ms = Some(rendered.duration_ms);
        verified = Some(rendered.verified);
    }
    Ok(FillerResult {
        source: req.source.clone(),
        duration_ms,
        keep_ranges: ranges,
        kept_ms,
        removed_fillers: removed,
        cleaned_text,
        retimed_words: retimed,
        output: req.output.clone(),
        measured_ms,
        verified,
        label: LABEL.into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interval_times_centred() {
        assert_eq!(interval_times(12_000, 4), vec![1500, 4500, 7500, 10500]);
        assert!(interval_times(0, 4).is_empty());
    }

    #[test]
    fn parse_scene_and_silence() {
        let err = "[Parsed_metadata_1] frame:0 pts:12000 pts_time:0.5\n\
                   [Parsed_metadata_1] lavfi.scene_score=0.812\n\
                   [Parsed_metadata_1] frame:1 pts:72000 pts_time:3\n";
        assert_eq!(parse_scene_times(err), vec![500, 3000]);
        let sil = "[silencedetect] silence_start: 1.25\n\
                   [silencedetect] silence_end: 2.5 | silence_duration: 1.25\n\
                   [silencedetect] silence_start: 5\n";
        assert_eq!(
            parse_silence(sil, 6000),
            vec![
                Interval { start_ms: 1250, end_ms: 2500 },
                Interval { start_ms: 5000, end_ms: 6000 },
            ]
        );
    }

    #[test]
    fn dhash_gradient_and_distance() {
        // Left bright -> right dark in every row: all bits 1.
        let mut gray = vec![0u8; 72];
        for row in 0..8 {
            for col in 0..9 {
                gray[row * 9 + col] = (255 - col * 28) as u8;
            }
        }
        assert_eq!(dhash_from_gray(&gray), Some(u64::MAX));
        let flat = vec![128u8; 72];
        assert_eq!(dhash_from_gray(&flat), Some(0));
        assert_eq!(hamming(u64::MAX, 0), 64);
        assert_eq!(hash_distance(&[0, u64::MAX], &[0, 0]), 32.0);
        assert_eq!(dhash_from_gray(&[0u8; 10]), None);
    }

    #[test]
    fn grouping_union_find() {
        assert_eq!(group_pairs(5, &[(0, 2), (2, 4), (1, 3)]), vec![vec![0, 2, 4], vec![1, 3]]);
        assert!(group_pairs(3, &[]).is_empty());
    }

    #[test]
    fn chapters_need_silence_near_cut() {
        let sil = vec![Interval { start_ms: 9000, end_ms: 10_000 }];
        let ch = select_chapters(60_000, &[10_500, 30_000], &sil, 10_000, 1_500, true);
        assert_eq!(ch.len(), 2);
        assert_eq!(ch[1].start_ms, 10_500);
        // No audio: scene cuts alone, min length enforced.
        let ch2 = select_chapters(60_000, &[10_000, 15_000, 40_000], &[], 20_000, 1_500, false);
        assert_eq!(ch2.len(), 2);
        assert_eq!(youtube_text(&ch), "0:00 Chapter 1\n0:10 Chapter 2");
    }

    #[test]
    fn highlight_scoring_picks_loud_scene_segment() {
        // 20s, 5s segments; RMS loud in segment 2, cuts in segment 2.
        let mut rms = vec![0.01f32; 200];
        for v in rms.iter_mut().skip(100).take(50) {
            *v = 0.9;
        }
        let segs = score_segments(20_000, 5_000, &rms, &[11_000, 12_000], &[], 5_000);
        assert_eq!(segs.len(), 4);
        assert!(segs[2].selected);
        assert_eq!(segs.iter().filter(|s| s.selected).count(), 1);
        assert!(segs[2].score > 0.9);
    }

    #[test]
    fn filler_plan_en_translit_and_retime() {
        let words = vec![
            WordTiming { start_ms: 0, end_ms: 400, text: s("Hello") },
            WordTiming { start_ms: 500, end_ms: 700, text: s("um,") },
            WordTiming { start_ms: 800, end_ms: 1200, text: s("world") },
            WordTiming { start_ms: 5000, end_ms: 5400, text: s("salam") },
            WordTiming { start_ms: 5500, end_ms: 5700, text: s("am") },
            WordTiming { start_ms: 5800, end_ms: 6200, text: s("donya") },
        ];
        assert!(is_filler("Um!"));
        assert!(is_filler("am"));
        assert!(!is_filler("like"));
        assert!(!is_filler("khob"));
        let (ranges, removed, retimed) =
            plan_filler_removal(&words, 7000, 80, Some(1000), true);
        assert_eq!(removed.len(), 2);
        // Long gap 1200..5000 cut: two ranges.
        assert_eq!(ranges.len(), 2);
        assert_eq!(retimed.len(), 4);
        assert_eq!(retimed[0].text, "Hello");
        // Second range starts right after first in output time.
        let first_len = ranges[0].end_ms - ranges[0].start_ms;
        assert_eq!(retimed[2].start_ms, first_len + (5000 - ranges[1].start_ms));
    }
}
