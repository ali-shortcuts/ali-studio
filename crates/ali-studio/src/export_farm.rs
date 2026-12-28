//! Multi-round-10 Round AD: export farm, native Rust.
//! One source -> many platform packages. Orchestration only,
//! reusing existing engines: tools::export presets (incl. new
//! x/podcast rows), qc two-pass loudnorm fix + QC auto-check
//! after render, decorate caption burn (optional), interchange
//! subtitle sidecars, real_render thumbnails, social draft
//! text (deterministic keywords, not AI). Per-platform title /
//! description / hashtag limits are caller-editable defaults
//! recorded in the manifest, not platform guarantees.
//! Upload-ready package per platform: video/audio + thumbnail
//! + captions (.srt/.vtt) + description.txt + qc.json, plus a
//! farm manifest.json. No weights, no upload, no accounts.

use crate::render_util::{inp, probe_media, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlatformSpec {
    pub platform: String,
    pub preset: String,
    pub qc_preset: String,
    pub target_lufs: f64,
    pub thumb_width: u32,
    pub thumb_height: u32,
    pub title_max_chars: usize,
    pub description_max_chars: usize,
    pub hashtag_max: usize,
}

/// Platform defaults (caller-editable via spec; labelled
/// defaults, platforms change their limits).
pub fn platform_spec(platform: &str) -> Result<PlatformSpec> {
    let p = |platform: &str, preset: &str, qc: &str, lufs: f64,
             tw: u32, th: u32, title: usize, desc: usize, tags: usize| PlatformSpec {
        platform: platform.into(), preset: preset.into(), qc_preset: qc.into(),
        target_lufs: lufs, thumb_width: tw, thumb_height: th,
        title_max_chars: title, description_max_chars: desc, hashtag_max: tags,
    };
    Ok(match platform {
        "youtube" => p("youtube", "youtube", "youtube", -14.0, 1280, 720, 100, 5000, 15),
        "shorts" => p("shorts", "shorts", "social", -14.0, 1080, 1920, 100, 5000, 15),
        "reels" => p("reels", "reels", "social", -14.0, 1080, 1920, 125, 2200, 30),
        "tiktok" => p("tiktok", "tiktok", "social", -14.0, 1080, 1920, 150, 2200, 30),
        "x" => p("x", "x", "youtube", -14.0, 1280, 720, 280, 280, 10),
        "square" => p("square", "square", "youtube", -14.0, 1080, 1080, 125, 2200, 30),
        "podcast" => p("podcast", "podcast", "podcast", -16.0, 1400, 1400, 200, 4000, 10),
        other => return Err(inp(format!(
            "export-farm: unknown platform {other:?} (youtube|shorts|reels|tiktok|x|square|podcast)"))),
    })
}

pub const PLATFORMS: &[&str] = &["youtube", "shorts", "reels", "tiktok", "x", "square", "podcast"];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportFarmRequest {
    /// run|plan
    pub action: String,
    #[serde(default)]
    pub source: Option<String>,
    /// Output directory; one subfolder per platform.
    #[serde(default)]
    pub output: String,
    #[serde(default)]
    pub platforms: Vec<String>,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub description: String,
    /// Caller transcript for deterministic draft text.
    #[serde(default)]
    pub transcript: String,
    /// fa|en|auto for draft.
    #[serde(default)]
    pub language: String,
    /// Optional subtitle file: sidecars + optional burn.
    #[serde(default)]
    pub srt_path: Option<String>,
    #[serde(default)]
    pub burn_captions: bool,
    /// pad|crop (default pad).
    #[serde(default)]
    pub fit: String,
    /// Loudnorm each output to platform target (default true).
    #[serde(default = "default_true")]
    pub loudness: bool,
    /// QC auto-check after render (default true).
    #[serde(default = "default_true")]
    pub qc: bool,
    #[serde(default)]
    pub thumbnail_at_ms: u64,
    #[serde(default)]
    pub allow_long: bool,
}
fn default_true() -> bool { true }

impl Default for ExportFarmRequest {
    fn default() -> Self {
        Self {
            action: "run".into(), source: None, output: String::new(),
            platforms: Vec::new(), title: String::new(), description: String::new(),
            transcript: String::new(), language: String::new(), srt_path: None,
            burn_captions: false, fit: String::new(), loudness: true, qc: true,
            thumbnail_at_ms: 0, allow_long: false,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FarmPackage {
    pub platform: String,
    pub preset: String,
    pub dir: String,
    pub media: String,
    pub thumbnail: String,
    pub captions: Vec<String>,
    pub description_file: String,
    pub qc_file: String,
    pub qc_verdict: String,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u64,
    pub integrated_lufs: Option<f64>,
    pub title: String,
    pub hashtags: Vec<String>,
    pub verified: bool,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ExportFarmResult {
    pub action: String,
    pub output: String,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u64,
    pub packages: Vec<FarmPackage>,
    pub manifest: String,
    pub verified: bool,
    pub notes: Vec<String>,
}

fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max { return s.to_string(); }
    s.chars().take(max.saturating_sub(1)).collect::<String>() + "…"
}

fn stem_of(source: &Path) -> String {
    let stem = source.file_stem().and_then(|s| s.to_str()).unwrap_or("video");
    let clean: String = stem.chars()
        .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '-' })
        .collect();
    if clean.is_empty() { "video".into() } else { clean }
}

pub fn run_export_farm(req: &ExportFarmRequest) -> Result<ExportFarmResult> {
    let action = req.action.as_str();
    if !matches!(action, "run" | "plan") {
        return Err(inp(format!("export-farm: unknown action {action:?} (run|plan)")));
    }
    let source_s = req.source.as_deref().filter(|s| !s.trim().is_empty())
        .ok_or_else(|| inp("export-farm: source required"))?;
    let source = Path::new(source_s);
    let info = probe_media(source)?;
    if req.output.trim().is_empty() {
        return Err(inp("export-farm: output directory required"));
    }
    let platforms = if req.platforms.is_empty() {
        vec!["youtube".to_string(), "shorts".to_string(), "tiktok".to_string()]
    } else { req.platforms.clone() };
    let specs: Vec<PlatformSpec> = platforms.iter()
        .map(|p| platform_spec(&p.to_lowercase())).collect::<Result<Vec<_>>>()?;
    let fit = if req.fit.is_empty() { "pad".to_string() } else { req.fit.clone() };
    if !matches!(fit.as_str(), "pad" | "crop") {
        return Err(inp(format!("export-farm: unknown fit {fit:?} (pad|crop)")));
    }
    // Draft text once (deterministic, caller transcript/title).
    let lang = match req.language.as_str() {
        "fa" | "en" => req.language.clone(),
        _ => crate::qc::detect_caption_lang(
            &format!("{} {}", req.title, req.transcript), "auto"),
    };
    let (draft_titles, draft_tags, draft_desc, _kw) = if req.transcript.trim().is_empty() {
        (Vec::new(), Vec::new(), String::new(), Vec::new())
    } else {
        crate::social::draft_from_transcript(&req.transcript, &lang)
    };
    let base_title = if !req.title.trim().is_empty() {
        req.title.clone()
    } else {
        draft_titles.first().cloned().unwrap_or_else(|| stem_of(source))
    };
    let base_desc = if !req.description.trim().is_empty() {
        req.description.clone()
    } else { draft_desc };
    let out_root = PathBuf::from(&req.output);
    let mut notes = vec![
        "platform limits are caller-editable defaults, not platform guarantees".into(),
        "draft text is deterministic keyword extraction, not AI".into(),
    ];
    if action == "plan" {
        let packages = specs.iter().map(|s| FarmPackage {
            platform: s.platform.clone(), preset: s.preset.clone(),
            dir: out_root.join(&s.platform).display().to_string(),
            title: truncate_chars(&base_title, s.title_max_chars),
            hashtags: draft_tags.iter().take(s.hashtag_max).cloned().collect(),
            notes: vec![format!("plan only: preset {} {} LUFS qc {}", s.preset, s.target_lufs, s.qc_preset)],
            ..Default::default()
        }).collect();
        return Ok(ExportFarmResult {
            action: action.into(), output: req.output.clone(),
            width: info.width, height: info.height, duration_ms: info.duration_ms,
            packages, manifest: String::new(), verified: false, notes,
        });
    }
    std::fs::create_dir_all(&out_root)
        .map_err(|e| inp(format!("export-farm: output dir: {e}")))?;
    let stem = stem_of(source);
    let thumb_at = if req.thumbnail_at_ms == 0 {
        info.duration_ms / 10
    } else { req.thumbnail_at_ms.min(info.duration_ms.saturating_sub(1)) };
    let mut packages = Vec::new();
    for spec in &specs {
        let dir = out_root.join(&spec.platform);
        std::fs::create_dir_all(&dir)
            .map_err(|e| inp(format!("export-farm: {} dir: {e}", spec.platform)))?;
        let preset = crate::tools::export::lookup_preset(&spec.preset)?;
        let media_name = format!("{stem}-{}.{}", spec.platform, preset.extension);
        let media_path = dir.join(&media_name);
        let mut pkg_notes = Vec::new();
        // 1. Export (native preset engine).
        let export = crate::tools::export::run_export(&crate::tools::export::ExportRequest {
            input: source.to_path_buf(),
            output: media_path.clone(),
            preset: spec.preset.clone(),
            fit: fit.clone(),
            allow_long: req.allow_long,
            // The farm regenerates its own package files on re-run.
            overwrite: true,
            timeout_secs: 1800,
            ffmpeg_skill_dir: PathBuf::new(),
        })?;
        pkg_notes.push(format!("export preset {} encoder {}", spec.preset, export.encoder));
        // 2. Optional caption burn (video only) via decorate.
        if req.burn_captions {
            if preset.is_audio() {
                pkg_notes.push("caption burn skipped: audio preset".into());
            } else if let Some(srt) = &req.srt_path {
                let burned = dir.join(format!(".{stem}-burned.mp4"));
                let dec = crate::decorate::run_decorate(&crate::decorate::DecorateSpec {
                    source_path: media_path.display().to_string(),
                    output_path: burned.display().to_string(),
                    subtitles: Some(crate::decorate::SubtitleSpec {
                        srt_path: Some(srt.clone()),
                        style: "outline".into(),
                        ..Default::default()
                    }),
                    loudnorm: false,
                    ..Default::default()
                })?;
                std::fs::rename(&burned, &media_path)
                    .map_err(|e| inp(format!("export-farm: replace burned: {e}")))?;
                pkg_notes.push(format!("captions burned: {}", dec.applied.join(", ")));
            } else {
                pkg_notes.push("caption burn requested but no srt_path; skipped".into());
            }
        }
        // 3. Loudness to platform target via QC two-pass fix
        // (trim off), only when the export has audio.
        let mut lufs: Option<f64> = None;
        if req.loudness && info.has_audio && preset.is_audio() {
            // QC fix writes AAC; for audio packages loudnorm
            // natively into the preset codec instead.
            let tmp = dir.join(format!(".{stem}-loud.{}", preset.extension));
            let codec: &[&str] = if preset.extension == "mp3" {
                &["-c:a", "libmp3lame", "-b:a", "192k"]
            } else {
                &["-c:a", "pcm_s16le", "-ar", "48000"]
            };
            let mut args: Vec<String> = vec![
                "-y".into(), "-v".into(), "error".into(),
                "-i".into(), media_path.display().to_string(),
                "-vn".into(),
                "-af".into(), format!("loudnorm=I={}:TP=-1:LRA=11,aresample=48000", spec.target_lufs),
            ];
            args.extend(codec.iter().map(|s| s.to_string()));
            args.push(tmp.display().to_string());
            match crate::render_util::run_ffmpeg(&args, "export-farm loudnorm") {
                Ok(_) => {
                    std::fs::rename(&tmp, &media_path)
                        .map_err(|e| inp(format!("export-farm: replace loudness: {e}")))?;
                    pkg_notes.push(format!(
                        "loudness: single-pass loudnorm to {} LUFS (verified by QC check)",
                        spec.target_lufs));
                }
                Err(e) => {
                    let _ = std::fs::remove_file(&tmp);
                    pkg_notes.push(format!("loudness skipped: {e}"));
                }
            }
        } else if req.loudness && info.has_audio {
            let tmp = dir.join(format!(".{stem}-loud.{}", preset.extension));
            match crate::qc::run_qc(&crate::qc::QcRequest {
                action: "fix".into(),
                source: Some(media_path.display().to_string()),
                output: tmp.display().to_string(),
                preset: spec.qc_preset.clone(),
                target_lufs: spec.target_lufs,
                fix_trim: false,
                fix_loudness: true,
                ..Default::default()
            }) {
                Ok(fix) => {
                    std::fs::rename(&tmp, &media_path)
                        .map_err(|e| inp(format!("export-farm: replace loudness: {e}")))?;
                    pkg_notes.push(format!(
                        "loudness: {}", fix.fixes_applied.join("; ")));
                }
                Err(e) => {
                    let _ = std::fs::remove_file(&tmp);
                    pkg_notes.push(format!("loudness skipped: {e}"))
                }
            }
        }
        // 4. QC auto-check after render.
        let (mut qc_verdict, mut qc_file) = (String::new(), String::new());
        if req.qc {
            let qc_path = dir.join("qc.json");
            // Square/x aspect differs from qc presets; check
            // with youtube preset (any aspect) for those.
            let qc_preset = if matches!(spec.platform.as_str(), "square" | "x") {
                "youtube"
            } else { spec.qc_preset.as_str() };
            let check = crate::qc::run_qc(&crate::qc::QcRequest {
                action: "check".into(),
                source: Some(media_path.display().to_string()),
                output: qc_path.display().to_string(),
                preset: qc_preset.into(),
                target_lufs: spec.target_lufs,
                srt_path: req.srt_path.clone(),
                language: lang.clone(),
                platform: if matches!(spec.platform.as_str(), "tiktok" | "reels" | "shorts") {
                    spec.platform.clone()
                } else { String::new() },
                ..Default::default()
            })?;
            qc_verdict = check.verdict.clone();
            lufs = check.integrated_lufs;
            qc_file = qc_path.display().to_string();
            pkg_notes.push(format!(
                "qc {qc_verdict} ({} pass, {} warn, {} fail)",
                check.pass_count, check.warn_count, check.fail_count));
        }
        // 5. Thumbnail (video platforms; podcast cover from
        // source frame when video exists).
        let mut thumbnail = String::new();
        if info.width > 0 {
            let thumb_path = dir.join("thumbnail.png");
            match crate::rust_form::real_render::render_thumbnail(
                source, thumb_at, &truncate_chars(&base_title, 40),
                spec.thumb_width, spec.thumb_height, &thumb_path,
            ) {
                Ok(_) => thumbnail = thumb_path.display().to_string(),
                Err(e) => pkg_notes.push(format!("thumbnail skipped: {e}")),
            }
        }
        // 6. Caption sidecars.
        let mut captions = Vec::new();
        if let Some(srt) = &req.srt_path {
            for fmt in ["srt", "vtt"] {
                let cap_path = dir.join(format!("{stem}-{}.{fmt}", spec.platform));
                match crate::interchange::convert_subtitles(
                    Path::new(srt), &cap_path, Some("srt"), Some(fmt),
                ) {
                    Ok(_) => captions.push(cap_path.display().to_string()),
                    Err(e) => pkg_notes.push(format!("caption sidecar {fmt} skipped: {e}")),
                }
            }
        }
        // 7. Description file with per-platform limits.
        let title = truncate_chars(&base_title, spec.title_max_chars);
        let tags: Vec<String> = draft_tags.iter().take(spec.hashtag_max).cloned().collect();
        let mut desc = format!("{title}\n\n{}", truncate_chars(&base_desc, spec.description_max_chars));
        if !tags.is_empty() {
            desc.push_str("\n\n");
            desc.push_str(&tags.join(" "));
        }
        desc.push('\n');
        let desc_path = dir.join("description.txt");
        std::fs::write(&desc_path, &desc)
            .map_err(|e| inp(format!("export-farm: description: {e}")))?;
        // probe_media requires video; audio packages report
        // 0x0 + export-measured duration.
        let (out_w, out_h, out_dur) = if preset.is_audio() {
            (0, 0, (export.output_duration_s * 1000.0).round() as u64)
        } else {
            let oi = probe_media(&media_path)?;
            (oi.width, oi.height, oi.duration_ms)
        };
        packages.push(FarmPackage {
            platform: spec.platform.clone(),
            preset: spec.preset.clone(),
            dir: dir.display().to_string(),
            media: media_path.display().to_string(),
            thumbnail,
            captions,
            description_file: desc_path.display().to_string(),
            qc_file,
            qc_verdict,
            width: out_w,
            height: out_h,
            duration_ms: out_dur,
            integrated_lufs: lufs,
            title,
            hashtags: tags,
            verified: export.verified && media_path.is_file(),
            notes: pkg_notes,
        });
    }
    let manifest_path = out_root.join("manifest.json");
    let manifest = serde_json::json!({
        "tool": "ali-studio/export-farm",
        "source": source_s,
        "title": base_title,
        "language": lang,
        "packages": packages,
        "notes": notes,
    });
    std::fs::write(&manifest_path, serde_json::to_string_pretty(&manifest).unwrap_or_default())
        .map_err(|e| inp(format!("export-farm: manifest: {e}")))?;
    let verified = packages.iter().all(|p| p.verified);
    notes.push(format!("{} package(s) under {}", packages.len(), req.output));
    Ok(ExportFarmResult {
        action: action.into(),
        output: req.output.clone(),
        width: info.width,
        height: info.height,
        duration_ms: info.duration_ms,
        packages,
        manifest: manifest_path.display().to_string(),
        verified,
        notes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn platform_specs_and_truncate() {
        assert_eq!(platform_spec("youtube").unwrap().preset, "youtube");
        assert_eq!(platform_spec("podcast").unwrap().target_lufs, -16.0);
        assert_eq!(platform_spec("x").unwrap().preset, "x");
        assert!(platform_spec("myspace").is_err());
        assert_eq!(truncate_chars("hello world", 5), "hell…");
        assert_eq!(truncate_chars("\u{633}\u{644}\u{627}\u{645} \u{62f}\u{646}\u{6cc}\u{627}", 4), "\u{633}\u{644}\u{627}…");
        assert_eq!(stem_of(Path::new("/tmp/my video!.mp4")), "my-video-");
    }

    #[test]
    fn plan_and_refusals() {
        let req = ExportFarmRequest { action: "bogus".into(), ..Default::default() };
        assert!(run_export_farm(&req).is_err());
        let req = ExportFarmRequest {
            action: "run".into(), source: Some("/nope.mp4".into()),
            output: "/tmp/farm".into(), ..Default::default()
        };
        assert!(run_export_farm(&req).is_err());
    }
}
