//! Perf/cache round (2026-12-15): on-disk cache for derived
//! artifacts — thumbnails, waveform peaks, scope PNGs, preview
//! frames and unchanged nested-sequence renders.
//!
//! Keys are a stable FNV-1a hash over: cache kind, the source
//! file's canonical path, its byte size and its mtime (nanos),
//! plus caller parameters (buckets, timestamp, dimensions...).
//! Changing the source file (size or mtime) changes the key, so a
//! stale entry is never served for edited media. Entries live
//! under `~/.ali-studio/cache/<kind>/` (`ALI_STUDIO_CACHE`
//! overrides the root, `ALI_STUDIO_CACHE=off` disables caching
//! entirely — every lookup is then a miss and nothing is stored).
//!
//! The cache is size-capped (`ALI_STUDIO_CACHE_CAP_MB`, default
//! 512 MiB): after each store, least-recently-used entries
//! (oldest mtime; hits touch the entry) are evicted until the
//! total fits. `clear_cache` removes entries explicitly (CLI
//! `cache-clear`, GUI Settings tab) and reports what it removed —
//! never silently.
//!
//! Honesty: a cache hit is labelled as such by callers in logs;
//! cached bytes are byte-identical copies of what the producer
//! wrote, and render-cache reuse is keyed on the full serialized
//! project plus every clip source's size+mtime fingerprint.

use crate::VideoError;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const DEFAULT_CAP_MB: u64 = 512;
pub const KINDS: [&str; 6] = [
    "thumbnails",
    "waveforms",
    "scopes",
    "preview",
    "render",
    "proxy",
];

/// Cache root, or `None` when disabled (`ALI_STUDIO_CACHE=off`).
pub fn cache_root() -> Option<PathBuf> {
    if let Ok(v) = std::env::var("ALI_STUDIO_CACHE") {
        let v = v.trim();
        if v.eq_ignore_ascii_case("off") || v == "0" {
            return None;
        }
        if !v.is_empty() {
            return Some(PathBuf::from(v));
        }
    }
    let home = ["HOME", "USERPROFILE"]
        .iter()
        .filter_map(|k| std::env::var_os(k))
        .map(PathBuf::from)
        .find(|p| !p.as_os_str().is_empty() && !p.to_string_lossy().trim().is_empty())
        .unwrap_or_else(|| PathBuf::from("."));
    Some(home.join(".ali-studio").join("cache"))
}

pub fn cache_cap_bytes() -> u64 {
    std::env::var("ALI_STUDIO_CACHE_CAP_MB")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|mb| *mb > 0)
        .unwrap_or(DEFAULT_CAP_MB)
        .saturating_mul(1024)
        .saturating_mul(1024)
}

/// Stable FNV-1a 64-bit hash (std's DefaultHasher is not stable
/// across releases, so cache keys must not use it).
pub fn fnv1a(data: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in data {
        h ^= *b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

fn hash_parts(parts: &[&str]) -> String {
    // Two independent FNV passes (forward + reversed input) give a
    // 128-bit-looking key; collisions across kinds are impossible
    // because the kind is part of the input and the directory.
    let joined = parts
        .iter()
        .map(|part| format!("{}:{part}", part.len()))
        .collect::<Vec<_>>()
        .join("\u{1f}");
    let a = fnv1a(joined.as_bytes());
    let rev: Vec<u8> = joined.bytes().rev().collect();
    let b = fnv1a(&rev);
    format!("{a:016x}{b:016x}")
}

/// Size+mtime fingerprint of a source file. Missing file is a
/// named `input` error — caching for a file that does not exist
/// would be inventing data.
pub fn file_fingerprint(path: &Path) -> Result<String, VideoError> {
    let meta = std::fs::metadata(path)
        .map_err(|_| VideoError::InputNotFound(path.to_path_buf()))?;
    if !meta.is_file() {
        return Err(VideoError::InputNotFound(path.to_path_buf()));
    }
    let mtime_ns: i128 = meta
        .modified()
        .ok()
        .map(|t| match t.duration_since(UNIX_EPOCH) {
            Ok(d) => d.as_nanos() as i128,
            Err(e) => -(e.duration().as_nanos() as i128),
        })
        .unwrap_or(0);
    let canon = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    Ok(format!(
        "{}|{}|{}",
        canon.to_string_lossy(),
        meta.len(),
        mtime_ns
    ))
}

/// Cache key for a derived artifact of one source file.
pub fn source_key(
    kind: &str,
    source: &Path,
    params: &str,
) -> Result<String, VideoError> {
    let fp = file_fingerprint(source)?;
    Ok(hash_parts(&[kind, &fp, params]))
}

/// Cache key for arbitrary content (render cache): caller supplies
/// the full serialized spec; source fingerprints are folded in by
/// `render_cache_key`.
pub fn content_key(kind: &str, content: &str) -> String {
    hash_parts(&[kind, content])
}

/// Hardening: kind/key/ext reach here from CLI/MCP callers.
/// Anything outside the known kinds, a 32-hex key and a short
/// alphanumeric extension is refused — `../` in any of them must
/// never escape the cache root (lookup/store/clear).
fn entry_parts_ok(kind: &str, key: &str, ext: &str) -> bool {
    // Key: 32 hex, optionally "-<lowercase name>" suffix
    // (scopes PNG entries are "<key>-histogram" etc.).
    let (hex, suffix_ok) = match key.split_once('-') {
        Some((h, suffix)) => (
            h,
            !suffix.is_empty()
                && suffix.len() <= 32
                && suffix.chars().all(|c| c.is_ascii_lowercase()),
        ),
        None => (key, true),
    };
    KINDS.contains(&kind)
        && hex.len() == 32
        && hex.chars().all(|c| c.is_ascii_hexdigit())
        && suffix_ok
        && !ext.trim_start_matches('.').is_empty()
        && ext.trim_start_matches('.').len() <= 8
        && ext
            .trim_start_matches('.')
            .chars()
            .all(|c| c.is_ascii_alphanumeric())
}

fn entry_path(root: &Path, kind: &str, key: &str, ext: &str) -> PathBuf {
    let ext = ext.trim_start_matches('.').to_ascii_lowercase();
    root.join(kind).join(format!("{}.{ext}", key.to_ascii_lowercase()))
}

/// A kind directory that is a symlink would let lookup/store/
/// clear reach files outside the cache root; only a real
/// directory inside the root is usable. (The root itself may
/// be a symlink: that is the user's own configured location.)
fn kind_dir_ok(dir: &Path) -> bool {
    std::fs::symlink_metadata(dir)
        .map(|m| m.is_dir() && !m.file_type().is_symlink())
        .unwrap_or(false)
}

fn touch(path: &Path) {
    // Best-effort LRU touch: rewrite mtime via opening append is
    // not portable for mtime; use filetime-free trick — read and
    // rewrite is wasteful, so instead rename to itself is a no-op.
    // We use `utimensat` through std? Not available. Fallback:
    // store last-access in a sidecar-free way by touching with
    // OpenOptions write + set_len to current length (updates
    // mtime on most filesystems without changing content).
    if let Ok(f) = std::fs::OpenOptions::new().write(true).open(path) {
        if let Ok(meta) = f.metadata() {
            let _ = f.set_len(meta.len());
        }
    }
}

/// Look up an entry. On hit the entry is touched (LRU) and its
/// path returned; the caller must not mutate it.
pub fn lookup(kind: &str, key: &str, ext: &str) -> Option<PathBuf> {
    if !entry_parts_ok(kind, key, ext) {
        return None;
    }
    let root = cache_root()?;
    if !kind_dir_ok(&root.join(kind)) {
        return None;
    }
    let p = entry_path(&root, kind, key, ext);
    let is_real_file = std::fs::symlink_metadata(&p)
        .map(|m| m.is_file() && !m.file_type().is_symlink())
        .unwrap_or(false);
    if is_real_file {
        touch(&p);
        Some(p)
    } else {
        None
    }
}

/// Store a produced file into the cache (atomic tmp+rename), then
/// enforce the size cap. Returns the cache path, or `None` when
/// caching is disabled. Store failures are non-fatal for the
/// caller (the produced file still exists) but are returned as
/// errors here so callers can log them honestly.
pub fn store(
    kind: &str,
    key: &str,
    ext: &str,
    produced: &Path,
) -> Result<Option<PathBuf>, VideoError> {
    if !entry_parts_ok(kind, key, ext) {
        return Err(VideoError::InvalidInput(format!(
            "cache entry kind/key/ext refused: {kind:?}/{key:?}/{ext:?}"
        )));
    }
    let Some(root) = cache_root() else {
        return Ok(None);
    };
    let dir = root.join(kind);
    std::fs::create_dir_all(&dir)?;
    if !kind_dir_ok(&dir) {
        return Err(VideoError::InvalidInput(format!(
            "cache kind dir {} is not a real directory inside the cache root",
            dir.display()
        )));
    }
    let dst = entry_path(&root, kind, key, ext);
    let tmp = dir.join(format!(
        ".tmp-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let stored = std::fs::copy(produced, &tmp).and_then(|_| std::fs::rename(&tmp, &dst));
    if let Err(e) = stored {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.into());
    }
    let _ = prune_to_cap(&root, cache_cap_bytes(), Some(&dst));
    Ok(Some(dst))
}

/// Store raw bytes (waveform JSON, preview RGBA with header).
pub fn store_bytes(
    kind: &str,
    key: &str,
    ext: &str,
    bytes: &[u8],
) -> Result<Option<PathBuf>, VideoError> {
    if !entry_parts_ok(kind, key, ext) {
        return Err(VideoError::InvalidInput(format!(
            "cache entry kind/key/ext refused: {kind:?}/{key:?}/{ext:?}"
        )));
    }
    let Some(root) = cache_root() else {
        return Ok(None);
    };
    let dir = root.join(kind);
    std::fs::create_dir_all(&dir)?;
    if !kind_dir_ok(&dir) {
        return Err(VideoError::InvalidInput(format!(
            "cache kind dir {} is not a real directory inside the cache root",
            dir.display()
        )));
    }
    let dst = entry_path(&root, kind, key, ext);
    let tmp = dir.join(format!(
        ".tmp-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let stored = std::fs::write(&tmp, bytes).and_then(|_| std::fs::rename(&tmp, &dst));
    if let Err(e) = stored {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.into());
    }
    let _ = prune_to_cap(&root, cache_cap_bytes(), Some(&dst));
    Ok(Some(dst))
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CacheStats {
    pub root: String,
    pub enabled: bool,
    pub cap_bytes: u64,
    pub total_bytes: u64,
    pub entries: usize,
    /// (kind, entries, bytes) per kind directory present.
    pub by_kind: Vec<(String, usize, u64)>,
}

fn walk_entries(root: &Path) -> Vec<(PathBuf, u64, SystemTime)> {
    let mut out = Vec::new();
    for kind_name in KINDS {
        let kind_path = root.join(kind_name);
        // Never follow symlinked kind dirs / entries: prune and
        // clear must not delete files outside the cache root.
        // Unknown directories under the root are not ours.
        if !kind_dir_ok(&kind_path) {
            continue;
        }
        let Ok(files) = std::fs::read_dir(&kind_path) else {
            continue;
        };
        for f in files.flatten() {
            if f.file_type().map(|t| t.is_symlink()).unwrap_or(true) {
                continue;
            }
            let p = f.path();
            if !p.is_file() {
                continue;
            }
            if p.file_name()
                .map(|n| n.to_string_lossy().starts_with(".tmp-"))
                .unwrap_or(false)
            {
                continue;
            }
            if let Ok(m) = f.metadata() {
                out.push((p, m.len(), m.modified().unwrap_or(UNIX_EPOCH)));
            }
        }
    }
    out
}

pub fn cache_stats() -> CacheStats {
    let cap = cache_cap_bytes();
    match cache_root() {
        None => CacheStats {
            root: "(disabled: ALI_STUDIO_CACHE=off)".into(),
            enabled: false,
            cap_bytes: cap,
            ..Default::default()
        },
        Some(root) => {
            let entries = walk_entries(&root);
            let mut by_kind: Vec<(String, usize, u64)> = Vec::new();
            for (p, len, _) in &entries {
                let kind = p
                    .parent()
                    .and_then(|d| d.file_name())
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                match by_kind.iter_mut().find(|(k, _, _)| *k == kind) {
                    Some(e) => {
                        e.1 += 1;
                        e.2 = e.2.saturating_add(*len);
                    }
                    None => by_kind.push((kind, 1, *len)),
                }
            }
            by_kind.sort();
            CacheStats {
                root: root.to_string_lossy().into_owned(),
                enabled: true,
                cap_bytes: cap,
                total_bytes: entries.iter().map(|e| e.1).fold(0u64, u64::saturating_add),
                entries: entries.len(),
                by_kind,
            }
        }
    }
}

/// Evict oldest entries until total <= cap. `keep` (the entry
/// just stored) is never evicted in this pass. Returns
/// (evicted_count, evicted_bytes).
pub fn prune_to_cap(
    root: &Path,
    cap_bytes: u64,
    keep: Option<&Path>,
) -> Result<(usize, u64), VideoError> {
    let mut entries = walk_entries(root);
    let mut total: u64 = entries.iter().map(|e| e.1).fold(0u64, u64::saturating_add);
    if total <= cap_bytes {
        return Ok((0, 0));
    }
    entries.sort_by_key(|e| e.2); // oldest first
    let (mut n, mut bytes) = (0usize, 0u64);
    for (p, len, _) in entries {
        if total <= cap_bytes {
            break;
        }
        if Some(p.as_path()) == keep {
            continue;
        }
        if std::fs::remove_file(&p).is_ok() {
            total = total.saturating_sub(len);
            n += 1;
            bytes += len;
        }
    }
    Ok((n, bytes))
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ClearReport {
    pub root: String,
    pub kind: Option<String>,
    pub removed_entries: usize,
    pub removed_bytes: u64,
}

/// Clear one kind, or the whole cache when `kind` is None.
/// Unknown kind refuses `input` naming the known kinds.
pub fn clear_cache(kind: Option<&str>) -> Result<ClearReport, VideoError> {
    if let Some(k) = kind {
        if !KINDS.contains(&k) {
            return Err(VideoError::InvalidInput(format!(
                "unknown cache kind {k:?}; known: {}",
                KINDS.join(", ")
            )));
        }
    }
    let Some(root) = cache_root() else {
        return Ok(ClearReport {
            root: "(disabled: ALI_STUDIO_CACHE=off)".into(),
            kind: kind.map(|s| s.to_string()),
            ..Default::default()
        });
    };
    let mut entries: Vec<(PathBuf, u64, SystemTime)> = Vec::new();
    let kinds: Vec<&str> = match kind {
        Some(k) => vec![k],
        None => KINDS.to_vec(),
    };
    for k in kinds {
        let dir = root.join(k);
        if !kind_dir_ok(&dir) {
            continue;
        }
        if let Ok(files) = std::fs::read_dir(&dir) {
            for f in files.flatten() {
                let Ok(m) = f.metadata() else { continue };
                let is_link = f.file_type().map(|t| t.is_symlink()).unwrap_or(false);
                if m.is_file() || is_link {
                    // Symlink entries count 0 bytes: removing the
                    // link never touches its target. Leftover
                    // .tmp-* files are cache garbage and go too.
                    entries.push((f.path(), if is_link { 0 } else { m.len() }, UNIX_EPOCH));
                }
            }
        }
    }
    let (mut n, mut bytes) = (0usize, 0u64);
    for (p, len, _) in entries {
        if std::fs::remove_file(&p).is_ok() {
            n += 1;
            bytes += len;
        }
    }
    Ok(ClearReport {
        root: root.to_string_lossy().into_owned(),
        kind: kind.map(|s| s.to_string()),
        removed_entries: n,
        removed_bytes: bytes,
    })
}

/// Render-cache key for a (sub-)project: full serialized project
/// (timeline + sequences + every clip field) folded with the
/// size+mtime fingerprint of every clip source it references.
/// Any edit to the timeline or any source file changes the key.
/// Missing sources fingerprint as "missing:<path>" so the render
/// itself still produces the honest missing-file error.
pub fn render_cache_key(project: &crate::Project) -> String {
    let mut sources: Vec<String> = Vec::new();
    let mut collect = |tl: &crate::Timeline| {
        for track in &tl.tracks {
            for item in &track.items {
                if let crate::TimelineItem::Clip(c) = item {
                    if c.sequence_ref.is_none() {
                        sources.push(
                            file_fingerprint(&c.source).unwrap_or_else(|_| {
                                format!("missing:{}", c.source.to_string_lossy())
                            }),
                        );
                    }
                }
            }
        }
    };
    collect(&project.timeline);
    for seq in project.sequences.values() {
        collect(seq);
    }
    sources.sort();
    sources.dedup();
    let spec = serde_json::to_string(project).unwrap_or_default();
    content_key("render", &format!("{spec}\u{1f}{}", sources.join("\u{1f}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    // Env mutation is process-global; serialize cache tests.
    static LOCK: Mutex<()> = Mutex::new(());

    fn temp_root(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "ali-cache-test-{tag}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn key_changes_with_size_and_params() {
        let _g = LOCK.lock().unwrap();
        let dir = temp_root("key");
        let src = dir.join("a.mp4");
        std::fs::write(&src, b"1234").unwrap();
        let k1 = source_key("thumbnails", &src, "320").unwrap();
        let k2 = source_key("thumbnails", &src, "640").unwrap();
        assert_ne!(k1, k2, "params must change key");
        std::fs::write(&src, b"12345678").unwrap();
        let k3 = source_key("thumbnails", &src, "320").unwrap();
        assert_ne!(k1, k3, "size change must change key");
        assert!(source_key("thumbnails", &dir.join("nope.mp4"), "320").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn store_lookup_prune_clear() {
        let _g = LOCK.lock().unwrap();
        let root = temp_root("store");
        std::env::set_var("ALI_STUDIO_CACHE", &root);
        std::env::set_var("ALI_STUDIO_CACHE_CAP_MB", "1");
        let produced = root.join("produced.bin");
        std::fs::write(&produced, vec![7u8; 1000]).unwrap();
        let key = content_key("thumbnails", "x");
        assert!(lookup("thumbnails", &key, "png").is_none());
        let stored = store("thumbnails", &key, "png", &produced)
            .unwrap()
            .expect("enabled");
        assert!(stored.is_file());
        assert_eq!(lookup("thumbnails", &key, "png"), Some(stored));
        let stats = cache_stats();
        assert_eq!(stats.entries, 1);
        assert_eq!(stats.total_bytes, 1000);
        // Prune: cap below one entry but keep protects the new one;
        // a second older entry gets evicted.
        let key2 = content_key("thumbnails", "y");
        store_bytes("thumbnails", &key2, "png", &vec![1u8; 1000]).unwrap();
        let (n, _) = prune_to_cap(&root, 1500, None).unwrap();
        assert_eq!(n, 1);
        assert_eq!(cache_stats().entries, 1);
        let report = clear_cache(Some("thumbnails")).unwrap();
        assert_eq!(report.removed_entries, 1);
        assert_eq!(cache_stats().entries, 0);
        assert!(clear_cache(Some("bogus")).is_err());
        std::env::remove_var("ALI_STUDIO_CACHE");
        std::env::remove_var("ALI_STUDIO_CACHE_CAP_MB");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn disabled_cache_is_always_miss() {
        let _g = LOCK.lock().unwrap();
        std::env::set_var("ALI_STUDIO_CACHE", "off");
        assert!(cache_root().is_none());
        assert!(lookup("preview", &"a".repeat(32), "rgba").is_none());
        assert!(store_bytes("preview", &"a".repeat(32), "rgba", b"x").unwrap().is_none());
        assert!(!cache_stats().enabled);
        std::env::remove_var("ALI_STUDIO_CACHE");
    }
}
