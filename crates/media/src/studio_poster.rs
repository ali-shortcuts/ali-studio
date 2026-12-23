//! Thumbnail / poster generation and output verification (wave 13).
//!
//! Native vs engine-driven: candidate-frame scoring (brightness,
//! contrast, saturation, sharpness), candidate timing, title
//! wrapping, template poster backgrounds and all decisions are
//! native Rust. ffmpeg is the engine only for frame extraction,
//! crop/scale, title-text rasterisation and ffprobe stream facts.
//! Nothing here claims a native video codec.

use crate::studio_native::{FrameScore, RgbImage};
use crate::studio_render::{find_font, template_by_id};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Command;

/// A poster size for a platform surface.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PosterVariant {
    pub id: String,
    pub name: String,
    pub width: u32,
    pub height: u32,
}

pub fn all_poster_variants() -> Vec<PosterVariant> {
    let v = |id: &str, name: &str, w, h| PosterVariant {
        id: id.into(), name: name.into(), width: w, height: h,
    };
    vec![
        v("wide-1280", "YouTube thumbnail 16:9", 1280, 720),
        v("vertical-720", "Shorts/Reels cover 9:16", 720, 1280),
        v("square-1080", "Square feed post 1:1", 1080, 1080),
    ]
}

pub fn poster_variant_by_id(id: &str) -> Option<PosterVariant> {
    all_poster_variants().into_iter().find(|v| v.id == id.trim().to_lowercase())
}

/// Candidate timestamps as fractions of duration: spread across the
/// video but clear of the intro/outro fades at both ends.
pub fn candidate_fractions(count: usize) -> Vec<f64> {
    match count {
        0 => Vec::new(),
        1 => vec![0.5],
        n => (0..n)
            .map(|i| 0.08 + 0.84 * i as f64 / (n - 1) as f64)
            .collect(),
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CandidateScore {
    pub at_secs: f64,
    pub score: FrameScore,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PosterFile {
    pub variant_id: String,
    pub path: String,
    pub width: u32,
    pub height: u32,
    pub bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PosterReport {
    pub source: String,
    pub duration_secs: f64,
    pub chosen_at_secs: f64,
    pub candidates: Vec<CandidateScore>,
    pub posters: Vec<PosterFile>,
    pub title: String,
    pub engine_note: String,
}

fn run_ffmpeg(cmd: &mut Command, what: &str) -> Result<(), String> {
    let out = cmd.output().map_err(|e| format!("{what}: cannot run ffmpeg: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        let tail: String = String::from_utf8_lossy(&out.stderr)
            .lines().rev().take(4).collect::<Vec<_>>()
            .into_iter().rev().collect::<Vec<_>>().join("\n");
        Err(format!("{what}: ffmpeg failed ({})\n{tail}", out.status))
    }
}

fn escape_filter_path(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/").replace(':', "\\:").replace('\'', "\\'")
}

/// Wrap a poster title to the variant width (native).
pub fn wrap_poster_title(title: &str, width: u32, font_size: u32) -> String {
    let per_line = ((width as f64) / (font_size as f64 * 0.60)).floor().max(6.0) as usize;
    let mut lines: Vec<String> = Vec::new();
    let mut line = String::new();
    for w in title.split_whitespace() {
        if !line.is_empty() && line.chars().count() + 1 + w.chars().count() > per_line {
            lines.push(std::mem::take(&mut line));
        }
        if !line.is_empty() { line.push(' '); }
        line.push_str(w);
        if lines.len() >= 3 { break; }
    }
    if !line.is_empty() && lines.len() < 3 { lines.push(line); }
    if lines.is_empty() { title.to_string() } else { lines.join("\n") }
}

fn title_filter(title: &str, variant: &PosterVariant, work_dir: &Path)
    -> Result<String, String>
{
    if title.trim().is_empty() {
        return Ok(String::new());
    }
    let Some(font) = find_font() else { return Ok(String::new()) };
    let font_size = (variant.width / 11).clamp(28, 110);
    let title_file = work_dir.join(format!("poster-title-{}.txt", variant.id));
    std::fs::write(&title_file, wrap_poster_title(title, variant.width, font_size))
        .map_err(|e| e.to_string())?;
    // Title in the upper third: clear of caption bands and of the
    // platform duration badge in the bottom-right corner.
    Ok(format!(
        ",drawtext=fontfile='{font}':textfile='{tf}':fontsize={font_size}:\
         fontcolor=white:x=(w-text_w)/2:y=h*0.10:box=1:boxcolor=black@0.55:\
         boxborderw=20:expansion=none:text_align=center:line_spacing=10",
        font = escape_filter_path(&font),
        tf = escape_filter_path(&title_file),
    ))
}

/// ffprobe facts about a media file (engine probe, native parsing).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProbeFacts {
    pub duration_secs: f64,
    pub width: u32,
    pub height: u32,
    pub video_codec: String,
    pub audio_codec: String,
    pub subtitle_codec: String,
    pub size_bytes: u64,
}

pub fn probe_facts(path: &Path) -> Result<ProbeFacts, String> {
    if !path.exists() {
        return Err(format!("file not found: {}", path.display()));
    }
    let out = Command::new("ffprobe")
        .args(["-v", "error", "-show_streams", "-show_format", "-of", "json"])
        .arg(path)
        .output()
        .map_err(|e| format!("cannot run ffprobe: {e}"))?;
    if !out.status.success() {
        return Err(format!("ffprobe failed for {}", path.display()));
    }
    let v: serde_json::Value = serde_json::from_slice(&out.stdout)
        .map_err(|e| format!("ffprobe output not JSON: {e}"))?;
    let mut facts = ProbeFacts {
        duration_secs: v["format"]["duration"].as_str()
            .and_then(|d| d.parse().ok()).unwrap_or(0.0),
        width: 0, height: 0,
        video_codec: String::new(), audio_codec: String::new(),
        subtitle_codec: String::new(),
        size_bytes: std::fs::metadata(path).map(|m| m.len()).unwrap_or(0),
    };
    for stream in v["streams"].as_array().cloned().unwrap_or_default() {
        match stream["codec_type"].as_str() {
            Some("video") if facts.video_codec.is_empty() => {
                facts.video_codec = stream["codec_name"].as_str().unwrap_or("").into();
                facts.width = stream["width"].as_u64().unwrap_or(0) as u32;
                facts.height = stream["height"].as_u64().unwrap_or(0) as u32;
            }
            Some("audio") if facts.audio_codec.is_empty() => {
                facts.audio_codec = stream["codec_name"].as_str().unwrap_or("").into();
            }
            Some("subtitle") if facts.subtitle_codec.is_empty() => {
                facts.subtitle_codec = stream["codec_name"].as_str().unwrap_or("").into();
            }
            _ => {}
        }
    }
    Ok(facts)
}

/// Post-render verification (wave 13 batch reliability): a render is
/// only "done" when the file probes as a real video with audio and,
/// when expected, a subtitle track, at a sane duration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OutputVerification {
    pub ok: bool,
    pub problems: Vec<String>,
    pub facts: Option<ProbeFacts>,
}

pub fn verify_output(path: &Path, expect_subtitles: bool, min_duration_secs: f64)
    -> OutputVerification
{
    let mut problems = Vec::new();
    let facts = match probe_facts(path) {
        Ok(f) => Some(f),
        Err(e) => {
            problems.push(e);
            None
        }
    };
    if let Some(f) = &facts {
        if f.video_codec.is_empty() || f.width == 0 || f.height == 0 {
            problems.push("no video stream".into());
        }
        if f.audio_codec.is_empty() {
            problems.push("no audio stream".into());
        }
        if expect_subtitles && f.subtitle_codec.is_empty() {
            problems.push("expected a subtitle track, found none".into());
        }
        if f.duration_secs < min_duration_secs {
            problems.push(format!(
                "duration {:.2}s below expected minimum {:.2}s",
                f.duration_secs, min_duration_secs));
        }
        if f.size_bytes < 10_000 {
            problems.push(format!("file suspiciously small: {} bytes", f.size_bytes));
        }
    }
    OutputVerification { ok: problems.is_empty(), problems, facts }
}

/// Generate posters from a rendered video: extract candidate frames
/// (ffmpeg engine), score them natively, pick the best, and render
/// each requested variant with an optional title overlay.
pub fn generate_posters(
    video: &Path,
    out_dir: &Path,
    stem: &str,
    title: &str,
    variant_ids: &[&str],
    candidate_count: usize,
) -> Result<PosterReport, String> {
    let facts = probe_facts(video)?;
    if facts.duration_secs <= 0.0 {
        return Err(format!("cannot probe duration of {}", video.display()));
    }
    let variants: Vec<PosterVariant> = if variant_ids.is_empty() {
        all_poster_variants()
    } else {
        variant_ids.iter()
            .map(|id| poster_variant_by_id(id)
                .ok_or_else(|| format!("unknown poster variant: {id}")))
            .collect::<Result<_, _>>()?
    };
    std::fs::create_dir_all(out_dir).map_err(|e| e.to_string())?;
    let work = out_dir.join(".poster-work");
    std::fs::create_dir_all(&work).map_err(|e| e.to_string())?;

    let mut candidates: Vec<CandidateScore> = Vec::new();
    for (i, frac) in candidate_fractions(candidate_count.clamp(1, 15)).iter().enumerate() {
        let at = facts.duration_secs * frac;
        let ppm = work.join(format!("candidate-{i:02}.ppm"));
        run_ffmpeg(
            Command::new("ffmpeg")
                .args(["-y", "-v", "error", "-ss", &format!("{at:.3}"), "-i"])
                .arg(video)
                .args(["-frames:v", "1", "-vf", "scale=270:-2"])
                .arg(&ppm),
            "poster candidate frame",
        )?;
        let frame = RgbImage::read_ppm(&ppm)?;
        candidates.push(CandidateScore { at_secs: at, score: frame.thumbnail_score() });
    }
    let chosen = candidates.iter()
        .max_by(|a, b| a.score.score.partial_cmp(&b.score.score).unwrap())
        .map(|c| c.at_secs)
        .unwrap_or(facts.duration_secs / 2.0);

    let mut posters = Vec::new();
    for variant in &variants {
        let out_png: PathBuf = out_dir.join(format!("{stem}-{}.png", variant.id));
        let vf = format!(
            "scale={w}:{h}:force_original_aspect_ratio=increase,crop={w}:{h}{title}",
            w = variant.width, h = variant.height,
            title = title_filter(title, variant, &work)?,
        );
        run_ffmpeg(
            Command::new("ffmpeg")
                .args(["-y", "-v", "error", "-ss", &format!("{chosen:.3}"), "-i"])
                .arg(video)
                .args(["-frames:v", "1", "-vf", &vf])
                .arg(&out_png),
            "poster render",
        )?;
        posters.push(PosterFile {
            variant_id: variant.id.clone(),
            path: out_png.to_string_lossy().to_string(),
            width: variant.width,
            height: variant.height,
            bytes: std::fs::metadata(&out_png).map(|m| m.len()).unwrap_or(0),
        });
    }
    let _ = std::fs::remove_dir_all(&work);
    Ok(PosterReport {
        source: video.to_string_lossy().to_string(),
        duration_secs: facts.duration_secs,
        chosen_at_secs: chosen,
        candidates,
        posters,
        title: title.to_string(),
        engine_note: "frame extraction/crop/title text: ffmpeg engine; \
            candidate scoring and selection: native Rust".into(),
    })
}

/// Poster without a video: native template-palette gradient PNG with
/// an engine-rasterised title (same honesty split as previews).
pub fn generate_template_poster(
    template_id: &str, title: &str, variant_id: &str, out_png: &Path,
) -> Result<PosterFile, String> {
    let t = template_by_id(template_id)
        .ok_or_else(|| format!("unknown template: {template_id}"))?;
    let variant = poster_variant_by_id(variant_id)
        .ok_or_else(|| format!("unknown poster variant: {variant_id}"))?;
    if let Some(parent) = out_png.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
    }
    // Render the gradient at half size natively, upscale in ffmpeg
    // only when a title must be rasterised; otherwise ship native.
    let bg = RgbImage::gradient(variant.width / 2, variant.height / 2, t.palette);
    if title.trim().is_empty() || find_font().is_none() {
        let full = RgbImage::gradient(variant.width, variant.height, t.palette);
        full.write_png(out_png).map_err(|e| e.to_string())?;
    } else {
        let work = out_png.with_extension("bg.png");
        bg.write_png(&work).map_err(|e| e.to_string())?;
        let work_dir = out_png.parent().unwrap_or(Path::new("."))
            .join(".poster-title-work");
        std::fs::create_dir_all(&work_dir).map_err(|e| e.to_string())?;
        let vf = format!(
            "scale={w}:{h}{title}",
            w = variant.width, h = variant.height,
            title = title_filter(title, &variant, &work_dir)?,
        );
        let result = run_ffmpeg(
            Command::new("ffmpeg").args(["-y", "-v", "error", "-i"])
                .arg(&work).args(["-frames:v", "1", "-vf", &vf]).arg(out_png),
            "template poster",
        );
        let _ = std::fs::remove_file(&work);
        let _ = std::fs::remove_dir_all(&work_dir);
        result?;
    }
    Ok(PosterFile {
        variant_id: variant.id,
        path: out_png.to_string_lossy().to_string(),
        width: variant.width,
        height: variant.height,
        bytes: std::fs::metadata(out_png).map(|m| m.len()).unwrap_or(0),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn poster_variants_and_candidates() {
        assert_eq!(all_poster_variants().len(), 3);
        assert_eq!(poster_variant_by_id("wide-1280").map(|v| (v.width, v.height)),
            Some((1280, 720)));
        assert!(poster_variant_by_id("poster-a0").is_none());
        let fracs = candidate_fractions(7);
        assert_eq!(fracs.len(), 7);
        assert!(fracs.first().unwrap() >= &0.05 && fracs.last().unwrap() <= &0.95);
        assert!(fracs.windows(2).all(|w| w[1] > w[0]));
        assert_eq!(candidate_fractions(1), vec![0.5]);
        assert!(candidate_fractions(0).is_empty());
    }

    #[test]
    fn poster_title_wrap_and_missing_file_refusals() {
        let wrapped = wrap_poster_title(
            "A very long poster title that must wrap onto several lines nicely",
            720, 65);
        assert!(wrapped.lines().count() >= 2 && wrapped.lines().count() <= 3);
        assert_eq!(wrap_poster_title("Short", 720, 65), "Short");
        let missing = Path::new("/nonexistent/video.mp4");
        assert!(probe_facts(missing).is_err());
        let v = verify_output(missing, true, 1.0);
        assert!(!v.ok && !v.problems.is_empty() && v.facts.is_none());
        assert!(generate_posters(missing, Path::new("out"), "x", "T",
            &["wide-1280"], 5).is_err());
        assert!(generate_template_poster("nope", "T", "wide-1280",
            Path::new("out/x.png")).is_err());
        assert!(generate_template_poster("news", "T", "nope",
            Path::new("out/x.png")).is_err());
    }

    #[test]
    fn template_poster_without_title_is_native_png() {
        let dir = std::env::temp_dir()
            .join(format!("unified-poster-test-{}", std::process::id()));
        let out = dir.join("poster.png");
        let file = generate_template_poster("fitness-workout", "", "vertical-720", &out)
            .unwrap();
        assert_eq!((file.width, file.height), (720, 1280));
        assert!(file.bytes > 1_000);
        let bytes = std::fs::read(&out).unwrap();
        assert_eq!(&bytes[..4], b"\x89PNG");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
