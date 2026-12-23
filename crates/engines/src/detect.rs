//! Engine detection: find ffmpeg / ffprobe / blender, probe version
//! and capabilities, classify the FFmpeg build's licence from its
//! own configuration line.
//!
//! Search order (first hit wins), so a bundled engine can be shipped
//! beside the unified binary where its licence allows, and a system
//! engine is used otherwise:
//! 1. explicit environment override (`UNIFIED_FFMPEG_PATH`,
//!    `UNIFIED_FFPROBE_PATH`, `UNIFIED_BLENDER_PATH`);
//! 2. `$UNIFIED_ENGINES_DIR/<name>`;
//! 3. `<exe dir>/engines/<name>` (bundled layout);
//! 4. PATH.
//!
//! Detection never invents an engine: absent means `present: false`
//! with the searched locations recorded.

use crate::runner::{run, CommandSpec};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EngineSource {
    EnvOverride,
    EnginesDir,
    BundledBesideExe,
    SystemPath,
}

impl EngineSource {
    pub fn label(&self) -> &'static str {
        match self {
            EngineSource::EnvOverride => "environment override",
            EngineSource::EnginesDir => "UNIFIED_ENGINES_DIR",
            EngineSource::BundledBesideExe => "bundled beside executable (engines/)",
            EngineSource::SystemPath => "system PATH",
        }
    }
}

/// FFmpeg build licence classification, derived from the binary's own
/// `configuration:` line. See `license.rs` for what each class means
/// for bundling.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FfmpegBuildLicence {
    /// No --enable-gpl / --enable-nonfree: LGPL build.
    Lgpl,
    /// --enable-gpl (e.g. libx264/libx265 included): GPL build.
    Gpl,
    /// --enable-nonfree: not redistributable as a bundle.
    NonFree,
    /// Configuration line could not be read.
    Unknown,
}

impl FfmpegBuildLicence {
    pub fn label(&self) -> &'static str {
        match self {
            FfmpegBuildLicence::Lgpl => "LGPL build (no --enable-gpl in configuration)",
            FfmpegBuildLicence::Gpl => "GPL build (--enable-gpl in configuration, e.g. libx264)",
            FfmpegBuildLicence::NonFree => {
                "non-free build (--enable-nonfree): must not be redistributed"
            }
            FfmpegBuildLicence::Unknown => "unknown build licence (configuration not readable)",
        }
    }
}

pub fn classify_ffmpeg_configuration(configuration_line: &str) -> FfmpegBuildLicence {
    if configuration_line.contains("--enable-nonfree") {
        FfmpegBuildLicence::NonFree
    } else if configuration_line.contains("--enable-gpl") {
        FfmpegBuildLicence::Gpl
    } else if configuration_line.contains("--") {
        FfmpegBuildLicence::Lgpl
    } else {
        FfmpegBuildLicence::Unknown
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EngineInfo {
    pub name: String,
    pub present: bool,
    pub path: Option<PathBuf>,
    pub source: Option<EngineSource>,
    /// First line of `-version` / `--version`, verbatim.
    pub version_line: Option<String>,
    /// Parsed version token, e.g. "9.1" or "4.2.0", when readable.
    pub version: Option<String>,
    /// FFmpeg only: build licence class.
    pub build_licence: Option<FfmpegBuildLicence>,
    /// FFmpeg only: the full configuration line, verbatim (evidence).
    pub configuration: Option<String>,
    /// Probed capability names relevant to this crate's jobs
    /// (encoders/filters for ffmpeg; empty for blender, whose
    /// capabilities are only knowable by running its Python API).
    pub capabilities: Vec<String>,
    pub notes: Vec<String>,
}

impl EngineInfo {
    fn absent(name: &str, searched: &[String]) -> Self {
        EngineInfo {
            name: name.into(),
            present: false,
            path: None,
            source: None,
            version_line: None,
            version: None,
            build_licence: None,
            configuration: None,
            capabilities: vec![],
            notes: vec![format!(
                "not found; searched: {}",
                searched.join(", ")
            )],
        }
    }
    pub fn has_capability(&self, cap: &str) -> bool {
        self.capabilities.iter().any(|c| c == cap)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DetectionReport {
    pub ffmpeg: EngineInfo,
    pub ffprobe: EngineInfo,
    pub blender: EngineInfo,
    /// Honest summary lines for UI/report use.
    pub summary: Vec<String>,
}

impl DetectionReport {
    pub fn detect() -> Self {
        let ffmpeg = detect_ffmpeg_like("ffmpeg", "UNIFIED_FFMPEG_PATH", true);
        let ffprobe = detect_ffmpeg_like("ffprobe", "UNIFIED_FFPROBE_PATH", false);
        let blender = detect_blender();
        let mut summary = Vec::new();
        for info in [&ffmpeg, &ffprobe, &blender] {
            if info.present {
                summary.push(format!(
                    "{}: {} at {} ({}){}",
                    info.name,
                    info.version_line.clone().unwrap_or_else(|| "version unreadable".into()),
                    info.path.as_ref().map(|p| p.display().to_string()).unwrap_or_default(),
                    info.source.map(|s| s.label()).unwrap_or("?"),
                    info.build_licence.map(|l| format!("; {}", l.label())).unwrap_or_default(),
                ));
            } else {
                summary.push(format!(
                    "{}: NOT INSTALLED — jobs needing it are unproven on this machine",
                    info.name
                ));
            }
        }
        DetectionReport { ffmpeg, ffprobe, blender, summary }
    }
}

/// Candidate locations for one engine, in search order.
pub fn candidates(name: &str, env_override_var: &str) -> Vec<(PathBuf, EngineSource)> {
    let mut out = Vec::new();
    let exe_name = if cfg!(windows) { format!("{name}.exe") } else { name.to_string() };
    if let Some(p) = std::env::var_os(env_override_var) {
        if !p.is_empty() {
            let p = PathBuf::from(p);
            out.push((p.clone(), EngineSource::EnvOverride));
            // Windows users commonly set the override without the
            // .exe suffix; accept that spelling too.
            if cfg!(windows) && p.extension().is_none() {
                out.push((p.with_extension("exe"), EngineSource::EnvOverride));
            }
        }
    }
    if let Some(dir) = std::env::var_os("UNIFIED_ENGINES_DIR") {
        if !dir.is_empty() {
            out.push((PathBuf::from(dir).join(&exe_name), EngineSource::EnginesDir));
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            out.push((dir.join("engines").join(&exe_name), EngineSource::BundledBesideExe));
        }
    }
    if let Some(p) = find_on_path(name) {
        out.push((p, EngineSource::SystemPath));
    }
    out
}

fn locate(name: &str, env_override_var: &str) -> (Option<(PathBuf, EngineSource)>, Vec<String>) {
    let cands = candidates(name, env_override_var);
    let searched: Vec<String> = cands
        .iter()
        .map(|(p, s)| format!("{} [{}]", p.display(), s.label()))
        .chain(std::iter::once("PATH".to_string()))
        .collect();
    let found = cands.into_iter().find(|(p, _)| p.is_file());
    (found, searched)
}

/// PATH lookup without shelling out to `which` (Windows-safe).
pub fn find_on_path(program: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    // .exe only on Windows: .bat/.cmd are shell scripts, not directly
    // spawnable engine binaries, and this crate never runs a shell.
    let exts: &[&str] = if cfg!(windows) { &[".exe", ""] } else { &[""] };
    for dir in std::env::split_paths(&path_var) {
        for ext in exts {
            let cand = dir.join(format!("{program}{ext}"));
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}

fn probe(spec: CommandSpec) -> Option<String> {
    let out = run(&spec.with_timeout(Duration::from_secs(10)), None).ok()?;
    // ffmpeg -version writes to stdout; some builds use stderr.
    let text = if out.stdout.trim().is_empty() { out.stderr } else { out.stdout };
    if text.trim().is_empty() {
        None
    } else {
        Some(text)
    }
}

/// "ffmpeg version 9.1 Copyright ..." -> Some("9.1");
/// "Blender 4.2.0" -> Some("4.2.0").
pub fn parse_version_token(line: &str) -> Option<String> {
    let mut tokens = line.split_whitespace();
    let first = tokens.next()?;
    if first.eq_ignore_ascii_case("blender") {
        return tokens.next().map(|t| t.trim().to_string());
    }
    // ffmpeg/ffprobe: "<name> version <token> ..."
    let second = tokens.next()?;
    if second == "version" {
        return tokens.next().map(|t| t.trim().to_string());
    }
    None
}

/// Encoders/filters this crate's jobs rely on; probed by name.
const FFMPEG_ENCODERS: &[&str] = &[
    "libx264", "libx265", "aac", "libmp3lame", "libopus", "mjpeg", "png",
    "libvpx-vp9", "libsvtav1", "rawvideo", "pcm_s16le",
];
const FFMPEG_FILTERS: &[&str] = &[
    "subtitles", "ass", "loudnorm", "amix", "sidechaincompress", "scale", "concat", "drawtext",
    // Wave 17: probed so native_media::route can label the fallback
    // precisely (minterpolate presence is reported even though the
    // native interpolation path is preferred).
    "minterpolate", "xfade", "overlay", "crop", "fps", "eq", "hue", "boxblur",
    "unsharp", "drawbox", "acrossfade", "atempo", "aresample", "aecho",
    "equalizer", "pan", "trim", "setpts", "hstack", "vstack", "blend",
];

/// Parse `ffmpeg -encoders` / `-filters` listings into the subset of
/// `wanted` names actually present. Listing lines look like
/// ` V....D libx264   libx264 H.264 ...` / ` .. amix  N->A ...`.
pub fn parse_listing(text: &str, wanted: &[&str]) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for line in text.lines() {
        let mut fields = line.split_whitespace();
        let _flags = fields.next();
        if let Some(name) = fields.next() {
            if wanted.contains(&name) && !found.iter().any(|f| f == name) {
                found.push(name.to_string());
            }
        }
    }
    found.sort();
    found
}

fn detect_ffmpeg_like(name: &str, env_var: &str, probe_capabilities: bool) -> EngineInfo {
    let (found, searched) = locate(name, env_var);
    let Some((path, source)) = found else {
        return EngineInfo::absent(name, &searched);
    };
    let version_text = probe(CommandSpec::new(path.clone(), vec!["-version".into()]));
    let (version_line, version, configuration, build_licence) = match &version_text {
        Some(text) => {
            let first = text.lines().next().unwrap_or("").trim().to_string();
            let conf = text
                .lines()
                .find(|l| l.trim_start().starts_with("configuration:"))
                .map(|l| l.trim().to_string());
            let licence = conf
                .as_deref()
                .map(classify_ffmpeg_configuration)
                .unwrap_or(FfmpegBuildLicence::Unknown);
            (Some(first.clone()), parse_version_token(&first), conf, Some(licence))
        }
        None => (None, None, None, Some(FfmpegBuildLicence::Unknown)),
    };
    let mut capabilities = Vec::new();
    let mut notes = Vec::new();
    if probe_capabilities {
        if let Some(text) = probe(CommandSpec::new(
            path.clone(),
            vec!["-hide_banner".into(), "-encoders".into()],
        )) {
            capabilities.extend(parse_listing(&text, FFMPEG_ENCODERS).into_iter().map(|e| format!("encoder:{e}")));
        }
        if let Some(text) = probe(CommandSpec::new(
            path.clone(),
            vec!["-hide_banner".into(), "-filters".into()],
        )) {
            capabilities.extend(parse_listing(&text, FFMPEG_FILTERS).into_iter().map(|f| format!("filter:{f}")));
        }
        if !capabilities.iter().any(|c| c == "filter:subtitles") {
            notes.push(
                "no libass subtitles filter: caption burn-in jobs will be refused for this build"
                    .to_string(),
            );
        }
        if !capabilities.iter().any(|c| c == "encoder:libx264") {
            notes.push(
                "no libx264 encoder (typical of an LGPL build): transcode must pick another codec"
                    .to_string(),
            );
        }
    }
    EngineInfo {
        name: name.into(),
        present: true,
        path: Some(path),
        source: Some(source),
        version_line,
        version,
        build_licence,
        configuration,
        capabilities,
        notes,
    }
}

fn detect_blender() -> EngineInfo {
    let (found, searched) = locate("blender", "UNIFIED_BLENDER_PATH");
    let Some((path, source)) = found else {
        let mut info = EngineInfo::absent("blender", &searched);
        info.notes.push(
            "Blender jobs can still be planned and their Python scripts generated/validated natively; rendering is unproven until blender is installed"
                .to_string(),
        );
        return info;
    };
    let version_text = probe(CommandSpec::new(path.clone(), vec!["--version".into()]));
    let (version_line, version) = match &version_text {
        Some(text) => {
            let first = text.lines().next().unwrap_or("").trim().to_string();
            let v = parse_version_token(&first);
            (Some(first), v)
        }
        None => (None, None),
    };
    EngineInfo {
        name: "blender".into(),
        present: true,
        path: Some(path),
        source: Some(source),
        version_line,
        version,
        build_licence: None,
        configuration: None,
        capabilities: vec![],
        notes: vec![
            "Blender is GPL; used only as a separate subprocess (see license notes)".to_string(),
            "render-engine availability (Eevee/Cycles) is only confirmed by an actual render"
                .to_string(),
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn licence_classification_from_configuration() {
        assert_eq!(
            classify_ffmpeg_configuration("configuration: --enable-gpl --enable-libx264"),
            FfmpegBuildLicence::Gpl
        );
        assert_eq!(
            classify_ffmpeg_configuration("configuration: --enable-shared --disable-static"),
            FfmpegBuildLicence::Lgpl
        );
        assert_eq!(
            classify_ffmpeg_configuration("configuration: --enable-gpl --enable-nonfree"),
            FfmpegBuildLicence::NonFree
        );
        assert_eq!(classify_ffmpeg_configuration(""), FfmpegBuildLicence::Unknown);
    }

    #[test]
    fn version_token_parsing() {
        assert_eq!(
            parse_version_token("ffmpeg version 9.1 Copyright (c) 2000-2026").as_deref(),
            Some("9.1")
        );
        assert_eq!(parse_version_token("Blender 4.2.0").as_deref(), Some("4.2.0"));
        assert_eq!(parse_version_token("something else entirely"), None);
    }

    #[test]
    fn listing_parsing_finds_only_real_entries() {
        let encoders = "Encoders:\n V..... = Video\n ------\n V....D libx264  libx264 H.264\n A....D aac  AAC\n";
        assert_eq!(parse_listing(encoders, FFMPEG_ENCODERS), vec!["aac", "libx264"]);
        let filters = " .. amix  N->A  Audio mixing.\n TS loudnorm  A->A  EBU R128\n";
        assert_eq!(parse_listing(filters, FFMPEG_FILTERS), vec!["amix", "loudnorm"]);
    }

    #[test]
    fn detection_report_is_structured_and_honest() {
        // Works whether or not engines exist on the test machine:
        // present engines have a path; absent ones say so.
        let report = DetectionReport::detect();
        for info in [&report.ffmpeg, &report.ffprobe, &report.blender] {
            if info.present {
                assert!(info.path.as_ref().map(|p| p.is_file()).unwrap_or(false), "{}", info.name);
            } else {
                assert!(info.path.is_none());
                assert!(info.notes.iter().any(|n| n.contains("not found")));
            }
        }
        assert_eq!(report.summary.len(), 3);
        // Serializable for evidence/UI.
        assert!(serde_json::to_string(&report).is_ok());
    }
}
