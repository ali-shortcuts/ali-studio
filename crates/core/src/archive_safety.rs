//! Safe archive extraction primitives (wave 21, `.alipack`).
//!
//! The bundle reader validates entry *names* and checksums, but
//! extraction into a possibly pre-existing `overwrite=true`
//! directory used `create_dir_all` + `File::create`: a
//! pre-planted symlink component (or destination file) was
//! followed outside the restore dir, case/NFC-alias duplicates
//! (`A.txt` + `a.txt`, `é` composed + decomposed) overwrote each
//! other on Windows/macOS, Windows reserved/trailing-dot names
//! (`CON`, `file.`) were allowed, and no total extracted-size
//! cap existed (100k entries of unbounded size = disk fill).
//!
//! [`SafeExtractor`] is the shared fix every unpacker should
//! route through: names are validated per component, alias
//! duplicates and file/dir prefix conflicts are refused before
//! anything is written, parent components are created one at a
//! time with symlink refusal at each step, the destination is
//! created with `create_new` (never following a planted link),
//! and a caller-supplied total byte cap is enforced against
//! both the declared size and the bytes actually read (a lying
//! header cannot exceed it; partial files are removed).

use std::collections::BTreeSet;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

/// Default total extracted-size cap for a project bundle.
/// Media projects are legitimately multi-GB, so this is a
/// disk-fill backstop, not a tight quota; callers with a
/// smaller expected bundle pass their own cap.
pub const MAX_ARCHIVE_TOTAL_BYTES: u64 = 64 * 1024 * 1024 * 1024;
/// Entry-count cap, matching the bundle reader's existing cap.
pub const MAX_ARCHIVE_ENTRIES: usize = 100_000;

const WINDOWS_RESERVED: [&str; 22] = [
    "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7",
    "com8", "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
];

/// Validate one bundle-relative entry path. Refuses absolute
/// paths, drive/ADS colons, backslashes, control characters,
/// empty/`.`/`..` components, trailing dots or spaces (Windows
/// strips them, aliasing `file.` onto `file`), and Windows
/// reserved device names in any component (`CON`, `aux.txt`,
/// `dir/NUL`, superscript `COM¹` forms included).
pub fn validate_archive_entry_path(name: &str) -> Result<PathBuf, String> {
    // Total path cap: per-component caps alone allowed a
    // 100k-component name no filesystem can create.
    if name.len() > 4096 {
        return Err(format!(
            "unsafe archive entry path ({} bytes, over the 4096-byte cap)",
            name.len()
        ));
    }
    if name.is_empty()
        || name.starts_with('/')
        || name.contains('\\')
        || name.contains(':')
        || name.chars().any(|c| c.is_control())
    {
        return Err(format!("unsafe archive entry path {name:?}"));
    }
    let mut out = PathBuf::new();
    for part in name.split('/') {
        if part.is_empty() || part == "." || part == ".." {
            return Err(format!(
                "unsafe archive entry path {name:?} (component {part:?})"
            ));
        }
        if part.ends_with('.') || part.ends_with(' ') {
            return Err(format!(
                "unsafe archive entry path {name:?} (trailing dot/space in {part:?} aliases on Windows)"
            ));
        }
        if part.len() > 255 {
            return Err(format!(
                "unsafe archive entry path {name:?} (component over 255 bytes)"
            ));
        }
        // Reserved device name: stem before the first dot,
        // case-insensitive, superscript digits folded (Windows
        // treats COM¹ as COM1).
        let stem: String = part
            .split('.')
            .next()
            .unwrap_or(part)
            .chars()
            .map(|c| match c {
                '¹' => '1',
                '²' => '2',
                '³' => '3',
                c => c,
            })
            .collect::<String>()
            .to_ascii_lowercase();
        if WINDOWS_RESERVED.contains(&stem.as_str()) {
            return Err(format!(
                "unsafe archive entry path {name:?} (Windows reserved name {part:?})"
            ));
        }
        out.push(part);
    }
    Ok(out)
}

/// Canonical decomposition for the precomposed Latin letters a
/// bundle filename plausibly carries, so composed and
/// decomposed spellings alias to the same key (APFS is
/// normalization-insensitive; NTFS preserves but compares
/// case-insensitively). Full Unicode NFC needs a table this
/// lean crate does not carry; the Latin-1 / Latin Extended-A
/// range covers the realistic filename space, and anything
/// outside it still case-folds.
fn decompose(c: char, out: &mut String) {
    // (precomposed, base, combining mark) for Latin-1 letters.
    const GRAVE: char = '\u{300}';
    const ACUTE: char = '\u{301}';
    const CIRC: char = '\u{302}';
    const TILDE: char = '\u{303}';
    const DIAER: char = '\u{308}';
    const RING: char = '\u{30a}';
    const CEDILLA: char = '\u{327}';
    let pair = match c {
        'À'..='Å' => Some(('A', [GRAVE, ACUTE, CIRC, TILDE, DIAER, RING][c as usize - 'À' as usize])),
        'à'..='å' => Some(('a', [GRAVE, ACUTE, CIRC, TILDE, DIAER, RING][c as usize - 'à' as usize])),
        'È'..='Ë' => Some(('E', [GRAVE, ACUTE, CIRC, DIAER][c as usize - 'È' as usize])),
        'è'..='ë' => Some(('e', [GRAVE, ACUTE, CIRC, DIAER][c as usize - 'è' as usize])),
        'Ì'..='Ï' => Some(('I', [GRAVE, ACUTE, CIRC, DIAER][c as usize - 'Ì' as usize])),
        'ì'..='ï' => Some(('i', [GRAVE, ACUTE, CIRC, DIAER][c as usize - 'ì' as usize])),
        'Ò'..='Ö' => Some(('O', [GRAVE, ACUTE, CIRC, TILDE, DIAER][c as usize - 'Ò' as usize])),
        'ò'..='ö' => Some(('o', [GRAVE, ACUTE, CIRC, TILDE, DIAER][c as usize - 'ò' as usize])),
        'Ù'..='Ü' => Some(('U', [GRAVE, ACUTE, CIRC, DIAER][c as usize - 'Ù' as usize])),
        'ù'..='ü' => Some(('u', [GRAVE, ACUTE, CIRC, DIAER][c as usize - 'ù' as usize])),
        'Ç' => Some(('C', CEDILLA)),
        'ç' => Some(('c', CEDILLA)),
        'Ñ' => Some(('N', TILDE)),
        'ñ' => Some(('n', TILDE)),
        'Ý' => Some(('Y', ACUTE)),
        'ý' => Some(('y', ACUTE)),
        'ÿ' => Some(('y', DIAER)),
        'Ÿ' => Some(('Y', DIAER)),
        _ => None,
    };
    match pair {
        Some((base, mark)) => {
            out.push(base);
            out.push(mark);
        }
        None => out.push(c),
    }
}

/// Alias key for duplicate detection: Unicode lowercase +
/// canonical decomposition, so `A.txt`/`a.txt` and composed /
/// decomposed `café.txt` collide exactly as they would on a
/// case/normalization-insensitive filesystem.
pub fn archive_alias_key(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for c in name.chars() {
        for lower in c.to_lowercase() {
            // Case-fold equivalents `to_lowercase` alone misses:
            // final sigma folds to sigma, micro sign to mu, long
            // s to s — case-insensitive filesystems alias these.
            let folded = match lower {
                '\u{3c2}' => '\u{3c3}',
                '\u{b5}' => '\u{3bc}',
                '\u{17f}' => 's',
                c => c,
            };
            decompose(folded, &mut out);
        }
    }
    out
}

/// True when `key` is under an earlier file entry (`a` then
/// `a/b`) or an earlier entry is under `key` (`a/b` then `a`).
/// BTree range/ancestor lookups, not a scan: 100k entries must
/// not turn pre-flight quadratic.
fn prefix_conflict(seen: &BTreeSet<String>, key: &str) -> bool {
    let mut ancestor = String::new();
    for part in key.split('/').take(key.matches('/').count()) {
        if !ancestor.is_empty() {
            ancestor.push('/');
        }
        ancestor.push_str(part);
        if seen.contains(&ancestor) {
            return true;
        }
    }
    let prefix = format!("{key}/");
    // First key at/after the prefix: a bounded range ending at
    // "{prefix}\u{10ffff}" missed nested names sorting at or
    // past that bound (e.g. "a/\u{10ffff}" before "a").
    seen.range(prefix.clone()..)
        .next()
        .is_some_and(|k| k.starts_with(&prefix))
}

/// Stateful extraction into one restore directory. See module
/// docs. `overwrite` permits replacing an existing *regular
/// file* (removed, then created fresh — never truncated
/// through a link); symlinks are refused either way.
pub struct SafeExtractor {
    root: PathBuf,
    max_total_bytes: u64,
    overwrite: bool,
    total_bytes: u64,
    seen: BTreeSet<String>,
}

impl SafeExtractor {
    pub fn new(root: &Path, max_total_bytes: u64, overwrite: bool) -> Result<Self, String> {
        std::fs::create_dir_all(root)
            .map_err(|e| format!("create {}: {e}", root.display()))?;
        let root = root
            .canonicalize()
            .map_err(|e| format!("resolve {}: {e}", root.display()))?;
        Ok(Self {
            root,
            max_total_bytes,
            overwrite,
            total_bytes: 0,
            seen: BTreeSet::new(),
        })
    }

    pub fn total_bytes(&self) -> u64 {
        self.total_bytes
    }

    /// Pre-flight a whole bundle without writing: name rules,
    /// alias duplicates, file/dir prefix conflicts, entry cap
    /// and the total declared-size cap. Bundle readers call this
    /// during the verify pass so a hostile bundle is refused
    /// before extraction starts. Does not consume the extractor:
    /// [`Self::extract_entry`] re-checks each entry as it writes.
    pub fn check_entries(
        entries: &[(String, u64)],
        max_total_bytes: u64,
    ) -> Result<(), String> {
        if entries.len() > MAX_ARCHIVE_ENTRIES {
            return Err(format!("archive over entry cap ({MAX_ARCHIVE_ENTRIES})"));
        }
        let mut seen: BTreeSet<String> = BTreeSet::new();
        let mut total: u64 = 0;
        for (name, size) in entries {
            validate_archive_entry_path(name)?;
            let key = archive_alias_key(name);
            if seen.contains(&key) || prefix_conflict(&seen, &key) {
                return Err(format!(
                    "duplicate/conflicting archive entry {name:?} (case/normalization alias or file/directory prefix)"
                ));
            }
            total = total.checked_add(*size).ok_or_else(|| {
                "archive total size overflow".to_string()
            })?;
            if total > max_total_bytes {
                return Err(format!(
                    "archive exceeds the total extracted-size cap ({max_total_bytes} bytes)"
                ));
            }
            seen.insert(key);
        }
        Ok(())
    }

    fn check_entry(
        &mut self,
        name: &str,
        declared_size: u64,
    ) -> Result<(PathBuf, String), String> {
        let rel = validate_archive_entry_path(name)?;
        if self.seen.len() >= MAX_ARCHIVE_ENTRIES {
            return Err(format!("archive over entry cap ({MAX_ARCHIVE_ENTRIES})"));
        }
        let key = archive_alias_key(name);
        if self.seen.contains(&key) {
            return Err(format!(
                "duplicate archive entry {name:?} (case/normalization alias of an earlier entry)"
            ));
        }
        if prefix_conflict(&self.seen, &key) {
            return Err(format!(
                "archive entry {name:?} conflicts with an earlier entry (file/directory prefix)"
            ));
        }
        if declared_size > self.max_total_bytes.saturating_sub(self.total_bytes) {
            return Err(format!(
                "archive entry {name:?} exceeds the total extracted-size cap ({} bytes)",
                self.max_total_bytes
            ));
        }
        self.seen.insert(key.clone());
        Ok((rel, key))
    }

    /// Extract one entry. `declared_size` is the header size;
    /// the bytes actually read must match it and fit the cap.
    /// A failed entry does not consume its name: the seen-set
    /// entry is rolled back so the caller may retry it (the
    /// partial file is already removed on failure).
    pub fn extract_entry(
        &mut self,
        name: &str,
        declared_size: u64,
        data: &mut dyn Read,
    ) -> Result<PathBuf, String> {
        let (rel, key) = self.check_entry(name, declared_size)?;
        match self.extract_checked(name, declared_size, data, &rel) {
            Ok(dest) => Ok(dest),
            Err(e) => {
                self.seen.remove(&key);
                Err(e)
            }
        }
    }

    fn extract_checked(
        &mut self,
        name: &str,
        declared_size: u64,
        data: &mut dyn Read,
        rel: &Path,
    ) -> Result<PathBuf, String> {
        let rel = rel.to_path_buf();
        let dest = self.root.join(&rel);
        // Parent components one at a time: an existing component
        // that is a symlink (or not a directory) refuses the
        // entry instead of being followed outside the root.
        let mut cur = self.root.clone();
        if let Some(parent) = rel.parent() {
            for part in parent.components() {
                cur.push(part.as_os_str());
                match std::fs::symlink_metadata(&cur) {
                    Ok(meta) => {
                        if meta.file_type().is_symlink() {
                            return Err(format!(
                                "archive entry {name:?}: parent component {} is a symlink; refused",
                                cur.display()
                            ));
                        }
                        if !meta.is_dir() {
                            return Err(format!(
                                "archive entry {name:?}: parent component {} is not a directory",
                                cur.display()
                            ));
                        }
                    }
                    Err(_) => {
                        std::fs::create_dir(&cur)
                            .map_err(|e| format!("create {}: {e}", cur.display()))?;
                        // Re-check after creation: a racing planter
                        // must not swap in a link unnoticed.
                        let meta = std::fs::symlink_metadata(&cur)
                            .map_err(|e| format!("stat {}: {e}", cur.display()))?;
                        if meta.file_type().is_symlink() || !meta.is_dir() {
                            return Err(format!(
                                "archive entry {name:?}: parent component {} is not a plain directory; refused",
                                cur.display()
                            ));
                        }
                    }
                }
            }
        }
        // Destination: never follow a planted link. An existing
        // regular file is removed first (overwrite only), then
        // create_new makes the create itself atomic.
        if let Ok(meta) = std::fs::symlink_metadata(&dest) {
            if meta.file_type().is_symlink() {
                return Err(format!(
                    "archive entry {name:?}: destination is a symlink; refused"
                ));
            }
            if meta.is_dir() {
                return Err(format!(
                    "archive entry {name:?}: destination is a directory; refused"
                ));
            }
            if !self.overwrite {
                return Err(format!(
                    "archive entry {name:?}: destination exists (pass overwrite to replace it)"
                ));
            }
            std::fs::remove_file(&dest)
                .map_err(|e| format!("remove {}: {e}", dest.display()))?;
        }
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            // O_NOFOLLOW: even if a link races in after the check
            // above, the open refuses it instead of following.
            #[cfg(target_os = "macos")]
            const O_NOFOLLOW: i32 = 0x0100;
            #[cfg(not(target_os = "macos"))]
            const O_NOFOLLOW: i32 = 0o400_000;
            opts.custom_flags(O_NOFOLLOW);
        }
        let mut file = opts
            .open(&dest)
            .map_err(|e| format!("create {}: {e}", dest.display()))?;
        // Read at most cap+1 / declared+1: a header that lies
        // about its size cannot write past either bound.
        let budget = declared_size
            .saturating_add(1)
            .min(self.max_total_bytes.saturating_sub(self.total_bytes).saturating_add(1));
        let written = std::io::copy(&mut data.take(budget), &mut file)
            .map_err(|e| format!("extract {}: {e}", dest.display()));
        let written = match written {
            Ok(n) if n == declared_size => n,
            Ok(n) => {
                drop(file);
                let _ = std::fs::remove_file(&dest);
                return Err(format!(
                    "archive entry {name:?}: size mismatch (declared {declared_size}, read {n}); partial file removed"
                ));
            }
            Err(e) => {
                drop(file);
                let _ = std::fs::remove_file(&dest);
                return Err(e);
            }
        };
        if let Err(e) = file.flush() {
            // Same partial-file cleanup as the size-mismatch
            // path: a retry must not trip over the leftover.
            drop(file);
            let _ = std::fs::remove_file(&dest);
            return Err(format!("extract {}: {e}", dest.display()));
        }
        self.total_bytes += written;
        Ok(dest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "ali-archive-safety-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn reserved_trailing_and_traversal_names_refuse() {
        for bad in [
            "../evil", "/abs", "media/../../evil", "C:/evil", "a\\b", "CON", "con.txt",
            "dir/AUX", "com1", "LPT9.dat", "COM¹", "file.", "file ", "dir./x", "a//b",
            "a/./b", "stream:ads", "",
        ] {
            assert!(validate_archive_entry_path(bad).is_err(), "{bad:?}");
        }
        for good in ["media/ok.mp4", "console.txt", "auxiliary/a.txt", "file.txt"] {
            assert!(validate_archive_entry_path(good).is_ok(), "{good:?}");
        }
    }

    #[test]
    fn case_and_nfc_alias_duplicates_refuse() {
        let root = temp_root("alias");
        let entries = |names: &[&str]| -> Vec<(String, u64)> {
            names.iter().map(|n| (n.to_string(), 1)).collect()
        };
        assert!(SafeExtractor::check_entries(&entries(&["media/A.txt", "media/a.txt"]), 1024).is_err());
        // Composed vs decomposed é.
        assert!(SafeExtractor::check_entries(
            &entries(&["caf\u{e9}.txt", "cafe\u{301}.txt"]), 1024).is_err());
        // File/dir prefix conflict in either order / case.
        assert!(SafeExtractor::check_entries(&entries(&["media/A.txt", "media/a.txt/inner"]), 1024).is_err());
        assert!(SafeExtractor::check_entries(&entries(&["a/b", "A"]), 1024).is_err());
        assert!(SafeExtractor::check_entries(&entries(&["a/b", "a/c", "d.txt"]), 1024).is_ok());
        // Prefix conflict where the nested name sorts at/after
        // the old range upper bound ("a/\u{10ffff}"): the range
        // scan missed it when the nested entry came first.
        assert!(SafeExtractor::check_entries(
            &entries(&["a/\u{10ffff}", "a"]), 1024).is_err());
        assert!(SafeExtractor::check_entries(
            &entries(&["a/\u{10ffff}x", "a"]), 1024).is_err());
        // Case-fold equivalents lowercase alone misses: final
        // sigma, micro sign, long s all fold onto another letter
        // on case-insensitive filesystems.
        assert!(SafeExtractor::check_entries(
            &entries(&["\u{3a3}.txt", "\u{3c2}.txt"]), 1024).is_err());
        assert!(SafeExtractor::check_entries(
            &entries(&["\u{b5}.txt", "\u{3bc}.txt"]), 1024).is_err());
        assert!(SafeExtractor::check_entries(
            &entries(&["\u{17f}.txt", "S.txt"]), 1024).is_err());
        let _ = root;
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn size_cap_enforced_on_declared_and_actual() {
        let root = temp_root("cap");
        let mut ex = SafeExtractor::new(&root, 10, true).unwrap();
        assert!(SafeExtractor::check_entries(&[("big.bin".into(), 11)], 10).is_err());
        // Declared fits, stream lies longer: refused, no partial.
        let mut lying: &[u8] = b"0123456789ABCDEF";
        assert!(ex.extract_entry("lie.bin", 4, &mut lying).is_err());
        assert!(!root.join("lie.bin").exists());
        // Exact fit works; the next byte over the total refuses.
        let mut exact: &[u8] = b"0123456789";
        ex.extract_entry("ok.bin", 10, &mut exact).unwrap();
        assert_eq!(ex.total_bytes(), 10);
        let mut one: &[u8] = b"x";
        assert!(ex.extract_entry("one.bin", 1, &mut one).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn failed_entry_can_be_retried() {
        // A failed extraction (size mismatch) must not poison
        // the seen-set: the same entry retried with correct
        // bytes succeeds instead of reporting a duplicate.
        let root = temp_root("retry");
        let mut ex = SafeExtractor::new(&root, 1024, true).unwrap();
        let mut lying: &[u8] = b"0123456789ABCDEF";
        assert!(ex.extract_entry("retry.bin", 4, &mut lying).is_err());
        let mut exact: &[u8] = b"0123";
        ex.extract_entry("retry.bin", 4, &mut exact).unwrap();
        assert_eq!(std::fs::read(root.join("retry.bin")).unwrap(), b"0123");
        assert_eq!(ex.total_bytes(), 4);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn planted_symlinks_are_never_followed() {
        let root = temp_root("links");
        let outside = temp_root("outside");
        std::fs::write(outside.join("victim.txt"), b"original").unwrap();
        // Symlink parent component.
        std::os::unix::fs::symlink(&outside, root.join("media")).unwrap();
        // Symlink destination file.
        std::os::unix::fs::symlink(outside.join("victim.txt"), root.join("dest.txt")).unwrap();
        let mut ex = SafeExtractor::new(&root, 1024, true).unwrap();
        let mut data: &[u8] = b"pwned";
        assert!(ex.extract_entry("media/evil.txt", 5, &mut data).is_err());
        let mut data: &[u8] = b"pwned";
        assert!(ex.extract_entry("dest.txt", 5, &mut data).is_err());
        assert_eq!(
            std::fs::read(outside.join("victim.txt")).unwrap(),
            b"original"
        );
        assert!(!outside.join("evil.txt").exists());
        // Normal nested extraction still works, overwrite of a
        // regular file replaces it.
        let mut data: &[u8] = b"hello";
        ex.extract_entry("sub/dir/ok.txt", 5, &mut data).unwrap();
        assert_eq!(std::fs::read(root.join("sub/dir/ok.txt")).unwrap(), b"hello");
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&outside);
    }
}
