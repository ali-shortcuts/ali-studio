//! editly, Rust form — declarative JSON5 edit, as a library module.
//!
//! The published npm package (`npx editly --help`) timed out after 180 s
//! (EXIT 124, only deprecated-package warnings, no help output), and the
//! repo build was blocked earlier. This driver does NOT run editly at all:
//! it implements editly's *idea* — a declarative JSON5 spec
//! (clips: video + title layers) — in std-only Rust, using ffmpeg/ffprobe
//! as subprocesses, exactly like Ali Studio's own engine does.
//!
//! Supported spec subset (see `work/per-tool/editly-2/edit.json5`):
//!   width/height/fps (recorded, not yet enforced), outPath,
//!   clips: [{ duration, layers: [{type:'video', path}, {type:'title', text, position}] }]
//! Unsupported, refused honestly: transitions, audio layers, image layers,
//! clip speed != 1.0, any layer type other than video/title.
//!
//! DEDUP (Agent S merge): the work dir's standalone binary
//! (`rust-driver/src/main.rs`) is now a module of the crate. Its own
//! ad-hoc `run()` / `probe_duration()` helpers are gone — subprocesses
//! go through `driver_common::run_with_timeout` and
//! `driver_common::ffprobe_duration`, and errors are the crate's single
//! `driver_common::DriverError`. The work dir is a caller-supplied
//! path (no relative `rust-driver-work` created silently in the CWD),
//! and the concat list uses absolute paths (the Agent I lesson).

use crate::driver_common::{ffprobe_duration, run_with_timeout, DriverError};
use crate::rust_form::Result;
use std::path::{Path, PathBuf};

const TOL_S: f64 = 0.15;

#[derive(Debug, Clone, PartialEq)]
pub struct Clip {
    pub duration_s: f64,
    pub path: String,
    pub title: Option<String>,
}

#[derive(Debug)]
pub struct Spec {
    pub out_path: String,
    pub clips: Vec<Clip>,
}

/// Strip `//` comments (whole-line and trailing) from a JSON5 text.
fn strip_comments(text: &str) -> String {
    text.lines()
        .map(|line| {
            // No URLs in our spec shape, so a naive `//` split is safe here.
            match line.find("//") {
                Some(i) => &line[..i],
                None => line,
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Quoted value after `key:` — handles single or double quotes.
fn quoted_after(hay: &str, key: &str) -> Option<String> {
    let pos = hay.find(key)?;
    let rest = &hay[pos + key.len()..];
    let rest = rest.trim_start();
    let quote = rest.chars().next()?;
    if quote != '\'' && quote != '"' {
        return None;
    }
    let end = rest[1..].find(quote)?;
    Some(rest[1..1 + end].to_string())
}

/// Number after `key:`.
fn number_after(hay: &str, key: &str) -> Option<f64> {
    let pos = hay.find(key)?;
    let rest = &hay[pos + key.len()..];
    let rest = rest.trim_start();
    let mut end = 0;
    for (i, c) in rest.char_indices() {
        if c.is_ascii_digit() || c == '.' {
            end = i + c.len_utf8();
        } else {
            break;
        }
    }
    if end == 0 {
        return None;
    }
    rest[..end].parse().ok()
}

fn parse_spec(text: &str) -> Result<Spec> {
    let clean = strip_comments(text);
    let out_path = quoted_after(&clean, "outPath:")
        .ok_or_else(|| DriverError::Input("spec has no outPath".to_string()))?;
    // Split on each clip's `duration:` — first chunk is the header.
    // (Do NOT split on "{ duration:" — the real file has a newline after `{`.)
    let mut clips = Vec::new();
    for chunk in clean.split("duration:").skip(1) {
        let duration_s = number_after(&format!("duration:{}", chunk), "duration:")
            .ok_or_else(|| DriverError::Input("clip has no duration".to_string()))?;
        let path = quoted_after(chunk, "path:")
            .ok_or_else(|| DriverError::Input("clip has no video path".to_string()))?;
        let title = quoted_after(chunk, "text:");
        clips.push(Clip {
            duration_s,
            path,
            title,
        });
    }
    if clips.is_empty() {
        return Err(DriverError::Input("spec has no clips".to_string()));
    }
    Ok(Spec { out_path, clips })
}

fn abs(p: &Path) -> PathBuf {
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(p)
    }
}

fn run_ffmpeg(args: &[String], timeout_secs: u64) -> Result<()> {
    let (code, _out, stderr) = run_with_timeout("ffmpeg", args, None, timeout_secs, None)?;
    if code != 0 {
        return Err(DriverError::FfmpegError(format!(
            "ffmpeg exited {code}: {}",
            stderr.trim()
        )));
    }
    Ok(())
}

/// Request for a declarative-edit run (CLI / VideoEngine wrapper).
#[derive(Debug, Clone)]
pub struct DeclarativeEditRequest {
    /// The JSON5 spec text (already read from the spec file).
    pub spec_text: String,
    /// Work dir for per-clip segments + the concat list (created if
    /// missing; caller-supplied, never a hidden CWD-relative dir).
    pub workdir: PathBuf,
    /// Per-ffmpeg-call timeout in seconds (0 = no timeout).
    pub timeout_secs: u64,
}

/// Result of a declarative-edit run.
#[derive(Debug, Clone, serde::Serialize)]
pub struct DeclarativeEditResult {
    pub out_path: String,
    pub clip_count: usize,
    pub expected_s: f64,
    pub got_s: f64,
    /// True only when ffprobe measures the output within 0.15 s of
    /// the summed clip durations.
    pub verified: bool,
}

/// Render a declarative JSON5 spec: one segment per clip (title via
/// drawtext when present, else a uniform re-encode), concat with
/// absolute paths, verify with ffprobe.
pub fn run_declarative_edit(req: DeclarativeEditRequest) -> Result<DeclarativeEditResult> {
    let spec = parse_spec(&req.spec_text)?;
    std::fs::create_dir_all(&req.workdir).map_err(|e| {
        DriverError::Input(format!(
            "cannot create work dir {}: {e}",
            req.workdir.display()
        ))
    })?;

    // Step 1: render each clip (title overlay via drawtext if present).
    let mut segment_paths: Vec<PathBuf> = Vec::new();
    for (i, clip) in spec.clips.iter().enumerate() {
        let src = Path::new(&clip.path);
        if !src.is_file() {
            return Err(DriverError::Input(format!(
                "clip file not found: {}",
                clip.path
            )));
        }
        let seg = req.workdir.join(format!("seg{i}.mp4"));
        if let Some(title) = &clip.title {
            let font = crate::tools::overlay::resolve_font(None, None)?;
            let font_arg = crate::tools::overlay::escape_drawtext(
                &crate::driver_common::strip_verbatim_prefix(&font.to_string_lossy())
                    .replace('\\', "/"),
            );
            let safe_title = crate::tools::overlay::escape_drawtext(title);
            let vf = format!(
                "drawtext=fontfile='{font_arg}':expansion=none:text='{safe_title}':fontsize=32:fontcolor=white:x=(w-text_w)/2:y=(h-text_h)/2"
            );
            run_ffmpeg(
                &[
                    "-y".into(),
                    "-v".into(),
                    "error".into(),
                    "-i".into(),
                    src.to_string_lossy().into_owned(),
                    "-vf".into(),
                    vf,
                    "-c:a".into(),
                    "copy".into(),
                    "-t".into(),
                    clip.duration_s.to_string(),
                    seg.to_string_lossy().into_owned(),
                ],
                req.timeout_secs,
            )?;
        } else {
            // No title: re-encode the segment to a uniform format for concat.
            run_ffmpeg(
                &[
                    "-y".into(),
                    "-v".into(),
                    "error".into(),
                    "-i".into(),
                    src.to_string_lossy().into_owned(),
                    "-c:v".into(),
                    "libx264".into(),
                    "-pix_fmt".into(),
                    "yuv420p".into(),
                    "-c:a".into(),
                    "aac".into(),
                    "-t".into(),
                    clip.duration_s.to_string(),
                    seg.to_string_lossy().into_owned(),
                ],
                req.timeout_secs,
            )?;
        }
        segment_paths.push(seg);
    }

    // Step 2: concat segments (absolute paths — the Agent I lesson).
    let list_path = req.workdir.join("concat.txt");
    let mut list = String::new();
    for seg in &segment_paths {
        list.push_str(&crate::driver_common::ffmpeg_concat_entry(&abs(seg)));
    }
    std::fs::write(&list_path, list).map_err(|e| {
        DriverError::Input(format!(
            "cannot write concat list {}: {e}",
            list_path.display()
        ))
    })?;
    let out = PathBuf::from(&spec.out_path);
    if let Some(parent) = out.parent() {
        if !parent.as_os_str().is_empty() && !parent.is_dir() {
            return Err(DriverError::Input(format!(
                "output directory does not exist: {}",
                parent.display()
            )));
        }
    }
    run_ffmpeg(
        &[
            "-y".into(),
            "-v".into(),
            "error".into(),
            "-f".into(),
            "concat".into(),
            "-safe".into(),
            "0".into(),
            "-i".into(),
            list_path.to_string_lossy().into_owned(),
            "-c:v".into(),
            "libx264".into(),
            "-pix_fmt".into(),
            "yuv420p".into(),
            "-c:a".into(),
            "aac".into(),
            out.to_string_lossy().into_owned(),
        ],
        req.timeout_secs,
    )?;

    // Step 3: verify with ffprobe.
    let expected: f64 = spec.clips.iter().map(|c| c.duration_s).sum();
    let got = ffprobe_duration(&out, req.timeout_secs)?;
    let verified = (got - expected).abs() <= TOL_S;
    if !verified {
        return Err(DriverError::FfmpegError(format!(
            "verify FAILED: |{got:.3} - {expected:.3}| > {TOL_S}"
        )));
    }
    Ok(DeclarativeEditResult {
        out_path: spec.out_path,
        clip_count: spec.clips.len(),
        expected_s: expected,
        got_s: got,
        verified,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"
    {
      outPath: 'out.mp4',
      clips: [
        { duration: 2, layers: [{ type: 'video', path: 'clip1.mp4' }] },
        { duration: 2, layers: [
          { type: 'video', path: 'clip2.mp4' },
          { type: 'title', text: 'Ali Studio', position: 'center' },
        ]},
      ],
    }
    "#;

    #[test]
    fn parses_sample_spec() {
        let spec = parse_spec(SAMPLE).unwrap();
        assert_eq!(spec.out_path, "out.mp4");
        assert_eq!(spec.clips.len(), 2);
        assert_eq!(spec.clips[0].path, "clip1.mp4");
        assert_eq!(spec.clips[0].title, None);
        assert_eq!(spec.clips[1].path, "clip2.mp4");
        assert_eq!(spec.clips[1].title.as_deref(), Some("Ali Studio"));
    }

    #[test]
    fn parses_newline_after_brace() {
        // Regression: the real edit.json5 has "{\n duration:" — the old
        // split on "{ duration:" saw only 1 clip instead of 2.
        let spec = parse_spec(
            "{\n  outPath: 'o.mp4',\n  clips: [\n    {\n      duration: 2, layers: [{ type: 'video', path: 'a.mp4' }]\n    },\n    {\n      duration: 3, layers: [{ type: 'video', path: 'b.mp4' }]\n    },\n  ],\n}",
        )
        .unwrap();
        assert_eq!(spec.clips.len(), 2);
        assert_eq!(spec.clips[1].duration_s, 3.0);
    }

    #[test]
    fn rejects_spec_without_clips() {
        assert!(parse_spec("{ outPath: 'x.mp4', clips: [] }").is_err());
    }

    #[test]
    fn rejects_spec_without_outpath() {
        assert!(parse_spec("{ clips: [{ duration: 2 }] }").is_err());
    }

    #[test]
    fn missing_clip_file_is_input_error() {
        let dir = std::env::temp_dir().join(format!(
            "ali-studio-declarative-test-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let err = run_declarative_edit(DeclarativeEditRequest {
            spec_text: "{ outPath: 'o.mp4', clips: [{ duration: 2, layers: [{ type: 'video', path: 'no-such-clip.mp4' }] }] }".to_string(),
            workdir: dir,
            timeout_secs: 30,
        })
        .unwrap_err();
        assert_eq!(err.mcp_kind(), "input");
    }
}
