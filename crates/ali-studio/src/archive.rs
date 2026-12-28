//! Archive round: project archive bundles, snapshots, diff,
//! media consolidation and checksum verification.
//!
//! `.alipack` is a deterministic, uncompressed ustar archive
//! written and read by this module in native Rust (no zip/tar
//! dependency, no weights): `manifest.json` first, then
//! `project.aliproject` with every asset path rewritten to a
//! bundle-relative entry, then the assets themselves under
//! `media/`, `fonts/`, `luts/`, `captions/` or `assets/`.
//! Every entry carries a SHA-256 (implemented here, streaming)
//! and byte size in the manifest; `verify` re-hashes the whole
//! bundle, `unpack` verifies while extracting and rewrites the
//! project paths back to the extracted absolute locations
//! (relink), reporting anything still missing by name.
//!
//! Honesty rules: missing assets refuse `pack` unless
//! `allow_missing` is set (then they are named in the manifest
//! and the result, never silently dropped); extraction routes
//! through core `SafeExtractor` (wave 21): absolute/`..` paths,
//! Windows reserved/trailing-dot names, case/NFC-alias duplicate
//! entries, file/dir prefix conflicts, pre-planted symlink
//! components/destinations and bundles over the total-size cap
//! are all refused, as are non-regular entries; a hash mismatch is a
//! *result* (`verdict: "fail"`), not a hidden pass.
//! Consolidation copies only media the timeline actually uses,
//! optionally trimming each source to the used span plus
//! handles (re-encode, labelled), and rewrites clip offsets.

use crate::driver_common::{ffprobe_duration, run_with_timeout, DriverError};
use crate::project_file::AliProject;
use crate::{Project, Timeline, TimelineItem};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

type Result<T> = std::result::Result<T, DriverError>;

fn inp(m: impl Into<String>) -> DriverError {
    DriverError::Input(m.into())
}
fn io_err(ctx: &str, e: std::io::Error) -> DriverError {
    DriverError::Input(format!("{ctx}: {e}"))
}

pub const PACK_FORMAT: &str = "ali-studio-pack";
pub const PACK_VERSION: u32 = 1;
pub const PACK_EXTENSION: &str = "alipack";
const MANIFEST_NAME: &str = "manifest.json";
const PROJECT_NAME: &str = "project.aliproject";
const MAX_ENTRIES: usize = 100_000;

// ---------------------------------------------------------------- request

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArchiveRequest {
    /// pack | unpack | verify | list | snapshot | snapshots |
    /// diff | consolidate | checksum
    pub action: String,
    /// .aliproject (or bare project.json) for pack / snapshot /
    /// diff (left) / consolidate.
    #[serde(default)]
    pub project_path: String,
    /// .alipack bundle for unpack / verify / list / checksum.
    #[serde(default)]
    pub pack_path: String,
    /// pack: bundle output. unpack/consolidate: output dir.
    /// snapshot: optional explicit snapshot file path.
    #[serde(default)]
    pub output: String,
    /// diff: right-hand project. checksum: file to hash when
    /// pack_path is empty (falls back to project_path).
    #[serde(default)]
    pub other_project_path: String,
    /// snapshot/snapshots: directory holding snapshots.
    #[serde(default)]
    pub snapshot_dir: String,
    /// snapshot: human name for the snapshot.
    #[serde(default)]
    pub snapshot_name: String,
    /// pack: extra files to include (fonts, LUTs, anything);
    /// classified by extension.
    #[serde(default)]
    pub extra_files: Vec<String>,
    /// pack: include the bundle even if some assets are
    /// missing on disk (named in manifest + result).
    #[serde(default)]
    pub allow_missing: bool,
    /// unpack/snapshot/consolidate: replace existing output.
    #[serde(default)]
    pub overwrite: bool,
    /// consolidate: trim each source to used span + handles
    /// (default true; false = copy whole used files).
    #[serde(default = "default_true")]
    pub trim: bool,
    /// consolidate: handle margin kept around the used span.
    #[serde(default = "default_handles")]
    pub handles_ms: u64,
}
fn default_true() -> bool {
    true
}
fn default_handles() -> u64 {
    1000
}

impl Default for ArchiveRequest {
    fn default() -> Self {
        Self {
            action: "verify".into(),
            project_path: String::new(),
            pack_path: String::new(),
            output: String::new(),
            other_project_path: String::new(),
            snapshot_dir: String::new(),
            snapshot_name: String::new(),
            extra_files: Vec::new(),
            allow_missing: false,
            overwrite: false,
            trim: true,
            handles_ms: default_handles(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PackEntry {
    /// Bundle-relative entry path, e.g. `media/ab12cd34-clip.mp4`.
    pub path: String,
    /// project | media | font | lut | caption | image | audio |
    /// video | asset
    pub kind: String,
    /// Original path as referenced by the project (or the
    /// extra-file argument). Empty for manifest/project.
    #[serde(default)]
    pub original_path: String,
    pub sha256: String,
    pub size: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Manifest {
    pub format: String,
    pub version: u32,
    pub project_name: String,
    /// Ali Studio version that wrote the bundle.
    pub created_by: String,
    pub entries: Vec<PackEntry>,
    /// Assets referenced but absent at pack time (only when
    /// allow_missing was set); their project paths were left
    /// untouched.
    #[serde(default)]
    pub missing: Vec<String>,
    #[serde(default)]
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ClipDiff {
    pub added: Vec<String>,
    pub removed: Vec<String>,
    /// "track/clip: field old -> new; ..."
    pub changed: Vec<String>,
    pub unchanged: usize,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SnapshotInfo {
    pub name: String,
    pub path: String,
    pub sha256: String,
    pub size: u64,
    /// One-line project summary when it loads.
    pub summary: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ArchiveResult {
    pub action: String,
    /// pass | fail | ok (verify/checksum verdict; others "ok")
    pub verdict: String,
    #[serde(default)]
    pub pack_path: String,
    /// Restored / consolidated / snapshot project path.
    #[serde(default)]
    pub project_path: String,
    #[serde(default)]
    pub project_name: String,
    pub entries: Vec<PackEntry>,
    pub entry_count: usize,
    pub total_bytes: u64,
    /// Assets missing on disk (pack allow_missing / relink).
    #[serde(default)]
    pub missing: Vec<String>,
    /// Entries whose bytes do not match the manifest.
    #[serde(default)]
    pub mismatched: Vec<String>,
    /// consolidate: original used-media bytes minus written
    /// media bytes (negative when re-encode grew files).
    #[serde(default)]
    pub saved_bytes: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff: Option<ClipDiff>,
    #[serde(default)]
    pub snapshots: Vec<SnapshotInfo>,
    #[serde(default)]
    pub notes: Vec<String>,
}

// ---------------------------------------------------------------- SHA-256
// Compact FIPS 180-4 SHA-256, streaming. No new dependency for
// one hash function; verified against the "abc" test vector.

const SHA_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

pub struct Sha256 {
    state: [u32; 8],
    buf: [u8; 64],
    buf_len: usize,
    total: u64,
}

impl Default for Sha256 {
    fn default() -> Self {
        Self::new()
    }
}

impl Sha256 {
    pub fn new() -> Self {
        Self {
            state: [
                0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
                0x5be0cd19,
            ],
            buf: [0; 64],
            buf_len: 0,
            total: 0,
        }
    }
    pub fn update(&mut self, mut data: &[u8]) {
        self.total = self.total.wrapping_add(data.len() as u64);
        if self.buf_len > 0 {
            let take = (64 - self.buf_len).min(data.len());
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&data[..take]);
            self.buf_len += take;
            data = &data[take..];
            if self.buf_len == 64 {
                let block = self.buf;
                self.compress(&block);
                self.buf_len = 0;
            }
        }
        while data.len() >= 64 {
            let mut block = [0u8; 64];
            block.copy_from_slice(&data[..64]);
            self.compress(&block);
            data = &data[64..];
        }
        if !data.is_empty() {
            self.buf[..data.len()].copy_from_slice(data);
            self.buf_len = data.len();
        }
    }
    fn compress(&mut self, block: &[u8; 64]) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                block[i * 4],
                block[i * 4 + 1],
                block[i * 4 + 2],
                block[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let (mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h) = (
            self.state[0],
            self.state[1],
            self.state[2],
            self.state[3],
            self.state[4],
            self.state[5],
            self.state[6],
            self.state[7],
        );
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(SHA_K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (s, v) in self.state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
            *s = s.wrapping_add(v);
        }
    }
    pub fn finalize_hex(mut self) -> String {
        let bit_len = self.total.wrapping_mul(8);
        self.update(&[0x80]);
        while self.buf_len != 56 {
            self.update(&[0]);
        }
        // Append length without counting it in `total` again:
        // feed the 8 length bytes through the block machinery.
        let len_bytes = bit_len.to_be_bytes();
        for b in len_bytes {
            self.buf[self.buf_len] = b;
            self.buf_len += 1;
            if self.buf_len == 64 {
                let block = self.buf;
                self.compress(&block);
                self.buf_len = 0;
            }
        }
        self.state.iter().map(|v| format!("{v:08x}")).collect()
    }
}

pub fn sha256_hex(data: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(data);
    h.finalize_hex()
}

/// Stream-hash a file; returns (hex, size).
pub fn sha256_file(path: &Path) -> Result<(String, u64)> {
    let mut f = std::fs::File::open(path)
        .map_err(|e| io_err(&format!("open {}", path.display()), e))?;
    let mut h = Sha256::new();
    let mut size = 0u64;
    let mut chunk = [0u8; 64 * 1024];
    loop {
        let n = f
            .read(&mut chunk)
            .map_err(|e| io_err(&format!("read {}", path.display()), e))?;
        if n == 0 {
            break;
        }
        h.update(&chunk[..n]);
        size += n as u64;
    }
    Ok((h.finalize_hex(), size))
}

// ---------------------------------------------------------------- ustar
// Deterministic stored tar: mode 0644, uid/gid 0, mtime 0,
// no pax extensions. Entry names are bundle-relative and short
// by construction; the reader still enforces traversal safety.

fn tar_header(name: &str, size: u64) -> Result<[u8; 512]> {
    if name.len() > 100 {
        return Err(inp(format!(
            "archive entry name too long for ustar ({} > 100): {name}",
            name.len()
        )));
    }
    let mut h = [0u8; 512];
    h[..name.len()].copy_from_slice(name.as_bytes());
    let put = |h: &mut [u8; 512], off: usize, len: usize, text: &str| {
        h[off..off + text.len()].copy_from_slice(text.as_bytes());
        h[off + len - 1] = 0;
    };
    put(&mut h, 100, 8, "0000644");
    put(&mut h, 108, 8, "0000000");
    put(&mut h, 116, 8, "0000000");
    put(&mut h, 124, 12, &format!("{size:011o}"));
    put(&mut h, 136, 12, "00000000000");
    h[148..156].copy_from_slice(b"        ");
    h[156] = b'0';
    h[257..263].copy_from_slice(b"ustar\0");
    h[263..265].copy_from_slice(b"00");
    let sum: u32 = h.iter().map(|b| *b as u32).sum();
    let chk = format!("{sum:06o}\0 ");
    h[148..156].copy_from_slice(chk.as_bytes());
    Ok(h)
}

fn tar_write_entry<W: Write>(w: &mut W, name: &str, size: u64) -> Result<()> {
    w.write_all(&tar_header(name, size)?)
        .map_err(|e| io_err("write archive header", e))
}

fn tar_write_padding<W: Write>(w: &mut W, size: u64) -> Result<()> {
    let pad = (512 - (size % 512)) % 512;
    if pad > 0 {
        w.write_all(&vec![0u8; pad as usize])
            .map_err(|e| io_err("write archive padding", e))?;
    }
    Ok(())
}

fn tar_write_bytes<W: Write>(w: &mut W, name: &str, data: &[u8]) -> Result<()> {
    tar_write_entry(w, name, data.len() as u64)?;
    w.write_all(data)
        .map_err(|e| io_err("write archive entry", e))?;
    tar_write_padding(w, data.len() as u64)
}

fn tar_write_file<W: Write>(w: &mut W, name: &str, path: &Path, size: u64) -> Result<()> {
    tar_write_entry(w, name, size)?;
    let mut f = std::fs::File::open(path)
        .map_err(|e| io_err(&format!("open {}", path.display()), e))?;
    let copied = std::io::copy(&mut f, w)
        .map_err(|e| io_err(&format!("copy {} into archive", path.display()), e))?;
    if copied != size {
        return Err(inp(format!(
            "{} changed size while packing ({size} -> {copied}); re-run pack",
            path.display()
        )));
    }
    tar_write_padding(w, size)
}

struct TarEntryHead {
    name: String,
    size: u64,
}

/// Validate a bundle-relative entry path via core
/// `validate_archive_entry_path` (wave 21): absolute paths, drive
/// letters, `..`/`.` components, backslashes, Windows reserved
/// names and trailing dot/space aliases are all refused — a
/// crafted bundle must never write outside the restore dir or
/// alias onto another entry on Windows/macOS.
fn safe_entry_path(name: &str) -> Result<PathBuf> {
    unified_core::archive_safety::validate_archive_entry_path(name).map_err(inp)
}

/// Streaming tar reader: yields (head, hasher+optional sink)
/// per entry via callback so multi-GB media never loads whole.
fn tar_scan<R: Read>(
    reader: &mut R,
    mut on_entry: impl FnMut(&TarEntryHead, &mut dyn Read) -> Result<()>,
) -> Result<Vec<String>> {
    let mut names = Vec::new();
    let mut seen = BTreeSet::new();
    loop {
        let mut header = [0u8; 512];
        let mut got = 0usize;
        while got < 512 {
            let n = reader
                .read(&mut header[got..])
                .map_err(|e| io_err("read archive header", e))?;
            if n == 0 {
                break;
            }
            got += n;
        }
        if got == 0 {
            break; // clean EOF without end blocks
        }
        if got < 512 {
            return Err(inp("truncated archive (partial header block)"));
        }
        if header.iter().all(|b| *b == 0) {
            break; // end-of-archive blocks
        }
        // Header checksum (field counted as spaces).
        let stored = parse_octal(&header[148..156])?;
        let sum: u32 = header
            .iter()
            .enumerate()
            .map(|(i, b)| {
                if (148..156).contains(&i) {
                    b' ' as u32
                } else {
                    *b as u32
                }
            })
            .sum();
        if stored != sum as u64 {
            return Err(inp(format!(
                "archive header checksum mismatch (stored {stored:o}, computed {sum:o}); not a valid .alipack"
            )));
        }
        if &header[257..262] != b"ustar" {
            return Err(inp(
                "not a ustar archive (missing magic); .alipack bundles are written by Ali Studio pack",
            ));
        }
        let name_raw = cstr(&header[0..100]);
        let prefix = cstr(&header[345..500]);
        let name = if prefix.is_empty() {
            name_raw
        } else {
            format!("{prefix}/{name_raw}")
        };
        let size = parse_octal(&header[124..136])?;
        let typeflag = header[156];
        if typeflag != b'0' && typeflag != 0 {
            return Err(inp(format!(
                "archive entry {name:?} has typeflag {:?}; only regular files are allowed in .alipack",
                typeflag as char
            )));
        }
        safe_entry_path(&name)?;
        // Alias-aware duplicate check: `A.txt` + `a.txt` (or
        // composed/decomposed spellings) are one file on
        // case/normalization-insensitive filesystems.
        if !seen.insert(unified_core::archive_safety::archive_alias_key(&name)) {
            return Err(inp(format!(
                "duplicate archive entry {name:?} (case/normalization alias of an earlier entry)"
            )));
        }
        if names.len() >= MAX_ENTRIES {
            return Err(inp(format!("archive over entry cap ({MAX_ENTRIES})")));
        }
        names.push(name.clone());
        let head = TarEntryHead { name, size };
        let mut limited = reader.take(size);
        on_entry(&head, &mut limited)?;
        // Drain anything the callback left, then padding.
        let mut sink = std::io::sink();
        std::io::copy(&mut limited, &mut sink)
            .map_err(|e| io_err("read archive entry", e))?;
        let pad = (512 - (size % 512)) % 512;
        if pad > 0 {
            let mut buf = vec![0u8; pad as usize];
            reader
                .read_exact(&mut buf)
                .map_err(|_| inp("truncated archive (padding)"))?;
        }
    }
    Ok(names)
}

fn cstr(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|b| *b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

fn parse_octal(bytes: &[u8]) -> Result<u64> {
    let text: String = bytes
        .iter()
        .filter(|b| **b != 0 && **b != b' ')
        .map(|b| *b as char)
        .collect();
    if text.is_empty() {
        return Ok(0);
    }
    u64::from_str_radix(&text, 8)
        .map_err(|_| inp(format!("invalid octal field in archive header: {text:?}")))
}

/// Read + hash every entry; returns manifest and per-entry
/// (sha256, size) actually measured in the bundle.
fn scan_pack(pack: &Path) -> Result<(Manifest, BTreeMap<String, (String, u64)>)> {
    let file = std::fs::File::open(pack)
        .map_err(|e| io_err(&format!("open {}", pack.display()), e))?;
    let mut reader = std::io::BufReader::new(file);
    let mut manifest: Option<Manifest> = None;
    let mut measured: BTreeMap<String, (String, u64)> = BTreeMap::new();
    tar_scan(&mut reader, |head, data| {
        let mut h = Sha256::new();
        let mut size = 0u64;
        let mut keep: Vec<u8> = Vec::new();
        let keep_manifest = head.name == MANIFEST_NAME;
        if keep_manifest && head.size > 64 * 1024 * 1024 {
            return Err(inp("manifest.json over 64 MiB cap; refusing"));
        }
        let mut chunk = [0u8; 64 * 1024];
        loop {
            let n = data
                .read(&mut chunk)
                .map_err(|e| io_err("read archive entry", e))?;
            if n == 0 {
                break;
            }
            h.update(&chunk[..n]);
            size += n as u64;
            if keep_manifest {
                keep.extend_from_slice(&chunk[..n]);
            }
        }
        if size != head.size {
            return Err(inp(format!(
                "truncated archive entry {:?} ({size} of {} bytes)",
                head.name, head.size
            )));
        }
        if keep_manifest {
            let text = String::from_utf8(keep)
                .map_err(|_| inp("manifest.json is not UTF-8"))?;
            manifest = Some(
                serde_json::from_str(&text)
                    .map_err(|e| inp(format!("invalid manifest.json: {e}")))?,
            );
        }
        measured.insert(head.name.clone(), (h.finalize_hex(), size));
        Ok(())
    })?;
    let manifest = manifest.ok_or_else(|| {
        inp(format!(
            "{} has no manifest.json; not an Ali Studio .alipack bundle",
            pack.display()
        ))
    })?;
    if manifest.format != PACK_FORMAT {
        return Err(inp(format!(
            "not an Ali Studio pack: manifest format {:?} (expected {PACK_FORMAT:?})",
            manifest.format
        )));
    }
    if manifest.version == 0 || manifest.version > PACK_VERSION {
        return Err(inp(format!(
            "pack version {} is not readable by this build (supported: 1..={PACK_VERSION})",
            manifest.version
        )));
    }
    // Whole-bundle pre-flight (wave 21): alias duplicates,
    // file/dir prefix conflicts and the total extracted-size cap
    // are refused during verify, before any extraction starts.
    // Manifest entry paths are held to the same name rules.
    for e in &manifest.entries {
        safe_entry_path(&e.path)?;
    }
    let entries: Vec<(String, u64)> = measured
        .iter()
        .map(|(name, (_, size))| (name.clone(), *size))
        .collect();
    unified_core::archive_safety::SafeExtractor::check_entries(
        &entries,
        unified_core::archive_safety::MAX_ARCHIVE_TOTAL_BYTES,
    )
    .map_err(inp)?;
    Ok((manifest, measured))
}

fn compare_manifest(
    manifest: &Manifest,
    measured: &BTreeMap<String, (String, u64)>,
) -> (Vec<String>, Vec<String>) {
    let mut mismatched = Vec::new();
    let mut missing = Vec::new();
    for e in &manifest.entries {
        match measured.get(&e.path) {
            None => missing.push(e.path.clone()),
            Some((sha, size)) => {
                if sha != &e.sha256 || *size != e.size {
                    mismatched.push(format!(
                        "{} (manifest {} {} B, bundle {} {} B)",
                        e.path, e.sha256, e.size, sha, size
                    ));
                }
            }
        }
    }
    for name in measured.keys() {
        if name != MANIFEST_NAME && !manifest.entries.iter().any(|e| &e.path == name) {
            mismatched.push(format!("{name} (present in bundle, absent from manifest)"));
        }
    }
    (mismatched, missing)
}

// ---------------------------------------------------------------- assets

fn classify(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "ttf" | "otf" | "woff" | "woff2" => "font",
        "cube" => "lut",
        "srt" | "vtt" | "ass" | "ssa" => "caption",
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "tif" | "tiff" => "image",
        "wav" | "mp3" | "m4a" | "aac" | "flac" | "ogg" | "opus" => "audio",
        "mp4" | "mov" | "mkv" | "webm" | "avi" | "m4v" | "mpg" | "mpeg" | "ts" => "video",
        _ => "asset",
    }
}

fn kind_dir(kind: &str) -> &'static str {
    match kind {
        "font" => "fonts",
        "lut" => "luts",
        "caption" => "captions",
        _ => "media",
    }
}

fn sanitize_basename(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches(|c| c == '.' || c == '-');
    let base = if trimmed.is_empty() { "asset" } else { trimmed };
    // Keep entry names comfortably under the ustar 100 limit:
    // dir(<=8) + '/' + hash8 + '-' + basename(<=64).
    if base.len() > 64 {
        let (stem, ext) = match base.rfind('.') {
            Some(i) if base.len() - i <= 10 => (&base[..i], &base[i..]),
            _ => (base, ""),
        };
        let keep = 64usize.saturating_sub(ext.len());
        format!("{}{}", &stem[..keep.min(stem.len())], ext)
    } else {
        base.to_string()
    }
}

struct Asset {
    /// Path as written in the project / argument.
    original: String,
    /// Resolved on-disk path.
    resolved: PathBuf,
    kind: String,
}

/// Load .aliproject or bare project.json into AliProject.
fn load_any_project(path: &Path) -> Result<AliProject> {
    let text = crate::driver_common::read_text_capped(
        path,
        crate::driver_common::CAP_PROJECT,
        "project",
    )
    .map_err(|e| inp(e.message()))?;
    let v: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| inp(format!("invalid project JSON: {e}")))?;
    if v.get("format").and_then(|f| f.as_str()) == Some(crate::project_file::PROJECT_FORMAT) {
        AliProject::from_json(&text).map_err(|e| inp(e.to_string()))
    } else {
        let project: Project = serde_json::from_value(v)
            .map_err(|e| inp(format!("invalid bare project.json: {e}")))?;
        let ap = AliProject::new(project);
        ap.validate().map_err(|e| inp(e.to_string()))?;
        Ok(ap)
    }
}

fn timelines_of(ap: &AliProject) -> Vec<&Timeline> {
    let mut out = vec![&ap.project.timeline];
    out.extend(ap.project.sequences.values());
    out
}
fn timelines_of_mut(ap: &mut AliProject) -> Vec<&mut Timeline> {
    let mut out = vec![&mut ap.project.timeline];
    out.extend(ap.project.sequences.values_mut());
    out
}

fn collect_string_assets(v: &serde_json::Value, base: &Path, out: &mut Vec<String>) {
    match v {
        serde_json::Value::String(s) => {
            // Only path-like strings with a known asset
            // extension that exist on disk (fonts/LUTs/media in
            // shape specs); plain words never become assets.
            if classify(Path::new(s)) != "asset" {
                let p = resolve(base, s);
                if p.is_file() {
                    out.push(s.clone());
                }
            }
        }
        serde_json::Value::Array(a) => {
            for item in a {
                collect_string_assets(item, base, out);
            }
        }
        serde_json::Value::Object(o) => {
            for item in o.values() {
                collect_string_assets(item, base, out);
            }
        }
        _ => {}
    }
}

fn resolve(base: &Path, p: &str) -> PathBuf {
    let path = PathBuf::from(p);
    if path.is_absolute() {
        path
    } else {
        base.join(path)
    }
}

/// Every asset the project references, deduped by resolved
/// canonical path, plus the referenced-but-missing list.
fn collect_assets(
    ap: &AliProject,
    base: &Path,
    extra_files: &[String],
) -> (Vec<Asset>, Vec<String>) {
    let mut originals: Vec<String> = Vec::new();
    for tl in timelines_of(ap) {
        for track in &tl.tracks {
            for item in &track.items {
                if let TimelineItem::Clip(c) = item {
                    if c.sequence_ref.is_none() && !c.source.as_os_str().is_empty() {
                        originals.push(c.source.to_string_lossy().into_owned());
                    }
                    let meta = serde_json::Value::Object(c.metadata.clone());
                    collect_string_assets(&meta, base, &mut originals);
                }
            }
        }
    }
    for m in &ap.media {
        if !m.path.is_empty() {
            originals.push(m.path.clone());
        }
        if let Some(p) = &m.proxy_path {
            originals.push(p.clone());
        }
        if let Some(p) = &m.thumbnail_path {
            originals.push(p.clone());
        }
    }
    if !ap.pipeline.source_path.is_empty() {
        originals.push(ap.pipeline.source_path.clone());
    }
    if !ap.pipeline.srt_path.is_empty() {
        originals.push(ap.pipeline.srt_path.clone());
    }
    for spec in ap.shape_specs.values() {
        collect_string_assets(spec, base, &mut originals);
    }
    for f in extra_files {
        originals.push(f.clone());
    }

    let mut assets: Vec<Asset> = Vec::new();
    let mut seen: BTreeSet<PathBuf> = BTreeSet::new();
    let mut missing: Vec<String> = Vec::new();
    for original in originals {
        let resolved = resolve(base, &original);
        if !resolved.is_file() {
            if !missing.contains(&original) {
                missing.push(original);
            }
            continue;
        }
        let key = resolved
            .canonicalize()
            .unwrap_or_else(|_| resolved.clone());
        if seen.insert(key) {
            assets.push(Asset {
                kind: classify(&resolved).to_string(),
                original,
                resolved,
            });
        }
    }
    (assets, missing)
}

/// Rewrite every reference to a packed asset. `map` keys are
/// both the original string and the resolved absolute string;
/// values are the replacement (bundle-relative or absolute).
fn rewrite_paths(ap: &mut AliProject, base: &Path, map: &BTreeMap<String, String>) {
    let lookup = |s: &str| -> Option<String> {
        if let Some(v) = map.get(s) {
            return Some(v.clone());
        }
        let resolved = resolve(base, s);
        let key = resolved
            .canonicalize()
            .unwrap_or(resolved)
            .to_string_lossy()
            .into_owned();
        map.get(&key).cloned()
    };
    for tl in timelines_of_mut(ap) {
        for track in &mut tl.tracks {
            for item in &mut track.items {
                if let TimelineItem::Clip(c) = item {
                    let src = c.source.to_string_lossy().into_owned();
                    if let Some(v) = lookup(&src) {
                        c.source = PathBuf::from(v);
                    }
                    let mut meta = serde_json::Value::Object(std::mem::take(&mut c.metadata));
                    rewrite_value(&mut meta, &lookup);
                    if let serde_json::Value::Object(o) = meta {
                        c.metadata = o;
                    }
                }
            }
        }
    }
    for m in &mut ap.media {
        if let Some(v) = lookup(&m.path.clone()) {
            m.path = v;
        }
        if let Some(p) = m.proxy_path.clone() {
            if let Some(v) = lookup(&p) {
                m.proxy_path = Some(v);
            }
        }
        if let Some(p) = m.thumbnail_path.clone() {
            if let Some(v) = lookup(&p) {
                m.thumbnail_path = Some(v);
            }
        }
    }
    if let Some(v) = lookup(&ap.pipeline.source_path.clone()) {
        ap.pipeline.source_path = v;
    }
    if let Some(v) = lookup(&ap.pipeline.srt_path.clone()) {
        ap.pipeline.srt_path = v;
    }
    for spec in ap.shape_specs.values_mut() {
        rewrite_value(spec, &lookup);
    }
}

fn rewrite_value(v: &mut serde_json::Value, lookup: &dyn Fn(&str) -> Option<String>) {
    match v {
        serde_json::Value::String(s) => {
            if let Some(new) = lookup(s) {
                *s = new;
            }
        }
        serde_json::Value::Array(a) => {
            for item in a {
                rewrite_value(item, lookup);
            }
        }
        serde_json::Value::Object(o) => {
            for item in o.values_mut() {
                rewrite_value(item, lookup);
            }
        }
        _ => {}
    }
}

// ---------------------------------------------------------------- pack

fn pack(req: &ArchiveRequest) -> Result<ArchiveResult> {
    if req.project_path.is_empty() || req.output.is_empty() {
        return Err(inp(
            "archive pack needs project_path (.aliproject) and output (.alipack)",
        ));
    }
    let project_path = PathBuf::from(&req.project_path);
    let base = project_path
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."));
    let mut ap = load_any_project(&project_path)?;
    let (assets, missing) = collect_assets(&ap, &base, &req.extra_files);
    if !missing.is_empty() && !req.allow_missing {
        return Err(inp(format!(
            "archive pack refused: {} referenced asset(s) missing on disk: {} (pass allow_missing to bundle anyway, named in the manifest)",
            missing.len(),
            missing.join(", ")
        )));
    }

    // Hash assets first: entry names embed the hash prefix, so
    // identical basenames from different folders never collide
    // and identical content dedupes to one entry.
    let mut entries: Vec<PackEntry> = Vec::new();
    let mut files: Vec<(String, PathBuf)> = Vec::new(); // entry -> disk
    let mut map: BTreeMap<String, String> = BTreeMap::new();
    let mut by_hash: BTreeMap<String, String> = BTreeMap::new();
    for asset in &assets {
        let (sha, size) = sha256_file(&asset.resolved)?;
        let entry_path = if let Some(existing) = by_hash.get(&sha) {
            existing.clone()
        } else {
            let base_name = asset
                .resolved
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "asset".into());
            let entry = format!(
                "{}/{}-{}",
                kind_dir(&asset.kind),
                &sha[..8],
                sanitize_basename(&base_name)
            );
            by_hash.insert(sha.clone(), entry.clone());
            entries.push(PackEntry {
                path: entry.clone(),
                kind: asset.kind.clone(),
                original_path: asset.original.clone(),
                sha256: sha,
                size,
            });
            files.push((entry.clone(), asset.resolved.clone()));
            entry
        };
        map.insert(asset.original.clone(), entry_path.clone());
        let canon = asset
            .resolved
            .canonicalize()
            .unwrap_or_else(|_| asset.resolved.clone());
        map.insert(canon.to_string_lossy().into_owned(), entry_path);
    }
    rewrite_paths(&mut ap, &base, &map);
    let project_json = ap.to_json().map_err(|e| inp(e.to_string()))?;
    let project_entry = PackEntry {
        path: PROJECT_NAME.into(),
        kind: "project".into(),
        original_path: req.project_path.clone(),
        sha256: sha256_hex(project_json.as_bytes()),
        size: project_json.len() as u64,
    };
    let mut all_entries = vec![project_entry];
    all_entries.extend(entries);
    let manifest = Manifest {
        format: PACK_FORMAT.into(),
        version: PACK_VERSION,
        project_name: ap.name.clone(),
        created_by: format!("{} {}", crate::PRODUCT_NAME, crate::VERSION),
        entries: all_entries.clone(),
        missing: missing.clone(),
        notes: vec![
            "uncompressed ustar; paths in project.aliproject are bundle-relative".into(),
        ],
    };
    let manifest_json = serde_json::to_string_pretty(&manifest)
        .map_err(|e| inp(format!("serialise manifest: {e}")))?;

    let out = PathBuf::from(&req.output);
    if let Some(parent) = out.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| io_err(&format!("create {}", parent.display()), e))?;
        }
    }
    // Write to temp then rename: a failed pack never leaves a
    // half bundle that looks complete.
    let tmp = PathBuf::from(format!("{}.tmp-{}", out.to_string_lossy(), std::process::id()));
    let write_result = (|| -> Result<u64> {
        let file = std::fs::File::create(&tmp)
            .map_err(|e| io_err(&format!("create {}", tmp.display()), e))?;
        let mut w = std::io::BufWriter::new(file);
        tar_write_bytes(&mut w, MANIFEST_NAME, manifest_json.as_bytes())?;
        tar_write_bytes(&mut w, PROJECT_NAME, project_json.as_bytes())?;
        for (entry, disk) in &files {
            let size = all_entries
                .iter()
                .find(|e| &e.path == entry)
                .map(|e| e.size)
                .unwrap_or(0);
            tar_write_file(&mut w, entry, disk, size)?;
        }
        w.write_all(&[0u8; 1024])
            .map_err(|e| io_err("write archive end blocks", e))?;
        w.flush().map_err(|e| io_err("flush archive", e))?;
        drop(w);
        Ok(std::fs::metadata(&tmp).map(|m| m.len()).unwrap_or(0))
    })();
    let total = match write_result {
        Ok(t) => t,
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            return Err(e);
        }
    };
    std::fs::rename(&tmp, &out).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        io_err(&format!("rename bundle to {}", out.display()), e)
    })?;

    Ok(ArchiveResult {
        action: "pack".into(),
        verdict: "ok".into(),
        pack_path: req.output.clone(),
        project_name: ap.name.clone(),
        entry_count: all_entries.len(),
        entries: all_entries,
        total_bytes: total,
        missing,
        notes: vec![format!(
            "bundled {} asset file(s) + project + manifest (uncompressed ustar, SHA-256 manifest)",
            files.len()
        )],
        ..Default::default()
    })
}

fn verify_like(req: &ArchiveRequest, action: &str) -> Result<ArchiveResult> {
    if req.pack_path.is_empty() {
        return Err(inp(format!("archive {action} needs pack_path (.alipack)")));
    }
    let pack = PathBuf::from(&req.pack_path);
    let (manifest, measured) = scan_pack(&pack)?;
    let (mismatched, missing) = compare_manifest(&manifest, &measured);
    let verdict = if mismatched.is_empty() && missing.is_empty() {
        "pass"
    } else {
        "fail"
    };
    Ok(ArchiveResult {
        action: action.into(),
        verdict: verdict.into(),
        pack_path: req.pack_path.clone(),
        project_name: manifest.project_name.clone(),
        entry_count: manifest.entries.len(),
        total_bytes: measured.values().map(|(_, s)| *s).sum(),
        entries: manifest.entries,
        missing,
        mismatched,
        notes: manifest.notes,
        ..Default::default()
    })
}

fn unpack(req: &ArchiveRequest) -> Result<ArchiveResult> {
    if req.pack_path.is_empty() || req.output.is_empty() {
        return Err(inp(
            "archive unpack needs pack_path (.alipack) and output (restore directory)",
        ));
    }
    let pack = PathBuf::from(&req.pack_path);
    // Verify first: never extract a corrupt bundle halfway.
    let (manifest, measured) = scan_pack(&pack)?;
    let (mismatched, missing_entries) = compare_manifest(&manifest, &measured);
    if !mismatched.is_empty() || !missing_entries.is_empty() {
        return Err(inp(format!(
            "archive unpack refused: bundle fails checksum verification (mismatched: {}; missing entries: {}); run archive verify for the full report",
            mismatched.join(", "),
            missing_entries.join(", ")
        )));
    }
    let out_dir = PathBuf::from(&req.output);
    if out_dir.exists() {
        let non_empty = std::fs::read_dir(&out_dir)
            .map(|mut d| d.next().is_some())
            .unwrap_or(false);
        if non_empty && !req.overwrite {
            return Err(inp(format!(
                "restore directory {} exists and is not empty (pass overwrite to extract into it)",
                out_dir.display()
            )));
        }
    }
    // Extraction through core SafeExtractor (wave 21): parent
    // components are created one at a time with symlink refusal,
    // destinations are create_new (a planted link is never
    // followed, even with overwrite), alias duplicates were
    // already refused in scan_pack, and the total extracted size
    // is capped against both declared and actual bytes.
    let mut extractor = unified_core::archive_safety::SafeExtractor::new(
        &out_dir,
        unified_core::archive_safety::MAX_ARCHIVE_TOTAL_BYTES,
        req.overwrite,
    )
    .map_err(inp)?;
    let out_canon = out_dir
        .canonicalize()
        .unwrap_or_else(|_| out_dir.clone());

    let file = std::fs::File::open(&pack)
        .map_err(|e| io_err(&format!("open {}", pack.display()), e))?;
    let mut reader = std::io::BufReader::new(file);
    tar_scan(&mut reader, |head, data| {
        if head.name == MANIFEST_NAME {
            return Ok(()); // drained by tar_scan
        }
        extractor
            .extract_entry(&head.name, head.size, data)
            .map_err(inp)?;
        Ok(())
    })?;

    // Relink: bundle-relative paths -> extracted absolute paths.
    let project_file = out_canon.join(PROJECT_NAME);
    let mut ap = load_any_project(&project_file)?;
    let mut map: BTreeMap<String, String> = BTreeMap::new();
    for e in &manifest.entries {
        if e.path != PROJECT_NAME {
            map.insert(
                e.path.clone(),
                out_canon.join(&e.path).to_string_lossy().into_owned(),
            );
        }
    }
    rewrite_paths(&mut ap, &out_canon, &map);
    ap.save(&project_file).map_err(|e| inp(e.to_string()))?;

    // Honest relink report: anything still pointing at a file
    // that is not there (allow_missing packs) is named.
    let (_, still_missing) = collect_assets(&ap, &out_canon, &[]);
    let mut notes = vec![format!(
        "extracted {} entries, checksums verified, project paths relinked to {}",
        manifest.entries.len(),
        out_canon.display()
    )];
    if !still_missing.is_empty() {
        notes.push(format!(
            "{} referenced asset(s) were missing at pack time and are still missing after restore",
            still_missing.len()
        ));
    }
    Ok(ArchiveResult {
        action: "unpack".into(),
        verdict: if still_missing.is_empty() { "pass" } else { "fail" }.into(),
        pack_path: req.pack_path.clone(),
        project_path: project_file.to_string_lossy().into_owned(),
        project_name: ap.name.clone(),
        entry_count: manifest.entries.len(),
        total_bytes: measured.values().map(|(_, s)| *s).sum(),
        entries: manifest.entries,
        missing: still_missing,
        notes,
        ..Default::default()
    })
}

fn checksum(req: &ArchiveRequest) -> Result<ArchiveResult> {
    if !req.pack_path.is_empty() {
        return verify_like(req, "checksum");
    }
    let target = if !req.other_project_path.is_empty() {
        &req.other_project_path
    } else {
        &req.project_path
    };
    if target.is_empty() {
        return Err(inp(
            "archive checksum needs pack_path (verify bundle) or project_path/other_project_path (hash one file)",
        ));
    }
    let path = PathBuf::from(target);
    let (sha, size) = sha256_file(&path)?;
    Ok(ArchiveResult {
        action: "checksum".into(),
        verdict: "ok".into(),
        project_path: target.clone(),
        entry_count: 1,
        total_bytes: size,
        entries: vec![PackEntry {
            path: target.clone(),
            kind: classify(&path).into(),
            original_path: target.clone(),
            sha256: sha,
            size,
        }],
        ..Default::default()
    })
}

// ---------------------------------------------------------------- snapshots

fn slugify(name: &str) -> String {
    let slug: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let slug = slug.trim_matches('-').to_string();
    if slug.is_empty() {
        "snapshot".into()
    } else {
        slug
    }
}

fn snapshot_dir(req: &ArchiveRequest) -> PathBuf {
    if !req.snapshot_dir.is_empty() {
        return PathBuf::from(&req.snapshot_dir);
    }
    if let Ok(env) = std::env::var("ALI_STUDIO_SNAPSHOTS") {
        if !env.is_empty() {
            return PathBuf::from(env);
        }
    }
    PathBuf::from("ali-studio-snapshots")
}

fn snapshot(req: &ArchiveRequest) -> Result<ArchiveResult> {
    if req.project_path.is_empty() {
        return Err(inp("archive snapshot needs project_path (.aliproject)"));
    }
    let src = PathBuf::from(&req.project_path);
    let ap = load_any_project(&src)?;
    let (sha, size) = sha256_file(&src)?;
    let name = if req.snapshot_name.is_empty() {
        ap.name.clone()
    } else {
        req.snapshot_name.clone()
    };
    let dest = if !req.output.is_empty() {
        PathBuf::from(&req.output)
    } else {
        snapshot_dir(req).join(format!("{}-{}.aliproject", slugify(&name), &sha[..8]))
    };
    if dest.exists() && !req.overwrite {
        return Err(inp(format!(
            "snapshot {} already exists (identical content hash in the name; pass overwrite to replace)",
            dest.display()
        )));
    }
    if let Some(parent) = dest.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| io_err(&format!("create {}", parent.display()), e))?;
        }
    }
    std::fs::copy(&src, &dest)
        .map_err(|e| io_err(&format!("copy snapshot to {}", dest.display()), e))?;
    Ok(ArchiveResult {
        action: "snapshot".into(),
        verdict: "ok".into(),
        project_path: dest.to_string_lossy().into_owned(),
        project_name: ap.name.clone(),
        entry_count: 1,
        total_bytes: size,
        snapshots: vec![SnapshotInfo {
            name,
            path: dest.to_string_lossy().into_owned(),
            sha256: sha,
            size,
            summary: ap.summary(),
        }],
        notes: vec![
            "snapshot stores the .aliproject only; use pack for a full bundle with media".into(),
        ],
        ..Default::default()
    })
}

fn snapshots(req: &ArchiveRequest) -> Result<ArchiveResult> {
    let dir = snapshot_dir(req);
    let mut out: Vec<SnapshotInfo> = Vec::new();
    if dir.is_dir() {
        let mut paths: Vec<PathBuf> = std::fs::read_dir(&dir)
            .map_err(|e| io_err(&format!("read {}", dir.display()), e))?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| {
                p.extension().map(|e| e == "aliproject").unwrap_or(false)
            })
            .collect();
        paths.sort();
        for p in paths {
            let (sha, size) = sha256_file(&p).unwrap_or_default();
            let (name, summary) = match load_any_project(&p) {
                Ok(ap) => (ap.name.clone(), ap.summary()),
                Err(e) => (
                    p.file_stem()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                    format!("does not load: {e}"),
                ),
            };
            out.push(SnapshotInfo {
                name,
                path: p.to_string_lossy().into_owned(),
                sha256: sha,
                size,
                summary,
            });
        }
    }
    Ok(ArchiveResult {
        action: "snapshots".into(),
        verdict: "ok".into(),
        entry_count: out.len(),
        total_bytes: out.iter().map(|s| s.size).sum(),
        notes: vec![format!("{} snapshot(s) in {}", out.len(), dir.display())],
        snapshots: out,
        ..Default::default()
    })
}

// ---------------------------------------------------------------- diff

struct FlatClip {
    key: String,
    label: String,
    source: String,
    start_s: f64,
    duration_s: f64,
    position_s: f64,
    speed: f64,
    enabled: bool,
    effects: Vec<String>,
}

fn flatten_clips(ap: &AliProject) -> Vec<FlatClip> {
    let mut out = Vec::new();
    let add_timeline = |tl: &Timeline, prefix: &str, out: &mut Vec<FlatClip>| {
        for track in &tl.tracks {
            let mut pos_frames: i64 = 0;
            for item in &track.items {
                if let TimelineItem::Clip(c) = item {
                    let source = c.source.to_string_lossy().into_owned();
                    let base = Path::new(&source)
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| source.clone());
                    out.push(FlatClip {
                        key: format!(
                            "{prefix}{:?}/{}|{}|{}",
                            track.kind, track.name, c.name, base
                        ),
                        label: format!("{prefix}{}/{}", track.name, c.name),
                        source,
                        start_s: c.source_range.seconds_start(),
                        duration_s: c.source_range.seconds_duration(),
                        position_s: pos_frames as f64 / tl.fps.max(1) as f64,
                        speed: c.speed,
                        enabled: c.enabled,
                        effects: c.effects.clone(),
                    });
                }
                pos_frames += item.duration_frames();
            }
        }
    };
    add_timeline(&ap.project.timeline, "", &mut out);
    for (name, tl) in &ap.project.sequences {
        add_timeline(tl, &format!("seq:{name}/"), &mut out);
    }
    out
}

pub fn diff_projects(left: &AliProject, right: &AliProject) -> ClipDiff {
    let l = flatten_clips(left);
    let r = flatten_clips(right);
    let mut r_by_key: BTreeMap<&str, Vec<&FlatClip>> = BTreeMap::new();
    for c in &r {
        r_by_key.entry(c.key.as_str()).or_default().push(c);
    }
    let mut diff = ClipDiff::default();
    for lc in &l {
        let matched = r_by_key
            .get_mut(lc.key.as_str())
            .and_then(|v| if v.is_empty() { None } else { Some(v.remove(0)) });
        match matched {
            None => diff.removed.push(format!(
                "{} ({} @ {:.2}s, {:.2}s)",
                lc.label, lc.source, lc.position_s, lc.duration_s
            )),
            Some(rc) => {
                let mut changes: Vec<String> = Vec::new();
                if lc.source != rc.source {
                    changes.push(format!("source {} -> {}", lc.source, rc.source));
                }
                if (lc.start_s - rc.start_s).abs() > 0.001 {
                    changes.push(format!("in {:.3}s -> {:.3}s", lc.start_s, rc.start_s));
                }
                if (lc.duration_s - rc.duration_s).abs() > 0.001 {
                    changes.push(format!(
                        "duration {:.3}s -> {:.3}s",
                        lc.duration_s, rc.duration_s
                    ));
                }
                if (lc.position_s - rc.position_s).abs() > 0.001 {
                    changes.push(format!(
                        "position {:.3}s -> {:.3}s",
                        lc.position_s, rc.position_s
                    ));
                }
                if (lc.speed - rc.speed).abs() > 0.0001 {
                    changes.push(format!("speed {} -> {}", lc.speed, rc.speed));
                }
                if lc.enabled != rc.enabled {
                    changes.push(format!("enabled {} -> {}", lc.enabled, rc.enabled));
                }
                if lc.effects != rc.effects {
                    changes.push(format!(
                        "effects [{}] -> [{}]",
                        lc.effects.join(","),
                        rc.effects.join(",")
                    ));
                }
                if changes.is_empty() {
                    diff.unchanged += 1;
                } else {
                    diff.changed
                        .push(format!("{}: {}", lc.label, changes.join("; ")));
                }
            }
        }
    }
    for clips in r_by_key.values() {
        for rc in clips {
            diff.added.push(format!(
                "{} ({} @ {:.2}s, {:.2}s)",
                rc.label, rc.source, rc.position_s, rc.duration_s
            ));
        }
    }
    diff.added.sort();
    diff.removed.sort();
    diff.changed.sort();
    diff
}

fn diff(req: &ArchiveRequest) -> Result<ArchiveResult> {
    if req.project_path.is_empty() || req.other_project_path.is_empty() {
        return Err(inp(
            "archive diff needs project_path (left/older) and other_project_path (right/newer)",
        ));
    }
    let left = load_any_project(Path::new(&req.project_path))?;
    let right = load_any_project(Path::new(&req.other_project_path))?;
    let d = diff_projects(&left, &right);
    let notes = vec![
        format!(
            "clips: {} added, {} removed, {} changed, {} unchanged",
            d.added.len(),
            d.removed.len(),
            d.changed.len(),
            d.unchanged
        ),
        format!(
            "tracks {} -> {}, markers {} -> {}, media bin {} -> {}, comments {} -> {}",
            left.project.timeline.tracks.len(),
            right.project.timeline.tracks.len(),
            left.project.timeline.markers.len(),
            right.project.timeline.markers.len(),
            left.media.len(),
            right.media.len(),
            left.comments.len(),
            right.comments.len()
        ),
        "clip identity = track kind+name, clip name, source basename (no clip IDs in the model); a rename reads as remove+add".into(),
    ];
    Ok(ArchiveResult {
        action: "diff".into(),
        verdict: "ok".into(),
        project_name: format!("{} -> {}", left.name, right.name),
        entry_count: d.added.len() + d.removed.len() + d.changed.len(),
        diff: Some(d),
        notes,
        ..Default::default()
    })
}

// ---------------------------------------------------------------- consolidate

fn consolidate(req: &ArchiveRequest) -> Result<ArchiveResult> {
    if req.project_path.is_empty() || req.output.is_empty() {
        return Err(inp(
            "archive consolidate needs project_path (.aliproject) and output (directory)",
        ));
    }
    let project_path = PathBuf::from(&req.project_path);
    let base = project_path
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."));
    let mut ap = load_any_project(&project_path)?;
    let out_dir = PathBuf::from(&req.output);
    if out_dir.exists() {
        let non_empty = std::fs::read_dir(&out_dir)
            .map(|mut d| d.next().is_some())
            .unwrap_or(false);
        if non_empty && !req.overwrite {
            return Err(inp(format!(
                "consolidate directory {} exists and is not empty (pass overwrite)",
                out_dir.display()
            )));
        }
    }
    let media_dir = out_dir.join("media");
    std::fs::create_dir_all(&media_dir)
        .map_err(|e| io_err(&format!("create {}", media_dir.display()), e))?;
    let out_canon = out_dir.canonicalize().unwrap_or_else(|_| out_dir.clone());

    // Used source -> union span of source_range across clips.
    let mut spans: BTreeMap<PathBuf, (f64, f64, String)> = BTreeMap::new();
    for tl in timelines_of(&ap) {
        for track in &tl.tracks {
            for item in &track.items {
                if let TimelineItem::Clip(c) = item {
                    if c.sequence_ref.is_some() || c.source.as_os_str().is_empty() {
                        continue;
                    }
                    let resolved = resolve(&base, &c.source.to_string_lossy());
                    let start = c.source_range.seconds_start();
                    let end = c.source_range.seconds_end();
                    let entry = spans
                        .entry(resolved)
                        .or_insert((start, end, c.source.to_string_lossy().into_owned()));
                    entry.0 = entry.0.min(start);
                    entry.1 = entry.1.max(end);
                }
            }
        }
    }
    if spans.is_empty() {
        return Err(inp(
            "consolidate: timeline uses no file media (nothing to consolidate)",
        ));
    }
    let handles_s = req.handles_ms as f64 / 1000.0;
    let mut map: BTreeMap<String, String> = BTreeMap::new();
    let mut offset_by_source: BTreeMap<String, f64> = BTreeMap::new();
    let mut entries: Vec<PackEntry> = Vec::new();
    let mut notes: Vec<String> = Vec::new();
    let mut original_bytes: i64 = 0;
    let mut written_bytes: i64 = 0;

    for (resolved, (used_start, used_end, original)) in &spans {
        if !resolved.is_file() {
            return Err(inp(format!(
                "consolidate refused: used media missing on disk: {original} ({})",
                resolved.display()
            )));
        }
        let kind = classify(resolved);
        let src_size = std::fs::metadata(resolved).map(|m| m.len()).unwrap_or(0);
        original_bytes += src_size as i64;
        let base_name = resolved
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "media".into());
        let (sha, _) = sha256_file(resolved)?;
        let stem = sanitize_basename(&base_name);
        let stem = stem.rsplit_once('.').map(|(s, _)| s.to_string()).unwrap_or(stem);

        let mut span_start = 0.0f64;
        let dest: PathBuf;
        let mut trimmed = false;
        if req.trim && (kind == "video" || kind == "audio") {
            let duration = ffprobe_duration(resolved, 60).map_err(|e| {
                inp(format!(
                    "consolidate: cannot probe {}: {}",
                    resolved.display(),
                    e.message()
                ))
            })?;
            span_start = (used_start - handles_s).max(0.0);
            let span_end = (used_end + handles_s).min(duration);
            if span_start <= 0.01 && span_end >= duration - 0.01 {
                // Whole file is used: copy, no re-encode loss.
                dest = media_dir.join(format!("{}-{}", &sha[..8], sanitize_basename(&base_name)));
                std::fs::copy(resolved, &dest)
                    .map_err(|e| io_err(&format!("copy {}", resolved.display()), e))?;
                span_start = 0.0;
                notes.push(format!("{base_name}: whole file used, copied"));
            } else {
                let ext = if kind == "video" { "mp4" } else { "m4a" };
                dest = media_dir.join(format!("{}-{stem}.{ext}", &sha[..8]));
                let mut args: Vec<String> = vec![
                    "-y".into(),
                    "-v".into(),
                    "error".into(),
                    "-ss".into(),
                    format!("{span_start:.3}"),
                    "-to".into(),
                    format!("{span_end:.3}"),
                    "-i".into(),
                    resolved.to_string_lossy().into_owned(),
                ];
                if kind == "video" {
                    args.extend([
                        "-map".into(),
                        "0:v:0".into(),
                        "-map".into(),
                        "0:a?".into(),
                        "-c:v".into(),
                        "libx264".into(),
                        "-preset".into(),
                        "veryfast".into(),
                        "-crf".into(),
                        "18".into(),
                        "-pix_fmt".into(),
                        "yuv420p".into(),
                        "-c:a".into(),
                        "aac".into(),
                    ]);
                } else {
                    args.extend(["-vn".into(), "-c:a".into(), "aac".into(), "-b:a".into(), "192k".into()]);
                }
                args.push(dest.to_string_lossy().into_owned());
                let (code, _out, stderr) = run_with_timeout("ffmpeg", &args, None, 3600, None)?;
                if code != 0 {
                    return Err(DriverError::FfmpegError(format!(
                        "consolidate trim {base_name} failed (exit {code}): {}",
                        stderr.trim()
                    )));
                }
                trimmed = true;
                notes.push(format!(
                    "{base_name}: trimmed {:.2}..{:.2}s of {:.2}s (used {:.2}..{:.2}s + {} ms handles, re-encoded)",
                    span_start, span_end, duration, used_start, used_end, req.handles_ms
                ));
            }
        } else {
            dest = media_dir.join(format!("{}-{}", &sha[..8], sanitize_basename(&base_name)));
            std::fs::copy(resolved, &dest)
                .map_err(|e| io_err(&format!("copy {}", resolved.display()), e))?;
            notes.push(format!("{base_name}: copied whole ({kind})"));
        }
        let (dest_sha, dest_size) = sha256_file(&dest)?;
        written_bytes += dest_size as i64;
        let dest_abs = out_canon
            .join("media")
            .join(dest.file_name().unwrap_or_default())
            .to_string_lossy()
            .into_owned();
        map.insert(original.clone(), dest_abs.clone());
        let canon = resolved
            .canonicalize()
            .unwrap_or_else(|_| resolved.clone());
        map.insert(canon.to_string_lossy().into_owned(), dest_abs.clone());
        if trimmed {
            offset_by_source.insert(dest_abs.clone(), span_start);
        }
        entries.push(PackEntry {
            path: dest_abs,
            kind: kind.into(),
            original_path: original.clone(),
            sha256: dest_sha,
            size: dest_size,
        });
    }

    // Fonts/LUTs/captions referenced from specs: copy to assets/.
    let (assets, _missing) = collect_assets(&ap, &base, &req.extra_files);
    for asset in &assets {
        if spans.contains_key(&asset.resolved) {
            continue;
        }
        let dir = out_dir.join(kind_dir(&asset.kind));
        std::fs::create_dir_all(&dir)
            .map_err(|e| io_err(&format!("create {}", dir.display()), e))?;
        let base_name = asset
            .resolved
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "asset".into());
        let (sha, _) = sha256_file(&asset.resolved)?;
        let dest = dir.join(format!("{}-{}", &sha[..8], sanitize_basename(&base_name)));
        std::fs::copy(&asset.resolved, &dest)
            .map_err(|e| io_err(&format!("copy {}", asset.resolved.display()), e))?;
        let dest_abs = out_canon
            .join(kind_dir(&asset.kind))
            .join(dest.file_name().unwrap_or_default())
            .to_string_lossy()
            .into_owned();
        map.insert(asset.original.clone(), dest_abs.clone());
        let canon = asset
            .resolved
            .canonicalize()
            .unwrap_or_else(|_| asset.resolved.clone());
        map.insert(canon.to_string_lossy().into_owned(), dest_abs.clone());
        let (dest_sha, dest_size) = sha256_file(&dest)?;
        entries.push(PackEntry {
            path: dest_abs,
            kind: asset.kind.clone(),
            original_path: asset.original.clone(),
            sha256: dest_sha,
            size: dest_size,
        });
    }

    rewrite_paths(&mut ap, &base, &map);
    // Shift clip in-points by the trimmed span start.
    for tl in timelines_of_mut(&mut ap) {
        let fps = tl.fps.max(1);
        for track in &mut tl.tracks {
            for item in &mut track.items {
                if let TimelineItem::Clip(c) = item {
                    let src = c.source.to_string_lossy().into_owned();
                    if let Some(off) = offset_by_source.get(&src) {
                        let shift = (*off * fps as f64).round() as i64;
                        c.source_range.start.value =
                            (c.source_range.start.value - shift).max(0);
                        if let Some(avail) = &mut c.available_range {
                            avail.start.value = 0;
                            avail.duration.value =
                                (avail.duration.value - shift).max(c.source_range.duration.value);
                        }
                    }
                }
            }
        }
    }
    // Drop media-bin entries that point at unused, uncopied
    // files; keep (rewritten) used ones. Named in notes.
    let before = ap.media.len();
    ap.media.retain(|m| {
        let p = PathBuf::from(&m.path);
        p.is_absolute() && p.starts_with(&out_canon)
    });
    if ap.media.len() < before {
        notes.push(format!(
            "dropped {} unused media-bin entr{} (not copied)",
            before - ap.media.len(),
            if before - ap.media.len() == 1 { "y" } else { "ies" }
        ));
    }
    let dest_project = out_canon.join("consolidated.aliproject");
    ap.save(&dest_project).map_err(|e| inp(e.to_string()))?;

    Ok(ArchiveResult {
        action: "consolidate".into(),
        verdict: "ok".into(),
        project_path: dest_project.to_string_lossy().into_owned(),
        project_name: ap.name.clone(),
        entry_count: entries.len(),
        total_bytes: written_bytes.max(0) as u64,
        saved_bytes: original_bytes - written_bytes,
        entries,
        notes,
        ..Default::default()
    })
}

// ---------------------------------------------------------------- entry

pub fn run_archive(req: &ArchiveRequest) -> Result<ArchiveResult> {
    match req.action.as_str() {
        "pack" => pack(req),
        "unpack" | "restore" => unpack(req),
        "verify" => verify_like(req, "verify"),
        "list" => verify_like(req, "list"),
        "checksum" => checksum(req),
        "snapshot" => snapshot(req),
        "snapshots" => snapshots(req),
        "diff" => diff(req),
        "consolidate" => consolidate(req),
        other => Err(inp(format!(
            "unknown archive action {other:?} (pack|unpack|verify|list|snapshot|snapshots|diff|consolidate|checksum)"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Clip, RationalTime, TimeRange, Timeline, Track, TrackKind};

    #[test]
    fn sha256_known_vectors() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        // Streaming across block boundaries equals one-shot.
        let data = vec![b'x'; 100_000];
        let mut h = Sha256::new();
        for chunk in data.chunks(777) {
            h.update(chunk);
        }
        assert_eq!(h.finalize_hex(), sha256_hex(&data));
    }

    #[test]
    fn tar_round_trip_and_traversal_refusal() {
        let mut buf: Vec<u8> = Vec::new();
        tar_write_bytes(&mut buf, "manifest.json", b"{}").unwrap();
        tar_write_bytes(&mut buf, "media/ab-clip.mp4", &[7u8; 1500]).unwrap();
        buf.extend_from_slice(&[0u8; 1024]);
        let mut names = Vec::new();
        let mut reader = &buf[..];
        tar_scan(&mut reader, |head, data| {
            let mut v = Vec::new();
            data.read_to_end(&mut v).unwrap();
            assert_eq!(v.len() as u64, head.size);
            names.push(head.name.clone());
            Ok(())
        })
        .unwrap();
        assert_eq!(names, vec!["manifest.json", "media/ab-clip.mp4"]);

        assert!(safe_entry_path("../evil").is_err());
        assert!(safe_entry_path("/abs").is_err());
        assert!(safe_entry_path("media/../../evil").is_err());
        assert!(safe_entry_path("C:/evil").is_err());
        assert!(safe_entry_path("media/ok.mp4").is_ok());

        // Crafted traversal entry is refused by the reader.
        let mut evil: Vec<u8> = Vec::new();
        tar_write_bytes(&mut evil, "../evil.txt", b"x").unwrap();
        evil.extend_from_slice(&[0u8; 1024]);
        let mut reader = &evil[..];
        let err = tar_scan(&mut reader, |_, _| Ok(())).unwrap_err();
        assert!(err.message().contains("unsafe"), "{}", err.message());
    }

    #[test]
    fn wave21_alias_reserved_and_symlink_unpack_refusals() {
        // Core SafeExtractor name rules reach .alipack reading.
        for bad in ["CON", "dir/aux.txt", "media/file.", "media/file ", "com1"] {
            assert!(safe_entry_path(bad).is_err(), "{bad}");
        }
        // Case-alias duplicates in a crafted bundle refuse in tar_scan.
        let mut buf: Vec<u8> = Vec::new();
        tar_write_bytes(&mut buf, "media/A.txt", b"one").unwrap();
        tar_write_bytes(&mut buf, "media/a.txt", b"two").unwrap();
        buf.extend_from_slice(&[0u8; 1024]);
        let mut reader = &buf[..];
        let err = tar_scan(&mut reader, |_, _| Ok(())).unwrap_err();
        assert!(err.message().contains("alias"), "{}", err.message());
    }

    #[cfg(unix)]
    #[test]
    fn wave21_unpack_never_follows_planted_symlink() {
        let root = std::env::temp_dir().join(format!(
            "ali-archive-wave21-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let ap = project_with(vec![]);
        let project = root.join("demo.aliproject");
        ap.save(&project).unwrap();
        let note = root.join("note.txt");
        std::fs::write(&note, b"hello").unwrap();
        let pack_path = root.join("demo.alipack");
        let packed = run_archive(&ArchiveRequest {
            action: "pack".into(),
            project_path: project.to_string_lossy().into_owned(),
            output: pack_path.to_string_lossy().into_owned(),
            extra_files: vec![note.to_string_lossy().into_owned()],
            ..Default::default()
        }).unwrap();
        assert!(packed.entries.iter().any(|e| e.path.starts_with("media/")), "{packed:?}");
        // Plant restore/media as a symlink outside; overwrite=true
        // must still refuse rather than write through it.
        let outside = root.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        let restore = root.join("restore");
        std::fs::create_dir_all(&restore).unwrap();
        std::os::unix::fs::symlink(&outside, restore.join("media")).unwrap();
        let err = run_archive(&ArchiveRequest {
            action: "unpack".into(),
            pack_path: pack_path.to_string_lossy().into_owned(),
            output: restore.to_string_lossy().into_owned(),
            overwrite: true,
            ..Default::default()
        }).unwrap_err();
        assert!(err.message().contains("symlink"), "{}", err.message());
        assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);
        // Clean restore works through the same path.
        std::fs::remove_file(restore.join("media")).unwrap();
        let un = run_archive(&ArchiveRequest {
            action: "unpack".into(),
            pack_path: pack_path.to_string_lossy().into_owned(),
            output: restore.to_string_lossy().into_owned(),
            overwrite: true,
            ..Default::default()
        }).unwrap();
        assert_eq!(un.verdict, "pass", "{un:?}");
        let _ = std::fs::remove_dir_all(&root);
    }

    fn project_with(clips: Vec<(&str, &str, i64, i64)>) -> AliProject {
        let fps = 30;
        let items = clips
            .into_iter()
            .map(|(name, source, start, dur)| {
                TimelineItem::Clip(Clip {
                    name: name.into(),
                    source: PathBuf::from(source),
                    source_range: TimeRange {
                        start: RationalTime { value: start, rate: fps },
                        duration: RationalTime { value: dur, rate: fps },
                    },
                    ..Default::default()
                })
            })
            .collect();
        AliProject::new(Project {
            name: "Demo".into(),
            timeline: Timeline {
                fps,
                tracks: vec![Track {
                    kind: TrackKind::Video,
                    name: "V1".into(),
                    items,
                    ..Default::default()
                }],
                markers: Vec::new(),
            },
            ..Default::default()
        })
    }

    #[test]
    fn diff_added_removed_changed() {
        let left = project_with(vec![
            ("intro", "media/a.mp4", 0, 90),
            ("gone", "media/b.mp4", 0, 60),
        ]);
        let right = project_with(vec![
            ("intro", "media/a.mp4", 30, 90),
            ("new", "media/c.mp4", 0, 45),
        ]);
        let d = diff_projects(&left, &right);
        assert_eq!(d.added.len(), 1, "{d:?}");
        assert!(d.added[0].contains("new"));
        assert_eq!(d.removed.len(), 1);
        assert!(d.removed[0].contains("gone"));
        assert_eq!(d.changed.len(), 1);
        assert!(d.changed[0].contains("in 0.000s -> 1.000s"), "{}", d.changed[0]);
        assert_eq!(d.unchanged, 0);
    }

    #[test]
    fn classify_and_sanitize() {
        assert_eq!(classify(Path::new("x.ttf")), "font");
        assert_eq!(classify(Path::new("x.cube")), "lut");
        assert_eq!(classify(Path::new("x.srt")), "caption");
        assert_eq!(sanitize_basename("my clip (1).mp4"), "my-clip--1-.mp4");
        assert_eq!(slugify("\u{642}\u{628}\u{644} \u{627}\u{632} \u{62e}\u{631}\u{648}\u{62c}\u{6cc}"), "snapshot");
        assert_eq!(slugify("Before Export!"), "before-export");
    }
}
