//! Native `ingest` tool: download/import web media by orchestrating
//! a **user-installed** yt-dlp binary (research
//! `docs/research/media-patterns.md` ranked #4).
//!
//! Licence boundary: yt-dlp's source is Unlicense but its standalone
//! release binaries are GPLv3+ combined works, so this tool never
//! bundles, downloads, or installs yt-dlp. It locates one the user
//! already installed (explicit `yt_dlp_path` arg, `UNIFIED_YT_DLP`
//! env, or PATH) and refuses with a clear `missing_tool` error
//! otherwise. Content legality is the user's: record a
//! `rights_label` (own / licensed / cc / …) per item — it is stored
//! in the ingest receipt. No DRM circumvention, no
//! cookies-from-browser extraction, and no arbitrary yt-dlp
//! argument passthrough are offered; those requests are refused.
//!
//! Modes: `metadata` (info JSON only, nothing downloaded),
//! `download` (media + info JSON into the workspace), `both`
//! (default). Downloads are idempotent via a download-archive file
//! in the output dir unless `archive:false`.

use crate::native::{
    arg_bool, arg_f64, arg_str, err, find_on_path, round3, run_timeout, stderr_tail, NResult,
};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

fn resolve_yt_dlp(args: &Value) -> Result<PathBuf, Value> {
    let explicit = arg_str(args, &["yt_dlp_path", "yt_dlp", "binary"])
        .map(str::to_string)
        .or_else(|| {
            std::env::var("UNIFIED_YT_DLP")
                .ok()
                .filter(|s| !s.trim().is_empty())
        });
    match explicit {
        Some(p) => find_on_path(&p).ok_or_else(|| {
            err(
                "missing_tool",
                format!(
                    "yt-dlp not found at configured path: {p}. Install yt-dlp yourself \
                     (e.g. your OS package manager or `pipx install yt-dlp`) and retry; \
                     ingest orchestrates a user-installed yt-dlp and never bundles one"
                ),
            )
        }),
        None => find_on_path("yt-dlp").ok_or_else(|| {
            err(
                "missing_tool",
                "yt-dlp not found on PATH. Install yt-dlp yourself (e.g. your OS \
                 package manager or `pipx install yt-dlp`), or pass yt_dlp_path / set \
                 UNIFIED_YT_DLP. Ingest orchestrates a user-installed yt-dlp and never \
                 bundles or downloads one (its standalone binaries are GPLv3+)",
            )
        }),
    }
}

fn validate_url(args: &Value) -> Result<String, Value> {
    let url = arg_str(args, &["url", "source", "link"])
        .ok_or_else(|| err("input", "missing required field: url"))?
        .trim()
        .to_string();
    if !(url.starts_with("https://") || url.starts_with("http://"))
        || url.chars().any(|c| c.is_whitespace() || c.is_control())
        || url.len() < 12
    {
        return Err(err(
            "input",
            format!("url must be a single http(s) URL, got: {url}"),
        ));
    }
    Ok(url)
}

/// Format-selection presets (yt-dlp `-f` DSL, sort-stable).
fn format_selector(preset: &str) -> Result<&'static str, Value> {
    Ok(match preset.to_lowercase().as_str() {
        "best" => "bv*+ba/b",
        "mp4" => "bv*[ext=mp4]+ba[ext=m4a]/b[ext=mp4]/bv*+ba/b",
        "1080p" => "bv*[height<=1080]+ba/b[height<=1080]",
        "720p" => "bv*[height<=720]+ba/b[height<=720]",
        "480p" => "bv*[height<=480]+ba/b[height<=480]",
        "360p" => "bv*[height<=360]+ba/b[height<=360]",
        "audio" => "ba/b",
        other => {
            return Err(err(
                "input",
                format!("unknown ingest format preset '{other}' (best|mp4|1080p|720p|480p|360p|audio)"),
            ))
        }
    })
}

fn metadata_summary(info: &Value) -> Value {
    let chapters: Vec<Value> = info["chapters"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .map(|c| json!({
                    "title": c["title"],
                    "start_time": c["start_time"],
                    "end_time": c["end_time"],
                }))
                .collect()
        })
        .unwrap_or_default();
    let subtitle_langs: Vec<String> = info["subtitles"]
        .as_object()
        .map(|o| o.keys().cloned().collect())
        .unwrap_or_default();
    json!({
        "id": info["id"],
        "title": info["title"],
        "uploader": info["uploader"],
        "channel": info["channel"],
        "duration_s": info["duration"].as_f64().map(round3),
        "webpage_url": info["webpage_url"],
        "extractor": info["extractor"],
        "upload_date": info["upload_date"],
        "view_count": info["view_count"],
        "like_count": info["like_count"],
        "license": info["license"],
        "width": info["width"],
        "height": info["height"],
        "fps": info["fps"],
        "formats_available": info["formats"].as_array().map(|a| a.len()),
        "chapters": chapters,
        "subtitle_languages": subtitle_langs,
        "thumbnail": info["thumbnail"],
        "description": info["description"].as_str()
            .map(|d| d.chars().take(1000).collect::<String>()),
    })
}

fn run_yt_dlp(
    bin: &std::path::Path,
    argv: &[String],
    timeout_s: u64,
    what: &str,
) -> Result<crate::native::RunOutput, Value> {
    let out = run_timeout(bin, argv, Some(Duration::from_secs(timeout_s)), None)?;
    if !out.success {
        return Err(err(
            "ingest",
            format!("yt-dlp {what} failed: {}", stderr_tail(&out.stderr, 6)),
        ));
    }
    Ok(out)
}

/// `ingest` — see module docs.
pub fn ingest(args: &Value) -> NResult {
    // Refuse licence/DRM/credential bypass shapes explicitly.
    for key in [
        "cookies_from_browser",
        "cookies",
        "cookie_file",
        "drm",
        "bypass_drm",
        "yt_dlp_args",
        "extra_args",
    ] {
        if args.get(key).is_some() {
            return Err(err(
                "unsupported",
                format!(
                    "ingest does not accept '{key}': no cookie extraction, no DRM \
                     circumvention, no arbitrary yt-dlp argument passthrough"
                ),
            ));
        }
    }
    let url = validate_url(args)?;
    let mode = arg_str(args, &["mode", "action"]).unwrap_or("both").to_lowercase();
    if !matches!(mode.as_str(), "metadata" | "download" | "both") {
        return Err(err("input", format!("unknown ingest mode '{mode}' (metadata|download|both)")));
    }
    let preset = arg_str(args, &["format", "preset", "quality"]).unwrap_or("best");
    let selector = format_selector(preset)?;
    let rights_label = arg_str(args, &["rights_label", "rights"])
        .unwrap_or("unlabelled")
        .to_string();
    let playlist = arg_bool(args, &["playlist"]).unwrap_or(false);
    let timeout_s = arg_f64(args, &["timeout_secs", "timeout"])
        .map(|v| v.clamp(5.0, 7200.0) as u64)
        .unwrap_or(900);

    let bin = resolve_yt_dlp(args)?;
    let version_out = run_yt_dlp(
        &bin,
        &["--version".to_string()],
        30,
        "--version",
    )?;
    let version = version_out.stdout.trim().to_string();

    let mut result = json!({
        "tool": "ali-studio/ingest",
        "status": "ok",
        "engine": "native-rust+yt-dlp(user-installed)",
        "mode": mode,
        "url": url,
        "rights_label": rights_label,
        "yt_dlp": {"path": bin.to_string_lossy(), "version": version},
        "format_preset": preset,
    });

    // --- metadata -------------------------------------------------
    let mut info: Option<Value> = None;
    if mode != "download" {
        let mut argv: Vec<String> = vec![
            "--dump-single-json".into(),
            "--no-warnings".into(),
            "--no-progress".into(),
        ];
        if !playlist {
            argv.push("--no-playlist".into());
        }
        argv.push("--".into());
        argv.push(url.clone());
        let out = run_yt_dlp(&bin, &argv, timeout_s.min(300), "metadata")?;
        let parsed: Value = serde_json::from_str(out.stdout.trim()).map_err(|e| {
            err("ingest", format!("unparseable yt-dlp metadata JSON: {e}"))
        })?;
        result["metadata"] = metadata_summary(&parsed);
        info = Some(parsed);
    }

    // --- download -------------------------------------------------
    if mode != "metadata" {
        let output_dir = match arg_str(args, &["output_dir", "dir", "workspace", "output"]) {
            Some(d) => PathBuf::from(d),
            None => {
                let home = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")).unwrap_or_else(|_| ".".into());
                PathBuf::from(home).join("workspace").join("ingest")
            }
        };
        std::fs::create_dir_all(&output_dir).map_err(|e| {
            err("io", format!("cannot create output dir {}: {e}", output_dir.display()))
        })?;
        let output_dir = std::fs::canonicalize(&output_dir).unwrap_or(output_dir);

        let template = output_dir
            .join("%(title).180B [%(id)s].%(ext)s")
            .to_string_lossy()
            .into_owned();
        let mut argv: Vec<String> = vec![
            "--no-warnings".into(),
            "--no-progress".into(),
            "--windows-filenames".into(),
            "--write-info-json".into(),
            "-f".into(), selector.into(),
            "-o".into(), template,
            "--print".into(), "after_move:filepath".into(),
        ];
        if !playlist {
            argv.push("--no-playlist".into());
        } else if let Some(n) = arg_f64(args, &["playlist_end", "max_items"]) {
            argv.extend(["--playlist-end".into(), format!("{}", n as u64)]);
        }
        let archive = arg_bool(args, &["archive"]).unwrap_or(true);
        let archive_path = output_dir.join(".download-archive.txt");
        if archive {
            argv.extend([
                "--download-archive".into(),
                archive_path.to_string_lossy().into_owned(),
            ]);
        }
        if arg_bool(args, &["thumbnail"]).unwrap_or(false) {
            argv.push("--write-thumbnail".into());
            if arg_bool(args, &["embed_thumbnail"]).unwrap_or(false) {
                argv.push("--embed-thumbnail".into());
            }
        }
        if arg_bool(args, &["subtitles", "subs"]).unwrap_or(false) {
            argv.push("--write-subs".into());
            if arg_bool(args, &["auto_subtitles", "auto_subs"]).unwrap_or(false) {
                argv.push("--write-auto-subs".into());
            }
            if let Some(langs) = arg_str(args, &["subtitle_languages", "sub_langs"]) {
                argv.extend(["--sub-langs".into(), langs.into()]);
            }
            if arg_bool(args, &["embed_subtitles", "embed_subs"]).unwrap_or(false) {
                argv.push("--embed-subs".into());
            }
        }
        if preset.eq_ignore_ascii_case("audio")
            && arg_bool(args, &["extract_audio"]).unwrap_or(false)
        {
            argv.extend(["-x".into(), "--audio-format".into(), "mp3".into()]);
        }
        argv.push("--".into());
        argv.push(url.clone());
        let out = run_yt_dlp(&bin, &argv, timeout_s, "download")?;

        let files: Vec<Value> = out
            .stdout
            .lines()
            .map(|l| l.trim())
            .filter(|l| !l.is_empty())
            .map(|p| {
                json!({
                    "path": p,
                    "bytes": std::fs::metadata(p).map(|m| m.len()).unwrap_or(0),
                })
            })
            .collect();
        let downloaded = files
            .iter()
            .any(|f| f["bytes"].as_u64().unwrap_or(0) > 0);
        result["output_dir"] = json!(output_dir.to_string_lossy());
        result["downloaded_files"] = json!(files);
        result["already_archived"] = json!(!downloaded && archive);
        result["archive_file"] = if archive {
            json!(archive_path.to_string_lossy())
        } else {
            Value::Null
        };

        // Receipt: rights label + provenance beside the media.
        let receipt = json!({
            "url": url,
            "rights_label": rights_label,
            "ingested_at_unix": SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0),
            "yt_dlp_version": version,
            "format_preset": preset,
            "metadata": result["metadata"].clone(),
            "downloaded_files": result["downloaded_files"].clone(),
            "note": "media fetched with a user-installed yt-dlp; content legality is the user's (own/licensed/CC material only)",
        });
        let receipt_path = output_dir.join("ingest-receipt.json");
        std::fs::write(
            &receipt_path,
            serde_json::to_string_pretty(&receipt).unwrap(),
        )
        .map_err(|e| err("io", format!("writing {}: {e}", receipt_path.display())))?;
        result["receipt"] = json!(receipt_path.to_string_lossy());
        result["verified"] = json!(downloaded || result["already_archived"] == true);
        if !downloaded && !archive {
            return Err(err(
                "ingest",
                "yt-dlp reported success but no downloaded file was produced",
            ));
        }
    } else {
        result["verified"] = json!(info.is_some());
    }

    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_yt_dlp_is_clear_missing_tool() {
        let e = ingest(&json!({
            "url": "https://example.com/video",
            "yt_dlp_path": "/nonexistent/yt-dlp",
        }))
        .unwrap_err();
        assert_eq!(e["kind"], "missing_tool");
        assert!(e["message"].as_str().unwrap().contains("never bundles"));
    }

    #[test]
    fn bypass_shapes_refused() {
        for key in ["cookies_from_browser", "yt_dlp_args"] {
            let mut args = json!({"url": "https://example.com/v"});
            args[key] = json!("chrome");
            let e = ingest(&args).unwrap_err();
            assert_eq!(e["kind"], "unsupported", "{key}");
        }
    }

    #[test]
    fn url_and_format_validation() {
        assert_eq!(
            ingest(&json!({"url": "file:///etc/passwd"})).unwrap_err()["kind"],
            "input"
        );
        assert_eq!(
            ingest(&json!({"url": "https://example.com/v", "format": "ultra"})).unwrap_err()["kind"],
            "input"
        );
        assert!(format_selector("720p").unwrap().contains("height<=720"));
    }

    #[test]
    fn metadata_summary_subset() {
        let info = json!({
            "id": "x1", "title": "T", "duration": 12.3456,
            "chapters": [{"title": "Intro", "start_time": 0, "end_time": 5}],
            "subtitles": {"en": [], "fa": []},
            "formats": [{}, {}],
            "description": "d",
        });
        let s = metadata_summary(&info);
        assert_eq!(s["duration_s"], 12.346);
        assert_eq!(s["formats_available"], 2);
        assert_eq!(s["chapters"][0]["title"], "Intro");
    }
}
