//! Media-engine inventory, bundling audit and native-conversion
//! roadmap (wave 15).
//!
//! Honesty rules enforced here:
//! * Only FFmpeg/ffprobe/Blender are used by this crate. Other
//!   well-known media tools are *inventoried* (detected on PATH,
//!   licence noted) so nobody mistakes them for dependencies or
//!   claims their work as ours.
//! * A bundle directory is reported as bundled only when the
//!   binary is actually inside it, and a licence-compliance
//!   warning is raised when no licence text sits beside it.
//! * The roadmap states, per capability, whether native Rust
//!   conversion is done, feasible, hard, or not feasible, and why.
//!   "Not feasible" means keep the engine subprocess, labelled.

use crate::capability_table;
use crate::detect::find_on_path;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EngineInventoryEntry {
    pub name: String,
    pub binary: String,
    pub role: String,
    pub licence: String,
    /// True only for engines this crate actually invokes.
    pub used_by_this_crate: bool,
    pub present_on_path: bool,
    pub path: Option<PathBuf>,
    pub note: String,
}

struct Known {
    name: &'static str,
    binary: &'static str,
    role: &'static str,
    licence: &'static str,
    used: bool,
    note: &'static str,
}

const KNOWN_ENGINES: &[Known] = &[
    Known { name: "FFmpeg", binary: "ffmpeg", role: "transcode/filter/mix/loudnorm/thumbnail/caption burn-in",
        licence: "LGPL-2.1-or-later plain build; GPL with --enable-gpl; non-redistributable with --enable-nonfree",
        used: true, note: "subprocess only, never linked; build classified from its configuration line" },
    Known { name: "ffprobe", binary: "ffprobe", role: "container/stream probing beyond the native subset",
        licence: "same build licence as its FFmpeg", used: true,
        note: "native MP4/image-header probe covers a stated subset first" },
    Known { name: "Blender", binary: "blender", role: "3D scene/title rendering (Eevee/Cycles)",
        licence: "GPL-2.0-or-later", used: true,
        note: "headless subprocess with generated script; absent means rendering is UNPROVEN" },
    Known { name: "ImageMagick", binary: "magick", role: "still-image conversion/effects",
        licence: "Apache-2.0 (ImageMagick licence)", used: false,
        note: "inventoried only; native PPM/BMP/PNG path is used instead" },
    Known { name: "SoX", binary: "sox", role: "audio conversion/effects",
        licence: "GPL-2.0-or-later / LGPL parts", used: false,
        note: "inventoried only; native WAV path is used instead" },
    Known { name: "Ghostscript", binary: "gs", role: "PDF/PostScript rendering",
        licence: "AGPL-3.0-or-later", used: false,
        note: "inventoried only; no PDF rendering is claimed by this crate" },
    Known { name: "ExifTool", binary: "exiftool", role: "media metadata read/write",
        licence: "GPL-1.0-or-later / Artistic", used: false,
        note: "inventoried only; metadata editing is not claimed" },
    Known { name: "MKVToolNix", binary: "mkvmerge", role: "Matroska muxing/remuxing",
        licence: "GPL-2.0-or-later", used: false,
        note: "inventoried only; Matroska work stays FFmpeg or unclaimed" },
    Known { name: "HandBrake CLI", binary: "handbrakecli", role: "video transcoding presets",
        licence: "GPL-2.0-or-later", used: false,
        note: "inventoried only; transcoding goes through FFmpeg plans" },
    Known { name: "whisper.cpp", binary: "whisper-cli", role: "speech transcription (transcribe-cpp)",
        licence: "MIT (code and Whisper model weights)", used: true,
        note: "wave20: user-installed binary + user-supplied model, supervised subprocess, verified SRT; never downloaded/bundled; licence label id whisper-cpp" },
    Known { name: "faster-whisper", binary: "faster-whisper-sidecar", role: "speech transcription (transcribe-fast)",
        licence: "MIT (faster-whisper and CTranslate2; Whisper weights MIT)", used: true,
        note: "wave20: user-installed sidecar + local CT2 model dir, supervised subprocess, verified SRT; never downloaded/bundled; licence label id faster-whisper" },
    Known { name: "yt-dlp", binary: "yt-dlp", role: "media ingest (media crate)",
        licence: "Unlicense source; standalone release binaries are GPLv3+ combined works", used: false,
        note: "orchestrated by the media crate only, user-installed; never bundled; licence label id yt-dlp" },
    Known { name: "Remotion", binary: "remotion", role: "React/Node programmatic video rendering",
        licence: "custom Remotion licence; eligibility declaration required before any render",
        used: false,
        note: "LICENCE-GATED and inventoried only: this crate never invokes Remotion, nothing is bundled, and ali-studio remotion-render returns a plan only until the owner declares licence eligibility" },
];

/// Inventory every known media engine: used vs merely present.
pub fn engine_inventory() -> Vec<EngineInventoryEntry> {
    KNOWN_ENGINES
        .iter()
        .map(|k| {
            let path = find_on_path(k.binary);
            EngineInventoryEntry {
                name: k.name.into(),
                binary: k.binary.into(),
                role: k.role.into(),
                licence: k.licence.into(),
                used_by_this_crate: k.used,
                present_on_path: path.is_some(),
                path,
                note: k.note.into(),
            }
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BundleAuditEntry {
    pub engine: String,
    pub binary_present: bool,
    pub binary_path: Option<PathBuf>,
    pub size_bytes: Option<u64>,
    pub licence_text_present: bool,
    pub verdict: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BundleAudit {
    pub directory: PathBuf,
    pub directory_exists: bool,
    pub entries: Vec<BundleAuditEntry>,
    /// True only if at least one used engine binary is really in
    /// the directory. Never claim "bundled" from intent alone.
    pub anything_actually_bundled: bool,
    pub warnings: Vec<String>,
}

fn licence_text_in(dir: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else { return false };
    entries.flatten().any(|e| {
        // A directory named LICENSE or an empty file is not
        // licence text beside the binary.
        let is_text_file = e
            .metadata()
            .map(|m| m.is_file() && m.len() > 0)
            .unwrap_or(false);
        if !is_text_file {
            return false;
        }
        let name = e.file_name().to_string_lossy().to_ascii_lowercase();
        name.starts_with("license")
            || name.starts_with("licence")
            || name.starts_with("copying")
            || name.starts_with("notice")
    })
}

/// Audit a candidate `engines/` bundle directory for honesty:
/// which used-engine binaries are really there, and whether
/// licence text accompanies them.
pub fn audit_bundle_dir(dir: &Path) -> BundleAudit {
    let exists = dir.is_dir();
    let mut warnings = Vec::new();
    if !exists {
        warnings.push(format!(
            "bundle directory {} does not exist: nothing is bundled; engines must be detected on the system",
            dir.display()
        ));
    }
    let licence = exists && licence_text_in(dir);
    let mut entries = Vec::new();
    for name in ["ffmpeg", "ffprobe", "blender", "whisper-cli", "faster-whisper-sidecar"] {
        // Platform executable name first, bare name as fallback so a
        // bundle assembled for the other platform is still audited
        // honestly instead of reported missing.
        let exe = if cfg!(windows) { format!("{name}.exe") } else { name.to_string() };
        let mut path = dir.join(&exe);
        let mut meta = std::fs::metadata(&path).ok().filter(|m| m.is_file() && m.len() > 0);
        if meta.is_none() && exe != name {
            let bare = dir.join(name);
            if let Some(m) = std::fs::metadata(&bare).ok().filter(|m| m.is_file() && m.len() > 0) {
                path = bare;
                meta = Some(m);
            }
        }
        let present = meta.is_some();
        let verdict = if !present {
            format!("{name}: NOT bundled (no binary in directory); system detection only")
        } else if !licence {
            format!("{name}: binary present but NO licence text beside it; do not ship this bundle as-is")
        } else {
            format!("{name}: binary + licence text present; still verify source-offer duties for its exact build")
        };
        if present && !licence {
            warnings.push(verdict.clone());
        }
        entries.push(BundleAuditEntry {
            engine: name.into(),
            binary_present: present,
            binary_path: present.then_some(path),
            size_bytes: meta.map(|m| m.len()),
            licence_text_present: licence,
            verdict,
        });
    }
    let anything = entries.iter().any(|e| e.binary_present);
    BundleAudit {
        directory: dir.to_path_buf(),
        directory_exists: exists,
        entries,
        anything_actually_bundled: anything,
        warnings,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Feasibility {
    /// Already native Rust in this crate.
    DoneNative,
    /// Realistic in pure Rust with bounded effort.
    Feasible,
    /// Possible but large / quality-sensitive.
    Hard,
    /// Keep the engine subprocess; do not attempt a fake native.
    NotFeasible,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RoadmapEntry {
    pub capability: String,
    pub current: String,
    pub feasibility: Feasibility,
    pub rationale: String,
    pub next_step: String,
}

fn road(cap: &str, cur: &str, f: Feasibility, why: &str, next: &str) -> RoadmapEntry {
    RoadmapEntry {
        capability: cap.into(),
        current: cur.into(),
        feasibility: f,
        rationale: why.into(),
        next_step: next.into(),
    }
}

/// Conversion roadmap: what can honestly become native Rust, in
/// what order, and what must stay engine-driven.
pub fn conversion_roadmap() -> Vec<RoadmapEntry> {
    use Feasibility::*;
    vec![
        road("WAV edit/analysis, PPM/BMP image edit", "native", DoneNative,
            "uncompressed formats; done waves 12-13", "keep; extend ops as needed"),
        road("PNG decode (non-interlaced 8/16-bit)", "native (wave 15)", DoneNative,
            "DEFLATE inflate + row filters implemented from RFC 1950/1951 and PNG spec",
            "Adam7 + sub-8-bit depths if real files demand it"),
        road("SRT/WebVTT parse, convert, shift, validate", "native (wave 15)", DoneNative,
            "pure text/timing work", "ASS style parsing if caption styling is edited natively"),
        road("MP4/MOV container probe subset + image headers", "native (wave 15)", DoneNative,
            "box walking is bounded and safe", "Matroska EBML probe subset is the analogous next step"),
        road("Timeline interchange authoring + measurement analysis", "native (wave 16)", DoneNative,
            "EDL/OTIO/MLT/FCPXML/OBS/VSE documents and scene/silence/loudness/tween math are pure functions over supplied data",
            "validate documents against real editors when available; rendering stays engine work"),
        road("GIF decode/encode", "engine (ffmpeg)", Feasible,
            "LZW + palette; well-specified, no patent issue today",
            "implement decoder first, cross-check frames against ffmpeg"),
        road("MP4 muxing (remux already-encoded streams)", "engine (ffmpeg)", Feasible,
            "box writing is mechanical; sample tables are the fiddly part",
            "write ftyp/moov/mdat for one video+audio track, verify with ffprobe"),
        road("JPEG decode (baseline DCT)", "engine (ffmpeg)", Feasible,
            "Huffman + IDCT is a known bounded build; progressive JPEG is more work",
            "baseline first, pixel-compare against ffmpeg within tolerance"),
        road("LUFS loudness measurement (BS.1770 K-weighting)", "engine (ffmpeg loudnorm)", Feasible,
            "filter coefficients and gating are published formulas over decoded samples",
            "implement over native WAV, compare against loudnorm on fixtures"),
        road("FLAC decode", "engine (ffmpeg)", Hard,
            "LPC residual decoding is doable but a large correctness surface",
            "only if lossless-audio demand appears; keep ffmpeg meanwhile"),
        road("MP3 decode", "engine (ffmpeg)", Hard,
            "MDCT/filterbank quality and patent-era edge cases; large surface",
            "prefer native WAV/FLAC path; keep ffmpeg for MP3"),
        road("High-quality audio resampling (sinc)", "native linear only; quality path engine", Hard,
            "linear resample exists and is labelled; mastering quality needs polyphase design + listening tests",
            "windowed-sinc resampler with measured SNR vs ffmpeg aresample"),
        road("WebP decode/encode", "engine (ffmpeg)", Hard,
            "VP8 intra codec + arithmetic coding; very large",
            "keep engine; revisit only with a maintained pure-Rust codec"),
        road("Caption burn-in / text rasterisation", "engine (ffmpeg libass)", Hard,
            "font shaping (HarfBuzz-class) plus rasterisation is its own engine",
            "native subtitle data is ready; rendering stays libass"),
        road("H.264/H.265/AV1 encode or decode", "engine (ffmpeg)", NotFeasible,
            "codec complexity plus patent licensing; a from-scratch native codec is not credible here",
            "keep ffmpeg subprocess; prefer LGPL build + native encoders if bundling"),
        road("3D rendering (Eevee/Cycles class)", "engine (blender, unproven when absent)", NotFeasible,
            "a renderer is a multi-year engine; generated-script path is the honest integration",
            "detect user Blender; never fake a native renderer"),
        road("OCR / speech recognition / ML upscaling", "not claimed", NotFeasible,
            "needs models and runtimes far outside this crate",
            "only via a separately-labelled engine/model integration"),
    ]
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Counts {
    pub capability_rows: usize,
    pub native_rows: usize,
    pub engine_driven_rows: usize,
    pub engine_absent_unproven_rows: usize,
    pub known_engines_inventoried: usize,
    pub engines_used_by_crate: usize,
    pub roadmap_done_native: usize,
    pub roadmap_feasible: usize,
    pub roadmap_hard: usize,
    pub roadmap_not_feasible: usize,
}

/// Machine-readable native vs engine counts for reports/UI.
pub fn counts(ffmpeg_present: bool, blender_present: bool) -> Counts {
    let table = capability_table(ffmpeg_present, blender_present);
    let roadmap = conversion_roadmap();
    let count_f = |f: Feasibility| roadmap.iter().filter(|r| r.feasibility == f).count();
    Counts {
        capability_rows: table.len(),
        native_rows: table.iter().filter(|c| c.execution.is_native()).count(),
        engine_driven_rows: table
            .iter()
            .filter(|c| matches!(c.execution, crate::Execution::EngineDriven { .. }))
            .count(),
        engine_absent_unproven_rows: table
            .iter()
            .filter(|c| matches!(c.execution, crate::Execution::EngineAbsentUnproven { .. }))
            .count(),
        known_engines_inventoried: KNOWN_ENGINES.len(),
        engines_used_by_crate: KNOWN_ENGINES.iter().filter(|k| k.used).count(),
        roadmap_done_native: count_f(Feasibility::DoneNative),
        roadmap_feasible: count_f(Feasibility::Feasible),
        roadmap_hard: count_f(Feasibility::Hard),
        roadmap_not_feasible: count_f(Feasibility::NotFeasible),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inventory_marks_used_engines_and_licences() {
        let inv = engine_inventory();
        assert_eq!(inv.len(), 13);
        let remotion = inv.iter().find(|e| e.binary == "remotion").unwrap();
        assert!(!remotion.used_by_this_crate);
        assert!(remotion.note.contains("LICENCE-GATED"));
        let used: Vec<&str> = inv
            .iter()
            .filter(|e| e.used_by_this_crate)
            .map(|e| e.binary.as_str())
            .collect();
        assert_eq!(used, vec!["ffmpeg", "ffprobe", "blender", "whisper-cli", "faster-whisper-sidecar"]);
        assert!(inv.iter().all(|e| !e.licence.is_empty()));
    }

    #[test]
    fn bundle_audit_never_claims_missing_bundle() {
        let missing_dir =
            std::env::temp_dir().join(format!("nonexistent-engines-dir-wave15-{}", std::process::id()));
        let missing = audit_bundle_dir(&missing_dir);
        assert!(!missing.anything_actually_bundled);
        assert!(missing.entries.iter().all(|e| !e.binary_present));
        assert!(!missing.warnings.is_empty());

        let dir = std::env::temp_dir().join(format!("engines-bundle-audit-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe_name = if cfg!(windows) { "ffmpeg.exe" } else { "ffmpeg" };
        std::fs::write(dir.join(exe_name), b"fake-binary-for-audit-test").unwrap();
        let no_licence = audit_bundle_dir(&dir);
        assert!(no_licence.anything_actually_bundled);
        assert!(no_licence.warnings.iter().any(|w| w.contains("NO licence")));
        std::fs::write(dir.join("LICENSE.txt"), b"licence text").unwrap();
        let with_licence = audit_bundle_dir(&dir);
        assert!(with_licence.warnings.is_empty(), "{:?}", with_licence.warnings);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn roadmap_and_counts_are_consistent() {
        let c = counts(true, false);
        assert_eq!(
            c.capability_rows,
            c.native_rows + c.engine_driven_rows + c.engine_absent_unproven_rows
        );
        assert_eq!(c.engine_absent_unproven_rows, 1, "only Blender row unproven");
        assert_eq!(c.engines_used_by_crate, 5);
        assert!(c.roadmap_done_native >= 4 && c.roadmap_not_feasible >= 3);
        for entry in conversion_roadmap() {
            assert!(!entry.rationale.is_empty() && !entry.next_step.is_empty());
        }
    }
}
