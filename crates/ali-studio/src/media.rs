//! Media round (2026-12-14): real media bin, waveform peaks,
//! markers/chapters, 540p proxies, relink.
//!
//! Everything here is measured from the caller's files with
//! ffprobe/ffmpeg subprocesses — nothing is invented: a missing
//! file is `input`, a file with no audio stream refuses waveform
//! `unsupported`, chapter/proxy outputs are verified by re-probing
//! the written file. No model weights are involved.

use crate::project_file::MediaEntry;
use crate::{
    Clip, Marker, Project, RationalTime, TimeRange, TimelineItem, Track, TrackKind, VideoError,
};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

fn run(cmd: &str, args: &[String]) -> Result<(i32, Vec<u8>, String), VideoError> {
    let out = std::process::Command::new(cmd)
        .args(args)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .map_err(|e| VideoError::MissingTool(format!("failed to spawn {cmd}: {e}")))?;
    Ok((
        out.status.code().unwrap_or(-1),
        out.stdout,
        String::from_utf8_lossy(&out.stderr).into_owned(),
    ))
}

fn ffmpeg_ok(args: &[String], what: &str) -> Result<Vec<u8>, VideoError> {
    let (code, stdout, stderr) = run("ffmpeg", args)?;
    if code != 0 {
        let tail: String = stderr.chars().rev().take(600).collect::<String>()
            .chars().rev().collect();
        return Err(VideoError::RenderFailed(format!(
            "ffmpeg {what} exit {code}: {tail}"
        )));
    }
    Ok(stdout)
}

/// One imported media-bin item: ffprobe-measured metadata.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MediaItem {
    pub path: String,
    pub name: String,
    /// "video" | "audio" | "image" (measured from streams).
    pub kind: String,
    pub duration_ms: u64,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub fps: Option<f64>,
    pub video_codec: Option<String>,
    pub audio_codec: Option<String>,
    pub channels: Option<u32>,
    pub has_audio: bool,
    /// Thumbnail PNG written at import, if a thumb dir was given.
    #[serde(default)]
    pub thumbnail_path: Option<String>,
    /// 540p proxy file, once generated (see `make_proxy`).
    #[serde(default)]
    pub proxy_path: Option<String>,
}

impl MediaItem {
    pub fn detail(&self) -> String {
        match (self.width, self.height) {
            (Some(w), Some(h)) => format!(
                "{w}x{h}{} {}",
                self.fps.map(|f| format!(" {f:.0}fps")).unwrap_or_default(),
                self.video_codec.as_deref().unwrap_or("")
            )
            .trim()
            .to_string(),
            _ => format!(
                "{} {}ch",
                self.audio_codec.as_deref().unwrap_or("audio"),
                self.channels.unwrap_or(0)
            ),
        }
    }
    pub fn to_entry(&self) -> MediaEntry {
        MediaEntry {
            path: self.path.clone(),
            kind: self.kind.clone(),
            duration_ms: Some(self.duration_ms),
            detail: self.detail(),
            proxy_path: self.proxy_path.clone(),
            thumbnail_path: self.thumbnail_path.clone(),
        }
    }
    pub fn missing(&self) -> bool {
        !Path::new(&self.path).exists()
    }
    /// Source to use for preview/render: proxy only when the caller
    /// toggled proxies on AND a proxy file exists; the label says
    /// which one was picked so a proxy render is never passed off
    /// as full-resolution.
    pub fn resolve_source(&self, use_proxy: bool) -> (String, &'static str) {
        if use_proxy {
            if let Some(p) = &self.proxy_path {
                if Path::new(p).exists() {
                    return (p.clone(), "proxy-540p");
                }
            }
        }
        (self.path.clone(), "original")
    }
}

/// Import one file into the media bin: ffprobe metadata plus an
/// optional thumbnail PNG in `thumb_dir` (video frame at ~10% /
/// image scaled / audio waveform picture). A thumbnail failure is
/// reported in the item as absent, never faked.
pub fn import_media(path: &Path, thumb_dir: Option<&Path>) -> Result<MediaItem, VideoError> {
    if !path.exists() {
        return Err(VideoError::InputNotFound(path.to_path_buf()));
    }
    let report = crate::probe_sync(&path.to_path_buf())?;
    let is_image = report.video_codec.is_some()
        && report.duration_s <= 0.1
        && matches!(
            report.video_codec.as_deref(),
            Some("png" | "mjpeg" | "bmp" | "webp" | "gif")
        );
    let kind = if is_image {
        "image"
    } else if report.video_codec.is_some() {
        "video"
    } else if report.audio_codec.is_some() {
        "audio"
    } else {
        return Err(VideoError::Unsupported(format!(
            "no video or audio stream in {} — not importable media",
            path.display()
        )));
    };
    let mut item = MediaItem {
        path: path.to_string_lossy().into_owned(),
        name: path
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "media".into()),
        kind: kind.to_string(),
        duration_ms: (report.duration_s * 1000.0).round() as u64,
        width: report.width,
        height: report.height,
        fps: report.fps,
        video_codec: report.video_codec.clone(),
        audio_codec: report.audio_codec.clone(),
        channels: report.channels,
        has_audio: report.audio_codec.is_some(),
        thumbnail_path: None,
        proxy_path: None,
    };
    if let Some(dir) = thumb_dir {
        std::fs::create_dir_all(dir)?;
        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "media".into());
        let thumb = dir.join(format!("{stem}.thumb.png"));
        // Perf/cache: thumbnail keyed by source size+mtime+kind;
        // a hit copies the cached PNG, no ffmpeg run.
        let cache_key = crate::cache::source_key("thumbnails", path, kind).ok();
        if let Some(key) = &cache_key {
            if let Some(hit) = crate::cache::lookup("thumbnails", key, "png") {
                if std::fs::copy(&hit, &thumb).is_ok() {
                    item.thumbnail_path =
                        Some(thumb.to_string_lossy().into_owned());
                    return Ok(item);
                }
            }
        }
        let src = path.to_string_lossy().into_owned();
        let dst = thumb.to_string_lossy().into_owned();
        let args: Vec<String> = match kind {
            "audio" => vec![
                "-v".into(), "error".into(), "-y".into(), "-i".into(), src,
                "-filter_complex".into(),
                "showwavespic=s=320x90:colors=#f0a832".into(),
                "-frames:v".into(), "1".into(), dst.clone(),
            ],
            "image" => vec![
                "-v".into(), "error".into(), "-y".into(), "-i".into(), src,
                "-vf".into(), "scale=320:-2".into(),
                "-frames:v".into(), "1".into(), dst.clone(),
            ],
            _ => {
                let at = (report.duration_s * 0.1).min(2.0);
                vec![
                    "-v".into(), "error".into(), "-y".into(),
                    "-ss".into(), format!("{at:.3}"), "-i".into(), src,
                    "-vf".into(), "scale=320:-2".into(),
                    "-frames:v".into(), "1".into(), dst.clone(),
                ]
            }
        };
        if ffmpeg_ok(&args, "thumbnail").is_ok() && thumb.exists() {
            if let Some(key) = &cache_key {
                let _ = crate::cache::store("thumbnails", key, "png", &thumb);
            }
            item.thumbnail_path = Some(dst);
        }
    }
    Ok(item)
}

/// Append an imported item to the timeline: video/image to the
/// first video track (created if absent), audio to the first audio
/// track. Image clips get a 5 s still duration (labelled in the
/// clip name metadata). Returns (track_idx, item_idx).
pub fn add_to_timeline(
    project: &mut Project,
    item: &MediaItem,
) -> Result<(usize, usize), VideoError> {
    let fps = project.timeline.fps.max(1);
    let want = if item.kind == "audio" {
        TrackKind::Audio
    } else {
        TrackKind::Video
    };
    let track_idx = match project.timeline.tracks.iter().position(|t| t.kind == want) {
        Some(i) => i,
        None => {
            project.timeline.tracks.push(Track {
                kind: want,
                name: if want == TrackKind::Audio { "A1".into() } else { "V1".into() },
                items: Vec::new(),
             ..Default::default() });
            project.timeline.tracks.len() - 1
        }
    };
    if project.timeline.tracks[track_idx].locked {
        return Err(VideoError::InvalidInput(format!(
            "track {:?} is locked — unlock it before adding media",
            project.timeline.tracks[track_idx].name
        )));
    }
    let dur_s = if item.kind == "image" {
        5.0
    } else {
        item.duration_ms as f64 / 1000.0
    };
    if dur_s <= 0.0 {
        return Err(VideoError::InvalidInput(format!(
            "media {} has zero measured duration — cannot place on timeline",
            item.path
        )));
    }
    let frames = ((dur_s * fps as f64).round() as i64).max(1);
    let mut clip = Clip {
        name: item.name.clone(),
        source: PathBuf::from(&item.path),
        source_range: TimeRange {
            start: RationalTime { value: 0, rate: fps },
            duration: RationalTime { value: frames, rate: fps },
        },
        available_range: Some(TimeRange {
            start: RationalTime { value: 0, rate: fps },
            duration: RationalTime { value: frames, rate: fps },
        }),
        speed: 1.0,
        enabled: true,
        effects: Vec::new(),
        metadata: serde_json::Map::new(),
     ..Default::default() };
    if item.kind == "image" {
        clip.metadata.insert(
            "still_duration_s".into(),
            serde_json::json!(5.0),
        );
    }
    if let Some(proxy) = &item.proxy_path {
        clip.metadata
            .insert("proxy_path".into(), serde_json::json!(proxy));
    }
    let track = &mut project.timeline.tracks[track_idx];
    track.items.push(TimelineItem::Clip(clip));
    Ok((track_idx, track.items.len() - 1))
}

// ---------------------------------------------------------------------------
// Waveform peaks + levels
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Waveform {
    pub path: String,
    pub duration_ms: u64,
    pub sample_rate: u32,
    /// Peak amplitude per bucket, 0.0..=1.0.
    pub peaks: Vec<f32>,
    /// RMS per bucket, 0.0..=1.0 (levels meter data).
    pub rms: Vec<f32>,
    pub peak_dbfs: f64,
    pub rms_dbfs: f64,
}

/// Pure bucket math over mono s16 samples (unit-tested).
pub fn peaks_from_samples(samples: &[i16], buckets: usize) -> (Vec<f32>, Vec<f32>) {
    let buckets = buckets.max(1);
    let mut peaks = vec![0.0f32; buckets];
    let mut rms = vec![0.0f32; buckets];
    if samples.is_empty() {
        return (peaks, rms);
    }
    for (i, s) in samples.iter().enumerate() {
        let b = (i * buckets / samples.len()).min(buckets - 1);
        let v = (*s as f32 / 32768.0).abs();
        if v > peaks[b] {
            peaks[b] = v;
        }
        rms[b] += v * v;
    }
    let per = (samples.len() as f32 / buckets as f32).max(1.0);
    for r in &mut rms {
        *r = (*r / per).sqrt().min(1.0);
    }
    (peaks, rms)
}

/// Decode audio to mono PCM (8 kHz is plenty for peaks) in Rust
/// and bucket it. No audio stream refuses `unsupported`.
pub fn waveform_peaks(path: &Path, buckets: usize) -> Result<Waveform, VideoError> {
    if !path.exists() {
        return Err(VideoError::InputNotFound(path.to_path_buf()));
    }
    let buckets = buckets.clamp(16, 4096);
    // Perf/cache: peaks JSON keyed by source size+mtime+buckets.
    let cache_key =
        crate::cache::source_key("waveforms", path, &format!("buckets={buckets}")).ok();
    if let Some(key) = &cache_key {
        if let Some(hit) = crate::cache::lookup("waveforms", key, "json") {
            if let Ok(bytes) = std::fs::read(&hit) {
                if let Ok(mut w) = serde_json::from_slice::<Waveform>(&bytes) {
                    w.path = path.to_string_lossy().into_owned();
                    return Ok(w);
                }
            }
        }
    }
    let report = crate::probe_sync(&path.to_path_buf())?;
    if report.audio_codec.is_none() {
        return Err(VideoError::Unsupported(format!(
            "no audio stream in {} — waveform not measured",
            path.display()
        )));
    }
    let args: Vec<String> = vec![
        "-v".into(), "error".into(), "-i".into(),
        path.to_string_lossy().into_owned(),
        "-vn".into(), "-ac".into(), "1".into(), "-ar".into(), "8000".into(),
        "-f".into(), "s16le".into(), "pipe:1".into(),
    ];
    let bytes = ffmpeg_ok(&args, "waveform decode")?;
    let samples: Vec<i16> = bytes
        .chunks_exact(2)
        .map(|c| i16::from_le_bytes([c[0], c[1]]))
        .collect();
    if samples.is_empty() {
        return Err(VideoError::NotMeasured(format!(
            "audio decode of {} produced no samples",
            path.display()
        )));
    }
    let (peaks, rms) = peaks_from_samples(&samples, buckets);
    let peak = peaks.iter().cloned().fold(0.0f32, f32::max) as f64;
    let mean_sq = samples
        .iter()
        .map(|s| (*s as f64 / 32768.0).powi(2))
        .sum::<f64>()
        / samples.len() as f64;
    let rms_all = mean_sq.sqrt();
    let db = |v: f64| if v > 0.0 { 20.0 * v.log10() } else { -120.0 };
    let waveform = Waveform {
        path: path.to_string_lossy().into_owned(),
        duration_ms: (report.duration_s * 1000.0).round() as u64,
        sample_rate: 8000,
        peaks,
        rms,
        peak_dbfs: db(peak),
        rms_dbfs: db(rms_all),
    };
    if let Some(key) = &cache_key {
        if let Ok(bytes) = serde_json::to_vec(&waveform) {
            let _ = crate::cache::store_bytes("waveforms", key, "json", &bytes);
        }
    }
    Ok(waveform)
}

/// Level (peak dBFS) of the bucket covering `t_ms` — scrub meter.
pub fn level_dbfs_at(w: &Waveform, t_ms: u64) -> f64 {
    if w.peaks.is_empty() || w.duration_ms == 0 {
        return -120.0;
    }
    let idx = ((t_ms as usize * w.peaks.len()) / w.duration_ms as usize)
        .min(w.peaks.len() - 1);
    let v = w.peaks[idx] as f64;
    if v > 0.0 { 20.0 * v.log10() } else { -120.0 }
}

// ---------------------------------------------------------------------------
// Markers / chapters
// ---------------------------------------------------------------------------

pub fn add_marker(
    project: &mut Project,
    frame: i64,
    comment: &str,
) -> Result<usize, VideoError> {
    if frame < 0 {
        return Err(VideoError::InvalidInput(format!(
            "marker frame must be >= 0, got {frame}"
        )));
    }
    let fps = project.timeline.fps.max(1);
    project.timeline.markers.push(Marker {
        time: RationalTime { value: frame, rate: fps },
        comment: comment.trim().to_string(),
    });
    project
        .timeline
        .markers
        .sort_by_key(|m| m.time.value);
    Ok(project.timeline.markers.len())
}

/// Sorted (start_ms, title) chapters from timeline markers.
/// Empty titles become "Chapter N"; a chapter at 0 is NOT
/// invented here — YouTube export adds its required 0:00 line
/// labelled as such, ffmetadata keeps only real markers.
pub fn chapters(project: &Project) -> Vec<(u64, String)> {
    let mut ms: Vec<(u64, String)> = project
        .timeline
        .markers
        .iter()
        .map(|m| {
            (
                (m.time.seconds() * 1000.0).round() as u64,
                m.comment.clone(),
            )
        })
        .collect();
    ms.sort_by_key(|(t, _)| *t);
    ms.dedup_by_key(|(t, _)| *t);
    ms.into_iter()
        .enumerate()
        .map(|(i, (t, title))| {
            (
                t,
                if title.trim().is_empty() {
                    format!("Chapter {}", i + 1)
                } else {
                    title
                },
            )
        })
        .collect()
}

fn fmt_ts(ms: u64, force_hours: bool) -> String {
    let s = ms / 1000;
    if force_hours || s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// YouTube chapter text: first line must be 0:00 (YouTube rule);
/// if the first marker is later, a "0:00 Intro" line is prepended
/// and that is visible in the output, not hidden.
pub fn youtube_chapters_text(project: &Project) -> Result<String, VideoError> {
    let ch = chapters(project);
    if ch.is_empty() {
        return Err(VideoError::InvalidInput(
            "no timeline markers — add markers before exporting chapters".into(),
        ));
    }
    let hours = ch.last().map(|(t, _)| *t >= 3_600_000).unwrap_or(false);
    let mut lines = Vec::new();
    if ch[0].0 != 0 {
        lines.push(format!("{} Intro", fmt_ts(0, hours)));
    }
    for (t, title) in &ch {
        lines.push(format!("{} {}", fmt_ts(*t, hours), title));
    }
    Ok(lines.join("\n") + "\n")
}

/// ffmetadata chapter block (timebase 1/1000). Titles escaped per
/// ffmetadata rules (= ; # \ and newline).
pub fn ffmetadata_chapters(project: &Project, duration_ms: u64) -> Result<String, VideoError> {
    let ch = chapters(project);
    if ch.is_empty() {
        return Err(VideoError::InvalidInput(
            "no timeline markers — nothing to embed".into(),
        ));
    }
    let esc = |s: &str| {
        s.replace('\\', "\\\\")
            .replace('=', "\\=")
            .replace(';', "\\;")
            .replace('#', "\\#")
            .replace('\n', " ")
    };
    let mut out = String::from(";FFMETADATA1\n");
    for (i, (start, title)) in ch.iter().enumerate() {
        let end = ch
            .get(i + 1)
            .map(|(t, _)| *t)
            .unwrap_or(duration_ms)
            .max(start + 1);
        out.push_str(&format!(
            "[CHAPTER]\nTIMEBASE=1/1000\nSTART={start}\nEND={end}\ntitle={}\n",
            esc(title)
        ));
    }
    Ok(out)
}

/// Embed timeline markers as MP4 chapters (stream copy, no
/// re-encode) and verify by re-probing `-show_chapters`.
pub fn embed_chapters(
    input: &Path,
    output: &Path,
    project: &Project,
) -> Result<usize, VideoError> {
    if !input.exists() {
        return Err(VideoError::InputNotFound(input.to_path_buf()));
    }
    if input == output {
        return Err(VideoError::InvalidInput(
            "chapters embed must never overwrite its input".into(),
        ));
    }
    let report = crate::probe_sync(&input.to_path_buf())?;
    let meta = ffmetadata_chapters(project, (report.duration_s * 1000.0) as u64)?;
    let meta_path = output.with_extension("ffmeta.txt");
    std::fs::write(&meta_path, &meta)?;
    let args: Vec<String> = vec![
        "-v".into(), "error".into(), "-y".into(),
        "-i".into(), input.to_string_lossy().into_owned(),
        "-i".into(), meta_path.to_string_lossy().into_owned(),
        "-map_metadata".into(), "1".into(),
        "-map_chapters".into(), "1".into(),
        "-codec".into(), "copy".into(),
        output.to_string_lossy().into_owned(),
    ];
    let r = ffmpeg_ok(&args, "embed chapters");
    let _ = std::fs::remove_file(&meta_path);
    r?;
    // Verify: ffprobe -show_chapters on the written file.
    let (code, stdout, stderr) = run(
        "ffprobe",
        &[
            "-v".into(), "error".into(), "-show_chapters".into(),
            "-of".into(), "json".into(),
            output.to_string_lossy().into_owned(),
        ],
    )?;
    if code != 0 {
        return Err(VideoError::VerifyFailed(format!(
            "ffprobe chapters exit {code}: {stderr}"
        )));
    }
    let v: serde_json::Value = serde_json::from_slice(&stdout)
        .map_err(|e| VideoError::VerifyFailed(format!("chapters JSON: {e}")))?;
    let n = v["chapters"].as_array().map(|a| a.len()).unwrap_or(0);
    let want = chapters(project).len();
    if n != want {
        return Err(VideoError::VerifyFailed(format!(
            "embedded {n} chapters, expected {want}"
        )));
    }
    Ok(n)
}

// ---------------------------------------------------------------------------
// Proxy + relink
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProxyResult {
    pub source: String,
    pub proxy_path: String,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u64,
    pub label: String,
}

/// Generate a 540p editing proxy (height 540, even width, fast
/// preset, AAC 96k when audio exists). Audio-only media refuses
/// `unsupported` — a proxy of audio is the audio itself.
pub fn make_proxy(input: &Path, out_dir: &Path) -> Result<ProxyResult, VideoError> {
    if !input.exists() {
        return Err(VideoError::InputNotFound(input.to_path_buf()));
    }
    let report = crate::probe_sync(&input.to_path_buf())?;
    if report.video_codec.is_none() {
        return Err(VideoError::Unsupported(format!(
            "no video stream in {} — proxy not applicable",
            input.display()
        )));
    }
    std::fs::create_dir_all(out_dir)?;
    let stem = input
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "media".into());
    let proxy = out_dir.join(format!("{stem}.proxy540.mp4"));
    // Perf/cache: an unchanged source reuses the cached proxy
    // (copied to the caller's out dir, still re-probed below).
    let cache_key = crate::cache::source_key("proxy", input, "540p").ok();
    let cache_hit = cache_key.as_ref().and_then(|key| {
        crate::cache::lookup("proxy", key, "mp4")
            .filter(|hit| std::fs::copy(hit, &proxy).is_ok())
    });
    if cache_hit.is_none() {
    let mut args: Vec<String> = vec![
        "-v".into(), "error".into(), "-y".into(),
        "-i".into(), input.to_string_lossy().into_owned(),
        "-vf".into(), "scale=-2:540".into(),
        "-c:v".into(), "libx264".into(), "-preset".into(), "veryfast".into(),
        "-crf".into(), "28".into(),
    ];
    if report.audio_codec.is_some() {
        args.extend(["-c:a".into(), "aac".into(), "-b:a".into(), "96k".into()]);
    } else {
        args.push("-an".into());
    }
    args.push(proxy.to_string_lossy().into_owned());
    ffmpeg_ok(&args, "proxy 540p")?;
    if let Some(key) = &cache_key {
        let _ = crate::cache::store("proxy", key, "mp4", &proxy);
    }
    }
    let check = crate::probe_sync(&proxy)?;
    let (w, h) = (check.width.unwrap_or(0), check.height.unwrap_or(0));
    if h != 540 {
        return Err(VideoError::VerifyFailed(format!(
            "proxy height {h}, expected 540"
        )));
    }
    Ok(ProxyResult {
        source: input.to_string_lossy().into_owned(),
        proxy_path: proxy.to_string_lossy().into_owned(),
        width: w,
        height: h,
        duration_ms: (check.duration_s * 1000.0).round() as u64,
        label: if cache_hit.is_some() {
            "proxy-540p (cache hit; editing only)".into()
        } else {
            "proxy-540p (editing only; render from original unless toggled)".into()
        },
    })
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RelinkReport {
    pub relinked: Vec<(String, String)>,
    pub still_missing: Vec<String>,
}

/// Relink missing media: for every bin entry / timeline clip whose
/// file is gone, look for the same file name inside `dir`
/// (non-recursive). Found files update bin + clip sources;
/// everything else is listed still-missing, never guessed.
pub fn relink_missing(
    project: &mut Project,
    media: &mut [MediaEntry],
    dir: &Path,
) -> Result<RelinkReport, VideoError> {
    if !dir.is_dir() {
        return Err(VideoError::InvalidInput(format!(
            "relink dir {} is not a directory",
            dir.display()
        )));
    }
    let mut report = RelinkReport::default();
    let find = |old: &str| -> Option<PathBuf> {
        let name = Path::new(old).file_name()?;
        let cand = dir.join(name);
        if cand.exists() && cand != Path::new(old) {
            Some(cand)
        } else {
            None
        }
    };
    for entry in media.iter_mut() {
        if !Path::new(&entry.path).exists() {
            match find(&entry.path) {
                Some(new) => {
                    report
                        .relinked
                        .push((entry.path.clone(), new.to_string_lossy().into_owned()));
                    entry.path = new.to_string_lossy().into_owned();
                }
                None => report.still_missing.push(entry.path.clone()),
            }
        }
    }
    for track in &mut project.timeline.tracks {
        for item in &mut track.items {
            if let TimelineItem::Clip(clip) = item {
                if !clip.source.exists() {
                    if let Some(new) = find(&clip.source.to_string_lossy()) {
                        clip.source = new;
                    }
                }
            }
        }
    }
    report.still_missing.sort();
    report.still_missing.dedup();
    Ok(report)
}

/// Bin entries whose file is gone (for the GUI missing badge).
pub fn missing_media(media: &[MediaEntry]) -> Vec<String> {
    media
        .iter()
        .filter(|m| !Path::new(&m.path).exists())
        .map(|m| m.path.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peaks_math() {
        let samples: Vec<i16> = (0..8000)
            .map(|i| if i < 4000 { 16384 } else { 0 })
            .collect();
        let (peaks, rms) = peaks_from_samples(&samples, 4);
        assert!((peaks[0] - 0.5).abs() < 0.01);
        assert!((peaks[3]).abs() < 0.01);
        assert!((rms[0] - 0.5).abs() < 0.01);
        let (p, _) = peaks_from_samples(&[], 8);
        assert_eq!(p.len(), 8);
    }

    fn project_with_markers() -> Project {
        let mut p = Project {
            name: "t".into(),
            timeline: crate::Timeline::new(30),
         ..Default::default() };
        add_marker(&mut p, 30 * 65, "Middle").unwrap();
        add_marker(&mut p, 0, "Intro").unwrap();
        add_marker(&mut p, 30 * 3661, "").unwrap();
        p
    }

    #[test]
    fn chapters_and_youtube_text() {
        let p = project_with_markers();
        let ch = chapters(&p);
        assert_eq!(ch.len(), 3);
        assert_eq!(ch[0], (0, "Intro".into()));
        assert_eq!(ch[2].1, "Chapter 3");
        let yt = youtube_chapters_text(&p).unwrap();
        assert!(yt.starts_with("0:00:00 Intro\n"), "{yt}");
        assert!(yt.contains("0:01:05 Middle"));
        assert!(yt.contains("1:01:01 Chapter 3"));
        // No zero marker -> labelled Intro prepended.
        let mut p2 = Project {
            name: "t".into(),
            timeline: crate::Timeline::new(30),
         ..Default::default() };
        add_marker(&mut p2, 300, "Start").unwrap();
        assert!(youtube_chapters_text(&p2).unwrap().starts_with("0:00 Intro\n0:10 Start"));
        // Empty refuses.
        let p3 = Project { name: "t".into(), timeline: crate::Timeline::new(30) , ..Default::default() };
        assert!(youtube_chapters_text(&p3).is_err());
    }

    #[test]
    fn ffmetadata_escapes() {
        let mut p = Project { name: "t".into(), timeline: crate::Timeline::new(30) , ..Default::default() };
        add_marker(&mut p, 0, "A=B;C#D").unwrap();
        let meta = ffmetadata_chapters(&p, 60_000).unwrap();
        assert!(meta.contains("title=A\\=B\\;C\\#D"), "{meta}");
        assert!(meta.contains("END=60000"));
    }

    #[test]
    fn resolve_source_labels_proxy() {
        let item = MediaItem {
            path: "/nonexistent/a.mp4".into(),
            name: "a.mp4".into(),
            kind: "video".into(),
            duration_ms: 1000,
            width: Some(1920),
            height: Some(1080),
            fps: Some(30.0),
            video_codec: Some("h264".into()),
            audio_codec: None,
            channels: None,
            has_audio: false,
            thumbnail_path: None,
            proxy_path: Some("/nonexistent/a.proxy540.mp4".into()),
        };
        // Proxy file missing -> original, labelled.
        assert_eq!(item.resolve_source(true).1, "original");
        assert_eq!(item.resolve_source(false).1, "original");
        assert!(item.missing());
    }
}
