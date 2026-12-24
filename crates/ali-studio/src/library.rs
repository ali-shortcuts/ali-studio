//! Multi-round-15 Round AS: media library, native Rust.
//!
//! Scan a caller directory of media, read dates/camera from
//! ffprobe tags (creation_time / make / model) with file-mtime
//! fallback labelled per file, plan or apply batch renames
//! (never overwrite; applying needs explicit confirm), copy or
//! move into a YYYY/YYYY-MM/camera tree, find exact duplicates
//! by size + SHA-256, and write an HTML catalog with ffmpeg
//! thumbnails. Renames/moves are the only destructive actions
//! and both refuse without `confirm: true`.

use crate::archive::sha256_file;
use crate::driver_common::{run_with_timeout, DriverError};
use crate::render_util::{inp, run_ffmpeg, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const MEDIA_EXTS: &[&str] = &[
    "mp4", "mov", "mkv", "webm", "avi", "m4v", "mts", "mpg", "mpeg",
    "mp3", "wav", "m4a", "aac", "flac", "ogg",
    "jpg", "jpeg", "png", "webp", "bmp", "gif", "tif", "tiff",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LibraryRequest {
    /// scan | rename-plan | rename | organize | duplicates | catalog | full
    pub action: String,
    /// Caller media directory.
    #[serde(default)]
    pub source_dir: String,
    /// Explicit caller files (alternative to source_dir).
    #[serde(default)]
    pub files: Vec<String>,
    /// Destination dir for organize / catalog output dir.
    #[serde(default)]
    pub output_dir: String,
    /// Catalog HTML path (catalog/full; default output_dir/catalog.html).
    #[serde(default)]
    pub output: String,
    /// Rename pattern: {date} {time} {camera} {seq} {name} {ext}
    #[serde(default)]
    pub pattern: String,
    /// Required true to actually rename/move.
    #[serde(default)]
    pub confirm: bool,
    /// organize: copy (default) | move (needs confirm)
    #[serde(default)]
    pub mode: String,
    #[serde(default)]
    pub recursive: bool,
    /// Cap on scanned files (0 = 2000).
    #[serde(default)]
    pub max_files: u32,
}

impl Default for LibraryRequest {
    fn default() -> Self {
        Self {
            action: "full".into(), source_dir: String::new(),
            files: Vec::new(), output_dir: String::new(),
            output: String::new(), pattern: String::new(),
            confirm: false, mode: String::new(),
            recursive: false, max_files: 0,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LibraryEntry {
    pub path: String,
    pub name: String,
    pub kind: String,
    pub bytes: u64,
    /// YYYY-MM-DD HH:MM:SS (best known)
    pub date: String,
    /// ffprobe creation_time | file mtime
    pub date_source: String,
    pub camera: String,
    pub duration_ms: u64,
    pub width: u32,
    pub height: u32,
    pub planned_name: String,
    pub organized_to: String,
    pub sha256: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DuplicateGroup {
    pub sha256: String,
    pub bytes: u64,
    pub paths: Vec<String>,
    pub wasted_bytes: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LibraryResult {
    pub action: String,
    pub output: String,
    pub files: u32,
    pub total_bytes: u64,
    pub entries: Vec<LibraryEntry>,
    pub renamed: u32,
    pub organized: u32,
    pub duplicate_groups: Vec<DuplicateGroup>,
    pub wasted_bytes: u64,
    pub catalog: String,
    pub verified: bool,
    pub notes: Vec<String>,
}

/// Pure filename sanitiser for rename/organize segments.
pub fn sanitize_segment(s: &str) -> String {
    let mut out: String = s.chars()
        .map(|c| if c.is_alphanumeric() || matches!(c, '-' | '_' | '.') { c } else { '-' })
        .collect();
    while out.contains("--") {
        out = out.replace("--", "-");
    }
    let out = out.trim_matches(|c| c == '-' || c == '.').to_string();
    if out.is_empty() { "unknown".into() } else { out }
}

/// Pure rename pattern expansion.
pub fn expand_pattern(pattern: &str, date: &str, camera: &str, seq: u32, name: &str, ext: &str) -> String {
    let (d, t) = match date.split_once(' ') {
        Some((d, t)) => (d.replace('-', ""), t.replace(':', "")),
        None => (date.replace('-', ""), String::new()),
    };
    let stem = name.rsplit_once('.').map(|(s, _)| s).unwrap_or(name);
    let mut out = pattern
        .replace("{date}", &d)
        .replace("{time}", &t)
        .replace("{camera}", &sanitize_segment(camera))
        .replace("{seq}", &format!("{seq:04}"))
        .replace("{name}", &sanitize_segment(stem))
        .replace("{ext}", ext);
    if !out.to_ascii_lowercase().ends_with(&format!(".{}", ext.to_ascii_lowercase())) {
        out = format!("{out}.{ext}");
    }
    sanitize_segment(&out)
}

fn kind_of(ext: &str) -> &'static str {
    match ext {
        "mp3" | "wav" | "m4a" | "aac" | "flac" | "ogg" => "audio",
        "jpg" | "jpeg" | "png" | "webp" | "bmp" | "gif" | "tif" | "tiff" => "image",
        _ => "video",
    }
}

fn collect_files(req: &LibraryRequest) -> Result<Vec<PathBuf>> {
    let cap = if req.max_files == 0 { 2000 } else { req.max_files.min(20000) } as usize;
    let mut out: Vec<PathBuf> = Vec::new();
    if !req.files.is_empty() {
        for f in &req.files {
            let p = PathBuf::from(f.trim());
            if !p.is_file() {
                return Err(inp(format!("library file not found: {}", p.display())));
            }
            out.push(p);
        }
    } else {
        if req.source_dir.trim().is_empty() {
            return Err(inp("library needs source_dir or files[] (caller media)"));
        }
        let root = PathBuf::from(req.source_dir.trim());
        if !root.is_dir() {
            return Err(inp(format!("source_dir not a directory: {}", root.display())));
        }
        let mut stack = vec![root];
        while let Some(dir) = stack.pop() {
            let rd = std::fs::read_dir(&dir)
                .map_err(|e| inp(format!("read_dir {}: {e}", dir.display())))?;
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() {
                    if req.recursive {
                        stack.push(p);
                    }
                } else if p.is_file() {
                    let ext = p.extension().and_then(|x| x.to_str()).unwrap_or_default().to_ascii_lowercase();
                    if MEDIA_EXTS.contains(&ext.as_str()) {
                        out.push(p);
                    }
                }
            }
        }
    }
    out.sort();
    if out.is_empty() {
        return Err(inp("library found no media files (mp4/mov/mkv/mp3/wav/jpg/png/…)"));
    }
    if out.len() > cap {
        return Err(inp(format!("library found {} files over cap {cap}; raise max_files or narrow source_dir", out.len())));
    }
    Ok(out)
}

fn mtime_string(path: &Path) -> String {
    // Civil date from unix seconds without a date crate.
    let secs = std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    civil(secs)
}

pub fn civil(secs: i64) -> String {
    let days = secs.div_euclid(86400);
    let rem = secs.rem_euclid(86400);
    let (h, mi, s) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    // Howard Hinnant civil-from-days.
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02} {h:02}:{mi:02}:{s:02}")
}


/// Native EXIF reader (JPEG APP1): DateTimeOriginal (0x9003,
/// via Exif IFD pointer 0x8769), DateTime (0x0132), Make
/// (0x010F), Model (0x0110). ffprobe exposes no EXIF for JPEG
/// (prep-lane measured), so photos need this. Bounded 1 MiB.
fn exif_photo(path: &Path) -> Option<(Option<String>, Option<String>)> {
    use std::io::Read;
    let mut f = std::fs::File::open(path).ok()?;
    let mut buf = vec![0u8; 1024 * 1024];
    let n = f.read(&mut buf).ok()?;
    buf.truncate(n);
    if buf.len() < 4 || buf[0] != 0xFF || buf[1] != 0xD8 { return None; }
    let mut i = 2usize;
    let tiff: &[u8] = loop {
        if i + 4 > buf.len() || buf[i] != 0xFF { return None; }
        let marker = buf[i + 1];
        if marker == 0xDA || marker == 0xD9 { return None; }
        let len = u16::from_be_bytes([buf[i + 2], buf[i + 3]]) as usize;
        if len < 2 || i + 2 + len > buf.len() { return None; }
        let seg = &buf[i + 4..i + 2 + len];
        if marker == 0xE1 && seg.len() > 6 && &seg[..6] == b"Exif\0\0" {
            break &seg[6..];
        }
        i += 2 + len;
    };
    if tiff.len() < 8 { return None; }
    let le = match &tiff[..2] { b"II" => true, b"MM" => false, _ => return None };
    let u16_at = |o: usize| -> Option<u16> {
        let b = tiff.get(o..o + 2)?;
        Some(if le { u16::from_le_bytes([b[0], b[1]]) } else { u16::from_be_bytes([b[0], b[1]]) })
    };
    let u32_at = |o: usize| -> Option<u32> {
        let b = tiff.get(o..o + 4)?;
        Some(if le { u32::from_le_bytes([b[0], b[1], b[2], b[3]]) }
             else { u32::from_be_bytes([b[0], b[1], b[2], b[3]]) })
    };
    if u16_at(2)? != 42 { return None; }
    let ascii = |e: usize| -> Option<String> {
        let count = u32_at(e + 4)? as usize;
        if count == 0 || count > 256 { return None; }
        let raw: &[u8] = if count <= 4 {
            tiff.get(e + 8..e + 8 + count)?
        } else {
            let off = u32_at(e + 8)? as usize;
            tiff.get(off..off + count)?
        };
        let text = String::from_utf8_lossy(raw).trim_end_matches('\0').trim().to_string();
        (!text.is_empty()).then_some(text)
    };
    let scan = |ifd: usize, want: &[u16]| -> Vec<(u16, String, usize)> {
        let mut found = Vec::new();
        if let Some(count) = u16_at(ifd) {
            if count <= 512 {
                for k in 0..count as usize {
                    let e = ifd + 2 + k * 12;
                    if let Some(tag) = u16_at(e) {
                        if want.contains(&tag) {
                            if let Some(v) = ascii(e) { found.push((tag, v, e)); }
                            else if tag == 0x8769 {
                                if let Some(off) = u32_at(e + 8) {
                                    found.push((tag, String::new(), off as usize));
                                }
                            }
                        }
                    }
                }
            }
        }
        found
    };
    let ifd0 = u32_at(4)? as usize;
    let top = scan(ifd0, &[0x010F, 0x0110, 0x0132, 0x8769]);
    let get = |tag: u16| top.iter().find(|(t, _, _)| *t == tag).map(|(_, v, _)| v.clone());
    let mut date = get(0x0132);
    if let Some((_, _, exif_ifd)) = top.iter().find(|(t, _, _)| *t == 0x8769) {
        let sub = scan(*exif_ifd, &[0x9003]);
        if let Some((_, v, _)) = sub.into_iter().next() { date = Some(v); }
    }
    // EXIF "2024:03:15 10:30:00" -> "2024-03-15 10:30:00"
    let date = date.and_then(|d| {
        let norm = d.replacen(':', "-", 2);
        (norm.len() >= 19).then(|| norm[..19].to_string())
    });
    let camera = match (get(0x010F), get(0x0110)) {
        (Some(a), Some(b)) if !b.to_lowercase().contains(&a.to_lowercase()) => Some(format!("{a} {b}")),
        (_, Some(b)) => Some(b),
        (Some(a), None) => Some(a),
        _ => None,
    };
    Some((date, camera))
}

fn probe_entry(path: &Path) -> LibraryEntry {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_string();
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase();
    let mut e = LibraryEntry {
        path: path.display().to_string(),
        name,
        kind: kind_of(&ext).into(),
        bytes: std::fs::metadata(path).map(|m| m.len()).unwrap_or(0),
        date: mtime_string(path),
        date_source: "file mtime".into(),
        camera: "unknown".into(),
        ..Default::default()
    };
    let args: Vec<String> = vec![
        "-v".into(), "error".into(),
        "-show_streams".into(), "-show_format".into(),
        "-of".into(), "json".into(),
        path.to_string_lossy().into_owned(),
    ];
    if let Ok((0, out, _)) = run_with_timeout("ffprobe", &args, None, 60, None) {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&out) {
            let tags = &v["format"]["tags"];
            let tag = |keys: &[&str]| -> Option<String> {
                for k in keys {
                    if let Some(s) = tags[*k].as_str().filter(|s| !s.trim().is_empty()) {
                        return Some(s.trim().to_string());
                    }
                    // stream tags too
                    if let Some(streams) = v["streams"].as_array() {
                        for st in streams {
                            if let Some(s) = st["tags"][*k].as_str().filter(|s| !s.trim().is_empty()) {
                                return Some(s.trim().to_string());
                            }
                        }
                    }
                }
                None
            };
            if let Some(ct) = tag(&["creation_time", "date", "DateTimeOriginal"]) {
                // 2026-12-17T10:00:00.000000Z -> 2026-12-17 10:00:00
                let norm = ct.replace('T', " ");
                let norm = norm.trim_end_matches('Z');
                let norm = norm.split('.').next().unwrap_or(norm).trim().to_string();
                if norm.len() >= 10 {
                    e.date = if norm.len() >= 19 { norm[..19].to_string() } else { format!("{norm} 00:00:00") };
                    e.date_source = "ffprobe creation_time".into();
                }
            }
            let make = tag(&["make", "Make", "com.apple.quicktime.make"]);
            let model = tag(&["model", "Model", "com.apple.quicktime.model"]);
            e.camera = match (make, model) {
                (Some(a), Some(b)) if !b.to_lowercase().contains(&a.to_lowercase()) => format!("{a} {b}"),
                (_, Some(b)) => b,
                (Some(a), None) => a,
                _ => "unknown".into(),
            };
            if let Some(d) = v["format"]["duration"].as_str().and_then(|s| s.parse::<f64>().ok()) {
                e.duration_ms = (d * 1000.0).round() as u64;
            }
            if let Some(streams) = v["streams"].as_array() {
                if let Some(vs) = streams.iter().find(|s| s["codec_type"].as_str() == Some("video")) {
                    e.width = vs["width"].as_u64().unwrap_or(0) as u32;
                    e.height = vs["height"].as_u64().unwrap_or(0) as u32;
                }
            }
        }
    }
    // Photos: EXIF wins over ffprobe/mtime (prep-lane rule).
    if e.kind == "image" {
        if let Some((date, camera)) = exif_photo(path) {
            if let Some(d) = date {
                e.date = d;
                e.date_source = "EXIF DateTimeOriginal".into();
            }
            if let Some(c) = camera {
                if e.camera == "unknown" { e.camera = c; }
            }
        }
    }
    e
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
        .replace('"', "&quot;")
}

pub fn run_library(req: &LibraryRequest) -> Result<LibraryResult> {
    let action = req.action.trim().to_ascii_lowercase();
    if !matches!(action.as_str(), "scan" | "rename-plan" | "rename" | "organize" | "duplicates" | "catalog" | "full") {
        return Err(inp(format!(
            "library action {:?} unsupported (scan|rename-plan|rename|organize|duplicates|catalog|full)",
            req.action
        )));
    }
    let mode = {
        let m = req.mode.trim().to_ascii_lowercase();
        if m.is_empty() { "copy".to_string() } else { m }
    };
    if !matches!(mode.as_str(), "copy" | "move") {
        return Err(inp(format!("library mode {:?} unsupported (copy|move)", req.mode)));
    }
    if action == "rename" && !req.confirm {
        return Err(DriverError::Unsupported(
            "library rename actually renames caller files; run rename-plan first, then pass confirm=true".into(),
        ));
    }
    if action == "organize" && mode == "move" && !req.confirm {
        return Err(DriverError::Unsupported(
            "library organize mode=move moves caller files; pass confirm=true (or mode=copy)".into(),
        ));
    }
    let files = collect_files(req)?;
    let mut entries: Vec<LibraryEntry> = files.iter().map(|p| probe_entry(p)).collect();
    entries.sort_by(|a, b| a.date.cmp(&b.date).then(a.path.cmp(&b.path)));
    let pattern = if req.pattern.trim().is_empty() {
        "{date}_{time}_{camera}_{seq}".to_string()
    } else {
        req.pattern.trim().to_string()
    };
    // planned names with collision suffixes (per directory)
    let mut seen: BTreeMap<String, u32> = BTreeMap::new();
    for (i, e) in entries.iter_mut().enumerate() {
        let ext = Path::new(&e.name).extension().and_then(|x| x.to_str()).unwrap_or_default().to_ascii_lowercase();
        let mut planned = expand_pattern(&pattern, &e.date, &e.camera, i as u32 + 1, &e.name, &ext);
        let dir = Path::new(&e.path).parent().map(|p| p.display().to_string()).unwrap_or_default();
        let key = format!("{dir}/{planned}");
        let n = seen.entry(key).or_insert(0);
        if *n > 0 {
            let stem = planned.rsplit_once('.').map(|(s, _)| s.to_string()).unwrap_or(planned.clone());
            planned = format!("{stem}-{}.{ext}", *n + 1);
        }
        *n += 1;
        e.planned_name = planned;
    }
    let mut r = LibraryResult {
        action: action.clone(),
        files: entries.len() as u32,
        total_bytes: entries.iter().map(|e| e.bytes).sum(),
        verified: true,
        ..Default::default()
    };
    let mut notes = vec![
        "dates: EXIF DateTimeOriginal (photos) > ffprobe creation_time > file mtime, labelled per file".into(),
    ];

    if action == "rename" {
        let mut renamed = 0u32;
        for e in entries.iter_mut() {
            let src = PathBuf::from(&e.path);
            if e.planned_name == e.name {
                continue;
            }
            let dst = src.with_file_name(&e.planned_name);
            if dst.exists() {
                notes.push(format!("rename skipped, target exists: {}", dst.display()));
                continue;
            }
            std::fs::rename(&src, &dst)
                .map_err(|err| inp(format!("rename {} -> {}: {err}", src.display(), dst.display())))?;
            e.path = dst.display().to_string();
            e.name = e.planned_name.clone();
            renamed += 1;
        }
        r.renamed = renamed;
        notes.push(format!("renamed {renamed} file(s); nothing overwritten"));
    }

    if action == "organize" {
        if req.output_dir.trim().is_empty() {
            return Err(inp("library organize needs output_dir"));
        }
        let root = PathBuf::from(req.output_dir.trim());
        let mut done = 0u32;
        for e in entries.iter_mut() {
            let year = e.date.get(..4).unwrap_or("unknown");
            let month = e.date.get(..7).unwrap_or("unknown");
            let cam = sanitize_segment(&e.camera);
            let dir = root.join(year).join(month).join(&cam);
            std::fs::create_dir_all(&dir)
                .map_err(|err| inp(format!("create {}: {err}", dir.display())))?;
            let mut dst = dir.join(&e.planned_name);
            let mut n = 2u32;
            while dst.exists() {
                let stem = e.planned_name.rsplit_once('.').map(|(s, _)| s.to_string()).unwrap_or(e.planned_name.clone());
                let ext = Path::new(&e.planned_name).extension().and_then(|x| x.to_str()).unwrap_or_default();
                dst = dir.join(format!("{stem}-{n}.{ext}"));
                n += 1;
            }
            if mode == "move" {
                std::fs::rename(&e.path, &dst)
                    .or_else(|_| std::fs::copy(&e.path, &dst).map(|_| ()).and_then(|_| std::fs::remove_file(&e.path)))
                    .map_err(|err| inp(format!("move {} -> {}: {err}", e.path, dst.display())))?;
            } else {
                std::fs::copy(&e.path, &dst)
                    .map_err(|err| inp(format!("copy {} -> {}: {err}", e.path, dst.display())))?;
            }
            e.organized_to = dst.display().to_string();
            done += 1;
        }
        r.organized = done;
        notes.push(format!("organized {done} file(s) by year/month/camera ({mode}); collisions suffixed, nothing overwritten"));
    }

    if matches!(action.as_str(), "duplicates" | "full") {
        // group by size first, hash only same-size files
        let mut by_size: BTreeMap<u64, Vec<usize>> = BTreeMap::new();
        for (i, e) in entries.iter().enumerate() {
            by_size.entry(e.bytes).or_default().push(i);
        }
        let mut by_hash: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        for (_size, idxs) in by_size.iter().filter(|(_, v)| v.len() > 1) {
            for &i in idxs {
                let (hash, _) = sha256_file(Path::new(&entries[i].path))?;
                entries[i].sha256 = hash.clone();
                by_hash.entry(hash).or_default().push(i);
            }
        }
        for (hash, idxs) in by_hash.iter().filter(|(_, v)| v.len() > 1) {
            let bytes = entries[idxs[0]].bytes;
            let wasted = bytes * (idxs.len() as u64 - 1);
            r.wasted_bytes += wasted;
            r.duplicate_groups.push(DuplicateGroup {
                sha256: hash.clone(),
                bytes,
                paths: idxs.iter().map(|&i| entries[i].path.clone()).collect(),
                wasted_bytes: wasted,
            });
        }
        notes.push(format!(
            "{} exact duplicate group(s), {} wasted bytes (size + SHA-256; near-duplicates not claimed)",
            r.duplicate_groups.len(), r.wasted_bytes
        ));
    }

    if matches!(action.as_str(), "catalog" | "full") {
        let catalog_path = if !req.output.trim().is_empty() {
            PathBuf::from(req.output.trim())
        } else if !req.output_dir.trim().is_empty() {
            PathBuf::from(req.output_dir.trim()).join("catalog.html")
        } else {
            return Err(inp("library catalog needs output (HTML path) or output_dir"));
        };
        if let Some(parent) = catalog_path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)
                .map_err(|e| inp(format!("create catalog dir {}: {e}", parent.display())))?;
        }
        let thumb_dir = catalog_path.with_extension("thumbs");
        std::fs::create_dir_all(&thumb_dir)
            .map_err(|e| inp(format!("create thumbs dir {}: {e}", thumb_dir.display())))?;
        let mut cards = String::new();
        let mut thumbs = 0u32;
        for (i, e) in entries.iter().enumerate() {
            let thumb_name = format!("thumb-{i:04}.jpg");
            let thumb_path = thumb_dir.join(&thumb_name);
            let made = match e.kind.as_str() {
                "video" => run_ffmpeg(&[
                    "-y".into(), "-v".into(), "error".into(),
                    "-ss".into(), "1".into(),
                    "-i".into(), e.path.clone(),
                    "-frames:v".into(), "1".into(),
                    "-vf".into(), "scale=320:-2".into(),
                    thumb_path.to_string_lossy().into_owned(),
                ], "library thumbnail").is_ok(),
                "image" => run_ffmpeg(&[
                    "-y".into(), "-v".into(), "error".into(),
                    "-i".into(), e.path.clone(),
                    "-frames:v".into(), "1".into(),
                    "-vf".into(), "scale=320:-2".into(),
                    thumb_path.to_string_lossy().into_owned(),
                ], "library thumbnail").is_ok(),
                _ => false,
            };
            if made && thumb_path.is_file() {
                thumbs += 1;
            }
            let rel = format!("{}/{thumb_name}",
                thumb_dir.file_name().and_then(|n| n.to_str()).unwrap_or("catalog.thumbs"));
            let img = if made {
                format!("<img src=\"{}\" alt=\"{}\" loading=\"lazy\">", html_escape(&rel), html_escape(&e.name))
            } else {
                format!("<div class=\"noimg\">{}</div>", html_escape(&e.kind))
            };
            cards.push_str(&format!(
                "<figure>{img}<figcaption><b>{}</b><br><span class=\"meta\">{} · {}<br>{} · {} bytes{}</span></figcaption></figure>\n",
                html_escape(&e.name),
                html_escape(&e.date),
                html_escape(&e.camera),
                html_escape(&e.kind),
                e.bytes,
                if e.duration_ms > 0 { format!(" · {:.1}s", e.duration_ms as f64 / 1000.0) } else { String::new() },
            ));
        }
        if cards.is_empty() {
            cards = "<p class=\"empty\">No media files in this catalog yet. Scan a folder with media files and rebuild the catalog.</p>\n".to_string();
        }
        let html = format!(
            "<!DOCTYPE html>\n<html lang=\"en\" dir=\"ltr\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"><meta name=\"color-scheme\" content=\"dark light\"><title>Ali Studio media catalog</title><style>:root{{--bg:#0b0e17;--surface:#141a2e;--surface-2:#1b233c;--border:#3d4a78;--text:#edf0fa;--muted:#9aa6c7}}@media (prefers-color-scheme:light){{:root{{--bg:#eef1f9;--surface:#fff;--surface-2:#f0f3fb;--border:#a8b4d4;--text:#18203a;--muted:#46537c}}}}*{{box-sizing:border-box}}body{{font-family:Inter,'Segoe UI',system-ui,-apple-system,Roboto,Arial,sans-serif;background:var(--bg);color:var(--text);margin:0;padding:28px;line-height:1.6;font-variant-numeric:tabular-nums}}h1{{letter-spacing:-.02em;margin:0 0 6px}}.sub{{color:var(--muted);margin:0 0 22px}}main{{display:grid;grid-template-columns:repeat(auto-fill,minmax(min(240px,100%),1fr));gap:16px}}figure{{margin:0;background:var(--surface);border:1px solid var(--border);padding:12px;border-radius:16px;box-shadow:0 2px 10px rgba(0,0,0,.25)}}figcaption{{margin-top:10px;overflow-wrap:anywhere}}figcaption .meta{{color:var(--muted);font-size:13px}}img{{width:100%;border-radius:10px;display:block}}.noimg{{height:140px;display:grid;place-items:center;background:var(--surface-2);border:1px dashed var(--border);border-radius:10px;text-transform:uppercase;color:var(--muted);font-weight:700;letter-spacing:.06em}}.empty{{grid-column:1/-1;text-align:center;color:var(--muted);border:1.5px dashed var(--border);border-radius:16px;padding:40px 20px}}@media (prefers-reduced-motion:reduce){{*{{transition:none!important;animation:none!important}}}}</style></head><body><h1>Media catalog</h1><p class=\"sub\">{} files · {} bytes · {} duplicate group(s)</p><main>\n{cards}</main></body></html>\n",
            entries.len(), r.total_bytes, r.duplicate_groups.len()
        );
        std::fs::write(&catalog_path, html)
            .map_err(|e| inp(format!("write catalog {}: {e}", catalog_path.display())))?;
        r.catalog = catalog_path.display().to_string();
        r.output = r.catalog.clone();
        notes.push(format!("catalog written with {thumbs} thumbnail(s)"));
    }

    r.entries = entries;
    r.notes = notes;
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pattern_and_sanitize() {
        assert_eq!(
            expand_pattern("{date}_{camera}_{seq}", "2026-12-17 10:30:00", "Canon EOS R5", 7, "IMG 1.jpg", "jpg"),
            "20261217_Canon-EOS-R5_0007.jpg"
        );
        assert_eq!(sanitize_segment("a/b:c"), "a-b-c");
        assert_eq!(civil(0), "1970-01-01 00:00:00");
        assert_eq!(civil(1765960200), "2025-12-17 08:30:00");
    }

    #[test]
    fn rename_needs_confirm() {
        let r = run_library(&LibraryRequest {
            action: "rename".into(),
            files: vec!["/nonexistent.mp4".into()],
            ..Default::default()
        });
        assert!(format!("{:?}", r.unwrap_err()).contains("confirm=true"));
    }
}
