//! APK static analyser (mr-scanner `core/apkanalyzer` equivalent:
//! `ApkStaticAnalyzer` + `AxmlParser` + `DexHeaderReader` +
//! `SignatureInspector`), native pure Rust, std-only, JSON only.
//!
//! Everything is parsed by hand so the scanner crate needs no new
//! dependency: ZIP central directory (+ ZIP64 sizes/offsets), raw
//! DEFLATE inflate for compressed entries, binary AndroidManifest.xml
//! (AXML string pools in UTF-8 and UTF-16, typed attribute values), a
//! plain-text manifest fallback, DEX headers and DEX string tables,
//! the APK Signing Block (v2/v3/v3.1 signer certificates), v1 JAR
//! signing (META-INF PKCS#7 certificates), and X.509 summaries via
//! the existing [`crate::tls::parse_certificate`].
//!
//! Safety: the analyser never executes, installs, or extracts to
//! disk. File size, entry count, per-entry and total decompressed
//! bytes are capped (zip-bomb guard); unsafe entry paths are
//! reported, never followed. Secret-looking strings are reported by
//! category and source with the value redacted; URLs are reported
//! with query/fragment stripped. Certificate *signature* chains are
//! not cryptographically verified (no crypto stack in this crate) —
//! `signature_verified` is always `false` and labelled, exactly like
//! the TLS inspector's chain-trust honesty rule.

use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

use crate::export::sha256_hex;
use crate::timeutil::now_unix;

pub const APK_SCHEMA: &str = "unified-scanner-apk/1";
pub const APK_METHOD: &str = "pure-Rust static analysis: ZIP/DEFLATE, binary AXML manifest, \
DEX header+string table, APK signing block v2/v3/v3.1, v1 PKCS#7 certificates; \
no execution, no extraction to disk, certificate signatures not cryptographically verified";

const MAX_FILE_BYTES: u64 = 512 * 1024 * 1024;
const MAX_ENTRIES: usize = 100_000;
const MAX_ENTRY_BYTES: u64 = 128 * 1024 * 1024;
const MAX_TOTAL_DECOMPRESSED: u64 = 512 * 1024 * 1024;
const MAX_DEX_STRINGS_SCANNED: usize = 200_000;
const MAX_URLS: usize = 200;
const MAX_STRING_HITS: usize = 200;

#[derive(Debug, Clone)]
pub struct ApkOptions {
    /// Clock for certificate expiry; injectable for tests.
    pub now_unix: i64,
    pub max_file_bytes: u64,
}

impl Default for ApkOptions {
    fn default() -> Self {
        ApkOptions { now_unix: now_unix(), max_file_bytes: MAX_FILE_BYTES }
    }
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct ManifestInfo {
    pub package: Option<String>,
    pub version_code: Option<i64>,
    pub version_name: Option<String>,
    pub compile_sdk_version: Option<i64>,
    pub min_sdk: Option<i64>,
    pub target_sdk: Option<i64>,
    pub max_sdk: Option<i64>,
    pub debuggable: Option<bool>,
    pub allow_backup: Option<bool>,
    pub uses_cleartext_traffic: Option<bool>,
    pub network_security_config: Option<String>,
    pub label: Option<String>,
    pub application_class: Option<String>,
    pub backup_agent: Option<String>,
    pub extract_native_libs: Option<bool>,
    pub request_legacy_external_storage: Option<bool>,
    pub uses_features: Vec<String>,
    /// `true` when the manifest was binary AXML (the real APK form).
    pub binary_axml: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct PermissionInfo {
    pub name: String,
    pub max_sdk_version: Option<i64>,
    /// Dangerous-permission group (location, sms, microphone, ...),
    /// `None` for normal/signature permissions.
    pub dangerous_group: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ComponentInfo {
    /// activity | activity-alias | service | receiver | provider
    pub kind: String,
    pub name: String,
    pub exported: Option<bool>,
    /// Exported after Android default rules (intent-filter / provider
    /// targetSdk defaults) are applied.
    pub exported_effective: bool,
    /// explicit | intent-filter-default | provider-default | not-exported
    pub exported_source: String,
    pub permission: Option<String>,
    pub read_permission: Option<String>,
    pub write_permission: Option<String>,
    pub authorities: Option<String>,
    pub enabled: Option<bool>,
    pub intent_actions: Vec<String>,
    pub intent_categories: Vec<String>,
    pub data_schemes: Vec<String>,
    pub data_hosts: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DexInfo {
    pub name: String,
    pub size: u64,
    pub version: Option<String>,
    pub valid_header: bool,
    pub error: Option<String>,
    pub string_ids: u32,
    pub type_ids: u32,
    pub proto_ids: u32,
    pub field_ids: u32,
    pub method_ids: u32,
    pub class_defs: u32,
    pub checksum_hex: Option<String>,
    pub signature_sha1_hex: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct NativeLib {
    pub path: String,
    pub abi: String,
    pub size: u64,
    /// ELF32 / ELF64 when the header could be read.
    pub elf_class: Option<String>,
    pub elf_machine: Option<u16>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ApkCertificate {
    /// v1-pkcs7 | signing-block-v2 | signing-block-v3 | signing-block-v3.1
    pub source: String,
    pub sha256_fingerprint: String,
    pub subject_cn: Option<String>,
    pub subject_org: Option<String>,
    pub issuer_cn: Option<String>,
    pub issuer_org: Option<String>,
    pub serial_hex: String,
    pub not_before_iso: String,
    pub not_after_iso: String,
    pub expired: bool,
    pub not_yet_valid: bool,
    pub self_signed: bool,
    pub debug_certificate: bool,
    pub signature_algorithm_oid: String,
    pub public_key_algorithm_oid: String,
    pub key_bits: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct SignatureInfo {
    pub v1_jar_signing: bool,
    pub v1_files: Vec<String>,
    pub v2: bool,
    pub v3: bool,
    pub v3_1: bool,
    /// Signing-block pair ids present, hex, in file order.
    pub signing_block_ids: Vec<String>,
    pub v3_min_sdk: Option<u32>,
    pub v3_max_sdk: Option<u32>,
    pub certificates: Vec<ApkCertificate>,
    pub unsigned: bool,
    /// Always false: structure is parsed, signatures are not
    /// cryptographically verified by this crate.
    pub signature_verified: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct EntryInfo {
    pub name: String,
    pub method: u16,
    pub compressed_size: u64,
    pub uncompressed_size: u64,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct EntrySummary {
    pub total: usize,
    pub total_compressed: u64,
    pub total_uncompressed: u64,
    pub by_category: BTreeMap<String, usize>,
    pub largest: Vec<EntryInfo>,
    pub duplicate_names: Vec<String>,
    pub unsafe_paths: Vec<String>,
    pub encrypted_entries: Vec<String>,
    pub unsupported_method_entries: Vec<String>,
    pub has_resources_arsc: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct StringHit {
    pub category: String,
    pub source: String,
    /// Redacted for secret categories; the matched indicator text
    /// (never a credential value) for code-indicator categories.
    pub evidence: String,
    pub count: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct ApkFinding {
    pub id: String,
    /// critical | high | medium | low | info
    pub severity: String,
    pub title: String,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ApkReport {
    pub schema: &'static str,
    pub file_name: String,
    pub file_size: u64,
    pub sha256: String,
    /// ZIP with a parseable AndroidManifest.xml at the root.
    pub is_apk: bool,
    pub manifest: Option<ManifestInfo>,
    pub manifest_error: Option<String>,
    pub permissions: Vec<PermissionInfo>,
    pub components: Vec<ComponentInfo>,
    pub dex_files: Vec<DexInfo>,
    pub abis: Vec<String>,
    pub native_libs: Vec<NativeLib>,
    pub signature: SignatureInfo,
    pub entries: EntrySummary,
    pub urls: Vec<String>,
    pub strings_of_interest: Vec<StringHit>,
    pub findings: Vec<ApkFinding>,
    pub warnings: Vec<String>,
    pub method: &'static str,
}

impl ApkReport {
    /// The single output format: JSON.
    pub fn to_json(&self) -> Result<String, String> {
        serde_json::to_string_pretty(self).map_err(|e| e.to_string())
    }
}

/// Analyse an APK file on disk (read-only, size-capped).
pub fn analyze_apk_path(path: &std::path::Path) -> Result<ApkReport, String> {
    analyze_apk_path_with_options(path, &ApkOptions::default())
}

pub fn analyze_apk_path_with_options(
    path: &std::path::Path,
    options: &ApkOptions,
) -> Result<ApkReport, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("apk: cannot stat {}: {e}", path.display()))?;
    if meta.len() > options.max_file_bytes {
        return Err(format!(
            "apk: file is {} bytes, over the {} byte analysis cap",
            meta.len(),
            options.max_file_bytes
        ));
    }
    let bytes = std::fs::read(path).map_err(|e| format!("apk: cannot read {}: {e}", path.display()))?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());
    analyze_apk_bytes(&name, &bytes, options)
}

/// Analyse APK bytes in memory. `Err` only when the input is not a
/// ZIP container at all or exceeds caps; a ZIP without a manifest is
/// reported (`is_apk: false`) rather than rejected.
pub fn analyze_apk_bytes(name: &str, bytes: &[u8], options: &ApkOptions) -> Result<ApkReport, String> {
    if bytes.len() as u64 > options.max_file_bytes {
        return Err(format!("apk: {} bytes over the {} byte analysis cap", bytes.len(), options.max_file_bytes));
    }
    let zip = parse_zip(bytes)?;
    let mut warnings: Vec<String> = Vec::new();
    let mut budget = MAX_TOTAL_DECOMPRESSED;
    let extract = |entry: &ZipEntry, cap: u64, budget: &mut u64, warnings: &mut Vec<String>| -> Option<Vec<u8>> {
        let cap = cap.min(*budget).min(MAX_ENTRY_BYTES);
        match extract_entry(bytes, entry, cap) {
            Ok(data) => {
                *budget = budget.saturating_sub(data.len() as u64);
                Some(data)
            }
            Err(e) => {
                warnings.push(format!("entry {}: {e}", entry.name));
                None
            }
        }
    };

    // ---- entry summary -------------------------------------------------
    let mut summary = EntrySummary { total: zip.entries.len(), ..Default::default() };
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for e in &zip.entries {
        summary.total_compressed += e.compressed_size;
        summary.total_uncompressed += e.uncompressed_size;
        *summary.by_category.entry(entry_category(&e.name).to_string()).or_insert(0) += 1;
        if !seen.insert(e.name.clone()) && !summary.duplicate_names.contains(&e.name) {
            summary.duplicate_names.push(e.name.clone());
        }
        if is_unsafe_path(&e.name) {
            summary.unsafe_paths.push(e.name.clone());
        }
        if e.flags & 0x1 != 0 {
            summary.encrypted_entries.push(e.name.clone());
        }
        if e.method != 0 && e.method != 8 {
            summary.unsupported_method_entries.push(format!("{} (method {})", e.name, e.method));
        }
        if e.name == "resources.arsc" {
            summary.has_resources_arsc = true;
        }
    }
    let mut largest: Vec<EntryInfo> = zip
        .entries
        .iter()
        .map(|e| EntryInfo {
            name: e.name.clone(),
            method: e.method,
            compressed_size: e.compressed_size,
            uncompressed_size: e.uncompressed_size,
        })
        .collect();
    largest.sort_by(|a, b| b.uncompressed_size.cmp(&a.uncompressed_size));
    largest.truncate(10);
    summary.largest = largest;

    let find = |want: &str| zip.entries.iter().find(|e| e.name == want);

    // ---- manifest ------------------------------------------------------
    let mut manifest: Option<ManifestInfo> = None;
    let mut manifest_error: Option<String> = None;
    let mut permissions: Vec<PermissionInfo> = Vec::new();
    let mut components: Vec<ComponentInfo> = Vec::new();
    match find("AndroidManifest.xml") {
        Some(entry) => match extract(entry, 32 * 1024 * 1024, &mut budget, &mut warnings) {
            Some(data) => match parse_manifest(&data) {
                Ok(parsed) => {
                    manifest = Some(parsed.manifest);
                    permissions = parsed.permissions;
                    components = parsed.components;
                }
                Err(e) => manifest_error = Some(e),
            },
            None => manifest_error = Some("AndroidManifest.xml could not be decompressed".into()),
        },
        None => manifest_error = Some("no AndroidManifest.xml at ZIP root".into()),
    }
    let is_apk = manifest.is_some();
    // Component exported defaults need targetSdk; resolve now.
    let target_sdk = manifest.as_ref().and_then(|m| m.target_sdk);
    for c in &mut components {
        resolve_exported(c, target_sdk);
    }

    // ---- DEX -----------------------------------------------------------
    let mut dex_files = Vec::new();
    let mut dex_strings: Vec<(String, String)> = Vec::new(); // (source, string)
    for entry in zip.entries.iter().filter(|e| is_dex_name(&e.name)) {
        match extract(entry, MAX_ENTRY_BYTES, &mut budget, &mut warnings) {
            Some(data) => {
                let (info, strings) = parse_dex(&entry.name, &data);
                for s in strings {
                    if dex_strings.len() < MAX_DEX_STRINGS_SCANNED {
                        dex_strings.push((entry.name.clone(), s));
                    }
                }
                dex_files.push(info);
            }
            None => dex_files.push(DexInfo {
                name: entry.name.clone(),
                size: entry.uncompressed_size,
                version: None,
                valid_header: false,
                error: Some("could not decompress".into()),
                string_ids: 0,
                type_ids: 0,
                proto_ids: 0,
                field_ids: 0,
                method_ids: 0,
                class_defs: 0,
                checksum_hex: None,
                signature_sha1_hex: None,
            }),
        }
    }
    dex_files.sort_by(|a, b| a.name.cmp(&b.name));

    // ---- native libs / ABIs -------------------------------------------
    let mut native_libs = Vec::new();
    let mut abi_set: BTreeSet<String> = BTreeSet::new();
    for entry in &zip.entries {
        if let Some(rest) = entry.name.strip_prefix("lib/") {
            if let Some((abi, file)) = rest.split_once('/') {
                if file.ends_with(".so") && !file.contains('/') {
                    abi_set.insert(abi.to_string());
                    let (elf_class, elf_machine) = if entry.uncompressed_size <= 64 * 1024 * 1024 {
                        match extract(entry, 64 * 1024 * 1024, &mut budget, &mut warnings) {
                            Some(data) => parse_elf_header(&data),
                            None => (None, None),
                        }
                    } else {
                        (None, None)
                    };
                    native_libs.push(NativeLib {
                        path: entry.name.clone(),
                        abi: abi.to_string(),
                        size: entry.uncompressed_size,
                        elf_class,
                        elf_machine,
                    });
                }
            }
        }
    }

    // ---- signature -----------------------------------------------------
    let signature = inspect_signature(bytes, &zip, options.now_unix, &mut budget, &mut warnings);

    // ---- strings of interest ------------------------------------------
    let mut scan_sources: Vec<(String, String)> = dex_strings;
    for entry in &zip.entries {
        let lower = entry.name.to_ascii_lowercase();
        let scannable = (lower.starts_with("assets/") || lower.starts_with("res/raw/"))
            && entry.uncompressed_size <= 2 * 1024 * 1024
            && !lower.ends_with(".png")
            && !lower.ends_with(".jpg")
            && !lower.ends_with(".so");
        if scannable {
            if let Some(data) = extract(entry, 2 * 1024 * 1024, &mut budget, &mut warnings) {
                for s in printable_strings(&data, 6) {
                    scan_sources.push((entry.name.clone(), s));
                }
            }
        }
    }
    let (urls, hits) = scan_strings(&scan_sources);

    // ---- findings ------------------------------------------------------
    let findings = build_findings(
        is_apk,
        manifest.as_ref(),
        &permissions,
        &components,
        &dex_files,
        &signature,
        &summary,
        &hits,
        &zip,
    );

    Ok(ApkReport {
        schema: APK_SCHEMA,
        file_name: name.to_string(),
        file_size: bytes.len() as u64,
        sha256: sha256_hex(bytes),
        is_apk,
        manifest,
        manifest_error,
        permissions,
        components,
        dex_files,
        abis: abi_set.into_iter().collect(),
        native_libs,
        signature,
        entries: summary,
        urls,
        strings_of_interest: hits,
        findings,
        warnings,
        method: APK_METHOD,
    })
}

fn entry_category(name: &str) -> &'static str {
    if name == "AndroidManifest.xml" {
        "manifest"
    } else if is_dex_name(name) {
        "dex"
    } else if name.starts_with("lib/") {
        "native-lib"
    } else if name.starts_with("res/") {
        "res"
    } else if name.starts_with("assets/") {
        "assets"
    } else if name.starts_with("META-INF/") {
        "meta-inf"
    } else if name == "resources.arsc" {
        "resources"
    } else if name.starts_with("kotlin/") {
        "kotlin"
    } else {
        "other"
    }
}

fn is_dex_name(name: &str) -> bool {
    // classes.dex, classes2.dex, ... at the root only.
    let Some(stem) = name.strip_suffix(".dex") else { return false };
    if stem == "classes" {
        return true;
    }
    stem.strip_prefix("classes")
        .map(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        .unwrap_or(false)
}

fn is_unsafe_path(name: &str) -> bool {
    name.starts_with('/')
        || name.starts_with('\\')
        || name.split('/').any(|p| p == "..")
        || name.contains('\\')
        || (name.len() > 2 && name.as_bytes()[1] == b':')
}

// ---------------------------------------------------------------- ZIP ---

#[derive(Debug, Clone)]
struct ZipEntry {
    name: String,
    method: u16,
    flags: u16,
    crc32: u32,
    compressed_size: u64,
    uncompressed_size: u64,
    local_offset: u64,
}

#[derive(Debug)]
struct ZipArchive {
    entries: Vec<ZipEntry>,
    central_dir_offset: u64,
}

fn u16le(b: &[u8], off: usize) -> Option<u16> {
    b.get(off..off + 2).map(|s| u16::from_le_bytes([s[0], s[1]]))
}
fn u32le(b: &[u8], off: usize) -> Option<u32> {
    b.get(off..off + 4).map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}
fn u64le(b: &[u8], off: usize) -> Option<u64> {
    b.get(off..off + 8).map(|s| u64::from_le_bytes(s.try_into().unwrap()))
}

fn parse_zip(bytes: &[u8]) -> Result<ZipArchive, String> {
    if bytes.len() < 22 {
        return Err("apk: too small to be a ZIP/APK".into());
    }
    // Find End Of Central Directory, honouring the comment length so a
    // signature inside a comment or entry data is not mistaken for it.
    let scan_start = bytes.len().saturating_sub(22 + 65_535);
    let mut eocd: Option<usize> = None;
    for i in (scan_start..=bytes.len() - 22).rev() {
        if u32le(bytes, i) == Some(0x0605_4b50) {
            let comment_len = u16le(bytes, i + 20).unwrap_or(0) as usize;
            if i + 22 + comment_len == bytes.len() {
                eocd = Some(i);
                break;
            }
        }
    }
    let eocd = eocd.ok_or("apk: no ZIP end-of-central-directory (not a ZIP/APK)")?;
    let mut total = u16le(bytes, eocd + 10).unwrap_or(0) as u64;
    let mut cd_size = u32le(bytes, eocd + 12).unwrap_or(0) as u64;
    let mut cd_offset = u32le(bytes, eocd + 16).unwrap_or(0) as u64;
    if total == 0xFFFF || cd_size == 0xFFFF_FFFF || cd_offset == 0xFFFF_FFFF {
        // ZIP64: locator (20 bytes) sits immediately before the EOCD.
        let loc = eocd.checked_sub(20).ok_or("apk: ZIP64 locator missing")?;
        if u32le(bytes, loc) != Some(0x0706_4b50) {
            return Err("apk: ZIP64 locator signature mismatch".into());
        }
        let rec_off = u64le(bytes, loc + 8).ok_or("apk: ZIP64 record offset unreadable")? as usize;
        if u32le(bytes, rec_off) != Some(0x0606_4b50) {
            return Err("apk: ZIP64 record signature mismatch".into());
        }
        total = u64le(bytes, rec_off + 32).ok_or("apk: ZIP64 entry count unreadable")?;
        cd_size = u64le(bytes, rec_off + 40).ok_or("apk: ZIP64 directory size unreadable")?;
        cd_offset = u64le(bytes, rec_off + 48).ok_or("apk: ZIP64 directory offset unreadable")?;
    }
    if total as usize > MAX_ENTRIES {
        return Err(format!("apk: {total} entries over the {MAX_ENTRIES} analysis cap"));
    }
    let cd_start = cd_offset as usize;
    let cd_end = cd_start
        .checked_add(cd_size as usize)
        .filter(|end| *end <= bytes.len())
        .ok_or("apk: central directory outside file")?;
    let mut entries = Vec::new();
    let mut pos = cd_start;
    while pos + 46 <= cd_end {
        if u32le(bytes, pos) != Some(0x0201_4b50) {
            return Err(format!("apk: bad central-directory signature at {pos}"));
        }
        let flags = u16le(bytes, pos + 8).unwrap_or(0);
        let method = u16le(bytes, pos + 10).unwrap_or(0);
        let crc32 = u32le(bytes, pos + 16).unwrap_or(0);
        let mut compressed = u32le(bytes, pos + 20).unwrap_or(0) as u64;
        let mut uncompressed = u32le(bytes, pos + 24).unwrap_or(0) as u64;
        let name_len = u16le(bytes, pos + 28).unwrap_or(0) as usize;
        let extra_len = u16le(bytes, pos + 30).unwrap_or(0) as usize;
        let comment_len = u16le(bytes, pos + 32).unwrap_or(0) as usize;
        let mut local_offset = u32le(bytes, pos + 42).unwrap_or(0) as u64;
        let name_start = pos + 46;
        let name_bytes = bytes
            .get(name_start..name_start + name_len)
            .ok_or("apk: central-directory name outside file")?;
        let name = String::from_utf8_lossy(name_bytes).into_owned();
        // ZIP64 extra field (0x0001): values appear, in order, only
        // for fields holding the 0xFFFFFFFF sentinel.
        let extra_start = name_start + name_len;
        if let Some(extra) = bytes.get(extra_start..extra_start + extra_len) {
            let mut p = 0usize;
            while p + 4 <= extra.len() {
                let id = u16le(extra, p).unwrap_or(0);
                let len = u16le(extra, p + 2).unwrap_or(0) as usize;
                let body = extra.get(p + 4..p + 4 + len).unwrap_or(&[]);
                if id == 0x0001 {
                    let mut q = 0usize;
                    let mut take = |slot: &mut u64| {
                        if *slot == 0xFFFF_FFFF {
                            if let Some(v) = u64le(body, q) {
                                *slot = v;
                            }
                            q += 8;
                        }
                    };
                    take(&mut uncompressed);
                    take(&mut compressed);
                    take(&mut local_offset);
                }
                p += 4 + len;
            }
        }
        entries.push(ZipEntry { name, method, flags, crc32, compressed_size: compressed, uncompressed_size: uncompressed, local_offset });
        pos = extra_start + extra_len + comment_len;
    }
    if entries.len() as u64 != total {
        // Tolerate a lying EOCD count only when the directory itself
        // parsed cleanly; surface it via the count mismatch warning
        // path in findings (duplicate/unsafe lists stay accurate).
        if entries.is_empty() && total > 0 {
            return Err("apk: central directory empty but EOCD claims entries".into());
        }
    }
    Ok(ZipArchive { entries, central_dir_offset: cd_offset })
}

fn extract_entry(bytes: &[u8], entry: &ZipEntry, cap: u64) -> Result<Vec<u8>, String> {
    if entry.flags & 0x1 != 0 {
        return Err("encrypted entry, not decompressed".into());
    }
    if entry.uncompressed_size > cap {
        return Err(format!("uncompressed size {} over cap {cap}", entry.uncompressed_size));
    }
    let local = entry.local_offset as usize;
    if u32le(bytes, local) != Some(0x0403_4b50) {
        return Err("bad local header signature".into());
    }
    let name_len = u16le(bytes, local + 26).ok_or("truncated local header")? as usize;
    let extra_len = u16le(bytes, local + 28).ok_or("truncated local header")? as usize;
    let data_start = local + 30 + name_len + extra_len;
    let data_end = data_start
        .checked_add(entry.compressed_size as usize)
        .filter(|end| *end <= bytes.len())
        .ok_or("entry data outside file")?;
    let raw = &bytes[data_start..data_end];
    let data = match entry.method {
        0 => raw.to_vec(),
        8 => inflate(raw, entry.uncompressed_size as usize)?,
        m => return Err(format!("unsupported compression method {m}")),
    };
    if data.len() as u64 != entry.uncompressed_size {
        return Err(format!(
            "size mismatch: header {} bytes, decompressed {}",
            entry.uncompressed_size,
            data.len()
        ));
    }
    if crc32(&data) != entry.crc32 {
        return Err("CRC-32 mismatch (corrupt or tampered entry)".into());
    }
    Ok(data)
}

pub(crate) fn crc32(data: &[u8]) -> u32 {
    let mut table = [0u32; 256];
    for (i, slot) in table.iter_mut().enumerate() {
        let mut c = i as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
        }
        *slot = c;
    }
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc = table[((crc ^ b as u32) & 0xFF) as usize] ^ (crc >> 8);
    }
    crc ^ 0xFFFF_FFFF
}

// ------------------------------------------------------------- inflate ---

struct BitReader<'a> {
    data: &'a [u8],
    pos: usize,
    bit_buf: u32,
    bit_len: u32,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        BitReader { data, pos: 0, bit_buf: 0, bit_len: 0 }
    }
    fn bits(&mut self, count: u32) -> Result<u32, String> {
        while self.bit_len < count {
            let byte = *self.data.get(self.pos).ok_or("inflate: truncated stream")?;
            self.pos += 1;
            self.bit_buf |= (byte as u32) << self.bit_len;
            self.bit_len += 8;
        }
        let value = self.bit_buf & ((1u32 << count) - 1);
        self.bit_buf >>= count;
        self.bit_len -= count;
        Ok(value)
    }
    fn align_byte(&mut self) {
        let drop = self.bit_len % 8;
        self.bit_buf >>= drop;
        self.bit_len -= drop;
    }
}

struct Huffman {
    /// (code, length) -> symbol, canonical codes stored MSB-first.
    counts: [u16; 16],
    symbols: Vec<u16>,
}

impl Huffman {
    fn new(lengths: &[u8]) -> Result<Huffman, String> {
        let mut counts = [0u16; 16];
        for &len in lengths {
            if len > 15 {
                return Err("inflate: code length over 15".into());
            }
            counts[len as usize] += 1;
        }
        counts[0] = 0;
        // Reject over-subscribed / incomplete codes (single-code
        // special case allowed by RFC 1951 practice).
        let mut left: i32 = 1;
        for len in 1..16 {
            left <<= 1;
            left -= counts[len] as i32;
            if left < 0 {
                return Err("inflate: over-subscribed Huffman code".into());
            }
        }
        let total: usize = counts.iter().map(|c| *c as usize).sum();
        if total == 0 {
            return Err("inflate: empty Huffman code".into());
        }
        // Incomplete codes are legal in practice (the fixed distance
        // code is 30 of 32 five-bit codes; dynamic blocks often emit
        // a single distance code). Decoding an unassigned path errors
        // in `decode`, so completeness is not enforced here.
        let _ = left;
        let mut offsets = [0u16; 16];
        for len in 1..15 {
            offsets[len + 1] = offsets[len] + counts[len];
        }
        let mut symbols = vec![0u16; total];
        for (sym, &len) in lengths.iter().enumerate() {
            if len != 0 {
                symbols[offsets[len as usize] as usize] = sym as u16;
                offsets[len as usize] += 1;
            }
        }
        Ok(Huffman { counts, symbols })
    }

    fn decode(&self, reader: &mut BitReader) -> Result<u16, String> {
        let mut code: i32 = 0;
        let mut first: i32 = 0;
        let mut index: i32 = 0;
        for len in 1..16 {
            code |= reader.bits(1)? as i32;
            let count = self.counts[len] as i32;
            if code - first < count {
                return Ok(self.symbols[(index + (code - first)) as usize]);
            }
            index += count;
            first = (first + count) << 1;
            code <<= 1;
        }
        Err("inflate: invalid Huffman code".into())
    }
}

const LENGTH_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115,
    131, 163, 195, 227, 258,
];
const LENGTH_EXTRA: [u32; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const DIST_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025,
    1537, 2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u32; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12,
    13, 13,
];

/// Raw DEFLATE (RFC 1951) inflate with a hard output cap.
fn inflate(data: &[u8], expected: usize) -> Result<Vec<u8>, String> {
    let mut reader = BitReader::new(data);
    let mut out: Vec<u8> = Vec::with_capacity(expected.min(1 << 20));
    loop {
        let final_block = reader.bits(1)? == 1;
        let block_type = reader.bits(2)?;
        match block_type {
            0 => {
                reader.align_byte();
                // Stored: LEN/NLEN follow at a byte boundary. The bit
                // buffer may already hold whole bytes; drain via bits.
                let len = reader.bits(16)? as usize;
                let nlen = reader.bits(16)? as usize;
                if len != (!nlen & 0xFFFF) {
                    return Err("inflate: stored block LEN/NLEN mismatch".into());
                }
                if out.len() + len > expected {
                    return Err("inflate: output over expected size".into());
                }
                for _ in 0..len {
                    out.push(reader.bits(8)? as u8);
                }
            }
            1 | 2 => {
                let (lit, dist) = if block_type == 1 {
                    let mut lit_lengths = [0u8; 288];
                    for (i, slot) in lit_lengths.iter_mut().enumerate() {
                        *slot = match i {
                            0..=143 => 8,
                            144..=255 => 9,
                            256..=279 => 7,
                            _ => 8,
                        };
                    }
                    (Huffman::new(&lit_lengths)?, Huffman::new(&[5u8; 30])?)
                } else {
                    let hlit = reader.bits(5)? as usize + 257;
                    let hdist = reader.bits(5)? as usize + 1;
                    let hclen = reader.bits(4)? as usize + 4;
                    const ORDER: [usize; 19] =
                        [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];
                    let mut code_lengths = [0u8; 19];
                    for &idx in ORDER.iter().take(hclen) {
                        code_lengths[idx] = reader.bits(3)? as u8;
                    }
                    let code_huff = Huffman::new(&code_lengths)?;
                    let total = hlit + hdist;
                    let mut lengths = vec![0u8; total];
                    let mut i = 0usize;
                    while i < total {
                        let sym = code_huff.decode(&mut reader)?;
                        match sym {
                            0..=15 => {
                                lengths[i] = sym as u8;
                                i += 1;
                            }
                            16 => {
                                if i == 0 {
                                    return Err("inflate: repeat with no previous length".into());
                                }
                                let prev = lengths[i - 1];
                                let repeat = reader.bits(2)? as usize + 3;
                                if i + repeat > total {
                                    return Err("inflate: code-length repeat overflow".into());
                                }
                                for _ in 0..repeat {
                                    lengths[i] = prev;
                                    i += 1;
                                }
                            }
                            17 => {
                                let repeat = reader.bits(3)? as usize + 3;
                                if i + repeat > total {
                                    return Err("inflate: code-length repeat overflow".into());
                                }
                                i += repeat;
                            }
                            18 => {
                                let repeat = reader.bits(7)? as usize + 11;
                                if i + repeat > total {
                                    return Err("inflate: code-length repeat overflow".into());
                                }
                                i += repeat;
                            }
                            _ => return Err("inflate: bad code-length symbol".into()),
                        }
                    }
                    if lengths[256] == 0 {
                        return Err("inflate: missing end-of-block code".into());
                    }
                    (
                        Huffman::new(&lengths[..hlit])?,
                        Huffman::new(&lengths[hlit..])?,
                    )
                };
                loop {
                    let sym = lit.decode(&mut reader)?;
                    match sym {
                        0..=255 => {
                            if out.len() >= expected {
                                return Err("inflate: output over expected size".into());
                            }
                            out.push(sym as u8);
                        }
                        256 => break,
                        257..=285 => {
                            let idx = (sym - 257) as usize;
                            let length = LENGTH_BASE[idx] as usize
                                + reader.bits(LENGTH_EXTRA[idx])? as usize;
                            let dist_sym = dist.decode(&mut reader)? as usize;
                            if dist_sym >= 30 {
                                return Err("inflate: invalid distance symbol".into());
                            }
                            let distance = DIST_BASE[dist_sym] as usize
                                + reader.bits(DIST_EXTRA[dist_sym])? as usize;
                            if distance > out.len() {
                                return Err("inflate: distance before output start".into());
                            }
                            if out.len() + length > expected {
                                return Err("inflate: output over expected size".into());
                            }
                            let start = out.len() - distance;
                            for j in 0..length {
                                let b = out[start + j];
                                out.push(b);
                            }
                        }
                        _ => return Err("inflate: invalid literal/length symbol".into()),
                    }
                }
            }
            _ => return Err("inflate: reserved block type".into()),
        }
        if final_block {
            break;
        }
    }
    Ok(out)
}

// ------------------------------------------------------------ manifest ---

struct ParsedManifest {
    manifest: ManifestInfo,
    permissions: Vec<PermissionInfo>,
    components: Vec<ComponentInfo>,
}

fn dangerous_group(permission: &str) -> Option<&'static str> {
    let short = permission.rsplit('.').next().unwrap_or(permission);
    Some(match short {
        "ACCESS_FINE_LOCATION" | "ACCESS_COARSE_LOCATION" | "ACCESS_BACKGROUND_LOCATION" => "location",
        "RECORD_AUDIO" => "microphone",
        "CAMERA" => "camera",
        "SEND_SMS" | "RECEIVE_SMS" | "READ_SMS" | "RECEIVE_MMS" | "RECEIVE_WAP_PUSH" => "sms",
        "READ_CONTACTS" | "WRITE_CONTACTS" | "GET_ACCOUNTS" => "contacts",
        "READ_CALL_LOG" | "WRITE_CALL_LOG" | "PROCESS_OUTGOING_CALLS" | "CALL_PHONE"
        | "READ_PHONE_STATE" | "READ_PHONE_NUMBERS" | "ANSWER_PHONE_CALLS" | "USE_SIP" => "phone",
        "READ_EXTERNAL_STORAGE" | "WRITE_EXTERNAL_STORAGE" | "MANAGE_EXTERNAL_STORAGE"
        | "READ_MEDIA_IMAGES" | "READ_MEDIA_VIDEO" | "READ_MEDIA_AUDIO" => "storage",
        "BODY_SENSORS" | "ACTIVITY_RECOGNITION" => "sensors",
        "READ_CALENDAR" | "WRITE_CALENDAR" => "calendar",
        "POST_NOTIFICATIONS" => "notifications",
        "BLUETOOTH_CONNECT" | "BLUETOOTH_SCAN" | "BLUETOOTH_ADVERTISE" | "NEARBY_WIFI_DEVICES"
        | "UWB_RANGING" => "nearby-devices",
        _ => return None,
    })
}

/// Attribute bag shared by the AXML and text manifest parsers.
type Attrs = Vec<(String, AttrValue)>;

#[derive(Debug, Clone)]
enum AttrValue {
    Str(String),
    Int(i64),
    Bool(bool),
    /// Resource reference `@0x7f...`; the id is kept, not resolved
    /// (resources.arsc resolution is out of scope and labelled).
    Ref(u32),
}

impl AttrValue {
    fn as_str(&self) -> Option<String> {
        match self {
            AttrValue::Str(s) => Some(s.clone()),
            AttrValue::Int(i) => Some(i.to_string()),
            AttrValue::Bool(b) => Some(b.to_string()),
            AttrValue::Ref(id) => Some(format!("@{id:#010x}")),
        }
    }
    fn as_int(&self) -> Option<i64> {
        match self {
            AttrValue::Int(i) => Some(*i),
            AttrValue::Str(s) => s.parse().ok(),
            _ => None,
        }
    }
    fn as_bool(&self) -> Option<bool> {
        match self {
            AttrValue::Bool(b) => Some(*b),
            AttrValue::Int(i) => Some(*i != 0),
            AttrValue::Str(s) => match s.as_str() {
                "true" => Some(true),
                "false" => Some(false),
                _ => None,
            },
            AttrValue::Ref(_) => None,
        }
    }
}

fn attr<'a>(attrs: &'a Attrs, name: &str) -> Option<&'a AttrValue> {
    attrs.iter().find(|(n, _)| n == name).map(|(_, v)| v)
}

struct ManifestBuilder {
    manifest: ManifestInfo,
    permissions: Vec<PermissionInfo>,
    components: Vec<ComponentInfo>,
    /// Stack frames: (element, component index if this frame is one,
    /// inside intent-filter of that component).
    stack: Vec<(String, Option<usize>, bool)>,
}

impl ManifestBuilder {
    fn new(binary: bool) -> Self {
        ManifestBuilder {
            manifest: ManifestInfo { binary_axml: binary, ..Default::default() },
            permissions: Vec::new(),
            components: Vec::new(),
            stack: Vec::new(),
        }
    }

    fn start(&mut self, element: &str, attrs: &Attrs) {
        let mut component_idx: Option<usize> = None;
        let mut in_filter = self.stack.last().map(|(_, _, f)| *f).unwrap_or(false);
        match element {
            "manifest" => {
                self.manifest.package = attr(attrs, "package").and_then(|v| v.as_str());
                self.manifest.version_code = attr(attrs, "versionCode").and_then(|v| v.as_int());
                self.manifest.version_name = attr(attrs, "versionName").and_then(|v| v.as_str());
                self.manifest.compile_sdk_version =
                    attr(attrs, "compileSdkVersion").and_then(|v| v.as_int());
            }
            "uses-sdk" => {
                self.manifest.min_sdk = attr(attrs, "minSdkVersion").and_then(|v| v.as_int());
                self.manifest.target_sdk = attr(attrs, "targetSdkVersion").and_then(|v| v.as_int());
                self.manifest.max_sdk = attr(attrs, "maxSdkVersion").and_then(|v| v.as_int());
            }
            "uses-permission" | "uses-permission-sdk-23" | "uses-permission-sdk-m" => {
                if let Some(name) = attr(attrs, "name").and_then(|v| v.as_str()) {
                    self.permissions.push(PermissionInfo {
                        dangerous_group: dangerous_group(&name).map(str::to_string),
                        name,
                        max_sdk_version: attr(attrs, "maxSdkVersion").and_then(|v| v.as_int()),
                    });
                }
            }
            "uses-feature" => {
                if let Some(name) = attr(attrs, "name").and_then(|v| v.as_str()) {
                    self.manifest.uses_features.push(name);
                }
            }
            "application" => {
                self.manifest.debuggable = attr(attrs, "debuggable").and_then(|v| v.as_bool());
                self.manifest.allow_backup = attr(attrs, "allowBackup").and_then(|v| v.as_bool());
                self.manifest.uses_cleartext_traffic =
                    attr(attrs, "usesCleartextTraffic").and_then(|v| v.as_bool());
                self.manifest.network_security_config =
                    attr(attrs, "networkSecurityConfig").and_then(|v| v.as_str());
                self.manifest.label = attr(attrs, "label").and_then(|v| v.as_str());
                self.manifest.application_class = attr(attrs, "name").and_then(|v| v.as_str());
                self.manifest.backup_agent = attr(attrs, "backupAgent").and_then(|v| v.as_str());
                self.manifest.extract_native_libs =
                    attr(attrs, "extractNativeLibs").and_then(|v| v.as_bool());
                self.manifest.request_legacy_external_storage =
                    attr(attrs, "requestLegacyExternalStorage").and_then(|v| v.as_bool());
            }
            "activity" | "activity-alias" | "service" | "receiver" | "provider" => {
                let raw_name = attr(attrs, "name").and_then(|v| v.as_str()).unwrap_or_default();
                let name = normalize_component_name(&raw_name, self.manifest.package.as_deref());
                self.components.push(ComponentInfo {
                    kind: element.to_string(),
                    name,
                    exported: attr(attrs, "exported").and_then(|v| v.as_bool()),
                    exported_effective: false,
                    exported_source: "not-exported".into(),
                    permission: attr(attrs, "permission").and_then(|v| v.as_str()),
                    read_permission: attr(attrs, "readPermission").and_then(|v| v.as_str()),
                    write_permission: attr(attrs, "writePermission").and_then(|v| v.as_str()),
                    authorities: attr(attrs, "authorities").and_then(|v| v.as_str()),
                    enabled: attr(attrs, "enabled").and_then(|v| v.as_bool()),
                    intent_actions: Vec::new(),
                    intent_categories: Vec::new(),
                    data_schemes: Vec::new(),
                    data_hosts: Vec::new(),
                });
                component_idx = Some(self.components.len() - 1);
                in_filter = false;
            }
            "intent-filter" => {
                in_filter = true;
            }
            "action" | "category" | "data" if in_filter => {
                if let Some(idx) = self.current_component() {
                    let c = &mut self.components[idx];
                    match element {
                        "action" => {
                            if let Some(v) = attr(attrs, "name").and_then(|v| v.as_str()) {
                                c.intent_actions.push(v);
                            }
                        }
                        "category" => {
                            if let Some(v) = attr(attrs, "name").and_then(|v| v.as_str()) {
                                c.intent_categories.push(v);
                            }
                        }
                        _ => {
                            if let Some(v) = attr(attrs, "scheme").and_then(|v| v.as_str()) {
                                c.data_schemes.push(v);
                            }
                            if let Some(v) = attr(attrs, "host").and_then(|v| v.as_str()) {
                                c.data_hosts.push(v);
                            }
                        }
                    }
                }
            }
            _ => {}
        }
        self.stack.push((element.to_string(), component_idx, in_filter));
    }

    fn current_component(&self) -> Option<usize> {
        self.stack.iter().rev().find_map(|(_, idx, _)| *idx)
    }

    fn end(&mut self, element: &str) {
        if let Some(pos) = self.stack.iter().rposition(|(n, _, _)| n == element) {
            self.stack.truncate(pos);
        }
    }

    fn finish(self) -> ParsedManifest {
        ParsedManifest {
            manifest: self.manifest,
            permissions: self.permissions,
            components: self.components,
        }
    }
}

fn normalize_component_name(name: &str, package: Option<&str>) -> String {
    match package {
        Some(pkg) if name.starts_with('.') => format!("{pkg}{name}"),
        Some(pkg) if !name.contains('.') && !name.is_empty() => format!("{pkg}.{name}"),
        _ => name.to_string(),
    }
}

fn resolve_exported(c: &mut ComponentInfo, target_sdk: Option<i64>) {
    if let Some(explicit) = c.exported {
        c.exported_effective = explicit;
        c.exported_source = "explicit".into();
    } else if c.kind == "provider" {
        // Providers default exported only for targetSdk <= 16.
        let exported = target_sdk.map(|t| t <= 16).unwrap_or(false);
        c.exported_effective = exported;
        c.exported_source = if exported { "provider-default".into() } else { "not-exported".into() };
    } else if !c.intent_actions.is_empty() {
        // Pre-Android-12 default; on targetSdk >= 31 the attribute is
        // mandatory and its absence is itself a finding.
        c.exported_effective = true;
        c.exported_source = "intent-filter-default".into();
    } else {
        c.exported_effective = false;
        c.exported_source = "not-exported".into();
    }
}

fn parse_manifest(data: &[u8]) -> Result<ParsedManifest, String> {
    // Binary AXML starts with RES_XML_TYPE (0x0003) + header size 8.
    if data.len() >= 8 && u16le(data, 0) == Some(0x0003) {
        parse_axml(data)
    } else {
        let text = String::from_utf8_lossy(data);
        if text.contains("<manifest") {
            parse_text_manifest(&text)
        } else {
            Err("AndroidManifest.xml is neither binary AXML nor text XML".into())
        }
    }
}

fn parse_axml(data: &[u8]) -> Result<ParsedManifest, String> {
    let total = u32le(data, 4).ok_or("axml: truncated header")? as usize;
    let limit = total.min(data.len());
    let mut strings: Vec<String> = Vec::new();
    let mut builder = ManifestBuilder::new(true);
    let mut pos = 8usize; // after file header chunk header
    while pos + 8 <= limit {
        let chunk_type = u16le(data, pos).unwrap_or(0);
        let _header_size = u16le(data, pos + 2).unwrap_or(0) as usize;
        let chunk_size = u32le(data, pos + 4).unwrap_or(0) as usize;
        if chunk_size < 8 || pos + chunk_size > limit + 8 {
            return Err(format!("axml: bad chunk size {chunk_size} at {pos}"));
        }
        let chunk_end = (pos + chunk_size).min(limit);
        match chunk_type {
            0x0001 => {
                strings = parse_string_pool(&data[pos..chunk_end])?;
            }
            0x0102 => {
                // Start element.
                let name_idx = u32le(data, pos + 20).ok_or("axml: truncated start element")?;
                let element = pool_str(&strings, name_idx).to_string();
                let attr_start = u16le(data, pos + 24).unwrap_or(0) as usize;
                let attr_size = u16le(data, pos + 26).unwrap_or(20) as usize;
                let attr_count = u16le(data, pos + 28).unwrap_or(0) as usize;
                let mut attrs: Attrs = Vec::new();
                for i in 0..attr_count {
                    let a = pos + 16 + attr_start + i * attr_size.max(20);
                    if a + 20 > chunk_end {
                        break;
                    }
                    let attr_name_idx = u32le(data, a + 4).unwrap_or(0xFFFF_FFFF);
                    let raw_idx = u32le(data, a + 8).unwrap_or(0xFFFF_FFFF);
                    let data_type = data.get(a + 15).copied().unwrap_or(0);
                    let value = u32le(data, a + 16).unwrap_or(0);
                    let name = pool_str(&strings, attr_name_idx).to_string();
                    if name.is_empty() {
                        continue;
                    }
                    let parsed = if raw_idx != 0xFFFF_FFFF {
                        AttrValue::Str(pool_str(&strings, raw_idx).to_string())
                    } else {
                        match data_type {
                            0x03 => AttrValue::Str(pool_str(&strings, value).to_string()),
                            0x10 | 0x11 => AttrValue::Int(value as i32 as i64),
                            0x12 => AttrValue::Bool(value != 0),
                            0x01 | 0x02 => AttrValue::Ref(value),
                            0x04 => AttrValue::Str(f32::from_bits(value).to_string()),
                            _ => AttrValue::Int(value as i32 as i64),
                        }
                    };
                    attrs.push((name, parsed));
                }
                builder.start(&element, &attrs);
            }
            0x0103 => {
                let name_idx = u32le(data, pos + 20).unwrap_or(0xFFFF_FFFF);
                let element = pool_str(&strings, name_idx).to_string();
                builder.end(&element);
            }
            _ => {} // namespace, resource map, text: not needed here
        }
        if chunk_size == 0 {
            break;
        }
        pos += chunk_size;
    }
    let parsed = builder.finish();
    if parsed.manifest.package.is_none() && parsed.components.is_empty() && parsed.permissions.is_empty() {
        return Err("axml: no manifest content decoded".into());
    }
    Ok(parsed)
}

fn pool_str<'a>(strings: &'a [String], idx: u32) -> &'a str {
    if idx == 0xFFFF_FFFF {
        ""
    } else {
        strings.get(idx as usize).map(String::as_str).unwrap_or("")
    }
}

fn parse_string_pool(chunk: &[u8]) -> Result<Vec<String>, String> {
    if chunk.len() < 28 {
        return Err("axml: truncated string pool".into());
    }
    let count = u32le(chunk, 8).unwrap_or(0) as usize;
    let flags = u32le(chunk, 16).unwrap_or(0);
    let strings_start = u32le(chunk, 20).unwrap_or(0) as usize;
    let utf8 = flags & 0x100 != 0;
    if count > 1_000_000 {
        return Err("axml: string pool count over cap".into());
    }
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let offset = u32le(chunk, 28 + i * 4).ok_or("axml: string offset table truncated")? as usize;
        let start = strings_start + offset;
        let s = if utf8 {
            read_axml_utf8(chunk, start)
        } else {
            read_axml_utf16(chunk, start)
        };
        out.push(s.unwrap_or_default());
    }
    Ok(out)
}

fn read_axml_utf8(chunk: &[u8], mut pos: usize) -> Option<String> {
    // Two length prefixes (UTF-16 length, then UTF-8 length), each
    // 1 byte, or 2 when the high bit is set.
    for _ in 0..2 {
        let first = *chunk.get(pos)?;
        pos += 1;
        if first & 0x80 != 0 {
            pos += 1;
        }
    }
    let end = chunk[pos..].iter().position(|b| *b == 0)? + pos;
    Some(String::from_utf8_lossy(&chunk[pos..end]).into_owned())
}

fn read_axml_utf16(chunk: &[u8], mut pos: usize) -> Option<String> {
    let first = u16le(chunk, pos)? as usize;
    pos += 2;
    let len = if first & 0x8000 != 0 {
        let second = u16le(chunk, pos)? as usize;
        pos += 2;
        ((first & 0x7FFF) << 16) | second
    } else {
        first
    };
    if len > 1_000_000 {
        return None;
    }
    let mut units = Vec::with_capacity(len);
    for i in 0..len {
        units.push(u16le(chunk, pos + i * 2)?);
    }
    Some(String::from_utf16_lossy(&units))
}

/// Minimal text-XML manifest reader (attribute scan only; used for
/// non-binary manifests, never as a general XML parser).
fn parse_text_manifest(text: &str) -> Result<ParsedManifest, String> {
    let mut builder = ManifestBuilder::new(false);
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] != b'<' {
            i += 1;
            continue;
        }
        let Some(end) = text[i..].find('>') else { break };
        let tag = &text[i + 1..i + end];
        i += end + 1;
        let tag = tag.trim();
        if tag.starts_with('?') || tag.starts_with('!') {
            continue;
        }
        if let Some(rest) = tag.strip_prefix('/') {
            builder.end(rest.trim());
            continue;
        }
        let self_closing = tag.ends_with('/');
        let tag = tag.trim_end_matches('/');
        let mut parts = tag.splitn(2, char::is_whitespace);
        let element = parts.next().unwrap_or("").trim();
        if element.is_empty() {
            continue;
        }
        let attr_text = parts.next().unwrap_or("");
        let mut attrs: Attrs = Vec::new();
        let mut rest = attr_text;
        while let Some(eq) = rest.find('=') {
            let name = rest[..eq].split_whitespace().last().unwrap_or("");
            let name = name.rsplit(':').next().unwrap_or(name);
            let after = rest[eq + 1..].trim_start();
            let quote = after.chars().next().unwrap_or('"');
            if quote != '"' && quote != '\'' {
                break;
            }
            let Some(close) = after[1..].find(quote) else { break };
            let value = &after[1..1 + close];
            attrs.push((name.to_string(), AttrValue::Str(value.to_string())));
            rest = &after[1 + close + 1..];
        }
        builder.start(element, &attrs);
        if self_closing {
            builder.end(element);
        }
    }
    let parsed = builder.finish();
    if parsed.manifest.package.is_none() {
        return Err("text manifest: no package attribute".into());
    }
    Ok(parsed)
}

// ----------------------------------------------------------------- DEX ---

fn parse_dex(name: &str, data: &[u8]) -> (DexInfo, Vec<String>) {
    let mut info = DexInfo {
        name: name.to_string(),
        size: data.len() as u64,
        version: None,
        valid_header: false,
        error: None,
        string_ids: 0,
        type_ids: 0,
        proto_ids: 0,
        field_ids: 0,
        method_ids: 0,
        class_defs: 0,
        checksum_hex: None,
        signature_sha1_hex: None,
    };
    if data.len() < 112 || &data[0..4] != b"dex\n" {
        info.error = Some("bad DEX magic".into());
        return (info, Vec::new());
    }
    info.version = Some(String::from_utf8_lossy(&data[4..7]).into_owned());
    info.checksum_hex = u32le(data, 8).map(|v| format!("{v:08x}"));
    info.signature_sha1_hex = Some(data[12..32].iter().map(|b| format!("{b:02x}")).collect());
    let file_size = u32le(data, 32).unwrap_or(0) as usize;
    let header_size = u32le(data, 36).unwrap_or(0);
    let endian = u32le(data, 40).unwrap_or(0);
    let count = |off: usize| u32le(data, off).unwrap_or(0);
    info.string_ids = count(56);
    info.type_ids = count(64);
    info.proto_ids = count(72);
    info.field_ids = count(80);
    info.method_ids = count(88);
    info.class_defs = count(96);
    if header_size != 112 {
        info.error = Some(format!("unexpected DEX header size {header_size}"));
        return (info, Vec::new());
    }
    if endian != 0x1234_5678 {
        info.error = Some(format!("unexpected DEX endian tag {endian:#x}"));
        return (info, Vec::new());
    }
    if file_size != data.len() {
        info.error = Some(format!("DEX file_size {file_size} != entry size {}", data.len()));
        // Counts are still reported; strings are not trusted.
        return (info, Vec::new());
    }
    info.valid_header = true;
    // String table: string_ids[i] is an offset to (uleb128 length,
    // MUTF-8 bytes, NUL). Bounded and lossy by design.
    let strings_off = u32le(data, 60).unwrap_or(0) as usize;
    let mut strings = Vec::new();
    let scan = (info.string_ids as usize).min(MAX_DEX_STRINGS_SCANNED);
    for i in 0..scan {
        let Some(off) = u32le(data, strings_off + i * 4).map(|v| v as usize) else { break };
        if let Some(s) = read_dex_string(data, off) {
            if s.len() >= 4 && s.len() <= 1024 {
                strings.push(s);
            }
        }
    }
    (info, strings)
}

fn read_dex_string(data: &[u8], mut pos: usize) -> Option<String> {
    // uleb128 UTF-16 length (value not needed beyond skipping).
    for _ in 0..5 {
        let b = *data.get(pos)?;
        pos += 1;
        if b & 0x80 == 0 {
            break;
        }
    }
    let end = data[pos..].iter().position(|b| *b == 0)? + pos;
    if end - pos > 4096 {
        return None;
    }
    Some(String::from_utf8_lossy(&data[pos..end]).into_owned())
}

fn parse_elf_header(data: &[u8]) -> (Option<String>, Option<u16>) {
    if data.len() < 20 || &data[0..4] != b"\x7fELF" {
        return (None, None);
    }
    let class = match data[4] {
        1 => Some("ELF32".to_string()),
        2 => Some("ELF64".to_string()),
        _ => None,
    };
    let machine = if data[5] == 2 {
        // big-endian
        Some(u16::from_be_bytes([data[18], data[19]]))
    } else {
        u16le(data, 18)
    };
    (class, machine)
}

// ------------------------------------------------------------- signing ---

fn cert_summary(source: &str, der: &[u8], now: i64) -> Option<ApkCertificate> {
    let info = crate::tls::parse_certificate(der).ok()?;
    let debug = info.subject_cn.as_deref() == Some("Android Debug")
        || info.issuer_cn.as_deref() == Some("Android Debug");
    Some(ApkCertificate {
        source: source.to_string(),
        sha256_fingerprint: sha256_hex(der),
        subject_cn: info.subject_cn,
        subject_org: info.subject_org,
        issuer_cn: info.issuer_cn,
        issuer_org: info.issuer_org,
        serial_hex: info.serial_hex,
        not_before_iso: info.not_before_iso,
        not_after_iso: info.not_after_iso,
        expired: now > info.not_after_unix,
        not_yet_valid: now < info.not_before_unix,
        self_signed: info.self_signed,
        debug_certificate: debug,
        signature_algorithm_oid: info.signature_algorithm_oid,
        public_key_algorithm_oid: info.public_key_algorithm_oid,
        key_bits: info.key_bits,
    })
}

/// One DER TLV: (tag, content range, total length).
fn der_tlv(data: &[u8], pos: usize) -> Option<(u8, std::ops::Range<usize>, usize)> {
    let tag = *data.get(pos)?;
    let first_len = *data.get(pos + 1)? as usize;
    let (len, header) = if first_len & 0x80 == 0 {
        (first_len, 2)
    } else {
        let n = first_len & 0x7F;
        if n == 0 || n > 4 {
            return None;
        }
        let mut len = 0usize;
        for i in 0..n {
            len = (len << 8) | *data.get(pos + 2 + i)? as usize;
        }
        (len, 2 + n)
    };
    let start = pos + header;
    let end = start.checked_add(len)?;
    if end > data.len() {
        return None;
    }
    Some((tag, start..end, header + len))
}

/// Certificates inside a PKCS#7 SignedData blob (v1 JAR signature).
fn pkcs7_certificates(data: &[u8]) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    // ContentInfo ::= SEQUENCE { contentType OID, [0] EXPLICIT content }
    let Some((0x30, content, _)) = der_tlv(data, 0) else { return out };
    let mut pos = content.start;
    let Some((0x06, _, used)) = der_tlv(data, pos) else { return out };
    pos += used;
    let Some((0xA0, explicit, _)) = der_tlv(data, pos) else { return out };
    // SignedData ::= SEQUENCE { version, digestAlgorithms SET,
    // contentInfo, [0] IMPLICIT certificates OPTIONAL, ... }
    let Some((0x30, signed, _)) = der_tlv(data, explicit.start) else { return out };
    let mut pos = signed.start;
    while pos < signed.end {
        let Some((tag, range, used)) = der_tlv(data, pos) else { break };
        if tag == 0xA0 {
            let mut inner = range.start;
            while inner < range.end {
                match der_tlv(data, inner) {
                    Some((0x30, _, cert_len)) => {
                        out.push(data[inner..inner + cert_len].to_vec());
                        inner += cert_len;
                    }
                    Some((_, _, skip)) => inner += skip,
                    None => break,
                }
            }
        }
        pos += used;
    }
    out
}

/// Length-prefixed (u32 LE) slice reader for the signing block.
fn lp_slice<'a>(data: &'a [u8], pos: &mut usize) -> Option<&'a [u8]> {
    let len = u32le(data, *pos)? as usize;
    *pos += 4;
    let end = pos.checked_add(len)?;
    let slice = data.get(*pos..end)?;
    *pos = end;
    Some(slice)
}

/// Signer certificates (+ v3 SDK range) from a v2/v3/v3.1 block value.
fn signing_block_certificates(
    value: &[u8],
    with_sdk_range: bool,
) -> (Vec<Vec<u8>>, Option<u32>, Option<u32>) {
    let mut certs = Vec::new();
    let (mut min_sdk, mut max_sdk) = (None, None);
    let mut pos = 0usize;
    while pos < value.len() {
        let Some(signer) = lp_slice(value, &mut pos) else { break };
        let mut sp = 0usize;
        let Some(signed_data) = lp_slice(signer, &mut sp) else { continue };
        let mut dp = 0usize;
        if lp_slice(signed_data, &mut dp).is_none() {
            continue; // digests
        }
        let Some(cert_seq) = lp_slice(signed_data, &mut dp) else { continue };
        let mut cp = 0usize;
        while cp < cert_seq.len() {
            match lp_slice(cert_seq, &mut cp) {
                Some(cert) => certs.push(cert.to_vec()),
                None => break,
            }
        }
        if with_sdk_range {
            if let (Some(min), Some(max)) = (u32le(signed_data, dp), u32le(signed_data, dp + 4)) {
                min_sdk = Some(min_sdk.map_or(min, |m: u32| m.min(min)));
                max_sdk = Some(max_sdk.map_or(max, |m: u32| m.max(max)));
            }
        }
    }
    (certs, min_sdk, max_sdk)
}

fn inspect_signature(
    bytes: &[u8],
    zip: &ZipArchive,
    now: i64,
    budget: &mut u64,
    warnings: &mut Vec<String>,
) -> SignatureInfo {
    let mut sig = SignatureInfo::default();
    // v1: META-INF/*.RSA|DSA|EC plus .SF/.MF.
    for entry in &zip.entries {
        let upper = entry.name.to_ascii_uppercase();
        if upper.starts_with("META-INF/")
            && (upper.ends_with(".RSA") || upper.ends_with(".DSA") || upper.ends_with(".EC")
                || upper.ends_with(".SF") || upper.ends_with(".MF"))
        {
            sig.v1_files.push(entry.name.clone());
            if upper.ends_with(".RSA") || upper.ends_with(".DSA") || upper.ends_with(".EC") {
                sig.v1_jar_signing = true;
                let cap = (8 * 1024 * 1024).min(*budget);
                match extract_entry(bytes, entry, cap) {
                    Ok(data) => {
                        *budget = budget.saturating_sub(data.len() as u64);
                        for der in pkcs7_certificates(&data) {
                            if let Some(c) = cert_summary("v1-pkcs7", &der, now) {
                                sig.certificates.push(c);
                            }
                        }
                    }
                    Err(e) => warnings.push(format!("entry {}: {e}", entry.name)),
                }
            }
        }
    }
    // APK Signing Block: footer (size u64 + magic) immediately
    // before the central directory.
    let cd = zip.central_dir_offset as usize;
    if cd >= 24 && bytes.get(cd - 16..cd) == Some(b"APK Sig Block 42".as_slice()) {
        if let Some(block_size) = u64le(bytes, cd - 24) {
            let block_total = block_size as usize + 8;
            if block_total <= cd && block_size >= 24 {
                let start = cd - block_total;
                // Header size must mirror the footer size.
                if u64le(bytes, start) == Some(block_size) {
                    let mut pos = start + 8;
                    let pairs_end = cd - 24;
                    while pos + 12 <= pairs_end {
                        let Some(pair_len) = u64le(bytes, pos).map(|v| v as usize) else { break };
                        if pair_len < 4 || pos + 8 + pair_len > pairs_end {
                            warnings.push("signing block: truncated ID-value pair".into());
                            break;
                        }
                        let id = u32le(bytes, pos + 8).unwrap_or(0);
                        let value = &bytes[pos + 12..pos + 8 + pair_len];
                        sig.signing_block_ids.push(format!("{id:#010x}"));
                        let (source, sdk_range) = match id {
                            0x7109_871a => {
                                sig.v2 = true;
                                (Some("signing-block-v2"), false)
                            }
                            0xf053_68c0 => {
                                sig.v3 = true;
                                (Some("signing-block-v3"), true)
                            }
                            0x1b93_ad61 => {
                                sig.v3_1 = true;
                                (Some("signing-block-v3.1"), true)
                            }
                            _ => (None, false),
                        };
                        if let Some(source) = source {
                            let (ders, min, max) = signing_block_certificates(value, sdk_range);
                            if sdk_range {
                                sig.v3_min_sdk = min;
                                sig.v3_max_sdk = max;
                            }
                            for der in &ders {
                                if let Some(c) = cert_summary(source, der, now) {
                                    sig.certificates.push(c);
                                }
                            }
                        }
                        pos += 8 + pair_len;
                    }
                } else {
                    warnings.push("signing block: header/footer size mismatch".into());
                }
            }
        }
    }
    sig.unsigned = !sig.v1_jar_signing && !sig.v2 && !sig.v3 && !sig.v3_1;
    sig
}

// -------------------------------------------------------------- strings ---

fn printable_strings(data: &[u8], min_len: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut current: Vec<u8> = Vec::new();
    for &b in data.iter().chain(std::iter::once(&0)) {
        if (0x20..0x7F).contains(&b) {
            current.push(b);
        } else {
            if current.len() >= min_len {
                out.push(String::from_utf8_lossy(&current).into_owned());
            }
            current.clear();
        }
    }
    out
}

/// (category, needles, redact_evidence). Indicator needles are API /
/// class names; secret needles report category only, never values.
const STRING_RULES: &[(&str, &[&str], bool)] = &[
    // Needles assembled at runtime (see private_key_needles) so the
    // shipped binary carries no literal private-key header.
    ("embedded-private-key", &[], true),
    ("runtime-exec", &["Ljava/lang/Runtime;", "/system/bin/sh", "/system/bin/su", "ProcessBuilder"], false),
    ("custom-trust-manager", &["X509TrustManager", "TrustManager", "HostnameVerifier", "ALLOW_ALL_HOSTNAME_VERIFIER"], false),
    ("webview-javascript", &["setJavaScriptEnabled", "addJavascriptInterface", "setAllowUniversalAccessFromFileURLs"], false),
    ("weak-crypto", &["DES/ECB", "AES/ECB", "MessageDigest.getInstance(\"MD5\")", "\"MD5\"", "\"SHA-1\"", "RC4"], false),
    ("root-detection-or-use", &["/system/xbin/su", "Superuser.apk", "eu.chainfire.supersu", "test-keys"], false),
    ("dynamic-code-loading", &["DexClassLoader", "PathClassLoader", "loadDex", "System.loadLibrary"], false),
    ("possible-secret", &["api_key=", "apikey=", "api-key:", "password=", "passwd=", "secret_key", "access_token=", "BEGIN OPENSSH"], true),
    ("cleartext-endpoint", &["http://"], false),
];

fn private_key_needles() -> Vec<String> {
    ["", "RSA ", "EC "].iter()
        .map(|mid| format!("-----{} {mid}{}-----", "BEGIN", "PRIVATE KEY"))
        .collect()
}

fn scan_strings(sources: &[(String, String)]) -> (Vec<String>, Vec<StringHit>) {
    let mut urls: BTreeSet<String> = BTreeSet::new();
    // (category, source) -> (count, evidence)
    let mut hits: BTreeMap<(String, String), (usize, String)> = BTreeMap::new();
    for (source, text) in sources {
        for token in text.split(|c: char| c.is_whitespace() || c == '"' || c == '\'' || c == '<' || c == '>') {
            if (token.starts_with("http://") || token.starts_with("https://")) && token.len() > 10 {
                // Strip query/fragment: they may carry tokens.
                let clean = token.split(['?', '#']).next().unwrap_or(token);
                let clean = clean.trim_end_matches([')', ']', ',', ';']);
                if urls.len() < MAX_URLS {
                    urls.insert(clean.to_string());
                }
            }
        }
        for (category, needles, redact) in STRING_RULES {
            let owned: Vec<String> = if *category == "embedded-private-key" {
                private_key_needles()
            } else {
                needles.iter().map(|n| n.to_string()).collect()
            };
            for needle in &owned {
                if text.contains(needle.as_str()) {
                    let key = (category.to_string(), source.clone());
                    let entry = hits.entry(key).or_insert_with(|| {
                        (0, if *redact { "redacted".to_string() } else { needle.to_string() })
                    });
                    entry.0 += 1;
                    break; // one count per string per category
                }
            }
        }
    }
    let hits = hits
        .into_iter()
        .take(MAX_STRING_HITS)
        .map(|((category, source), (count, evidence))| StringHit { category, source, evidence, count })
        .collect();
    (urls.into_iter().collect(), hits)
}

// ------------------------------------------------------------- findings ---

#[allow(clippy::too_many_arguments)]
fn build_findings(
    is_apk: bool,
    manifest: Option<&ManifestInfo>,
    permissions: &[PermissionInfo],
    components: &[ComponentInfo],
    dex_files: &[DexInfo],
    signature: &SignatureInfo,
    entries: &EntrySummary,
    hits: &[StringHit],
    zip: &ZipArchive,
) -> Vec<ApkFinding> {
    let mut out: Vec<ApkFinding> = Vec::new();
    let mut add = |id: &str, severity: &str, title: &str, detail: String| {
        out.push(ApkFinding {
            id: id.to_string(),
            severity: severity.to_string(),
            title: title.to_string(),
            detail,
        });
    };
    if !is_apk {
        add("not-an-apk", "high", "No parseable AndroidManifest.xml",
            "ZIP container without a readable manifest at the root; not an installable APK.".into());
    }
    if let Some(m) = manifest {
        if m.debuggable == Some(true) {
            add("debuggable", "critical", "Application is debuggable",
                "android:debuggable=true allows debugger attach and run-as data access.".into());
        }
        // allowBackup defaults to true when absent.
        if m.allow_backup != Some(false) {
            add("allow-backup", "medium", "Backup allowed",
                format!("android:allowBackup is {} (default true); app data can be extracted via adb backup on older Android.",
                    if m.allow_backup == Some(true) { "true" } else { "unset" }));
        }
        let cleartext = m.uses_cleartext_traffic.unwrap_or_else(|| m.target_sdk.map(|t| t < 28).unwrap_or(true));
        if cleartext {
            add("cleartext-traffic", "medium", "Cleartext traffic permitted",
                format!("usesCleartextTraffic={} targetSdk={}; HTTP endpoints are not blocked by platform policy.",
                    m.uses_cleartext_traffic.map(|b| b.to_string()).unwrap_or_else(|| "unset".into()),
                    m.target_sdk.map(|t| t.to_string()).unwrap_or_else(|| "unknown".into())));
        }
        if m.network_security_config.is_none() && cleartext {
            add("no-network-security-config", "low", "No network security config",
                "No android:networkSecurityConfig; no pinning or per-domain cleartext policy declared.".into());
        }
        if let Some(min) = m.min_sdk {
            if min < 23 {
                add("low-min-sdk", "medium", "Very low minSdkVersion",
                    format!("minSdkVersion={min}; runtime permissions and modern TLS defaults unavailable on old devices."));
            } else if min < 26 {
                add("low-min-sdk", "low", "Low minSdkVersion",
                    format!("minSdkVersion={min}."));
            }
        }
        if m.request_legacy_external_storage == Some(true) {
            add("legacy-external-storage", "low", "Legacy external storage requested",
                "android:requestLegacyExternalStorage=true opts out of scoped storage.".into());
        }
    }
    for p in permissions {
        let short = p.name.rsplit('.').next().unwrap_or(&p.name);
        match short {
            "REQUEST_INSTALL_PACKAGES" => add("install-packages", "high",
                "Can request package installation", p.name.clone()),
            "SYSTEM_ALERT_WINDOW" => add("overlay-permission", "medium",
                "Draw-over-other-apps permission", p.name.clone()),
            "BIND_ACCESSIBILITY_SERVICE" => add("accessibility-service", "high",
                "Accessibility service binding", p.name.clone()),
            "QUERY_ALL_PACKAGES" => add("query-all-packages", "low",
                "Can enumerate all installed packages", p.name.clone()),
            _ => {}
        }
        if let Some(group) = &p.dangerous_group {
            add(&format!("dangerous-permission-{group}"), "low",
                &format!("Dangerous permission ({group})"), p.name.clone());
        }
    }
    for c in components {
        if c.exported_effective && c.permission.is_none()
            && !(c.kind == "provider" && (c.read_permission.is_some() || c.write_permission.is_some()))
        {
            let launcher = c.intent_actions.iter().any(|a| a == "android.intent.action.MAIN");
            if !launcher {
                add("exported-component", if c.kind == "provider" { "high" } else { "medium" },
                    "Exported component without permission",
                    format!("{} {} is exported ({}) with no android:permission guard.",
                        c.kind, c.name, c.exported_source));
            }
        }
        if c.exported.is_none()
            && !c.intent_actions.is_empty()
            && manifest.and_then(|m| m.target_sdk).map(|t| t >= 31).unwrap_or(false)
        {
            add("exported-unspecified-android12", "medium",
                "Exported not specified (Android 12+ install failure)",
                format!("{} {} has an intent-filter but no android:exported while targetSdk >= 31.", c.kind, c.name));
        }
        for scheme in &c.data_schemes {
            if scheme == "http" {
                add("cleartext-deep-link", "low", "HTTP deep-link scheme",
                    format!("{} {} accepts http:// deep links.", c.kind, c.name));
            }
        }
    }
    if signature.unsigned {
        add("unsigned", "critical", "APK is unsigned",
            "No v1 JAR signature and no APK signing block (v2/v3/v3.1).".into());
    } else if signature.v1_jar_signing && !signature.v2 && !signature.v3 && !signature.v3_1 {
        add("v1-only-signature", "medium", "v1 (JAR) signature only",
            "No signing block; v1-only APKs are exposed to Janus-style tampering on old Android.".into());
    }
    for cert in &signature.certificates {
        if cert.debug_certificate {
            add("debug-certificate", "high", "Signed with Android debug certificate",
                format!("{} certificate subject CN=Android Debug.", cert.source));
        }
        if cert.expired {
            add("certificate-expired", "medium", "Signing certificate expired",
                format!("{} certificate expired {}.", cert.source, cert.not_after_iso));
        }
        if cert.not_yet_valid {
            add("certificate-not-yet-valid", "medium", "Signing certificate not yet valid",
                format!("{} certificate valid from {}.", cert.source, cert.not_before_iso));
        }
        if cert.self_signed && !cert.debug_certificate {
            add("self-signed-certificate", "info", "Self-signed signing certificate",
                format!("{} certificate is self-signed (normal for Android release keys).", cert.source));
        }
        if let Some(bits) = cert.key_bits {
            if bits < 2048 && cert.public_key_algorithm_oid == "1.2.840.113549.1.1.1" {
                add("weak-signing-key", "medium", "Weak RSA signing key",
                    format!("{} RSA key is {bits} bits.", cert.source));
            }
        }
    }
    if dex_files.is_empty() && is_apk {
        add("no-dex", "medium", "No classes.dex",
            "Manifest present but no DEX file; not a runnable app (or a split/config APK).".into());
    }
    for dex in dex_files {
        if !dex.valid_header {
            add("invalid-dex", "medium", "DEX header invalid",
                format!("{}: {}", dex.name, dex.error.clone().unwrap_or_default()));
        }
    }
    for hit in hits {
        let (severity, title) = match hit.category.as_str() {
            "embedded-private-key" => ("critical", "Embedded private key material"),
            "possible-secret" => ("high", "Possible embedded secret"),
            "custom-trust-manager" => ("high", "Custom TrustManager / hostname verifier indicator"),
            "runtime-exec" => ("medium", "Runtime exec indicator"),
            "dynamic-code-loading" => ("medium", "Dynamic code loading indicator"),
            "webview-javascript" => ("medium", "WebView JavaScript bridge indicator"),
            "weak-crypto" => ("low", "Weak crypto indicator"),
            "root-detection-or-use" => ("info", "Root indicator"),
            "cleartext-endpoint" => ("low", "Cleartext HTTP endpoint string"),
            _ => ("info", "String of interest"),
        };
        add(&format!("string-{}", hit.category), severity, title,
            format!("{} occurrence(s) in {} (evidence: {}).", hit.count, hit.source, hit.evidence));
    }
    for entry in &zip.entries {
        let lower = entry.name.to_ascii_lowercase();
        if lower.ends_with(".keystore") || lower.ends_with(".jks") || lower.ends_with(".p12")
            || lower.ends_with(".pem") || lower.ends_with(".key")
        {
            add("key-material-entry", "high", "Key material file inside APK", entry.name.clone());
        }
    }
    if !entries.unsafe_paths.is_empty() {
        add("unsafe-entry-paths", "medium", "Unsafe ZIP entry paths",
            format!("{} entr(ies) with traversal/absolute paths, e.g. {}",
                entries.unsafe_paths.len(), entries.unsafe_paths[0]));
    }
    if !entries.duplicate_names.is_empty() {
        add("duplicate-entries", "medium", "Duplicate ZIP entries",
            format!("Duplicate names (parser-differential risk): {}", entries.duplicate_names.join(", ")));
    }
    if !entries.encrypted_entries.is_empty() {
        add("encrypted-entries", "low", "Encrypted ZIP entries",
            format!("{} encrypted entr(ies) not analysed.", entries.encrypted_entries.len()));
    }
    // Deterministic order: severity, then id.
    let rank = |s: &str| match s {
        "critical" => 0,
        "high" => 1,
        "medium" => 2,
        "low" => 3,
        _ => 4,
    };
    out.sort_by(|a, b| rank(&a.severity).cmp(&rank(&b.severity)).then(a.id.cmp(&b.id)).then(a.detail.cmp(&b.detail)));
    out
}

// ---------------------------------------------------------------- tests ---

#[cfg(test)]
mod tests {
    use super::*;

    // Same openssl self-signed fixture as tls::tests (CN=example.test).
    const FIXTURE_DER_HEX: &str = "308203743082025ca00302010202141b2fe615ae618344631580e59686822cfb1aa68c300d06092a864886f70d01010b050030313115301306035504030c0c6578616d706c652e7465737431183016060355040a0c0f5363616e6e65722046697874757265301e170d3236313232313135333533365a170d3237313232313135333533365a30313115301306035504030c0c6578616d706c652e7465737431183016060355040a0c0f5363616e6e6572204669787475726530820122300d06092a864886f70d01010105000382010f003082010a0282010100c773e3729d325db6c04e9a4c6ef2b7054c8bb6396465f21580f63f058d340c1cc07a7f41a9c3672904597e3571d83f131fdf2e00761840ae873be078de0646999718e36cc72490a6d63527998bb8ccee22e4ba68694e833da563352dc7a203ed66f6bb0b415b53e1c0347e958f8a99e8986c29064e634f4c259c03949fe160e8cb1dc0f5b443d45e8af649a092d2de5472fd246bee56c905117d7f62b7fdece154d664b02d88dd5cc16b1977d7a4e57ea180f40da1df2ad84fbeb2e86751236b0532b32c143cf2bb3bba2405927b2272bddec52a3912363bef58557dd2fe1dec2dc025d9203e21ae5fd3aa66bef6f78adf1b5cdff7f64340ded8d09775b081430203010001a38183308180301d0603551d0e04160414a3f0314f1a4628ce8af78ff64a2cc95003aed982301f0603551d23041830168014a3f0314f1a4628ce8af78ff64a2cc95003aed982300f0603551d130101ff040530030101ff302d0603551d1104263024820c6578616d706c652e74657374820e2a2e6578616d706c652e7465737487047f000001300d06092a864886f70d01010b050003820101002dff4287176f1db9ece3e71339bcd927985425168bc799ac530bf608370f69533a919ba2424760b975b7182fde7a044c5806352755048838c3c17f601745527d3910e220aca608d70ddce111b7d29e5c7cf2492351cfaafdbb3a052afb3b3150a4e0b55ad029adce430a9b0536f2fb4f1f074856a99c8502a5f7a011a9fb949562fad37666653a4bf697a522a0aa3be922750f97a15913fcf863f81c5465d1a93ac31e89bfdecfe664a982bc1f9c64f27e9f8beb22912347e3ab3ab9168a3da67dd7c872745d2534057b09d63098f36230215bae15f1e64d3f8a1c060d1e16bd16ac5a2c1801604aad5f52142b1c3d0cb85f9b7a525aadad64b0e65f18b628e8";

    fn fixture_der() -> Vec<u8> {
        (0..FIXTURE_DER_HEX.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&FIXTURE_DER_HEX[i..i + 2], 16).unwrap())
            .collect()
    }

    fn hex_bytes(hex: &str) -> Vec<u8> {
        (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect()
    }

    #[derive(Clone)]
    struct TestEntry {
        name: String,
        method: u16,
        flags: u16,
        compressed: Vec<u8>,
        uncompressed_size: u64,
        crc: u32,
    }

    fn stored(name: &str, data: &[u8]) -> TestEntry {
        TestEntry {
            name: name.into(),
            method: 0,
            flags: 0,
            compressed: data.to_vec(),
            uncompressed_size: data.len() as u64,
            crc: crc32(data),
        }
    }

    fn build_zip(entries: &[TestEntry], signing_block: Option<&[u8]>) -> Vec<u8> {
        let mut out = Vec::new();
        let mut central = Vec::new();
        for e in entries {
            let local_offset = out.len() as u32;
            out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
            out.extend_from_slice(&20u16.to_le_bytes());
            out.extend_from_slice(&e.flags.to_le_bytes());
            out.extend_from_slice(&e.method.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes()); // time
            out.extend_from_slice(&0u16.to_le_bytes()); // date
            out.extend_from_slice(&e.crc.to_le_bytes());
            out.extend_from_slice(&(e.compressed.len() as u32).to_le_bytes());
            out.extend_from_slice(&(e.uncompressed_size as u32).to_le_bytes());
            out.extend_from_slice(&(e.name.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes()); // extra
            out.extend_from_slice(e.name.as_bytes());
            out.extend_from_slice(&e.compressed);

            central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&e.flags.to_le_bytes());
            central.extend_from_slice(&e.method.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&e.crc.to_le_bytes());
            central.extend_from_slice(&(e.compressed.len() as u32).to_le_bytes());
            central.extend_from_slice(&(e.uncompressed_size as u32).to_le_bytes());
            central.extend_from_slice(&(e.name.len() as u16).to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes()); // extra
            central.extend_from_slice(&0u16.to_le_bytes()); // comment
            central.extend_from_slice(&0u16.to_le_bytes()); // disk
            central.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
            central.extend_from_slice(&0u32.to_le_bytes()); // external attrs
            central.extend_from_slice(&local_offset.to_le_bytes());
            central.extend_from_slice(e.name.as_bytes());
        }
        if let Some(block) = signing_block {
            out.extend_from_slice(block);
        }
        let cd_offset = out.len() as u32;
        out.extend_from_slice(&central);
        out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(central.len() as u32).to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    fn lp(data: &[u8]) -> Vec<u8> {
        let mut out = (data.len() as u32).to_le_bytes().to_vec();
        out.extend_from_slice(data);
        out
    }

    fn signer_value(cert: &[u8], sdk_range: Option<(u32, u32)>) -> Vec<u8> {
        let cert_seq = lp(cert);
        let mut signed_data = lp(&lp(&[1, 2, 3])); // digests
        signed_data.extend_from_slice(&lp(&cert_seq));
        if let Some((min, max)) = sdk_range {
            signed_data.extend_from_slice(&min.to_le_bytes());
            signed_data.extend_from_slice(&max.to_le_bytes());
            signed_data.extend_from_slice(&lp(&[])); // attributes
        }
        let mut signer = lp(&signed_data);
        signer.extend_from_slice(&lp(&lp(&[9, 9]))); // signatures
        signer.extend_from_slice(&lp(&[7, 7, 7])); // public key
        lp(&signer)
    }

    fn signing_block(pairs: &[(u32, Vec<u8>)]) -> Vec<u8> {
        let mut body = Vec::new();
        for (id, value) in pairs {
            body.extend_from_slice(&((value.len() + 4) as u64).to_le_bytes());
            body.extend_from_slice(&id.to_le_bytes());
            body.extend_from_slice(value);
        }
        let size = (body.len() + 24) as u64;
        let mut out = size.to_le_bytes().to_vec();
        out.extend_from_slice(&body);
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(b"APK Sig Block 42");
        out
    }

    fn der(tag: u8, content: &[u8]) -> Vec<u8> {
        let mut out = vec![tag];
        if content.len() < 128 {
            out.push(content.len() as u8);
        } else if content.len() < 256 {
            out.extend_from_slice(&[0x81, content.len() as u8]);
        } else {
            out.extend_from_slice(&[0x82, (content.len() >> 8) as u8, content.len() as u8]);
        }
        out.extend_from_slice(content);
        out
    }

    fn pkcs7(cert: &[u8]) -> Vec<u8> {
        // SignedData: version, empty digest SET, contentInfo, [0] certs
        let mut signed = der(0x02, &[1]);
        signed.extend_from_slice(&der(0x31, &[]));
        signed.extend_from_slice(&der(0x30, &der(0x06, &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x07, 0x01])));
        signed.extend_from_slice(&der(0xA0, cert));
        let mut content = der(0x06, &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x07, 0x02]);
        content.extend_from_slice(&der(0xA0, &der(0x30, &signed)));
        der(0x30, &content)
    }

    #[derive(Clone)]
    enum A {
        S(&'static str),
        I(i32),
        B(bool),
    }

    enum Ev {
        Start(&'static str, Vec<(&'static str, A)>),
        End(&'static str),
    }

    fn build_axml(events: &[Ev], utf8_pool: bool) -> Vec<u8> {
        let mut strings: Vec<String> = Vec::new();
        let idx = |s: &str, strings: &mut Vec<String>| -> u32 {
            if let Some(p) = strings.iter().position(|x| x == s) {
                p as u32
            } else {
                strings.push(s.to_string());
                (strings.len() - 1) as u32
            }
        };
        // First pass: intern every string.
        for ev in events {
            if let Ev::Start(name, attrs) = ev {
                idx(name, &mut strings);
                for (an, av) in attrs {
                    idx(an, &mut strings);
                    if let A::S(v) = av {
                        idx(v, &mut strings);
                    }
                }
            } else if let Ev::End(name) = ev {
                idx(name, &mut strings);
            }
        }
        let find = |s: &str| strings.iter().position(|x| x == s).unwrap() as u32;
        // String pool chunk.
        let mut pool_data = Vec::new();
        let mut offsets = Vec::new();
        for s in &strings {
            offsets.push(pool_data.len() as u32);
            if utf8_pool {
                let bytes = s.as_bytes();
                pool_data.push(s.chars().count() as u8);
                pool_data.push(bytes.len() as u8);
                pool_data.extend_from_slice(bytes);
                pool_data.push(0);
            } else {
                let units: Vec<u16> = s.encode_utf16().collect();
                pool_data.extend_from_slice(&(units.len() as u16).to_le_bytes());
                for u in units {
                    pool_data.extend_from_slice(&u.to_le_bytes());
                }
                pool_data.extend_from_slice(&0u16.to_le_bytes());
            }
        }
        while pool_data.len() % 4 != 0 {
            pool_data.push(0);
        }
        let strings_start = 28 + strings.len() * 4;
        let mut pool = Vec::new();
        pool.extend_from_slice(&0x0001u16.to_le_bytes());
        pool.extend_from_slice(&28u16.to_le_bytes());
        pool.extend_from_slice(&((strings_start + pool_data.len()) as u32).to_le_bytes());
        pool.extend_from_slice(&(strings.len() as u32).to_le_bytes());
        pool.extend_from_slice(&0u32.to_le_bytes()); // styles
        pool.extend_from_slice(&(if utf8_pool { 0x100u32 } else { 0 }).to_le_bytes());
        pool.extend_from_slice(&(strings_start as u32).to_le_bytes());
        pool.extend_from_slice(&0u32.to_le_bytes());
        for off in &offsets {
            pool.extend_from_slice(&off.to_le_bytes());
        }
        pool.extend_from_slice(&pool_data);

        let mut body = pool;
        for ev in events {
            match ev {
                Ev::Start(name, attrs) => {
                    let size = 36 + attrs.len() * 20;
                    let mut chunk = Vec::new();
                    chunk.extend_from_slice(&0x0102u16.to_le_bytes());
                    chunk.extend_from_slice(&16u16.to_le_bytes());
                    chunk.extend_from_slice(&(size as u32).to_le_bytes());
                    chunk.extend_from_slice(&0u32.to_le_bytes()); // line
                    chunk.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes()); // comment
                    chunk.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes()); // ns
                    chunk.extend_from_slice(&find(name).to_le_bytes());
                    chunk.extend_from_slice(&20u16.to_le_bytes()); // attr start
                    chunk.extend_from_slice(&20u16.to_le_bytes()); // attr size
                    chunk.extend_from_slice(&(attrs.len() as u16).to_le_bytes());
                    chunk.extend_from_slice(&0u16.to_le_bytes());
                    chunk.extend_from_slice(&0u16.to_le_bytes());
                    chunk.extend_from_slice(&0u16.to_le_bytes());
                    for (an, av) in attrs {
                        chunk.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes()); // ns
                        chunk.extend_from_slice(&find(an).to_le_bytes());
                        match av {
                            A::S(v) => {
                                chunk.extend_from_slice(&find(v).to_le_bytes()); // raw
                                chunk.extend_from_slice(&8u16.to_le_bytes());
                                chunk.push(0);
                                chunk.push(0x03);
                                chunk.extend_from_slice(&find(v).to_le_bytes());
                            }
                            A::I(v) => {
                                chunk.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
                                chunk.extend_from_slice(&8u16.to_le_bytes());
                                chunk.push(0);
                                chunk.push(0x10);
                                chunk.extend_from_slice(&v.to_le_bytes());
                            }
                            A::B(v) => {
                                chunk.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
                                chunk.extend_from_slice(&8u16.to_le_bytes());
                                chunk.push(0);
                                chunk.push(0x12);
                                chunk.extend_from_slice(&(if *v { 0xFFFF_FFFFu32 } else { 0 }).to_le_bytes());
                            }
                        }
                    }
                    body.extend_from_slice(&chunk);
                }
                Ev::End(name) => {
                    let mut chunk = Vec::new();
                    chunk.extend_from_slice(&0x0103u16.to_le_bytes());
                    chunk.extend_from_slice(&16u16.to_le_bytes());
                    chunk.extend_from_slice(&24u32.to_le_bytes());
                    chunk.extend_from_slice(&0u32.to_le_bytes());
                    chunk.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
                    chunk.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
                    chunk.extend_from_slice(&find(name).to_le_bytes());
                    body.extend_from_slice(&chunk);
                }
            }
        }
        let mut out = Vec::new();
        out.extend_from_slice(&0x0003u16.to_le_bytes());
        out.extend_from_slice(&8u16.to_le_bytes());
        out.extend_from_slice(&((body.len() + 8) as u32).to_le_bytes());
        out.extend_from_slice(&body);
        out
    }

    fn manifest_events() -> Vec<Ev> {
        use A::*;
        vec![
            Ev::Start("manifest", vec![
                ("package", S("com.example.app")), ("versionCode", I(42)),
                ("versionName", S("1.2")), ("compileSdkVersion", I(34)),
            ]),
            Ev::Start("uses-sdk", vec![("minSdkVersion", I(21)), ("targetSdkVersion", I(34))]),
            Ev::End("uses-sdk"),
            Ev::Start("uses-permission", vec![("name", S("android.permission.INTERNET"))]),
            Ev::End("uses-permission"),
            Ev::Start("uses-permission", vec![("name", S("android.permission.SEND_SMS"))]),
            Ev::End("uses-permission"),
            Ev::Start("uses-permission", vec![("name", S("android.permission.RECORD_AUDIO"))]),
            Ev::End("uses-permission"),
            Ev::Start("application", vec![
                ("label", S("Example")), ("debuggable", B(true)),
                ("allowBackup", B(false)), ("usesCleartextTraffic", B(true)),
            ]),
            Ev::Start("activity", vec![("name", S(".MainActivity")), ("exported", B(true))]),
            Ev::Start("intent-filter", vec![]),
            Ev::Start("action", vec![("name", S("android.intent.action.MAIN"))]),
            Ev::End("action"),
            Ev::Start("category", vec![("name", S("android.intent.category.LAUNCHER"))]),
            Ev::End("category"),
            Ev::End("intent-filter"),
            Ev::End("activity"),
            Ev::Start("activity", vec![("name", S(".HiddenActivity"))]),
            Ev::Start("intent-filter", vec![]),
            Ev::Start("action", vec![("name", S("android.intent.action.VIEW"))]),
            Ev::End("action"),
            Ev::Start("data", vec![("scheme", S("http")), ("host", S("example.com"))]),
            Ev::End("data"),
            Ev::End("intent-filter"),
            Ev::End("activity"),
            Ev::Start("service", vec![("name", S(".SyncService")), ("exported", B(false))]),
            Ev::End("service"),
            Ev::Start("provider", vec![
                ("name", S(".DataProvider")), ("authorities", S("com.example.app.provider")),
            ]),
            Ev::End("provider"),
            Ev::Start("receiver", vec![("name", S(".BootReceiver")), ("exported", B(true))]),
            Ev::End("receiver"),
            Ev::End("application"),
            Ev::End("manifest"),
        ]
    }

    fn build_dex(strings: &[&str]) -> Vec<u8> {
        let header = 112usize;
        let ids_off = header;
        let data_off = ids_off + strings.len() * 4;
        let mut data = Vec::new();
        let mut offsets = Vec::new();
        for s in strings {
            offsets.push((data_off + data.len()) as u32);
            // uleb128 length (short strings only in fixtures)
            data.push(s.len() as u8);
            data.extend_from_slice(s.as_bytes());
            data.push(0);
        }
        let total = data_off + data.len();
        let mut out = vec![0u8; total];
        out[0..8].copy_from_slice(b"dex\n035\0");
        out[32..36].copy_from_slice(&(total as u32).to_le_bytes());
        out[36..40].copy_from_slice(&112u32.to_le_bytes());
        out[40..44].copy_from_slice(&0x1234_5678u32.to_le_bytes());
        let put = |out: &mut Vec<u8>, off: usize, v: u32| {
            out[off..off + 4].copy_from_slice(&v.to_le_bytes());
        };
        put(&mut out, 56, strings.len() as u32);
        put(&mut out, 60, ids_off as u32);
        put(&mut out, 64, 1); // type_ids
        put(&mut out, 72, 1); // proto_ids
        put(&mut out, 80, 2); // field_ids
        put(&mut out, 88, 3); // method_ids
        put(&mut out, 96, 1); // class_defs
        for (i, off) in offsets.iter().enumerate() {
            put(&mut out, ids_off + i * 4, *off);
        }
        out[data_off..].copy_from_slice(&data);
        out
    }

    fn elf(class: u8, machine: u16) -> Vec<u8> {
        let mut out = vec![0u8; 64];
        out[0..4].copy_from_slice(b"\x7fELF");
        out[4] = class;
        out[5] = 1;
        out[18..20].copy_from_slice(&machine.to_le_bytes());
        out
    }

    fn full_apk() -> Vec<u8> {
        let cert = fixture_der();
        let manifest = build_axml(&manifest_events(), false);
        let dex = build_dex(&[
            "https://api.example.com/v1?token=secret123",
            "http://clear.example.com/x",
            "Ljava/lang/Runtime;",
            "X509TrustManager",
            "api_key=supersecretvalue",
            "Lcom/example/Main;",
        ]);
        // Deflated entry: zlib raw vector for "hello apk " * 60-ish.
        let readme_plain = "hello apk hello apk hello apk ".repeat(20);
        let readme = TestEntry {
            name: "assets/readme.txt".into(),
            method: 8,
            flags: 0,
            compressed: hex_bytes("cb48cdc9c957482cc856c818658db2a8c60200"),
            uncompressed_size: readme_plain.len() as u64,
            crc: crc32(readme_plain.as_bytes()),
        };
        let entries = vec![
            stored("AndroidManifest.xml", &manifest),
            stored("classes.dex", &dex),
            stored("resources.arsc", &[1, 2, 3, 4]),
            stored("lib/arm64-v8a/libx.so", &elf(2, 183)),
            stored("lib/armeabi-v7a/libx.so", &elf(1, 40)),
            stored("assets/config.txt", b"key: -----BEGIN PRIVATE KEY----- abc"),
            readme,
            stored("META-INF/MANIFEST.MF", b"Manifest-Version: 1.0\r\n"),
            stored("META-INF/CERT.SF", b"Signature-Version: 1.0\r\n"),
            stored("META-INF/CERT.RSA", &pkcs7(&cert)),
        ];
        let block = signing_block(&[
            (0x7109_871a, signer_value(&cert, None)),
            (0xf053_68c0, signer_value(&cert, Some((24, 34)))),
        ]);
        build_zip(&entries, Some(&block))
    }

    #[test]
    fn full_apk_report_json_only_and_redacted() {
        let apk = full_apk();
        let report = analyze_apk_bytes("example.apk", &apk, &ApkOptions::default()).unwrap();
        assert!(report.is_apk);
        assert_eq!(report.schema, APK_SCHEMA);
        let m = report.manifest.as_ref().unwrap();
        assert_eq!(m.package.as_deref(), Some("com.example.app"));
        assert_eq!(m.version_code, Some(42));
        assert_eq!(m.version_name.as_deref(), Some("1.2"));
        assert_eq!(m.min_sdk, Some(21));
        assert_eq!(m.target_sdk, Some(34));
        assert_eq!(m.debuggable, Some(true));
        assert_eq!(m.allow_backup, Some(false));
        assert!(m.binary_axml);
        assert_eq!(report.permissions.len(), 3);
        assert!(report.permissions.iter().any(|p| p.dangerous_group.as_deref() == Some("sms")));
        assert!(report.permissions.iter().any(|p| p.dangerous_group.as_deref() == Some("microphone")));
        let hidden = report.components.iter().find(|c| c.name.ends_with("HiddenActivity")).unwrap();
        assert!(hidden.exported_effective);
        assert_eq!(hidden.exported_source, "intent-filter-default");
        assert_eq!(hidden.data_schemes, vec!["http"]);
        let provider = report.components.iter().find(|c| c.kind == "provider").unwrap();
        assert!(!provider.exported_effective);
        assert_eq!(report.dex_files.len(), 1);
        assert!(report.dex_files[0].valid_header);
        assert_eq!(report.dex_files[0].string_ids, 6);
        assert_eq!(report.dex_files[0].class_defs, 1);
        assert_eq!(report.abis, vec!["arm64-v8a", "armeabi-v7a"]);
        assert_eq!(report.native_libs[0].elf_class.as_deref(), Some("ELF64"));
        let sig = &report.signature;
        assert!(sig.v1_jar_signing && sig.v2 && sig.v3 && !sig.unsigned);
        assert_eq!(sig.v3_min_sdk, Some(24));
        assert_eq!(sig.v3_max_sdk, Some(34));
        assert_eq!(sig.certificates.len(), 3);
        assert!(sig.certificates.iter().all(|c| c.sha256_fingerprint.len() == 64));
        assert!(sig.certificates.iter().any(|c| c.source == "v1-pkcs7"));
        assert!(!sig.signature_verified);
        assert!(report.urls.contains(&"https://api.example.com/v1".to_string()));
        let ids: Vec<&str> = report.findings.iter().map(|f| f.id.as_str()).collect();
        for want in ["debuggable", "cleartext-traffic", "exported-component",
                     "exported-unspecified-android12", "string-embedded-private-key",
                     "string-possible-secret", "string-custom-trust-manager"] {
            assert!(ids.contains(&want), "missing finding {want}: {ids:?}");
        }
        assert_eq!(report.findings[0].severity, "critical");
        let json = report.to_json().unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed["schema"], APK_SCHEMA);
        assert!(!json.contains("supersecretvalue"), "secret value leaked");
        assert!(!json.contains("token=secret123"), "URL query leaked");
        assert!(report.warnings.is_empty(), "warnings: {:?}", report.warnings);
    }

    #[test]
    fn utf8_pool_and_text_manifest() {
        let manifest = build_axml(&manifest_events(), true);
        let apk = build_zip(&[stored("AndroidManifest.xml", &manifest)], None);
        let report = analyze_apk_bytes("u.apk", &apk, &ApkOptions::default()).unwrap();
        assert_eq!(report.manifest.unwrap().package.as_deref(), Some("com.example.app"));
        assert!(report.signature.unsigned);

        let text = r#"<?xml version="1.0"?><manifest xmlns:android="http://schemas.android.com/apk/res/android" package="org.text.app" android:versionCode="7" android:versionName="0.7">
<uses-sdk android:minSdkVersion="26" android:targetSdkVersion="33"/>
<uses-permission android:name="android.permission.CAMERA"/>
<application android:label="Text" android:debuggable="false">
<activity android:name=".Main" android:exported="true"><intent-filter><action android:name="android.intent.action.MAIN"/></intent-filter></activity>
</application></manifest>"#;
        let apk = build_zip(&[stored("AndroidManifest.xml", text.as_bytes())], None);
        let report = analyze_apk_bytes("t.apk", &apk, &ApkOptions::default()).unwrap();
        let m = report.manifest.unwrap();
        assert_eq!(m.package.as_deref(), Some("org.text.app"));
        assert_eq!(m.version_code, Some(7));
        assert!(!m.binary_axml);
        assert_eq!(report.permissions[0].dangerous_group.as_deref(), Some("camera"));
        assert_eq!(report.components[0].name, "org.text.app.Main");
    }

    #[test]
    fn not_apk_unsigned_and_adversarial_inputs() {
        assert!(analyze_apk_bytes("x.apk", b"not a zip at all........", &ApkOptions::default()).is_err());
        let zip = build_zip(&[stored("hello.txt", b"hello")], None);
        let report = analyze_apk_bytes("x.zip", &zip, &ApkOptions::default()).unwrap();
        assert!(!report.is_apk);
        assert!(report.findings.iter().any(|f| f.id == "not-an-apk"));
        assert!(report.findings.iter().any(|f| f.id == "unsigned"));
        // Every truncation and single-byte mutation of a real report
        // input must return (Ok or Err), never panic.
        let apk = full_apk();
        for cut in (0..apk.len()).step_by(37) {
            let _ = analyze_apk_bytes("cut.apk", &apk[..cut], &ApkOptions::default());
        }
        for i in (0..apk.len()).step_by(53) {
            let mut mutated = apk.clone();
            mutated[i] ^= 0xFF;
            let _ = analyze_apk_bytes("mut.apk", &mutated, &ApkOptions::default());
        }
        // Size cap.
        let small = ApkOptions { max_file_bytes: 10, ..Default::default() };
        assert!(analyze_apk_bytes("big.apk", &apk, &small).is_err());
    }

    #[test]
    fn inflate_vectors_and_crc() {
        // zlib raw DEFLATE vectors (dynamic + fixed Huffman paths).
        let plain = "hello apk hello apk hello apk ".repeat(20);
        let out = inflate(&hex_bytes("cb48cdc9c957482cc856c818658db2a8c60200"), plain.len()).unwrap();
        assert_eq!(out, plain.as_bytes());
        let range: Vec<u8> = (0..4).flat_map(|_| 0u8..=255).collect();
        let compressed = hex_bytes("6360646266616563e7e0e4e2e6e1e5e3171014121611151397909492969195935750545256515553d7d0d4d2d6d1d5d33730343236313533b7b0b4b2b6b1b5b37770747276717573f7f0f4f2f6f1f5f30f080c0a0e090d0b8f888c8a8e898d8b4f484c4a4e494d4bcfc8cccacec9cdcb2f282c2a2e292d2bafa8acaaaea9adab6f686c6a6e696d6befe8eceaeee9edeb9f3071d2e42953a74d9f3173d6ec3973e7cd5fb070d1e2254b972d5fb172d5ea356bd7addfb071d3e62d5bb76ddfb173d7ee3d7bf7ed3f70f0d0e123478f1d3f71f2d4e93367cf9dbf70f1d2e52b57af5dbf71f3d6ed3b77efdd7ff0f0d1e3274f9f3d7ff1f2d5eb376fdfbdfff0f1d3e72f5fbf7dfff1f3d7ef3f7ffffd6718f5ffa8ff47b0ff01");
        assert_eq!(inflate(&compressed, range.len()).unwrap(), range);
        // Stored block.
        let mut stored_block = vec![0x01, 5, 0, 0xFA, 0xFF];
        stored_block.extend_from_slice(b"hello");
        assert_eq!(inflate(&stored_block, 5).unwrap(), b"hello");
        // Output cap is enforced.
        assert!(inflate(&hex_bytes("cb48cdc9c957482cc856c818658db2a8c60200"), 10).is_err());
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn duplicate_unsafe_encrypted_and_crc_mismatch() {
        let mut encrypted = stored("secret.bin", b"1234");
        encrypted.flags = 1;
        let mut bad_crc = stored("assets/bad.txt", b"data");
        bad_crc.crc ^= 0xFFFF;
        let entries = vec![
            stored("../evil.txt", b"x"),
            stored("dup.txt", b"a"),
            stored("dup.txt", b"b"),
            encrypted,
            bad_crc,
        ];
        let zip = build_zip(&entries, None);
        let report = analyze_apk_bytes("bad.zip", &zip, &ApkOptions::default()).unwrap();
        assert_eq!(report.entries.unsafe_paths, vec!["../evil.txt"]);
        assert_eq!(report.entries.duplicate_names, vec!["dup.txt"]);
        assert_eq!(report.entries.encrypted_entries, vec!["secret.bin"]);
        assert!(report.warnings.iter().any(|w| w.contains("CRC-32")), "{:?}", report.warnings);
        assert!(report.findings.iter().any(|f| f.id == "unsafe-entry-paths"));
    }
}
