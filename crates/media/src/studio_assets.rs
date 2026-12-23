//! Asset library (wave 10 lane 9; wave 11 lane 2 depth): scan, ingest,
//! tag, search and deduplicate media assets in a serialisable index.
//!
//! All native Rust: SHA-256 content hashing (`studio_native`) drives
//! dedup -- ingesting the same bytes twice stores one file and merges
//! tags. Probing (duration / resolution) stays with the media tools.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum AssetKind {
    Video,
    Audio,
    Image,
    Subtitle,
    Font,
    Other,
}

pub fn kind_for_extension(ext: &str) -> AssetKind {
    match ext.to_ascii_lowercase().as_str() {
        "mp4" | "mov" | "mkv" | "webm" | "avi" | "m4v" => AssetKind::Video,
        "mp3" | "wav" | "aac" | "ogg" | "flac" | "m4a" => AssetKind::Audio,
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" => AssetKind::Image,
        "srt" | "ass" | "vtt" => AssetKind::Subtitle,
        "ttf" | "otf" => AssetKind::Font,
        _ => AssetKind::Other,
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Asset {
    pub path: String,
    pub name: String,
    pub kind: AssetKind,
    pub extension: String,
    pub size_bytes: u64,
    /// SHA-256 of the file contents (empty when not yet hashed).
    #[serde(default)]
    pub hash_sha256: String,
    #[serde(default)]
    pub tags: Vec<String>,
    /// Unix seconds when ingested (0 for plain scans / old indexes).
    #[serde(default)]
    pub added_unix: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AssetLibrary {
    pub root: String,
    pub assets: Vec<Asset>,
}

impl AssetLibrary {
    /// Scan `root` (optionally recursively). Hidden files/dirs skipped,
    /// symlinks not followed. Sorted by path for a stable index.
    pub fn scan(root: &Path, recursive: bool) -> std::io::Result<Self> {
        let mut assets = Vec::new();
        let mut stack: Vec<PathBuf> = vec![root.to_path_buf()];
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir)? {
                let entry = entry?;
                let name = entry.file_name().to_string_lossy().to_string();
                if name.starts_with('.') {
                    continue;
                }
                let ft = entry.file_type()?;
                if ft.is_dir() {
                    if recursive {
                        stack.push(entry.path());
                    }
                } else if ft.is_file() {
                    let path = entry.path();
                    let extension = path
                        .extension()
                        .map(|e| e.to_string_lossy().to_ascii_lowercase())
                        .unwrap_or_default();
                    assets.push(Asset {
                        kind: kind_for_extension(&extension),
                        path: path.to_string_lossy().to_string(),
                        name,
                        extension,
                        size_bytes: entry.metadata().map(|m| m.len()).unwrap_or(0),
                        hash_sha256: String::new(),
                        tags: Vec::new(),
                        added_unix: 0,
                    });
                }
            }
        }
        assets.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(Self { root: root.to_string_lossy().to_string(), assets })
    }

    pub fn counts_by_kind(&self) -> BTreeMap<AssetKind, usize> {
        let mut m = BTreeMap::new();
        for a in &self.assets {
            *m.entry(a.kind).or_insert(0) += 1;
        }
        m
    }

    pub fn total_bytes(&self) -> u64 {
        self.assets.iter().map(|a| a.size_bytes).sum()
    }

    /// Case-insensitive substring search over name + path, optional kind.
    pub fn search(&self, query: &str, kind: Option<AssetKind>) -> Vec<&Asset> {
        let q = query.to_lowercase();
        self.assets
            .iter()
            .filter(|a| kind.map(|k| a.kind == k).unwrap_or(true))
            .filter(|a| {
                q.is_empty()
                    || a.name.to_lowercase().contains(&q)
                    || a.path.to_lowercase().contains(&q)
            })
            .collect()
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_else(|_| "{}".to_string())
    }

    /// Load a previously saved index (round-trips with [`Self::to_json`]).
    pub fn from_json(text: &str) -> Result<Self, String> {
        serde_json::from_str(text).map_err(|e| format!("invalid asset index JSON: {e}"))
    }

    /// Assets of one kind, in index order.
    pub fn by_kind(&self, kind: AssetKind) -> Vec<&Asset> {
        self.assets.iter().filter(|a| a.kind == kind).collect()
    }
}


/// Outcome of ingesting one file into the library.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IngestOutcome {
    pub asset: Asset,
    /// True when identical bytes already existed: nothing was copied,
    /// the existing asset was returned (with tags merged).
    pub deduplicated: bool,
}

pub fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn sanitize_file_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let cleaned = cleaned.trim_matches('.').to_string();
    if cleaned.is_empty() { "asset".to_string() } else { cleaned }
}

fn normalize_tags(tags: &[String]) -> Vec<String> {
    let mut out: Vec<String> = tags
        .iter()
        .map(|t| t.trim().to_lowercase())
        .filter(|t| !t.is_empty())
        .collect();
    out.sort();
    out.dedup();
    out
}

impl AssetLibrary {
    /// Open (creating if needed) a library rooted at `root`, loading
    /// `index.json` from the root when it exists.
    pub fn open(root: &Path) -> std::io::Result<Self> {
        std::fs::create_dir_all(root)?;
        let index = root.join("index.json");
        if index.is_file() {
            if let Ok(text) = std::fs::read_to_string(&index) {
                if let Ok(mut lib) = Self::from_json(&text) {
                    lib.root = root.to_string_lossy().to_string();
                    return Ok(lib);
                }
            }
        }
        Ok(Self { root: root.to_string_lossy().to_string(), assets: Vec::new() })
    }

    /// Scan and hash every file (content hashes enable dedup).
    pub fn scan_hashed(root: &Path, recursive: bool) -> std::io::Result<Self> {
        let mut lib = Self::scan(root, recursive)?;
        for asset in &mut lib.assets {
            asset.hash_sha256 =
                crate::studio_native::sha256_file_hex(Path::new(&asset.path))
                    .unwrap_or_default();
        }
        Ok(lib)
    }

    pub fn find_by_hash(&self, hash: &str) -> Option<&Asset> {
        if hash.is_empty() {
            return None;
        }
        self.assets.iter().find(|a| a.hash_sha256 == hash)
    }

    /// Ingest a file: hash it natively, deduplicate by content, copy
    /// new bytes under `<root>/<kind>/<hash8>-<name>`, tag and index.
    /// A file already inside the root is registered in place.
    pub fn ingest_file(&mut self, src: &Path, tags: &[String]) -> Result<IngestOutcome, String> {
        if !src.is_file() {
            return Err(format!("asset source is not a file: {}", src.display()));
        }
        let hash = crate::studio_native::sha256_file_hex(src)
            .map_err(|e| format!("hash {}: {e}", src.display()))?;
        let wanted_tags = normalize_tags(tags);
        if let Some(existing) = self.assets.iter_mut().find(|a| a.hash_sha256 == hash) {
            let mut merged = existing.tags.clone();
            merged.extend(wanted_tags);
            existing.tags = normalize_tags(&merged);
            return Ok(IngestOutcome { asset: existing.clone(), deduplicated: true });
        }
        let name = src
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "asset".to_string());
        let extension = src
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        let kind = kind_for_extension(&extension);
        let root = PathBuf::from(&self.root);
        let src_abs = std::fs::canonicalize(src).unwrap_or_else(|_| src.to_path_buf());
        let root_abs = std::fs::canonicalize(&root).unwrap_or(root.clone());
        let dest = if src_abs.starts_with(&root_abs) {
            src_abs.clone()
        } else {
            let kind_dir = match kind {
                AssetKind::Video => "video",
                AssetKind::Audio => "audio",
                AssetKind::Image => "image",
                AssetKind::Subtitle => "subtitle",
                AssetKind::Font => "font",
                AssetKind::Other => "other",
            };
            let dir = root.join(kind_dir);
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let dest = dir.join(format!("{}-{}", &hash[..8], sanitize_file_name(&name)));
            if !dest.exists() {
                std::fs::copy(src, &dest)
                    .map_err(|e| format!("copy asset to {}: {e}", dest.display()))?;
            }
            dest
        };
        let asset = Asset {
            path: dest.to_string_lossy().to_string(),
            name,
            kind,
            extension,
            size_bytes: std::fs::metadata(&dest).map(|m| m.len()).unwrap_or(0),
            hash_sha256: hash,
            tags: wanted_tags,
            added_unix: now_unix(),
        };
        self.assets.push(asset.clone());
        self.assets.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(IngestOutcome { asset, deduplicated: false })
    }

    /// Add tags to the asset identified by path or hash. Returns false
    /// when no such asset exists.
    pub fn add_tags(&mut self, path_or_hash: &str, tags: &[String]) -> bool {
        match self
            .assets
            .iter_mut()
            .find(|a| a.path == path_or_hash || a.hash_sha256 == path_or_hash)
        {
            Some(asset) => {
                let mut merged = asset.tags.clone();
                merged.extend(normalize_tags(tags));
                asset.tags = normalize_tags(&merged);
                true
            }
            None => false,
        }
    }

    pub fn remove_tags(&mut self, path_or_hash: &str, tags: &[String]) -> bool {
        let drop: Vec<String> = normalize_tags(tags);
        match self
            .assets
            .iter_mut()
            .find(|a| a.path == path_or_hash || a.hash_sha256 == path_or_hash)
        {
            Some(asset) => {
                asset.tags.retain(|t| !drop.contains(t));
                true
            }
            None => false,
        }
    }

    pub fn all_tags(&self) -> Vec<String> {
        let mut tags: Vec<String> = self.assets.iter().flat_map(|a| a.tags.clone()).collect();
        tags.sort();
        tags.dedup();
        tags
    }

    /// Extended search: free text (name/path/tags), optional kind,
    /// optional exact tag. All filters must match.
    pub fn search_extended(
        &self,
        query: &str,
        kind: Option<AssetKind>,
        tag: Option<&str>,
    ) -> Vec<&Asset> {
        let q = query.trim().to_lowercase();
        let tag = tag.map(|t| t.trim().to_lowercase());
        self.assets
            .iter()
            .filter(|a| kind.map(|k| a.kind == k).unwrap_or(true))
            .filter(|a| {
                tag.as_ref()
                    .map(|t| a.tags.iter().any(|x| x == t))
                    .unwrap_or(true)
            })
            .filter(|a| {
                q.is_empty()
                    || a.name.to_lowercase().contains(&q)
                    || a.path.to_lowercase().contains(&q)
                    || a.tags.iter().any(|t| t.contains(&q))
                    || a.hash_sha256.starts_with(&q)
            })
            .collect()
    }

    /// Groups of assets sharing one content hash (duplicates that a
    /// plain scan found; ingest prevents new ones).
    pub fn duplicate_groups(&self) -> Vec<Vec<&Asset>> {
        let mut by_hash: BTreeMap<&str, Vec<&Asset>> = BTreeMap::new();
        for asset in &self.assets {
            if !asset.hash_sha256.is_empty() {
                by_hash.entry(asset.hash_sha256.as_str()).or_default().push(asset);
            }
        }
        by_hash.into_values().filter(|g| g.len() > 1).collect()
    }

    /// Drop index entries whose files no longer exist. Returns count.
    pub fn prune_missing(&mut self) -> usize {
        let before = self.assets.len();
        self.assets.retain(|a| Path::new(&a.path).is_file());
        before - self.assets.len()
    }

    /// Persist the index atomically (write temp, rename).
    pub fn save_index(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, self.to_json())?;
        std::fs::rename(&tmp, path)
    }

    /// List/search result as the JSON value the web UI consumes.
    pub fn list_json(&self, query: &str, kind: Option<AssetKind>, tag: Option<&str>) -> serde_json::Value {
        let found = self.search_extended(query, kind, tag);
        serde_json::json!({
            "version": 1,
            "root": self.root,
            "total": self.assets.len(),
            "count": found.len(),
            "total_bytes": self.total_bytes(),
            "tags": self.all_tags(),
            "tag_counts": self.tag_counts().into_iter()
                .map(|(tag, count)| serde_json::json!({"tag": tag, "count": count}))
                .collect::<Vec<_>>(),
            "assets": found,
        })
    }
}

// ------------------------------------------------- wave 12 search/tags

/// Sort orders for advanced asset search.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AssetSort {
    Name,
    Newest,
    Oldest,
    Largest,
    Smallest,
    Path,
}

impl AssetSort {
    pub fn from_id(id: &str) -> Option<Self> {
        match id.trim().to_lowercase().as_str() {
            "name" => Some(AssetSort::Name),
            "newest" => Some(AssetSort::Newest),
            "oldest" => Some(AssetSort::Oldest),
            "largest" => Some(AssetSort::Largest),
            "smallest" => Some(AssetSort::Smallest),
            "path" => Some(AssetSort::Path),
            _ => None,
        }
    }
}

/// Advanced asset search (wave 12). Free-text `query` is multi-token
/// AND; tokens may be `tag:<tag>`, `kind:<kind>` or `ext:<ext>` filters,
/// other tokens match name/path/tags/hash-prefix. All structured
/// filters must also match. `limit=0` means no limit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AssetSearch {
    #[serde(default)]
    pub query: String,
    #[serde(default)]
    pub kinds: Vec<AssetKind>,
    /// Asset must carry every one of these tags.
    #[serde(default)]
    pub tags_all: Vec<String>,
    /// Asset must carry at least one (when non-empty).
    #[serde(default)]
    pub tags_any: Vec<String>,
    /// Asset must carry none of these.
    #[serde(default)]
    pub tags_none: Vec<String>,
    #[serde(default)]
    pub min_size_bytes: Option<u64>,
    #[serde(default)]
    pub max_size_bytes: Option<u64>,
    #[serde(default)]
    pub added_after_unix: Option<u64>,
    #[serde(default)]
    pub added_before_unix: Option<u64>,
    #[serde(default = "default_sort")]
    pub sort: AssetSort,
    #[serde(default)]
    pub limit: usize,
    #[serde(default)]
    pub offset: usize,
}

fn default_sort() -> AssetSort { AssetSort::Name }

impl Default for AssetSearch {
    fn default() -> Self {
        Self {
            query: String::new(), kinds: Vec::new(), tags_all: Vec::new(),
            tags_any: Vec::new(), tags_none: Vec::new(),
            min_size_bytes: None, max_size_bytes: None,
            added_after_unix: None, added_before_unix: None,
            sort: AssetSort::Name, limit: 0, offset: 0,
        }
    }
}

impl AssetSearch {
    pub fn validate(&self) -> Result<(), String> {
        if let (Some(min), Some(max)) = (self.min_size_bytes, self.max_size_bytes) {
            if min > max { return Err("min_size_bytes exceeds max_size_bytes".into()); }
        }
        if let (Some(a), Some(b)) = (self.added_after_unix, self.added_before_unix) {
            if a > b { return Err("added_after_unix exceeds added_before_unix".into()); }
        }
        if self.limit > 10_000 { return Err("asset search limit too large (max 10000)".into()); }
        Ok(())
    }
}

/// A tag is usable when non-empty, <=64 chars, no whitespace/control.
pub fn validate_tag(tag: &str) -> Result<String, String> {
    let t = tag.trim().to_lowercase();
    if t.is_empty() || t.chars().count() > 64
        || t.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(format!("invalid tag: {tag:?} (1-64 chars, no whitespace)"));
    }
    Ok(t)
}

impl AssetLibrary {
    fn matches_search(&self, a: &Asset, q: &AssetSearch) -> bool {
        if !q.kinds.is_empty() && !q.kinds.contains(&a.kind) { return false; }
        let all = normalize_tags(&q.tags_all);
        if !all.iter().all(|t| a.tags.contains(t)) { return false; }
        let any = normalize_tags(&q.tags_any);
        if !any.is_empty() && !any.iter().any(|t| a.tags.contains(t)) { return false; }
        let none = normalize_tags(&q.tags_none);
        if none.iter().any(|t| a.tags.contains(t)) { return false; }
        if q.min_size_bytes.map(|m| a.size_bytes < m).unwrap_or(false) { return false; }
        if q.max_size_bytes.map(|m| a.size_bytes > m).unwrap_or(false) { return false; }
        if q.added_after_unix.map(|t| a.added_unix < t).unwrap_or(false) { return false; }
        if q.added_before_unix.map(|t| a.added_unix > t).unwrap_or(false) { return false; }
        for token in q.query.split_whitespace() {
            let token = token.to_lowercase();
            let ok = if let Some(tag) = token.strip_prefix("tag:") {
                a.tags.iter().any(|t| t == tag)
            } else if let Some(kind) = token.strip_prefix("kind:") {
                format!("{:?}", a.kind).to_lowercase() == kind
            } else if let Some(ext) = token.strip_prefix("ext:") {
                a.extension == ext.trim_start_matches('.')
            } else {
                a.name.to_lowercase().contains(&token)
                    || a.path.to_lowercase().contains(&token)
                    || a.tags.iter().any(|t| t.contains(&token))
                    || (!a.hash_sha256.is_empty() && a.hash_sha256.starts_with(&token))
            };
            if !ok { return false; }
        }
        true
    }

    /// Advanced search with sort + pagination. Returns
    /// `(total_matches_before_pagination, page)`.
    pub fn search_advanced(&self, q: &AssetSearch) -> Result<(usize, Vec<&Asset>), String> {
        q.validate()?;
        let mut found: Vec<&Asset> = self.assets.iter()
            .filter(|a| self.matches_search(a, q)).collect();
        match q.sort {
            AssetSort::Name => found.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then(a.path.cmp(&b.path))),
            AssetSort::Path => found.sort_by(|a, b| a.path.cmp(&b.path)),
            AssetSort::Newest => found.sort_by(|a, b| b.added_unix.cmp(&a.added_unix).then(a.path.cmp(&b.path))),
            AssetSort::Oldest => found.sort_by(|a, b| a.added_unix.cmp(&b.added_unix).then(a.path.cmp(&b.path))),
            AssetSort::Largest => found.sort_by(|a, b| b.size_bytes.cmp(&a.size_bytes).then(a.path.cmp(&b.path))),
            AssetSort::Smallest => found.sort_by(|a, b| a.size_bytes.cmp(&b.size_bytes).then(a.path.cmp(&b.path))),
        }
        let total = found.len();
        let page = found.into_iter().skip(q.offset)
            .take(if q.limit == 0 { usize::MAX } else { q.limit }).collect();
        Ok((total, page))
    }

    /// Tag -> asset count, most used first, then alphabetical.
    pub fn tag_counts(&self) -> Vec<(String, usize)> {
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        for a in &self.assets {
            for t in &a.tags { *counts.entry(t.clone()).or_insert(0) += 1; }
        }
        let mut out: Vec<(String, usize)> = counts.into_iter().collect();
        out.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        out
    }

    /// Rename a tag everywhere (merging if the target already exists
    /// on an asset). Returns how many assets changed.
    pub fn rename_tag(&mut self, old: &str, new: &str) -> Result<usize, String> {
        let old = validate_tag(old)?;
        let new = validate_tag(new)?;
        let mut changed = 0;
        for a in &mut self.assets {
            if a.tags.contains(&old) {
                let mut tags: Vec<String> = a.tags.iter()
                    .map(|t| if t == &old { new.clone() } else { t.clone() }).collect();
                tags.sort(); tags.dedup();
                a.tags = tags;
                changed += 1;
            }
        }
        Ok(changed)
    }

    /// Remove a tag from every asset. Returns how many assets changed.
    pub fn delete_tag(&mut self, tag: &str) -> Result<usize, String> {
        let tag = validate_tag(tag)?;
        let mut changed = 0;
        for a in &mut self.assets {
            let before = a.tags.len();
            a.tags.retain(|t| t != &tag);
            if a.tags.len() != before { changed += 1; }
        }
        Ok(changed)
    }

    pub fn untagged(&self) -> Vec<&Asset> {
        self.assets.iter().filter(|a| a.tags.is_empty()).collect()
    }

    pub fn recently_added(&self, n: usize) -> Vec<&Asset> {
        let q = AssetSearch { sort: AssetSort::Newest, limit: n, ..AssetSearch::default() };
        self.search_advanced(&q).map(|(_, page)| page).unwrap_or_default()
    }

    /// Library statistics for the UI header (wave 12).
    pub fn stats_json(&self) -> serde_json::Value {
        let mut by_kind = serde_json::Map::new();
        for kind in [AssetKind::Video, AssetKind::Audio, AssetKind::Image,
                     AssetKind::Subtitle, AssetKind::Font, AssetKind::Other] {
            let items: Vec<&Asset> = self.by_kind(kind);
            by_kind.insert(
                format!("{:?}", kind).to_lowercase(),
                serde_json::json!({
                    "count": items.len(),
                    "bytes": items.iter().map(|a| a.size_bytes).sum::<u64>(),
                }),
            );
        }
        serde_json::json!({
            "version": 1,
            "total": self.assets.len(),
            "total_bytes": self.total_bytes(),
            "untagged": self.untagged().len(),
            "duplicate_groups": self.duplicate_groups().len(),
            "by_kind": by_kind,
            "tag_counts": self.tag_counts().into_iter()
                .map(|(tag, count)| serde_json::json!({"tag": tag, "count": count}))
                .collect::<Vec<_>>(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scan_classifies_searches_and_counts() {
        let dir = std::env::temp_dir().join(format!("studio-assets-test-{}", std::process::id()));
        let sub = dir.join("clips");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(dir.join("intro.MP4"), b"12345").unwrap();
        std::fs::write(dir.join("voice.mp3"), b"123").unwrap();
        std::fs::write(dir.join("subs.srt"), b"1").unwrap();
        std::fs::write(dir.join(".hidden.png"), b"x").unwrap();
        std::fs::write(sub.join("broll.mov"), b"1234567").unwrap();

        let flat = AssetLibrary::scan(&dir, false).unwrap();
        assert_eq!(flat.assets.len(), 3); // hidden + subdir excluded
        let deep = AssetLibrary::scan(&dir, true).unwrap();
        assert_eq!(deep.assets.len(), 4);
        assert_eq!(deep.counts_by_kind()[&AssetKind::Video], 2);
        assert_eq!(deep.total_bytes(), 5 + 3 + 1 + 7);
        assert_eq!(deep.search("BROLL", None).len(), 1);
        assert_eq!(deep.search("", Some(AssetKind::Audio)).len(), 1);
        assert!(deep.to_json().contains("\"Video\""));
        assert_eq!(AssetLibrary::from_json(&deep.to_json()).unwrap(), deep);
        assert!(AssetLibrary::from_json("not json").is_err());
        assert_eq!(deep.by_kind(AssetKind::Video).len(), 2);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn extension_kinds() {
        assert_eq!(kind_for_extension("WEBM"), AssetKind::Video);
        assert_eq!(kind_for_extension("ass"), AssetKind::Subtitle);
        assert_eq!(kind_for_extension("xyz"), AssetKind::Other);
    }

    #[test]
    fn ingest_dedups_by_hash_tags_and_searches() {
        let dir = std::env::temp_dir().join(format!("studio-assets-ingest-{}", std::process::id()));
        let src_dir = dir.join("src");
        std::fs::create_dir_all(&src_dir).unwrap();
        std::fs::write(src_dir.join("clip one.mp4"), b"same-bytes").unwrap();
        std::fs::write(src_dir.join("copy.mp4"), b"same-bytes").unwrap();
        std::fs::write(src_dir.join("voice.wav"), b"different").unwrap();

        let mut lib = AssetLibrary::open(&dir.join("library")).unwrap();
        let first = lib.ingest_file(&src_dir.join("clip one.mp4"), &["News".into()]).unwrap();
        assert!(!first.deduplicated);
        assert_eq!(first.asset.hash_sha256.len(), 64);
        assert!(first.asset.path.contains("video"));
        // Same bytes, different name: deduplicated, tags merged.
        let second = lib.ingest_file(&src_dir.join("copy.mp4"), &["promo".into()]).unwrap();
        assert!(second.deduplicated);
        assert_eq!(lib.assets.len(), 1);
        assert_eq!(second.asset.tags, vec!["news".to_string(), "promo".to_string()]);
        let voice = lib.ingest_file(&src_dir.join("voice.wav"), &["news".into()]).unwrap();
        assert!(!voice.deduplicated);
        assert_eq!(lib.assets.len(), 2);
        assert!(lib.duplicate_groups().is_empty());

        assert_eq!(lib.search_extended("", None, Some("news")).len(), 2);
        assert_eq!(lib.search_extended("promo", None, None).len(), 1);
        assert_eq!(lib.search_extended("", Some(AssetKind::Audio), None).len(), 1);
        assert_eq!(lib.all_tags(), vec!["news".to_string(), "promo".to_string()]);
        assert!(lib.add_tags(&voice.asset.hash_sha256, &["voiceover".into()]));
        assert!(lib.remove_tags(&voice.asset.path, &["news".into()]));
        assert_eq!(lib.search_extended("", None, Some("news")).len(), 1);
        assert!(!lib.add_tags("nope", &["x".into()]));
        assert!(lib.ingest_file(&src_dir.join("missing.mp4"), &[]).is_err());

        // Index persists and reopens; old-format JSON still loads.
        lib.save_index(&dir.join("library/index.json")).unwrap();
        let reopened = AssetLibrary::open(&dir.join("library")).unwrap();
        assert_eq!(reopened.assets.len(), 2);
        let old = r#"{"root":"/x","assets":[{"path":"/x/a.mp4","name":"a.mp4","kind":"Video","extension":"mp4","size_bytes":3}]}"#;
        let old_lib = AssetLibrary::from_json(old).unwrap();
        assert_eq!(old_lib.assets[0].hash_sha256, "");
        assert!(old_lib.assets[0].tags.is_empty());

        // Prune drops entries whose files vanished.
        std::fs::remove_file(&voice.asset.path).unwrap();
        let mut lib2 = reopened;
        assert_eq!(lib2.prune_missing(), 1);
        let json = lib2.list_json("", None, None);
        assert_eq!(json["count"], 1);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn advanced_search_tags_and_stats() {
        let mk = |name: &str, kind: AssetKind, size: u64, tags: &[&str], added: u64| Asset {
            path: format!("/lib/{name}"), name: name.into(), kind,
            extension: name.rsplit('.').next().unwrap_or("").into(),
            size_bytes: size, hash_sha256: format!("{:064x}", size),
            tags: tags.iter().map(|t| t.to_string()).collect(), added_unix: added,
        };
        let mut lib = AssetLibrary { root: "/lib".into(), assets: vec![
            mk("kabul-news.mp4", AssetKind::Video, 900, &["news", "kabul"], 300),
            mk("kabul-promo.mp4", AssetKind::Video, 500, &["promo", "kabul"], 200),
            mk("voice.wav", AssetKind::Audio, 100, &["news"], 400),
            mk("cover.png", AssetKind::Image, 50, &[], 100),
        ]};
        // Multi-token AND + tag:/kind:/ext: syntax.
        let (total, page) = lib.search_advanced(&AssetSearch {
            query: "kabul tag:news".into(), ..AssetSearch::default() }).unwrap();
        assert_eq!((total, page.len()), (1, 1));
        assert_eq!(page[0].name, "kabul-news.mp4");
        let (total, _) = lib.search_advanced(&AssetSearch {
            query: "kind:video ext:mp4".into(), ..AssetSearch::default() }).unwrap();
        assert_eq!(total, 2);
        // Structured filters + sort + pagination.
        let (total, page) = lib.search_advanced(&AssetSearch {
            tags_any: vec!["news".into(), "promo".into()],
            tags_none: vec!["promo".into()],
            sort: AssetSort::Largest, limit: 1, offset: 1,
            ..AssetSearch::default() }).unwrap();
        assert_eq!(total, 2);
        assert_eq!(page[0].name, "voice.wav");
        let (_, page) = lib.search_advanced(&AssetSearch {
            min_size_bytes: Some(400), added_after_unix: Some(250),
            ..AssetSearch::default() }).unwrap();
        assert_eq!(page.len(), 1);
        assert!(lib.search_advanced(&AssetSearch {
            min_size_bytes: Some(9), max_size_bytes: Some(1),
            ..AssetSearch::default() }).is_err());
        assert_eq!(AssetSort::from_id("newest"), Some(AssetSort::Newest));
        assert!(AssetSort::from_id("random").is_none());
        // Tag counts / rename (merge) / delete / untagged / stats.
        assert_eq!(lib.tag_counts()[0], ("kabul".to_string(), 2));
        assert_eq!(lib.rename_tag("kabul", "news").unwrap(), 2);
        assert!(lib.assets[0].tags == vec!["news".to_string()]); // merged, deduped
        assert_eq!(lib.delete_tag("promo").unwrap(), 1);
        assert!(lib.rename_tag("bad tag", "x").is_err());
        assert_eq!(lib.untagged().len(), 1); // only cover.png
        assert_eq!(lib.recently_added(1)[0].name, "voice.wav");
        let stats = lib.stats_json();
        assert_eq!(stats["total"], 4);
        assert_eq!(stats["by_kind"]["video"]["count"], 2);
        assert_eq!(stats["by_kind"]["video"]["bytes"], 1400);
        assert_eq!(stats["untagged"], 1);
    }
}
