//! Multi-round-5 Round M: podcast editor.
//!
//! Multitrack voice alignment by waveform cross-correlation
//! (reusing the multicam sync), aligned mixdown with per-track
//! gain/pan and loudness normalisation (podcast -16 LUFS
//! default), filler/silence cleaning from caller word timings
//! or measured silence, chapter embedding (ffmetadata, verified
//! by ffprobe), audiogram video (cover + animated waveform +
//! title, Persian shaped in Rust), and transcript-based editing
//! (caller words + explicit cut ranges; timings are never
//! invented — no transcript weights exist in Ali Studio).
//!
//! Honest limits: alignment needs shared audio between tracks
//! (a clap / bleed); uncorrelated tracks refuse not_measured
//! instead of inventing an offset. Filler removal is the
//! conservative en/fa list from smart_local. Loudnorm is
//! single-pass measured on the written file.

use crate::driver_common::{check_input_output, run_with_timeout, DriverError};
use crate::render_util::{inp, require_filter, run_ffmpeg, Result};
use crate::smart_local::{self, Interval, WordTiming};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PodcastTrack {
    pub path: String,
    #[serde(default)]
    pub name: String,
    /// Caller offset applied in mix (ms; negative trims head).
    #[serde(default)]
    pub offset_ms: i64,
    #[serde(default)]
    pub gain_db: f64,
    /// Stereo pan -1 (left) ..= 1 (right).
    #[serde(default)]
    pub pan: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ChapterInput {
    pub start_ms: u64,
    pub title: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CutRange {
    pub start_ms: u64,
    pub end_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PodcastRequest {
    /// align | mix | clean | chapters | audiogram | transcript-edit
    pub action: String,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub output: String,
    #[serde(default)]
    pub tracks: Vec<PodcastTrack>,
    /// mix: align tracks by correlation before mixing.
    #[serde(default)]
    pub align: bool,
    /// Target loudness (0 = -16 podcast).
    #[serde(default)]
    pub target_lufs: f64,
    /// Caller word timings (clean / transcript-edit).
    #[serde(default)]
    pub words: Vec<WordTiming>,
    /// Explicit ranges to cut (transcript-edit).
    #[serde(default)]
    pub cut_ranges: Vec<CutRange>,
    #[serde(default)]
    pub remove_fillers: bool,
    /// Cut gaps longer than this ms (0 = keep gaps in clean,
    /// default 1200 in transcript-edit when words given).
    #[serde(default)]
    pub max_gap_ms: u64,
    /// Silence threshold for clean without words (0 = -35 dB).
    #[serde(default)]
    pub silence_db: f64,
    /// Minimum silence to cut in clean (0 = 700 ms).
    #[serde(default)]
    pub min_silence_ms: u64,
    #[serde(default)]
    pub chapters: Vec<ChapterInput>,
    /// chapters: derive from silence gaps when none supplied.
    #[serde(default)]
    pub auto_chapters: bool,
    #[serde(default)]
    pub min_chapter_ms: u64,
    /// audiogram cover image (optional; gradient generated).
    #[serde(default)]
    pub cover: Option<String>,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub subtitle: String,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    /// audiogram style: wave | cline | freq (default wave).
    #[serde(default)]
    pub style: String,
    /// audiogram waveform colour RRGGBB (default F5A623 amber).
    #[serde(default)]
    pub color: String,
}

impl Default for PodcastRequest {
    fn default() -> Self {
        Self {
            action: "mix".into(),
            source: None,
            output: String::new(),
            tracks: Vec::new(),
            align: false,
            target_lufs: 0.0,
            words: Vec::new(),
            cut_ranges: Vec::new(),
            remove_fillers: false,
            max_gap_ms: 0,
            silence_db: 0.0,
            min_silence_ms: 0,
            chapters: Vec::new(),
            auto_chapters: false,
            min_chapter_ms: 0,
            cover: None,
            title: String::new(),
            subtitle: String::new(),
            width: 0,
            height: 0,
            style: String::new(),
            color: String::new(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TrackReport {
    pub path: String,
    pub name: String,
    pub duration_ms: u64,
    pub offset_ms: i64,
    pub correlation: Option<f64>,
    pub ambiguity: Option<f64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PodcastResult {
    pub action: String,
    pub output: String,
    pub duration_ms: u64,
    pub source_duration_ms: u64,
    pub measured_lufs: Option<f64>,
    pub target_lufs: f64,
    pub tracks: Vec<TrackReport>,
    pub chapters: Vec<ChapterInput>,
    pub youtube_chapters: String,
    pub keep_ranges: Vec<Interval>,
    pub kept_ms: u64,
    pub removed_fillers: u32,
    pub cleaned_text: String,
    pub retimed_words: Vec<WordTiming>,
    pub width: u32,
    pub height: u32,
    pub verified: bool,
    pub notes: Vec<String>,
}

fn target_lufs(req: &PodcastRequest) -> Result<f64> {
    let t = if req.target_lufs == 0.0 { -16.0 } else { req.target_lufs };
    if !(-40.0..=-5.0).contains(&t) {
        return Err(inp(format!("target_lufs {t} outside -40..=-5")));
    }
    Ok(t)
}

fn audio_duration_ms(path: &Path) -> Result<u64> {
    if !path.is_file() {
        return Err(inp(format!("track/source not found: {}", path.display())));
    }
    let (code, out, err) = run_with_timeout(
        "ffprobe",
        &[
            "-v".into(), "error".into(),
            "-show_entries".into(), "format=duration:stream=codec_type".into(),
            "-of".into(), "json".into(),
            path.to_string_lossy().into_owned(),
        ],
        None, 120, None,
    )?;
    if code != 0 {
        return Err(DriverError::FfmpegError(format!(
            "ffprobe {} exit {code}: {}",
            path.display(),
            crate::render_util::tail(&err, 300)
        )));
    }
    let v: serde_json::Value = serde_json::from_str(&out)
        .map_err(|e| DriverError::FfmpegError(format!("ffprobe JSON: {e}")))?;
    let has_audio = v["streams"]
        .as_array()
        .map(|a| a.iter().any(|s| s["codec_type"].as_str() == Some("audio")))
        .unwrap_or(false);
    if !has_audio {
        return Err(DriverError::Unsupported(format!(
            "no audio stream in {}",
            path.display()
        )));
    }
    let dur = v["format"]["duration"]
        .as_str()
        .and_then(|s| s.parse::<f64>().ok())
        .unwrap_or(0.0);
    if dur <= 0.0 {
        return Err(DriverError::NotMeasured(format!(
            "duration of {} not measurable",
            path.display()
        )));
    }
    Ok((dur * 1000.0).round() as u64)
}

fn output_path(req: &PodcastRequest, inputs: &[&Path]) -> Result<PathBuf> {
    if req.output.trim().is_empty() {
        return Err(inp(format!("action {:?} needs output", req.action)));
    }
    let out = PathBuf::from(&req.output);
    for i in inputs {
        check_input_output(i, &out)?;
    }
    if let Some(parent) = out.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .map_err(|e| inp(format!("create output dir {}: {e}", parent.display())))?;
    }
    Ok(out)
}

/// Audio codec args from the output extension.
fn audio_codec_args(output: &Path) -> Result<Vec<String>> {
    let ext = output
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let args: &[&str] = match ext.as_str() {
        "mp3" => &["-c:a", "libmp3lame", "-b:a", "192k"],
        "m4a" | "aac" | "mp4" | "mov" | "mkv" => &["-c:a", "aac", "-b:a", "192k"],
        "wav" => &["-c:a", "pcm_s16le"],
        "flac" => &["-c:a", "flac"],
        "ogg" | "opus" => &["-c:a", "libopus", "-b:a", "160k"],
        other => {
            return Err(inp(format!(
                "podcast output extension {other:?} unsupported (mp3|m4a|wav|flac|ogg|opus)"
            )))
        }
    };
    Ok(args.iter().map(|s| s.to_string()).collect())
}

fn validate(req: &PodcastRequest) -> Result<()> {
    if req.width > 3840 || req.height > 3840 {
        return Err(inp("audiogram size too large (max 3840)"));
    }
    for t in &req.tracks {
        if !(-30.0..=30.0).contains(&t.gain_db) {
            return Err(inp(format!("track gain_db {} outside -30..=30", t.gain_db)));
        }
        if !(-1.0..=1.0).contains(&t.pan) {
            return Err(inp(format!("track pan {} outside -1..=1", t.pan)));
        }
        if t.offset_ms.abs() > 3_600_000 {
            return Err(inp("track offset_ms beyond 1h"));
        }
    }
    for c in &req.cut_ranges {
        if c.end_ms <= c.start_ms {
            return Err(inp(format!(
                "cut range {}..{} is empty/reversed",
                c.start_ms, c.end_ms
            )));
        }
    }
    match req.style.trim().to_ascii_lowercase().as_str() {
        "" | "wave" | "cline" | "freq" => {}
        other => return Err(inp(format!("unknown audiogram style {other:?} (wave|cline|freq)"))),
    }
    Ok(())
}

/// Align every track to track 0 by waveform correlation.
/// Returns reports with applied offsets (caller offset + sync).
fn align_tracks(tracks: &[PodcastTrack]) -> Result<Vec<TrackReport>> {
    if tracks.len() < 2 {
        return Err(inp("align needs at least 2 tracks"));
    }
    let reference = Path::new(&tracks[0].path);
    let ref_ms = audio_duration_ms(reference)?;
    let mut reports = vec![TrackReport {
        path: tracks[0].path.clone(),
        name: track_name(&tracks[0], 0),
        duration_ms: ref_ms,
        offset_ms: tracks[0].offset_ms,
        correlation: Some(1.0),
        ambiguity: Some(0.0),
    }];
    for (i, t) in tracks.iter().enumerate().skip(1) {
        let p = Path::new(&t.path);
        let ms = audio_duration_ms(p)?;
        // multicam_sync: offset = add to other's timestamps to
        // align with reference (positive = other started later,
        // so in the mix it must be delayed by that amount...
        // actually its content lags: delaying further is wrong;
        // see note in mix: we trim/delay by -offset convention
        // proven in multicam_render: other is seeked by offset).
        let sync = crate::color_audio::multicam_sync(reference, p)
            .map_err(|e| match e {
                crate::VideoError::NotMeasured(m) => DriverError::NotMeasured(format!(
                    "track {} ({}) cannot align: {m}",
                    i,
                    t.path
                )),
                other => DriverError::FfmpegError(other.to_string()),
            })?;
        reports.push(TrackReport {
            path: t.path.clone(),
            name: track_name(t, i),
            duration_ms: ms,
            // Mix placement: a track whose content lags the
            // reference by `offset` is placed at -offset (head
            // trimmed); one that started early is delayed.
            offset_ms: t.offset_ms - sync.offset_ms,
            correlation: Some(sync.correlation),
            ambiguity: Some(sync.ambiguity),
        });
    }
    Ok(reports)
}

fn track_name(t: &PodcastTrack, i: usize) -> String {
    if t.name.trim().is_empty() {
        format!("track {}", i + 1)
    } else {
        t.name.clone()
    }
}

/// Per-track filter chain: trim/delay to offset, gain, pan,
/// resample to a common format for amix.
fn track_filter(index: usize, t: &PodcastTrack, offset_ms: i64) -> String {
    let mut parts: Vec<String> = Vec::new();
    if offset_ms < 0 {
        parts.push(format!(
            "atrim=start={:.3},asetpts=PTS-STARTPTS",
            -offset_ms as f64 / 1000.0
        ));
    }
    parts.push("aresample=48000".into());
    parts.push("aformat=sample_fmts=fltp:channel_layouts=stereo".into());
    if t.gain_db != 0.0 {
        parts.push(format!("volume={:.2}dB", t.gain_db));
    }
    if t.pan != 0.0 {
        // Constant-power-ish pan via stereo gains.
        let l = ((1.0 - t.pan) / 2.0).sqrt() * std::f64::consts::SQRT_2;
        let r = ((1.0 + t.pan) / 2.0).sqrt() * std::f64::consts::SQRT_2;
        parts.push(format!("pan=stereo|c0={l:.4}*c0|c1={r:.4}*c1"));
    }
    if offset_ms > 0 {
        parts.push(format!("adelay={offset_ms}:all=1"));
    }
    format!("[{index}:a]{}[t{index}]", parts.join(","))
}

fn mix(req: &PodcastRequest) -> Result<PodcastResult> {
    if req.tracks.is_empty() {
        return Err(inp("mix needs tracks[] (at least one voice track)"));
    }
    let target = target_lufs(req)?;
    let inputs: Vec<PathBuf> = req.tracks.iter().map(|t| PathBuf::from(&t.path)).collect();
    let input_refs: Vec<&Path> = inputs.iter().map(|p| p.as_path()).collect();
    let output = output_path(req, &input_refs)?;
    let mut notes = Vec::new();
    let reports = if req.align && req.tracks.len() >= 2 {
        notes.push(
            "tracks aligned to track 1 by waveform cross-correlation (shared audio required; offsets reported)"
                .into(),
        );
        align_tracks(&req.tracks)?
    } else {
        let mut r = Vec::new();
        for (i, t) in req.tracks.iter().enumerate() {
            r.push(TrackReport {
                path: t.path.clone(),
                name: track_name(t, i),
                duration_ms: audio_duration_ms(Path::new(&t.path))?,
                offset_ms: t.offset_ms,
                correlation: None,
                ambiguity: None,
            });
        }
        r
    };
    // Render to a temp wav when chapters must be embedded after.
    let want_chapters = !req.chapters.is_empty();
    let render_out = if want_chapters {
        output.with_extension("mix-tmp.wav")
    } else {
        output.clone()
    };
    let mut args: Vec<String> = vec!["-y".into(), "-v".into(), "error".into()];
    for t in &req.tracks {
        args.extend(["-i".into(), t.path.clone()]);
    }
    let mut chains: Vec<String> = req
        .tracks
        .iter()
        .enumerate()
        .map(|(i, t)| track_filter(i, t, reports[i].offset_ms))
        .collect();
    let labels: String = (0..req.tracks.len()).map(|i| format!("[t{i}]")).collect();
    chains.push(format!(
        "{labels}amix=inputs={}:normalize=0:dropout_transition=0,\
         loudnorm=I={target:.1}:TP=-1.0:LRA=11,aresample=48000[a]",
        req.tracks.len()
    ));
    args.extend([
        "-filter_complex".into(),
        chains.join(";"),
        "-map".into(),
        "[a]".into(),
    ]);
    if want_chapters {
        args.extend(["-c:a".into(), "pcm_s16le".into()]);
    } else {
        args.extend(audio_codec_args(&output)?);
    }
    args.push(render_out.to_string_lossy().into_owned());
    run_ffmpeg(&args, "podcast mix")?;
    correct_loudness(&render_out, target)?;

    let mut chapters = req.chapters.clone();
    if want_chapters {
        embed_chapters(&render_out, &output, &chapters)?;
        let _ = std::fs::remove_file(&render_out);
        notes.push(format!("{} chapters embedded (ffprobe-verified)", chapters.len()));
    }
    let duration_ms = audio_duration_ms(&output)?;
    let measured = crate::color_audio::measure_lufs(&output);
    chapters.sort_by_key(|c| c.start_ms);
    notes.push(format!(
        "mixdown {} track(s), loudnorm to {target:.0} LUFS (measured on written file)",
        req.tracks.len()
    ));
    Ok(PodcastResult {
        action: req.action.clone(),
        output: output.display().to_string(),
        duration_ms,
        measured_lufs: measured,
        target_lufs: target,
        tracks: reports,
        youtube_chapters: youtube_chapters(&chapters),
        chapters,
        verified: duration_ms > 0
            && measured.map(|m| (m - target).abs() <= 1.5).unwrap_or(false),
        notes,
        ..Default::default()
    })
}

pub fn youtube_chapters(chapters: &[ChapterInput]) -> String {
    let mut sorted = chapters.to_vec();
    sorted.sort_by_key(|c| c.start_ms);
    sorted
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

fn ffmetadata(chapters: &[ChapterInput], duration_ms: u64) -> Result<String> {
    if chapters.is_empty() {
        return Err(inp("no chapters to embed"));
    }
    let mut sorted = chapters.to_vec();
    sorted.sort_by_key(|c| c.start_ms);
    let esc = |t: &str| {
        t.replace('\\', "\\\\")
            .replace('=', "\\=")
            .replace(';', "\\;")
            .replace('#', "\\#")
            .replace('\n', " ")
    };
    let mut out = String::from(";FFMETADATA1\n");
    for (i, c) in sorted.iter().enumerate() {
        if c.start_ms >= duration_ms {
            return Err(inp(format!(
                "chapter {:?} at {} ms beyond duration {duration_ms} ms",
                c.title, c.start_ms
            )));
        }
        let end = sorted
            .get(i + 1)
            .map(|n| n.start_ms)
            .unwrap_or(duration_ms)
            .min(duration_ms);
        if end <= c.start_ms {
            return Err(inp(format!("chapter {:?} has empty span", c.title)));
        }
        out.push_str(&format!(
            "[CHAPTER]\nTIMEBASE=1/1000\nSTART={}\nEND={}\ntitle={}\n",
            c.start_ms,
            end,
            esc(&c.title)
        ));
    }
    Ok(out)
}

/// Embed chapters by stream copy + ffmetadata; verify count.
fn embed_chapters(input: &Path, output: &Path, chapters: &[ChapterInput]) -> Result<usize> {
    let duration_ms = audio_duration_ms(input)?;
    let meta = ffmetadata(chapters, duration_ms)?;
    let meta_path = output.with_extension("ffmeta.txt");
    std::fs::write(&meta_path, &meta)
        .map_err(|e| inp(format!("write {}: {e}", meta_path.display())))?;
    // Stream-copy only when container/codec already match;
    // otherwise re-encode audio for the output container
    // (a WAV temp copied into .mp3 is invalid — measured).
    let same_ext = input.extension() == output.extension();
    let mut args: Vec<String> = vec![
        "-y".into(), "-v".into(), "error".into(),
        "-i".into(), input.to_string_lossy().into_owned(),
        "-i".into(), meta_path.to_string_lossy().into_owned(),
        "-map".into(), "0:a".into(),
        "-map_metadata".into(), "1".into(),
        "-map_chapters".into(), "1".into(),
    ];
    if same_ext {
        args.push("-codec".into());
        args.push("copy".into());
    } else {
        args.extend(audio_codec_args(output)?);
    }
    args.push(output.to_string_lossy().into_owned());
    let r = run_ffmpeg(&args, "podcast chapters embed");
    let _ = std::fs::remove_file(&meta_path);
    r?;
    let (code, out, err) = run_with_timeout(
        "ffprobe",
        &[
            "-v".into(), "error".into(),
            "-show_chapters".into(), "-of".into(), "json".into(),
            output.to_string_lossy().into_owned(),
        ],
        None, 120, None,
    )?;
    if code != 0 {
        return Err(DriverError::FfmpegError(format!(
            "ffprobe chapters exit {code}: {}",
            crate::render_util::tail(&err, 300)
        )));
    }
    let v: serde_json::Value = serde_json::from_str(&out)
        .map_err(|e| DriverError::FfmpegError(format!("chapters JSON: {e}")))?;
    let n = v["chapters"].as_array().map(|a| a.len()).unwrap_or(0);
    if n != chapters.len() {
        return Err(DriverError::FfmpegError(format!(
            "embedded {n} chapters, expected {} (container may not carry chapters)",
            chapters.len()
        )));
    }
    Ok(n)
}

/// Invert cut ranges into keep ranges over [0, duration].
pub fn keep_from_cuts(cuts: &[CutRange], duration_ms: u64) -> Vec<Interval> {
    let mut sorted: Vec<(u64, u64)> = cuts
        .iter()
        .map(|c| (c.start_ms.min(duration_ms), c.end_ms.min(duration_ms)))
        .filter(|(s, e)| e > s)
        .collect();
    sorted.sort();
    let mut keep = Vec::new();
    let mut cursor = 0u64;
    for (s, e) in sorted {
        if s > cursor {
            keep.push(Interval { start_ms: cursor, end_ms: s });
        }
        cursor = cursor.max(e);
    }
    if cursor < duration_ms {
        keep.push(Interval { start_ms: cursor, end_ms: duration_ms });
    }
    keep
}

/// Map a source time onto the kept timeline (None if cut).
pub fn map_time(t_ms: u64, keep: &[Interval]) -> Option<u64> {
    let mut offset = 0u64;
    for r in keep {
        if t_ms >= r.start_ms && t_ms < r.end_ms {
            return Some(offset + (t_ms - r.start_ms));
        }
        if t_ms < r.start_ms {
            return Some(offset);
        }
        offset += r.end_ms - r.start_ms;
    }
    None
}

/// Render kept audio ranges concatenated + loudnorm.
fn render_keep_ranges(
    source: &Path,
    keep: &[Interval],
    target: f64,
    output: &Path,
) -> Result<()> {
    if keep.is_empty() {
        return Err(DriverError::NotMeasured(
            "nothing left to keep after cuts".into(),
        ));
    }
    let mut chains: Vec<String> = Vec::new();
    for (i, r) in keep.iter().enumerate() {
        chains.push(format!(
            "[0:a]atrim=start={:.3}:end={:.3},asetpts=PTS-STARTPTS,\
             aresample=48000,aformat=sample_fmts=fltp:channel_layouts=stereo[k{i}]",
            r.start_ms as f64 / 1000.0,
            r.end_ms as f64 / 1000.0
        ));
    }
    let labels: String = (0..keep.len()).map(|i| format!("[k{i}]")).collect();
    chains.push(format!(
        "{labels}concat=n={}:v=0:a=1,loudnorm=I={target:.1}:TP=-1.0:LRA=11,aresample=48000[a]",
        keep.len()
    ));
    let mut args: Vec<String> = vec![
        "-y".into(), "-v".into(), "error".into(),
        "-i".into(), source.to_string_lossy().into_owned(),
        "-filter_complex".into(), chains.join(";"),
        "-map".into(), "[a]".into(),
    ];
    args.extend(audio_codec_args(output)?);
    args.push(output.to_string_lossy().into_owned());
    run_ffmpeg(&args, "podcast keep-ranges render")
}

/// Second loudness pass: single-pass loudnorm lands up to ~1.2 LU
/// off on sparse material (measured); measure the written file
/// and apply one exact gain correction when off by >0.4 LU.
fn correct_loudness(path: &Path, target: f64) -> Result<()> {
    let Some(measured) = crate::color_audio::measure_lufs(path) else {
        return Ok(());
    };
    let diff = target - measured;
    if diff.abs() <= 0.4 {
        return Ok(());
    }
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("wav");
    let tmp = PathBuf::from(format!("{}.loud-tmp.{ext}", path.display()));
    let mut args: Vec<String> = vec![
        "-y".into(), "-v".into(), "error".into(),
        "-i".into(), path.to_string_lossy().into_owned(),
        "-af".into(), format!("volume={diff:.2}dB,aresample=48000"),
    ];
    args.extend(audio_codec_args(path)?);
    args.push(tmp.to_string_lossy().into_owned());
    run_ffmpeg(&args, "podcast loudness correction")?;
    std::fs::rename(&tmp, path).map_err(|e| inp(format!("loudness correction move: {e}")))?;
    Ok(())
}

fn clean_or_transcript(req: &PodcastRequest) -> Result<PodcastResult> {
    let source_s = req
        .source
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| inp(format!("action {:?} needs source", req.action)))?;
    let source = Path::new(source_s);
    let duration_ms = audio_duration_ms(source)?;
    let output = output_path(req, &[source])?;
    let target = target_lufs(req)?;
    let mut notes = Vec::new();

    let (keep, removed_fillers, cleaned_text, retimed) = if !req.words.is_empty() {
        // Caller transcript: filler plan + explicit cuts.
        let mut words = req.words.clone();
        words.sort_by_key(|w| w.start_ms);
        for w in &words {
            if w.end_ms <= w.start_ms || w.end_ms > duration_ms + 1_000 {
                return Err(inp(format!(
                    "word {:?} timing {}..{} outside duration {duration_ms}ms",
                    w.text, w.start_ms, w.end_ms
                )));
            }
        }
        let remove = req.remove_fillers || req.action == "clean";
        let max_gap = if req.max_gap_ms > 0 {
            Some(req.max_gap_ms)
        } else if req.action == "transcript-edit" {
            Some(1_200)
        } else {
            None
        };
        let (mut ranges, removed, _retimed) =
            smart_local::plan_filler_removal(&words, duration_ms, 80, max_gap, remove);
        if !req.cut_ranges.is_empty() {
            // Intersect filler keep-ranges with explicit cuts.
            let cut_keep = keep_from_cuts(&req.cut_ranges, duration_ms);
            ranges = intersect_ranges(&ranges, &cut_keep);
            notes.push(format!("{} explicit cut range(s) applied", req.cut_ranges.len()));
        }
        if ranges.is_empty() {
            return Err(DriverError::NotMeasured(
                "every word was removed; nothing to keep".into(),
            ));
        }
        // Re-time kept words onto the final keep ranges.
        let kept_words: Vec<WordTiming> = words
            .iter()
            .filter(|w| !(remove && smart_local::is_filler(&w.text)))
            .filter(|w| {
                !req.cut_ranges
                    .iter()
                    .any(|c| w.start_ms >= c.start_ms && w.start_ms < c.end_ms)
            })
            .cloned()
            .collect();
        let retimed: Vec<WordTiming> = kept_words
            .iter()
            .filter_map(|w| {
                map_time(w.start_ms, &ranges).map(|s| WordTiming {
                    start_ms: s,
                    end_ms: s + (w.end_ms - w.start_ms),
                    text: w.text.clone(),
                })
            })
            .collect();
        let cleaned = retimed
            .iter()
            .map(|w| w.text.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        notes.push(
            "caller word timings (never invented); conservative en/fa filler list".into(),
        );
        (ranges, removed.len() as u32, cleaned, retimed)
    } else if req.action == "transcript-edit" && !req.cut_ranges.is_empty() {
        notes.push("explicit cut ranges only (no transcript supplied)".into());
        (keep_from_cuts(&req.cut_ranges, duration_ms), 0, String::new(), Vec::new())
    } else if req.action == "transcript-edit" {
        return Err(DriverError::Unsupported(
            "transcript-edit needs caller words[] or cut_ranges[] (no transcript weights; timings are never invented)"
                .into(),
        ));
    } else {
        // Measured silence cleaning.
        let noise = if req.silence_db == 0.0 { -35.0 } else { req.silence_db };
        let min_sil = if req.min_silence_ms == 0 { 700 } else { req.min_silence_ms };
        let silences = smart_local::silence_intervals(source, noise, min_sil)?;
        // Keep speech with 120 ms pad around silences; very long
        // silences shrink to a breath (max_gap) instead of vanishing.
        let max_gap = if req.max_gap_ms > 0 { req.max_gap_ms } else { 400 };
        let cuts: Vec<CutRange> = silences
            .iter()
            .filter(|iv| iv.end_ms - iv.start_ms > max_gap + 240)
            .map(|iv| CutRange {
                start_ms: iv.start_ms + 120,
                end_ms: iv.end_ms - 120 - max_gap.min(iv.end_ms - iv.start_ms - 240),
            })
            .filter(|c| c.end_ms > c.start_ms)
            .collect();
        notes.push(format!(
            "measured silence (noise {noise:.0} dB, min {min_sil} ms): {} silence(s), long pauses shrunk to ~{max_gap} ms breath",
            silences.len()
        ));
        (keep_from_cuts(&cuts, duration_ms), 0, String::new(), Vec::new())
    };

    let kept_ms: u64 = keep.iter().map(|r| r.end_ms - r.start_ms).sum();
    // Chapters (if any) are remapped through the cuts and embedded.
    let want_chapters = !req.chapters.is_empty();
    let render_out = if want_chapters {
        output.with_extension("clean-tmp.wav")
    } else {
        output.clone()
    };
    render_keep_ranges(source, &keep, target, &render_out)?;
    correct_loudness(&render_out, target)?;
    let mut chapters: Vec<ChapterInput> = req
        .chapters
        .iter()
        .filter_map(|c| {
            map_time(c.start_ms, &keep).map(|s| ChapterInput {
                start_ms: s,
                title: c.title.clone(),
            })
        })
        .collect();
    chapters.sort_by_key(|c| c.start_ms);
    chapters.dedup_by_key(|c| c.start_ms);
    if want_chapters && !chapters.is_empty() {
        embed_chapters(&render_out, &output, &chapters)?;
        let _ = std::fs::remove_file(&render_out);
        notes.push(format!("{} chapters remapped through cuts + embedded", chapters.len()));
    } else if want_chapters {
        std::fs::rename(&render_out, &output)
            .map_err(|e| inp(format!("move cleaned audio: {e}")))?;
        notes.push("all chapters fell inside cut ranges; none embedded".into());
    }
    let out_ms = audio_duration_ms(&output)?;
    let measured = crate::color_audio::measure_lufs(&output);
    Ok(PodcastResult {
        action: req.action.clone(),
        output: output.display().to_string(),
        duration_ms: out_ms,
        source_duration_ms: duration_ms,
        measured_lufs: measured,
        target_lufs: target,
        youtube_chapters: youtube_chapters(&chapters),
        chapters,
        keep_ranges: keep,
        kept_ms,
        removed_fillers,
        cleaned_text,
        retimed_words: retimed,
        verified: (out_ms as i64 - kept_ms as i64).abs() <= 400,
        notes,
        ..Default::default()
    })
}

pub fn intersect_ranges(a: &[Interval], b: &[Interval]) -> Vec<Interval> {
    let mut out = Vec::new();
    for x in a {
        for y in b {
            let s = x.start_ms.max(y.start_ms);
            let e = x.end_ms.min(y.end_ms);
            if e > s {
                out.push(Interval { start_ms: s, end_ms: e });
            }
        }
    }
    out.sort_by_key(|r| r.start_ms);
    out
}

fn chapters_action(req: &PodcastRequest) -> Result<PodcastResult> {
    let source_s = req
        .source
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| inp("chapters needs source"))?;
    let source = Path::new(source_s);
    let duration_ms = audio_duration_ms(source)?;
    let output = output_path(req, &[source])?;
    let mut notes = Vec::new();
    let mut chapters = req.chapters.clone();
    if chapters.is_empty() {
        if !req.auto_chapters {
            return Err(inp(
                "chapters needs chapters[] or auto_chapters=true (silence-gap boundaries)",
            ));
        }
        let min_ch = if req.min_chapter_ms == 0 { 60_000 } else { req.min_chapter_ms };
        let silences = smart_local::silence_intervals(source, -35.0, 800)?;
        chapters.push(ChapterInput { start_ms: 0, title: "Chapter 1".into() });
        let mut last = 0u64;
        for iv in &silences {
            let at = iv.end_ms;
            if at > last && at - last >= min_ch && at < duration_ms {
                chapters.push(ChapterInput {
                    start_ms: at,
                    title: format!("Chapter {}", chapters.len() + 1),
                });
                last = at;
            }
        }
        notes.push(format!(
            "auto chapters from {} measured silence gap(s), min {} ms; titles positional, semantics never invented",
            silences.len(),
            min_ch
        ));
    }
    chapters.sort_by_key(|c| c.start_ms);
    let n = embed_chapters(source, &output, &chapters)?;
    let out_ms = audio_duration_ms(&output)?;
    Ok(PodcastResult {
        action: req.action.clone(),
        output: output.display().to_string(),
        duration_ms: out_ms,
        source_duration_ms: duration_ms,
        youtube_chapters: youtube_chapters(&chapters),
        chapters,
        verified: n > 0 && (out_ms as i64 - duration_ms as i64).abs() <= 400,
        notes,
        ..Default::default()
    })
}

fn audiogram(req: &PodcastRequest) -> Result<PodcastResult> {
    let source_s = req
        .source
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| inp("audiogram needs source (audio)"))?;
    let source = Path::new(source_s);
    let duration_ms = audio_duration_ms(source)?;
    let mut inputs: Vec<&Path> = vec![source];
    let cover_path = req.cover.as_deref().map(Path::new);
    if let Some(c) = cover_path {
        if !c.is_file() {
            return Err(inp(format!("cover not found: {}", c.display())));
        }
        inputs.push(c);
    }
    let output = output_path(req, &inputs)?;
    let w = if req.width == 0 { 1080 } else { req.width } & !1;
    let h = if req.height == 0 { 1080 } else { req.height } & !1;
    let style = if req.style.is_empty() {
        "wave".to_string()
    } else {
        req.style.to_ascii_lowercase()
    };
    let color = {
        let c = req.color.trim().trim_start_matches('#');
        if c.is_empty() {
            "F5A623".to_string()
        } else if c.len() == 6 && c.chars().all(|x| x.is_ascii_hexdigit()) {
            c.to_ascii_uppercase()
        } else {
            return Err(inp(format!("color {c:?} is not RRGGBB hex")));
        }
    };
    require_filter("showwaves", "audiogram waveform")?;

    // Background PNG in Rust: cover (centre-crop decode) or a
    // dark gradient, darkened, title/subtitle drawn with the
    // bundled Liberation Sans + Persian shaping.
    let mut rgba: Vec<u8> = if let Some(c) = cover_path {
        crate::frameio::decode_rgba_image(c, w, h)?
    } else {
        let mut buf = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            let t = y as f32 / h.max(1) as f32;
            let (r, g, b) = (
                (18.0 + 26.0 * t) as u8,
                (16.0 + 14.0 * t) as u8,
                (34.0 + 30.0 * (1.0 - t)) as u8,
            );
            for x in 0..w {
                let i = ((y * w + x) * 4) as usize;
                buf[i] = r;
                buf[i + 1] = g;
                buf[i + 2] = b;
                buf[i + 3] = 255;
            }
        }
        buf
    };
    if cover_path.is_some() {
        for px in rgba.chunks_exact_mut(4) {
            px[0] = (px[0] as f32 * 0.55) as u8;
            px[1] = (px[1] as f32 * 0.55) as u8;
            px[2] = (px[2] as f32 * 0.55) as u8;
            px[3] = 255;
        }
    }
    // RGB24 copy for text drawing, then back to RGBA.
    let mut rgb: Vec<u8> = Vec::with_capacity((w * h * 3) as usize);
    for px in rgba.chunks_exact(4) {
        rgb.extend_from_slice(&px[..3]);
    }
    if !req.title.trim().is_empty() {
        crate::frameio::draw_text_rgb(
            &mut rgb, w, h, &req.title,
            w as f32 / 2.0, h as f32 * 0.20,
            (w as f32 / 14.0).clamp(28.0, 96.0),
            [255, 255, 255],
        );
    }
    if !req.subtitle.trim().is_empty() {
        crate::frameio::draw_text_rgb(
            &mut rgb, w, h, &req.subtitle,
            w as f32 / 2.0, h as f32 * 0.30,
            (w as f32 / 26.0).clamp(18.0, 54.0),
            [230, 220, 200],
        );
    }
    for (i, px) in rgba.chunks_exact_mut(4).enumerate() {
        px[..3].copy_from_slice(&rgb[i * 3..i * 3 + 3]);
        px[3] = 255;
    }
    let bg_path = output.with_extension("audiogram-bg.png");
    std::fs::write(&bg_path, crate::vector_motion::encode_png(w, h, &rgba))
        .map_err(|e| inp(format!("write {}: {e}", bg_path.display())))?;

    let wave_h = (h / 4).max(80) & !1;
    let wave_y = h * 3 / 5;
    let wave = match style.as_str() {
        "freq" => {
            require_filter("showfreqs", "audiogram freq")?;
            format!(
                "[0:a]showfreqs=s={w}x{wave_h}:mode=bar:ascale=log:fscale=log:colors=0x{color}[wv]"
            )
        }
        "cline" => format!(
            "[0:a]showwaves=s={w}x{wave_h}:mode=cline:rate=30:colors=0x{color}[wv]"
        ),
        _ => format!(
            "[0:a]showwaves=s={w}x{wave_h}:mode=line:rate=30:colors=0x{color}[wv]"
        ),
    };
    let complex = format!(
        "{wave};[1:v][wv]overlay=0:{wave_y}:format=auto,format=yuv420p[v]"
    );
    let args: Vec<String> = vec![
        "-y".into(), "-v".into(), "error".into(),
        "-i".into(), source.to_string_lossy().into_owned(),
        "-loop".into(), "1".into(),
        "-framerate".into(), "30".into(),
        "-i".into(), bg_path.to_string_lossy().into_owned(),
        "-filter_complex".into(), complex,
        "-map".into(), "[v]".into(),
        "-map".into(), "0:a".into(),
        "-c:v".into(), "libx264".into(),
        "-preset".into(), "veryfast".into(),
        "-pix_fmt".into(), "yuv420p".into(),
        "-r".into(), "30".into(),
        "-c:a".into(), "aac".into(), "-b:a".into(), "192k".into(),
        "-shortest".into(),
        output.to_string_lossy().into_owned(),
    ];
    let r = run_ffmpeg(&args, "podcast audiogram");
    let _ = std::fs::remove_file(&bg_path);
    r?;
    let info = crate::render_util::probe_media(&output)?;
    let measured = crate::color_audio::measure_lufs(&output);
    Ok(PodcastResult {
        action: req.action.clone(),
        output: output.display().to_string(),
        duration_ms: info.duration_ms,
        source_duration_ms: duration_ms,
        measured_lufs: measured,
        width: info.width,
        height: info.height,
        verified: info.width == w
            && info.height == h
            && (info.duration_ms as i64 - duration_ms as i64).abs() <= 600,
        notes: vec![format!(
            "audiogram {style} waveform over {} (title shaped in Rust, bundled Liberation Sans)",
            if cover_path.is_some() { "darkened cover" } else { "generated gradient" }
        )],
        ..Default::default()
    })
}

pub fn run_podcast(req: &PodcastRequest) -> Result<PodcastResult> {
    validate(req)?;
    match req.action.as_str() {
        "align" => {
            let reports = align_tracks(&req.tracks)?;
            let mut result = PodcastResult {
                action: req.action.clone(),
                tracks: reports,
                verified: true,
                notes: vec![
                    "offsets are mix placement (negative = head trimmed); correlation/ambiguity measured"
                        .into(),
                ],
                ..Default::default()
            };
            if !req.output.trim().is_empty() {
                // Align + mix in one call.
                let mut mix_req = req.clone();
                mix_req.action = "mix".into();
                mix_req.align = true;
                let mixed = mix(&mix_req)?;
                result.output = mixed.output;
                result.duration_ms = mixed.duration_ms;
                result.measured_lufs = mixed.measured_lufs;
                result.target_lufs = mixed.target_lufs;
                result.verified = mixed.verified;
                result.notes.extend(mixed.notes);
            }
            Ok(result)
        }
        "mix" => mix(req),
        "clean" | "transcript-edit" => clean_or_transcript(req),
        "chapters" => chapters_action(req),
        "audiogram" => audiogram(req),
        other => Err(inp(format!(
            "unknown podcast action {other:?} (align|mix|clean|chapters|audiogram|transcript-edit)"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keep_from_cuts_and_map() {
        let cuts = vec![
            CutRange { start_ms: 1000, end_ms: 2000 },
            CutRange { start_ms: 1500, end_ms: 3000 },
            CutRange { start_ms: 9000, end_ms: 12000 },
        ];
        let keep = keep_from_cuts(&cuts, 10_000);
        assert_eq!(
            keep,
            vec![
                Interval { start_ms: 0, end_ms: 1000 },
                Interval { start_ms: 3000, end_ms: 9000 },
            ]
        );
        assert_eq!(map_time(500, &keep), Some(500));
        assert_eq!(map_time(4000, &keep), Some(2000));
        assert_eq!(map_time(9500, &keep), None);
    }

    #[test]
    fn intersect_and_youtube() {
        let a = vec![Interval { start_ms: 0, end_ms: 5000 }];
        let b = vec![Interval { start_ms: 2000, end_ms: 3000 }];
        assert_eq!(intersect_ranges(&a, &b), b);
        let ch = vec![
            ChapterInput { start_ms: 65_000, title: "\u{62f}\u{648}\u{645}".into() },
            ChapterInput { start_ms: 0, title: "Intro".into() },
        ];
        assert_eq!(youtube_chapters(&ch), "0:00 Intro\n1:05 \u{62f}\u{648}\u{645}");
    }

    #[test]
    fn ffmetadata_escapes_and_bounds() {
        let ch = vec![ChapterInput { start_ms: 0, title: "a=b;c#d".into() }];
        let meta = ffmetadata(&ch, 10_000).unwrap();
        assert!(meta.contains("title=a\\=b\\;c\\#d"));
        let bad = vec![ChapterInput { start_ms: 20_000, title: "x".into() }];
        assert!(ffmetadata(&bad, 10_000).is_err());
    }

    #[test]
    fn validate_refusals() {
        let mut r = PodcastRequest::default();
        r.tracks.push(PodcastTrack { pan: 2.0, ..Default::default() });
        assert_eq!(validate(&r).unwrap_err().mcp_kind(), "input");
        r.tracks[0].pan = 0.0;
        r.style = "sparkle".into();
        assert!(validate(&r).is_err());
    }
}
