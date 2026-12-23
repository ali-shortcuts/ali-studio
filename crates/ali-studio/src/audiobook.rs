//! Multi-round-14 Round AP: audiobook builder, native Rust.
//!
//! Caller audio files + caller chapter timings become one
//! .m4b (or .m4a/.mp3) with embedded chapters, title/author/
//! narrator metadata and caller cover art, speed-adjusted and
//! loudness-normalised with the result re-measured on the
//! written file. A waveform audiogram video and an info probe
//! (chapters/metadata/cover read back) complete the round.
//! Nothing is transcribed; chapters are caller data (or one
//! chapter per caller file, labelled).

use crate::color_audio::measure_lufs;
use crate::driver_common::check_input_output;
use crate::frameio;
use crate::meme::wrap_text;
use crate::raster::{check_canvas, encode_rgba, Canvas};
use crate::render_util::{inp, probe_media, run_ffmpeg, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BookChapter {
    pub title: String,
    /// Start in the concatenated source timeline (pre-speed).
    #[serde(default)]
    pub start_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AudiobookRequest {
    /// build | waveform | info | full (full = build)
    pub action: String,
    #[serde(default)]
    pub output: String,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub sources: Vec<String>,
    #[serde(default)]
    pub chapters: Vec<BookChapter>,
    #[serde(default)]
    pub cover: Option<String>,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub narrator: String,
    /// Playback speed 0.5..=3 (0 = 1.0).
    #[serde(default)]
    pub speed: f64,
    /// Loudness target LUFS (0 = -18, audiobook norm range).
    #[serde(default)]
    pub loudness_lufs: f64,
    /// AAC bitrate kbps (0 = 96).
    #[serde(default)]
    pub bitrate_kbps: u32,
    /// ink | warm | night (waveform video)
    #[serde(default)]
    pub style: String,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    #[serde(default)]
    pub duration_ms: u64,
    #[serde(default)]
    pub fps: u32,
    #[serde(default)]
    pub fa_digits: bool,
}

impl Default for AudiobookRequest {
    fn default() -> Self {
        Self {
            action: "build".into(), output: String::new(), source: None,
            sources: Vec::new(), chapters: Vec::new(), cover: None,
            title: String::new(), author: String::new(), narrator: String::new(),
            speed: 0.0, loudness_lufs: 0.0, bitrate_kbps: 0,
            style: String::new(), width: 0, height: 0, duration_ms: 0,
            fps: 0, fa_digits: false,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AudiobookChapterOut {
    pub title: String,
    pub start_ms: u64,
    pub end_ms: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AudiobookResult {
    pub action: String,
    pub output: String,
    pub format: String,
    pub duration_ms: u64,
    pub sources: u32,
    pub chapters: Vec<AudiobookChapterOut>,
    pub cover_embedded: bool,
    pub speed: f64,
    pub loudness_target_lufs: f64,
    pub loudness_measured_lufs: Option<f64>,
    pub title: String,
    pub author: String,
    pub narrator: String,
    pub verified: bool,
    pub notes: Vec<String>,
}

/// Pure atempo chain: ffmpeg atempo accepts 0.5..=100 per
/// instance; split into <=2.0 factors for quality.
pub fn atempo_chain(speed: f64) -> String {
    let mut parts = Vec::new();
    let mut rest = speed;
    while rest > 2.0 {
        parts.push("atempo=2.0".to_string());
        rest /= 2.0;
    }
    while rest < 0.5 {
        parts.push("atempo=0.5".to_string());
        rest /= 0.5;
    }
    parts.push(format!("atempo={rest:.4}"));
    parts.join(",")
}

/// Pure chapter scaling for speed + end filling.
pub fn scaled_chapters(
    chapters: &[BookChapter],
    speed: f64,
    duration_ms: u64,
) -> Vec<AudiobookChapterOut> {
    let mut sorted = chapters.to_vec();
    sorted.sort_by_key(|c| c.start_ms);
    sorted.iter().enumerate().map(|(i, c)| {
        let start = (c.start_ms as f64 / speed).round() as u64;
        let end = sorted.get(i + 1)
            .map(|n| (n.start_ms as f64 / speed).round() as u64)
            .unwrap_or(duration_ms)
            .max(start + 1);
        AudiobookChapterOut { title: c.title.clone(), start_ms: start, end_ms: end }
    }).collect()
}

fn ffmeta_escape(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('=', "\\=")
        .replace(';', "\\;")
        .replace('#', "\\#")
        .replace('\n', " ")
}

fn ffmetadata(req: &AudiobookRequest, chapters: &[AudiobookChapterOut]) -> String {
    let mut out = String::from(";FFMETADATA1\n");
    if !req.title.trim().is_empty() {
        out.push_str(&format!("title={}\n", ffmeta_escape(req.title.trim())));
        out.push_str(&format!("album={}\n", ffmeta_escape(req.title.trim())));
    }
    if !req.author.trim().is_empty() {
        out.push_str(&format!("artist={}\n", ffmeta_escape(req.author.trim())));
        out.push_str(&format!("album_artist={}\n", ffmeta_escape(req.author.trim())));
        out.push_str(&format!("composer={}\n", ffmeta_escape(req.author.trim())));
    }
    if !req.narrator.trim().is_empty() {
        out.push_str(&format!("narrator={}\n", ffmeta_escape(req.narrator.trim())));
        out.push_str(&format!("performer={}\n", ffmeta_escape(req.narrator.trim())));
        // ipod/m4b muxer drops narrator/performer; comment
        // survives and probe_book reads it back.
        out.push_str(&format!("comment=Read by {}\n", ffmeta_escape(req.narrator.trim())));
    }
    out.push_str("genre=Audiobook\n");
    for c in chapters {
        out.push_str(&format!(
            "[CHAPTER]\nTIMEBASE=1/1000\nSTART={}\nEND={}\ntitle={}\n",
            c.start_ms, c.end_ms, ffmeta_escape(&c.title)
        ));
    }
    out
}

/// Read chapters + metadata + cover presence back with ffprobe.
fn probe_book(path: &Path) -> Result<(Vec<AudiobookChapterOut>, bool, String, String, String)> {
    let out = std::process::Command::new("ffprobe")
        .args([
            "-v", "error", "-show_chapters", "-show_format", "-show_streams",
            "-of", "json",
        ])
        .arg(path)
        .output()
        .map_err(|e| inp(format!("ffprobe spawn: {e}")))?;
    if !out.status.success() {
        return Err(inp(format!(
            "ffprobe {} exit {}",
            path.display(),
            out.status.code().unwrap_or(-1)
        )));
    }
    let v: serde_json::Value = serde_json::from_slice(&out.stdout)
        .map_err(|e| inp(format!("ffprobe JSON: {e}")))?;
    let chapters = v["chapters"].as_array().map(|arr| {
        arr.iter().map(|c| AudiobookChapterOut {
            title: c["tags"]["title"].as_str().unwrap_or_default().to_string(),
            start_ms: (c["start_time"].as_str().unwrap_or("0").parse::<f64>().unwrap_or(0.0) * 1000.0).round() as u64,
            end_ms: (c["end_time"].as_str().unwrap_or("0").parse::<f64>().unwrap_or(0.0) * 1000.0).round() as u64,
        }).collect()
    }).unwrap_or_default();
    let cover = v["streams"].as_array().map(|arr| {
        arr.iter().any(|s| {
            s["codec_type"].as_str() == Some("video")
                && s["disposition"]["attached_pic"].as_i64() == Some(1)
        })
    }).unwrap_or(false);
    let tags = &v["format"]["tags"];
    let title = tags["title"].as_str().unwrap_or_default().to_string();
    let author = tags["artist"].as_str()
        .or_else(|| tags["album_artist"].as_str())
        .unwrap_or_default().to_string();
    let narrator = tags["performer"].as_str()
        .or_else(|| tags["narrator"].as_str())
        .map(|v| v.to_string())
        .or_else(|| tags["comment"].as_str()
            .and_then(|c| c.strip_prefix("Read by ")).map(|v| v.to_string()))
        .unwrap_or_default();
    Ok((chapters, cover, title, author, narrator))
}

/// Audio-aware probe (render_util::probe_media is video-only).
fn probe_audio(path: &Path) -> Result<(u64, bool)> {
    let report = crate::probe_sync(&path.to_path_buf())
        .map_err(|e| inp(format!("probe {}: {e}", path.display())))?;
    Ok((
        (report.duration_s.max(0.0) * 1000.0).round() as u64,
        report.audio_codec.is_some(),
    ))
}

struct Palette { bg: [u8; 3], panel: [u8; 3], ink: [u8; 3], muted: [u8; 3], a: [u8; 3], b: [u8; 3] }

fn palette(style: &str) -> Result<Palette> {
    Ok(match style {
        "" | "ink" => Palette { bg: [22, 24, 34], panel: [32, 36, 52], ink: [246, 247, 252], muted: [165, 170, 190], a: [255, 170, 66], b: [92, 200, 255] },
        "warm" => Palette { bg: [40, 28, 22], panel: [56, 40, 30], ink: [252, 244, 230], muted: [205, 180, 155], a: [255, 150, 70], b: [255, 205, 110] },
        "night" => Palette { bg: [10, 12, 26], panel: [20, 24, 44], ink: [235, 240, 255], muted: [150, 160, 195], a: [170, 130, 255], b: [92, 220, 200] },
        other => return Err(inp(format!("unknown style {other:?} (ink|warm|night)"))),
    })
}

pub fn run_audiobook(req: &AudiobookRequest) -> Result<AudiobookResult> {
    let action = req.action.as_str();
    if !matches!(action, "build" | "waveform" | "info" | "full") {
        return Err(inp(format!(
            "unknown audiobook action {action:?} (build|waveform|info|full)"
        )));
    }
    let mut source_names = req.sources.clone();
    if let Some(s) = req.source.clone().filter(|s| !s.trim().is_empty()) {
        source_names.insert(0, s);
    }
    source_names.retain(|s| !s.trim().is_empty());
    source_names.dedup();
    if source_names.is_empty() {
        return Err(inp("audiobook needs caller source audio file(s)"));
    }
    if source_names.len() > 200 {
        return Err(inp("audiobook sources cap 200"));
    }
    if req.chapters.len() > 1000 {
        return Err(inp("audiobook chapters cap 1000"));
    }
    let speed = if req.speed == 0.0 { 1.0 } else { req.speed };
    if !(0.5..=3.0).contains(&speed) {
        return Err(inp("audiobook speed outside 0.5..=3"));
    }
    let target = if req.loudness_lufs == 0.0 { -18.0 } else { req.loudness_lufs };
    if !(-30.0..=-10.0).contains(&target) {
        return Err(inp("audiobook loudness_lufs outside -30..=-10"));
    }
    let bitrate = if req.bitrate_kbps == 0 { 96 } else { req.bitrate_kbps };
    if !(32..=320).contains(&bitrate) {
        return Err(inp("audiobook bitrate_kbps outside 32..=320"));
    }
    let style_name = if req.style.is_empty() { "ink" } else { &req.style };
    let pal = palette(style_name)?;

    let mut sources: Vec<PathBuf> = Vec::new();
    let mut source_durations: Vec<u64> = Vec::new();
    for name in &source_names {
        let p = PathBuf::from(name);
        if !p.is_file() {
            return Err(inp(format!("source audio {} not found", p.display())));
        }
        let (duration_ms, has_audio) = probe_audio(&p)?;
        if !has_audio {
            return Err(inp(format!("source {} has no audio stream", p.display())));
        }
        sources.push(p);
        source_durations.push(duration_ms);
    }
    let total_source_ms: u64 = source_durations.iter().sum();

    // Chapters: caller timings, else one per file (labelled).
    let mut notes = vec![
        "chapters/metadata/cover are caller data; nothing transcribed".into(),
    ];
    let chapters_in: Vec<BookChapter> = if !req.chapters.is_empty() {
        let mut ch = req.chapters.clone();
        ch.sort_by_key(|c| c.start_ms);
        for c in &ch {
            if c.title.trim().is_empty() {
                return Err(inp("audiobook chapter needs caller title"));
            }
            if c.start_ms >= total_source_ms && total_source_ms > 0 {
                return Err(inp(format!(
                    "audiobook chapter {:?} starts past source duration", c.title
                )));
            }
        }
        ch
    } else {
        notes.push("no caller chapters: one chapter per source file (filename titles)".into());
        let mut cursor = 0u64;
        sources.iter().zip(&source_durations).map(|(p, d)| {
            let title = p.file_stem().map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| "Chapter".into());
            let ch = BookChapter { title, start_ms: cursor };
            cursor += d;
            ch
        }).collect()
    };

    if action == "info" {
        // Probe the first source as an existing book.
        let path = &sources[0];
        let (chapters, cover, title, author, narrator) = probe_book(path)?;
        let (duration_ms, has_audio) = probe_audio(path)?;
        return Ok(AudiobookResult {
            action: action.into(),
            output: path.display().to_string(),
            format: path.extension().and_then(|e| e.to_str()).unwrap_or_default().to_string(),
            duration_ms,
            sources: 1,
            chapters,
            cover_embedded: cover,
            speed,
            loudness_target_lufs: target,
            loudness_measured_lufs: measure_lufs(path),
            title,
            author,
            narrator,
            verified: has_audio,
            notes,
        });
    }

    if req.output.trim().is_empty() {
        return Err(inp("audiobook needs output"));
    }
    let output = PathBuf::from(&req.output);
    for p in &sources {
        check_input_output(p, &output)?;
    }
    let cover_path = req.cover.as_deref().filter(|s| !s.trim().is_empty()).map(PathBuf::from);
    if let Some(p) = &cover_path {
        if !p.is_file() {
            return Err(inp(format!("cover {} not found", p.display())));
        }
        check_input_output(p, &output)?;
    }
    if let Some(parent) = output.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .map_err(|e| inp(format!("create output dir {}: {e}", parent.display())))?;
    }

    if action == "waveform" {
        return run_waveform(req, &sources, &chapters_in, cover_path.as_deref(),
            &output, speed, target, style_name, &pal, notes);
    }

    // ---- build / full: .m4b/.m4a/.mp3 with chapters+cover ----
    let ext = output.extension().and_then(|e| e.to_str())
        .unwrap_or_default().to_ascii_lowercase();
    if !matches!(ext.as_str(), "m4b" | "m4a" | "mp3") {
        return Err(inp(format!(
            "audiobook output extension {ext:?} unsupported (m4b|m4a|mp3)"
        )));
    }
    let expected_ms = (total_source_ms as f64 / speed).round() as u64;
    let chapters = scaled_chapters(&chapters_in, speed, expected_ms);

    let meta_path = output.with_extension("ffmeta.txt");
    std::fs::write(&meta_path, ffmetadata(req, &chapters))
        .map_err(|e| inp(format!("write ffmetadata: {e}")))?;

    let build_once = |gain_db: f64| -> Result<()> {
        let mut args: Vec<String> = vec!["-y".into(), "-v".into(), "error".into()];
        for p in &sources {
            args.push("-i".into());
            args.push(p.to_string_lossy().into_owned());
        }
        let meta_idx = sources.len();
        args.push("-i".into());
        args.push(meta_path.to_string_lossy().into_owned());
        let cover_idx = meta_idx + 1;
        if let Some(p) = &cover_path {
            args.push("-i".into());
            args.push(p.to_string_lossy().into_owned());
        }
        // Concat all sources, speed, loudnorm (+ correction gain).
        let mut filter = String::new();
        for i in 0..sources.len() {
            filter.push_str(&format!("[{i}:a]aresample=44100[a{i}];"));
        }
        for i in 0..sources.len() {
            filter.push_str(&format!("[a{i}]"));
        }
        filter.push_str(&format!(
            "concat=n={}:v=0:a=1,{},loudnorm=I={target:.1}:TP=-3.0:LRA=11",
            sources.len(),
            atempo_chain(speed),
        ));
        if gain_db.abs() > 0.05 {
            filter.push_str(&format!(",volume={gain_db:.2}dB"));
        }
        filter.push_str(",aresample=44100[aout]");
        args.extend([
            "-filter_complex".into(), filter,
            "-map".into(), "[aout]".into(),
        ]);
        if cover_path.is_some() {
            args.extend([
                "-map".into(), format!("{cover_idx}:v"),
                "-c:v".into(), "mjpeg".into(),
                "-disposition:v".into(), "attached_pic".into(),
            ]);
        }
        args.extend([
            "-map_metadata".into(), meta_idx.to_string(),
            "-map_chapters".into(), meta_idx.to_string(),
        ]);
        if ext == "mp3" {
            args.extend([
                "-c:a".into(), "libmp3lame".into(),
                "-b:a".into(), format!("{bitrate}k"),
                "-id3v2_version".into(), "3".into(),
            ]);
        } else {
            args.extend([
                "-c:a".into(), "aac".into(),
                "-b:a".into(), format!("{bitrate}k"),
                "-movflags".into(), "+faststart".into(),
            ]);
            if ext == "m4b" {
                // ipod muxer writes the audiobook brand; plain
                // mp4 muxer also accepts .m4b but ipod is the
                // documented audiobook container.
                args.extend(["-brand".into(), "M4B ".into(), "-f".into(), "ipod".into()]);
            }
        }
        args.push(output.to_string_lossy().into_owned());
        run_ffmpeg(&args, "audiobook build")
    };

    let build_result = build_once(0.0).and_then(|()| {
        // Loudness correction pass when single-pass loudnorm
        // lands off target (measured, never assumed).
        if let Some(measured) = measure_lufs(&output) {
            let err = target - measured;
            if err.abs() > 1.5 {
                notes.push(format!(
                    "loudness correction pass {err:+.1} dB (first pass measured {measured:.1} LUFS)"
                ));
                return build_once(err);
            }
        }
        Ok(())
    });
    let _ = std::fs::remove_file(&meta_path);
    build_result?;

    let (out_duration_ms, out_has_audio) = probe_audio(&output)?;
    let (read_chapters, cover_embedded, read_title, read_author, read_narrator) = probe_book(&output)?;
    let measured = measure_lufs(&output);
    let verified = out_has_audio
        && read_chapters.len() == chapters.len()
        && (out_duration_ms as i64 - expected_ms as i64).abs()
            <= (expected_ms as i64 / 20).max(1500)
        && (cover_path.is_none() || cover_embedded);
    if cover_path.is_some() && !cover_embedded {
        notes.push("cover art was supplied but ffprobe shows no attached_pic".into());
    }
    Ok(AudiobookResult {
        action: action.into(),
        output: output.display().to_string(),
        format: ext,
        duration_ms: out_duration_ms,
        sources: sources.len() as u32,
        chapters: read_chapters,
        cover_embedded,
        speed,
        loudness_target_lufs: target,
        loudness_measured_lufs: measured,
        title: if read_title.is_empty() { req.title.clone() } else { read_title },
        author: if read_author.is_empty() { req.author.clone() } else { read_author },
        narrator: if read_narrator.is_empty() { req.narrator.clone() } else { read_narrator },
        verified,
        notes,
    })
}

#[allow(clippy::too_many_arguments)]
fn run_waveform(
    req: &AudiobookRequest,
    sources: &[PathBuf],
    chapters_in: &[BookChapter],
    cover: Option<&Path>,
    output: &Path,
    speed: f64,
    target: f64,
    style_name: &str,
    pal: &Palette,
    mut notes: Vec<String>,
) -> Result<AudiobookResult> {
    let ext = output.extension().and_then(|e| e.to_str())
        .unwrap_or_default().to_ascii_lowercase();
    if !matches!(ext.as_str(), "mp4" | "mov" | "mkv" | "webm") {
        return Err(inp(format!(
            "audiobook waveform output extension {ext:?} unsupported (mp4|mov|mkv|webm)"
        )));
    }
    let (w, h, fps) = {
        let (w, h, _, fps) = check_canvas(
            if req.width == 0 { 1280 } else { req.width },
            if req.height == 0 { 720 } else { req.height },
            4000,
            if req.fps == 0 { 30 } else { req.fps },
        )?;
        (w, h, fps)
    };
    // Waveform over the concatenated sources (first source
    // peaks when several: labelled).
    let wave = crate::media::waveform_peaks(&sources[0], 240)
        .map_err(|e| inp(format!("audiobook waveform: {e}")))?;
    if sources.len() > 1 {
        notes.push("waveform peaks from first source; audio carried from first source".into());
    }
    let total_ms: u64 = sources.iter()
        .map(|p| probe_audio(p).map(|(d, _)| d).unwrap_or(0)).sum();
    let want_ms = if req.duration_ms > 0 {
        req.duration_ms
    } else {
        (total_ms as f64 / speed).round() as u64
    };
    let (_, _, duration_ms, _) = check_canvas(w, h, want_ms.clamp(500, 300_000), fps)?;
    let frames = ((duration_ms as f64 * fps as f64) / 1000.0).round().max(1.0) as u32;
    let chapters = scaled_chapters(chapters_in, speed, duration_ms);

    notes.push(format!("waveform style {style_name}"));
    let cover_img = match cover {
        Some(p) => Some(frameio::decode_rgba_image(p, 720, 720)?),
        None => None,
    };
    let title = if req.title.trim().is_empty() {
        "Audiobook".to_string()
    } else {
        req.title.clone()
    };
    let author = req.author.clone();
    let narrator = req.narrator.clone();
    let peaks = wave.peaks.clone();
    let fa = req.fa_digits;

    let render = |frame: u32| -> Vec<u8> {
        let at_ms = frame as u64 * 1000 / fps.max(1) as u64;
        let t = at_ms as f64 / duration_ms.max(1) as f64;
        let mut cv = Canvas::new(w, h, [pal.bg[0], pal.bg[1], pal.bg[2], 255]);
        for y in 0..h {
            let f = y as f32 / h.max(1) as f32;
            cv.rect(0.0, y as f32, w as f32, y as f32 + 1.0, pal.panel, 0.4 * (1.0 - f));
        }
        // Cover left, text + waveform right.
        let cover_size = h as f32 * 0.62;
        let cover_x = w as f32 * 0.06;
        let cover_y = (h as f32 - cover_size) / 2.0;
        if let Some(img) = &cover_img {
            cv.blit_rgba(img, 720, 720, cover_x, cover_y,
                cover_x + cover_size, cover_y + cover_size,
                "cover", 1.0, 0.0, 0.0, 1.0);
        } else {
            cv.rounded_rect(cover_x, cover_y, cover_x + cover_size,
                cover_y + cover_size, 18.0, pal.panel, 1.0);
            cv.disc(cover_x + cover_size / 2.0, cover_y + cover_size * 0.38,
                cover_size * 0.16, pal.a, 1.0);
            let lines = wrap_text(&cv, &title, cover_size * 0.09, cover_size * 0.8);
            for (i, line) in lines.iter().enumerate() {
                cv.text(line, cover_x + cover_size / 2.0,
                    cover_y + cover_size * (0.66 + i as f32 * 0.11),
                    cover_size * 0.09, pal.ink);
            }
        }
        cv.rounded_rect(cover_x, cover_y, cover_x + cover_size, cover_y + 4.0,
            2.0, pal.a, 1.0);
        let tx = cover_x + cover_size + w as f32 * 0.05;
        let tw = w as f32 * 0.94 - tx;
        let title_lines = wrap_text(&cv, &title, h as f32 * 0.062, tw);
        for (i, line) in title_lines.iter().enumerate() {
            cv.text(line, tx + tw / 2.0, h as f32 * (0.20 + i as f32 * 0.085),
                h as f32 * 0.062, pal.ink);
        }
        if !author.trim().is_empty() {
            cv.text(&author, tx + tw / 2.0, h as f32 * 0.40,
                h as f32 * 0.040, pal.a);
        }
        if !narrator.trim().is_empty() {
            cv.text(&format!("{} {narrator}", "Read by"),
                tx + tw / 2.0, h as f32 * 0.465, h as f32 * 0.034, pal.muted);
        }
        // Chapter title at playhead.
        if let Some(ch) = chapters.iter().rev().find(|c| at_ms >= c.start_ms) {
            cv.rounded_rect(tx, h as f32 * 0.52, tx + tw, h as f32 * 0.60,
                12.0, pal.panel, 0.92);
            cv.text(&ch.title, tx + tw / 2.0, h as f32 * 0.56,
                h as f32 * 0.038, pal.b);
        }
        // Waveform bars with progress colouring.
        let wave_y = h as f32 * 0.76;
        let wave_h = h as f32 * 0.20;
        let bars = peaks.len().max(1);
        let bar_w = tw / bars as f32;
        for (i, peak) in peaks.iter().enumerate() {
            let x = tx + i as f32 * bar_w;
            let bh = (*peak as f32 * wave_h).max(3.0);
            let done = (i as f64 / bars as f64) <= t;
            cv.rect(x, wave_y - bh / 2.0, x + bar_w * 0.62, wave_y + bh / 2.0,
                if done { pal.a } else { pal.muted }, if done { 1.0 } else { 0.55 });
        }
        // Time readout.
        let fmt_t = |ms: u64| {
            let s = ms / 1000;
            let text = format!("{}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60);
            if fa { crate::dataviz::fa_digits(&text) } else { text }
        };
        cv.text(&format!("{} / {}", fmt_t(at_ms), fmt_t(duration_ms)),
            tx + tw / 2.0, h as f32 * 0.925, h as f32 * 0.036, pal.muted);
        cv.px
    };

    encode_rgba(output, w, h, fps, frames, false, "qtrle",
        Some(sources[0].as_path()), render)?;
    let info = probe_media(output)?;
    Ok(AudiobookResult {
        action: "waveform".into(),
        output: output.display().to_string(),
        format: ext,
        duration_ms: info.duration_ms,
        sources: sources.len() as u32,
        chapters,
        cover_embedded: cover.is_some(),
        speed,
        loudness_target_lufs: target,
        loudness_measured_lufs: measure_lufs(output),
        title: req.title.clone(),
        author: req.author.clone(),
        narrator: req.narrator.clone(),
        verified: info.width == w && info.height == h
            && (info.duration_ms as i64 - duration_ms as i64).abs() <= 900,
        notes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atempo_and_chapter_scaling() {
        assert_eq!(atempo_chain(1.0), "atempo=1.0000");
        assert_eq!(atempo_chain(2.5), "atempo=2.0,atempo=1.2500");
        assert_eq!(atempo_chain(0.5), "atempo=0.5000");
        let chapters = vec![
            BookChapter { title: "One".into(), start_ms: 0 },
            BookChapter { title: "Two".into(), start_ms: 10_000 },
        ];
        let scaled = scaled_chapters(&chapters, 2.0, 10_000);
        assert_eq!(scaled[0].end_ms, 5000);
        assert_eq!(scaled[1].start_ms, 5000);
        assert_eq!(scaled[1].end_ms, 10_000);
        let meta = ffmetadata(&AudiobookRequest {
            title: "\u{6a9}\u{62a}\u{627}\u{628}; \u{62a}\u{633}\u{62a}".into(), author: "Ali".into(), ..Default::default()
        }, &scaled);
        assert!(meta.contains("title=\u{6a9}\u{62a}\u{627}\u{628}\\; \u{62a}\u{633}\u{62a}"));
        assert!(meta.contains("[CHAPTER]"));
    }

    #[test]
    fn refusals_are_named() {
        let no_source = run_audiobook(&AudiobookRequest {
            action: "build".into(), output: "x.m4b".into(), ..Default::default()
        });
        assert!(format!("{:?}", no_source.unwrap_err()).contains("caller source"));
        let bad_speed = run_audiobook(&AudiobookRequest {
            action: "build".into(), output: "x.m4b".into(),
            source: Some("nope.mp3".into()), speed: 9.0, ..Default::default()
        });
        assert!(format!("{:?}", bad_speed.unwrap_err()).contains("speed outside"));
    }
}
